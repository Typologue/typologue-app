use std::cell::RefCell;

use html5ever::{
    LocalName,
    tokenizer::{
        BufferQueue, CharacterTokens, EndTag, StartTag, Tag, TagToken, Token, TokenSink,
        TokenSinkResult, Tokenizer, states::RawKind,
    },
};
use icu_normalizer::ComposingNormalizer;
use unicode_segmentation::UnicodeSegmentation;

use super::text::{RubyReading, supported_kana_reading};
use crate::{Failure, Result};

mod metadata;

const MAX_RUBY_SPANS: usize = super::MAX_CONTENT_BYTES / 3;
const MAX_READING_BYTES: usize = 512;
const MAX_AUXILIARY_BYTES: usize = 64 * 1024;

pub struct Page {
    pub title: String,
    pub author: String,
    pub body: String,
    pub(super) ruby: Vec<RubyReading>,
}

#[derive(Clone, Copy)]
pub(super) enum Publisher {
    Bbc,
    Nhk,
    Kbs,
    KoreanWikipedia,
}

impl Publisher {
    pub(super) fn of(url: &url::Url) -> Option<Self> {
        match url.host_str()? {
            "www.bbc.co.uk" | "bbc.co.uk" | "www.bbc.com" | "bbc.com"
                if url.path().starts_with("/news/") =>
            {
                Some(Self::Bbc)
            }
            "news.web.nhk" | "www3.nhk.or.jp" | "www.nhk.or.jp"
                if url.path().starts_with("/news/") || url.path().starts_with("/newsweb/") =>
            {
                Some(Self::Nhk)
            }
            "world.kbs.co.kr" if url.path() == "/service/contents_view.htm" => Some(Self::Kbs),
            "ko.wikipedia.org"
                if url.path() == "/"
                    && url.query_pairs().any(|(key, id)| {
                        key == "curid" && id.parse::<u64>().is_ok_and(|id| id > 0)
                    }) =>
            {
                Some(Self::KoreanWikipedia)
            }
            _ => None,
        }
    }

    pub(super) fn extract(self, source: &str, destination: Option<&url::Url>) -> Result<Page> {
        let mut page = extract_document(
            source,
            Document {
                publisher: Some(self),
                destination: destination.cloned(),
                web_article: matches!(self, Self::Kbs | Self::KoreanWikipedia),
                ..Document::default()
            },
        )?;
        if matches!(self, Self::KoreanWikipedia) {
            let encyclopedia = " - \u{c704}\u{d0a4}\u{bc31}\u{acfc}, \u{c6b0}\u{b9ac} \u{baa8}\u{b450}\u{c758} \u{bc31}\u{acfc}\u{c0ac}\u{c804}";
            if let Some(title) = page.title.strip_suffix(encyclopedia) {
                page.title = title.into();
            }
            if page.author.is_empty() {
                page.author = "Wikipedia contributors".into();
            }
        }
        Ok(page)
    }
}

pub fn extract(source: &str) -> Result<Page> {
    extract_document(source, Document::default())
}

pub(super) fn extract_web(source: &str, destination: Option<&url::Url>) -> Result<Page> {
    extract_document(
        source,
        Document {
            web_article: true,
            destination: destination.cloned(),
            ..Document::default()
        },
    )
}

pub fn extract_wikipedia_featured(source: &str) -> Result<Page> {
    let mut page = extract_document(
        source,
        Document {
            wikipedia_featured: true,
            ..Document::default()
        },
    )?;
    if let Some(title) = page.title.strip_suffix(" - Wikipedia") {
        page.title = title.into();
    }
    if page.author.is_empty() {
        page.author = "Wikipedia contributors".into();
    }
    Ok(page)
}

fn extract_document(source: &str, document: Document) -> Result<Page> {
    let queue = BufferQueue::default();
    queue.push_back(source.into());
    let tokenizer = Tokenizer::new(Sink(RefCell::new(document)), Default::default());
    let _ = tokenizer.feed(&queue);
    tokenizer.end();
    tokenizer.sink.0.into_inner().finish()
}

struct Sink(RefCell<Document>);

impl TokenSink for Sink {
    type Handle = ();

    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
        let mut document = self.0.borrow_mut();
        match token {
            TagToken(tag) if tag.kind == StartTag => return document.start(tag),
            TagToken(tag) if tag.kind == EndTag => document.end(tag.name.as_ref()),
            CharacterTokens(text) => document.text(&text),
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

#[derive(Default)]
struct Document {
    web_article: bool,
    wikipedia_featured: bool,
    publisher: Option<Publisher>,
    destination: Option<url::Url>,
    access_required: bool,
    auxiliary: Option<Auxiliary>,
    prose_scope: Option<(String, usize)>,
    prose: Candidate,
    metadata_title: String,
    document_title: String,
    author: String,
    structured: Vec<metadata::Article>,
    in_title: bool,
    in_head: bool,
    in_block: bool,
    ignored: Option<(String, usize)>,
    active: Vec<ActiveCandidate>,
    candidates: Vec<Candidate>,
    running: String,
    in_link: bool,
    has_unlinked_prose: bool,
    line_break: bool,
    running_ruby: Vec<RubyReading>,
    ruby: Option<RubyCapture>,
}

struct Auxiliary {
    tag: &'static str,
    text: Option<String>,
}

#[derive(Clone, Copy, Default, PartialOrd, Ord, PartialEq, Eq)]
enum Region {
    #[default]
    Page,
    Main,
    Article,
    ArticleBody,
}

struct ActiveCandidate {
    tag: LocalName,
    depth: usize,
    index: usize,
}

#[derive(Default)]
struct Candidate {
    region: Region,
    bytes: usize,
    blocks: Vec<Paragraph>,
}

impl Candidate {
    fn rank(&self, web_article: bool) -> (Region, usize, Region) {
        if web_article && matches!(self.region, Region::Main | Region::Article) {
            // A small story card nested in main should not outrank the prose beside it.
            let weight = if self.region == Region::Article { 2 } else { 1 };
            (Region::Main, self.bytes * weight, self.region)
        } else {
            (self.region, self.bytes, self.region)
        }
    }

    fn append(&mut self, paragraph: Paragraph) {
        self.bytes += paragraph.text.len();
        self.blocks.push(paragraph);
    }
}

struct Paragraph {
    text: String,
    ruby: Vec<RubyReading>,
}

struct RubyCapture {
    depth: usize,
    ambiguous: bool,
    next_base: usize,
    current_base: Option<usize>,
    bases: Vec<[usize; 2]>,
    readings: Vec<RubyReading>,
    current_reading: Option<RubyReading>,
}

impl RubyCapture {
    fn new(start: usize) -> Self {
        Self {
            depth: 1,
            ambiguous: false,
            next_base: start,
            current_base: None,
            bases: Vec::new(),
            readings: Vec::new(),
            current_reading: None,
        }
    }

    fn finish_base(&mut self, end: usize) {
        if let Some(start) = self.current_base.take() {
            if self.bases.len() == MAX_RUBY_SPANS {
                self.ambiguous = true;
            } else {
                self.bases.push([start, end]);
            }
        }
    }

    fn begin_reading(&mut self, end: usize) {
        self.finish_reading();
        self.finish_base(end);
        self.current_reading = Some(RubyReading {
            span: [self.next_base, end],
            reading: String::new(),
        });
        self.next_base = end;
    }

    fn finish_reading(&mut self) {
        if let Some(reading) = self.current_reading.take() {
            if self.readings.len() == MAX_RUBY_SPANS {
                self.ambiguous = true;
            } else {
                self.readings.push(reading);
            }
        }
    }

    fn finish(mut self, paragraph: &str, output: &mut Vec<RubyReading>) {
        self.finish_reading();
        if self.ambiguous || self.readings.is_empty() {
            return;
        }
        let Some(inferred) = self
            .readings
            .iter()
            .map(|ruby| trimmed_span(paragraph, ruby.span))
            .collect::<Option<Vec<_>>>()
        else {
            if self.bases.len() == self.readings.len() {
                // Older XHTML can put each explicit base before the entire reading sequence.
                self.bases.retain_mut(|base| {
                    if let Some(span) = trimmed_span(paragraph, *base) {
                        *base = span;
                        true
                    } else {
                        false
                    }
                });
                if self.bases.len() == self.readings.len()
                    && self
                        .bases
                        .windows(2)
                        .all(|pair| paragraph[pair[0][1]..pair[1][0]].trim().is_empty())
                    && whitespace_between(paragraph, self.readings[0].span[0], self.bases[0][0])
                    && whitespace_between(
                        paragraph,
                        self.bases.last().expect("ruby bases")[1],
                        self.readings[0].span[1],
                    )
                    && self.readings[1..].iter().all(|reading| {
                        whitespace_between(paragraph, reading.span[0], reading.span[1])
                    })
                {
                    append_readings(output, self.bases, self.readings);
                }
            }
            return;
        };
        append_readings(output, inferred, self.readings);
    }
}

fn trimmed_span(text: &str, [start, end]: [usize; 2]) -> Option<[usize; 2]> {
    let value = text.get(start..end)?;
    let nonempty = value.trim();
    if nonempty.is_empty() {
        return None;
    }
    let trimmed_start = start + value.len() - value.trim_start().len();
    Some([trimmed_start, trimmed_start + nonempty.len()])
}

fn whitespace_between(text: &str, start: usize, end: usize) -> bool {
    text.get(start..end)
        .is_some_and(|chunk| chunk.trim().is_empty())
}

fn append_readings(
    output: &mut Vec<RubyReading>,
    spans: Vec<[usize; 2]>,
    readings: Vec<RubyReading>,
) {
    let nfc = ComposingNormalizer::new_nfc();
    for (span, ruby) in spans.into_iter().zip(readings) {
        if output.len() >= MAX_RUBY_SPANS {
            break;
        }
        let reading = nfc.normalize(ruby.reading.trim());
        if supported_kana_reading(&reading) {
            output.push(RubyReading {
                span,
                reading: reading.into_owned(),
            });
        }
    }
}

impl Document {
    fn finish(mut self) -> Result<Page> {
        self.flush();
        if self.access_required {
            return Err(Failure::new(
                "article_access_required",
                false,
                "the publisher asks readers to continue on its website",
            ));
        }
        let mut best = if self.prose.bytes > 0 {
            self.prose
        } else {
            self.candidates
                .into_iter()
                .filter(|item| {
                    item.bytes > 0 && (self.publisher.is_none() || item.region == Region::Article)
                })
                .max_by_key(|item| item.rank(self.web_article))
                .ok_or_else(|| Failure::invalid("the page has no readable article text"))?
        };
        let document_title = clean(&self.document_title);
        let published_title = if self.metadata_title.is_empty() {
            &document_title
        } else {
            &self.metadata_title
        };
        let structured = metadata::preferred(&self.structured, published_title);
        let title = if self.metadata_title.is_empty() {
            structured
                .filter(|article| !article.title.is_empty())
                .map_or(document_title, |article| article.title.clone())
        } else {
            self.metadata_title
        };
        let author = if self.author.is_empty() {
            structured.map_or_else(String::new, |article| article.author.clone())
        } else {
            self.author
        };
        if best.blocks.len() > 1
            && best
                .blocks
                .first()
                .is_some_and(|block| block.text == ComposingNormalizer::new_nfc().normalize(&title))
        {
            best.blocks.remove(0);
        }
        let mut body = String::new();
        let mut ruby = Vec::new();
        for block in best.blocks {
            if !body.is_empty() {
                body.push_str("\n\n");
            }
            let offset = body.len();
            body.push_str(&block.text);
            ruby.extend(
                block
                    .ruby
                    .into_iter()
                    .take(MAX_RUBY_SPANS - ruby.len())
                    .map(|mut reading| {
                        reading.span[0] += offset;
                        reading.span[1] += offset;
                        reading
                    }),
            );
        }
        if body.starts_with('\u{feff}') {
            let bom = '\u{feff}'.len_utf8();
            body.drain(..bom);
            ruby.retain_mut(|reading| {
                if reading.span[0] < bom {
                    return false;
                }
                reading.span[0] -= bom;
                reading.span[1] -= bom;
                true
            });
        }
        Ok(Page {
            title,
            author,
            body,
            ruby,
        })
    }

    fn start(&mut self, tag: Tag) -> TokenSinkResult<()> {
        let name = tag.name.as_ref();
        let raw = match name {
            "script" => Some(RawKind::ScriptData),
            "style" | "iframe" | "xmp" | "noembed" | "noframes" | "noscript" => {
                Some(RawKind::Rawtext)
            }
            "title" | "textarea" => Some(RawKind::Rcdata),
            _ => None,
        };
        let next = raw.map_or(TokenSinkResult::Continue, TokenSinkResult::RawData);
        if self.auxiliary.is_some() {
            return next;
        }
        if let Some((ignored, depth)) = &mut self.ignored {
            if ignored == name {
                *depth += 1;
            }
            return next;
        }
        if (self.web_article || self.publisher.is_some())
            && name == "script"
            && attr(&tag, "type").is_some_and(|kind| {
                kind.split(';')
                    .next()
                    .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/ld+json"))
            })
        {
            self.auxiliary = Some(Auxiliary {
                tag: "script",
                text: Some(String::new()),
            });
            return next;
        }
        if matches!(self.publisher, Some(Publisher::Nhk))
            && name == "button"
            && self
                .active
                .iter()
                .any(|candidate| candidate.tag.as_ref() == "main")
        {
            self.flush();
            self.auxiliary = Some(Auxiliary {
                tag: "button",
                text: Some(String::new()),
            });
            return next;
        }
        if matches!(name, "rp" | "rtc")
            && let Some(ruby) = &mut self.ruby
        {
            ruby.finish_reading();
        }
        if !is_void(name)
            && (matches!(
                name,
                "script"
                    | "style"
                    | "noscript"
                    | "template"
                    | "svg"
                    | "math"
                    | "form"
                    | "iframe"
                    | "nav"
                    | "aside"
                    | "footer"
                    | "rp"
                    | "rtc"
                    | "textarea"
                    | "xmp"
                    | "noembed"
                    | "noframes"
            ) || name == "rt" && self.ruby.is_none()
                || attr(&tag, "hidden").is_some()
                || attr(&tag, "aria-hidden") == Some("true")
                || self.web_article && web_chrome(&tag, self.active.is_empty())
                || self
                    .publisher
                    .is_some_and(|publisher| publisher.chrome(&tag))
                || self.wikipedia_featured && wikipedia_featured_chrome(&tag))
        {
            if name == "rt"
                && let Some(ruby) = &mut self.ruby
            {
                ruby.finish_reading();
                ruby.finish_base(self.running.len());
                ruby.next_base = self.running.len();
                ruby.bases.clear();
            }
            if tag.self_closing && matches!(name, "rt" | "rp" | "rtc") {
                return next;
            }
            self.ignored = Some((name.into(), 1));
            return next;
        }
        if ruby_boundary(name) {
            if let Some(ruby) = &mut self.ruby
                && ruby.current_reading.is_some()
            {
                ruby.ambiguous = true;
                self.ignored = Some((name.into(), 1));
                return next;
            }
            self.ruby = None;
        } else if self.start_ruby(name) {
            if tag.self_closing {
                self.end(name);
            }
            return next;
        }
        if let Some((tag, depth)) = &mut self.prose_scope {
            if tag == name {
                *depth += 1;
            }
        } else if self.publisher.is_some_and(|publisher| {
            publisher.prose_region(
                &tag,
                self.active
                    .iter()
                    .any(|candidate| candidate.tag.as_ref() == "article"),
            )
        }) {
            self.flush();
            self.prose_scope = Some((name.into(), 1));
        }
        if !is_void(name) && self.start_candidate(&tag) {
            return next;
        }
        match name {
            "head" => self.in_head = true,
            "body" => self.in_head = false,
            "title" => self.in_title = true,
            "meta" => self.metadata(&tag),
            "br" if self.in_block || !self.active.is_empty() || self.prose_scope.is_some() => {
                if self.web_article && self.line_break {
                    self.flush();
                } else {
                    self.running.push(' ');
                    self.line_break = true;
                }
            }
            "a" if self.web_article => self.in_link = attr(&tag, "href").is_some(),
            _ if is_text_block(name) => {
                self.flush();
                self.in_block = true;
            }
            "div" | "section" | "article" | "main" => self.flush(),
            _ => {}
        }
        next
    }

    fn end(&mut self, name: &str) {
        if let Some(auxiliary) = &self.auxiliary {
            if auxiliary.tag == name {
                let auxiliary = self.auxiliary.take().expect("matched auxiliary block");
                self.read_auxiliary(auxiliary);
            }
            return;
        }
        if let Some((ignored, depth)) = &mut self.ignored {
            if ignored == name {
                *depth -= 1;
                if *depth == 0 {
                    self.ignored = None;
                }
            }
            return;
        }
        if ruby_boundary(name) {
            self.ruby = None;
        } else if self.end_ruby(name) {
            return;
        }
        if let Some((tag, depth)) = &mut self.prose_scope
            && tag == name
        {
            *depth -= 1;
            if *depth == 0 {
                self.flush();
                self.prose_scope = None;
            }
        }
        if self.end_candidate(name) {
            return;
        }
        match name {
            "head" => self.in_head = false,
            "title" => self.in_title = false,
            "a" => self.in_link = false,
            _ if is_text_block(name) => {
                self.flush();
                self.in_block = false;
            }
            "div" | "section" | "article" | "main" | "body" => self.flush(),
            _ => {}
        }
    }

    fn text(&mut self, text: &str) {
        if let Some(auxiliary) = &mut self.auxiliary {
            if let Some(buffer) = &mut auxiliary.text {
                if buffer.len() + text.len() <= MAX_AUXILIARY_BYTES {
                    buffer.push_str(text);
                } else {
                    auxiliary.text = None;
                }
            }
            return;
        }
        if self.ignored.is_some() {
            return;
        }
        if let Some(ruby) = &mut self.ruby
            && let Some(reading) = &mut ruby.current_reading
        {
            if reading.reading.len() + text.len() <= MAX_READING_BYTES {
                reading.reading.push_str(text);
            } else {
                ruby.ambiguous = true;
            }
            return;
        }
        if self.in_title {
            self.document_title.push_str(text);
        } else if !self.in_head
            && (self.in_block || !self.active.is_empty() || self.prose_scope.is_some())
        {
            if self.web_article {
                self.line_break &= text.chars().all(char::is_whitespace);
                if !self.in_link {
                    self.has_unlinked_prose |= text.chars().any(char::is_alphanumeric);
                }
            }
            self.running.push_str(text);
        }
    }

    fn start_ruby(&mut self, name: &str) -> bool {
        let position = self.running.len();
        if name == "ruby" {
            if let Some(ruby) = &mut self.ruby {
                ruby.ambiguous = true;
                if ruby.current_reading.is_some() {
                    self.ignored = Some(("ruby".into(), 1));
                } else {
                    ruby.depth += 1;
                }
            } else if !self.in_head
                && (self.in_block || !self.active.is_empty() || self.prose_scope.is_some())
            {
                self.ruby = Some(RubyCapture::new(position));
            }
            return true;
        }
        let Some(ruby) = &mut self.ruby else {
            return false;
        };
        match name {
            "rt" => {
                ruby.begin_reading(position);
                true
            }
            "rb" => {
                ruby.finish_reading();
                ruby.finish_base(position);
                ruby.current_base = Some(position);
                true
            }
            _ => ruby.current_reading.is_some(),
        }
    }

    fn end_ruby(&mut self, name: &str) -> bool {
        let Some(ruby) = &mut self.ruby else {
            return false;
        };
        match name {
            "rt" => ruby.finish_reading(),
            "rb" => ruby.finish_base(self.running.len()),
            "ruby" => {
                ruby.finish_reading();
                ruby.depth -= 1;
                if ruby.depth == 0 {
                    let ruby = self.ruby.take().expect("closed ruby");
                    ruby.finish(&self.running, &mut self.running_ruby);
                }
            }
            _ => return ruby.current_reading.is_some(),
        }
        true
    }

    fn start_candidate(&mut self, tag: &Tag) -> bool {
        let web_region = self.web_article.then(|| web_region(tag)).flatten();
        let region = web_region.or(match tag.name.as_ref() {
            "main" => Some(Region::Main),
            "article" => Some(Region::Article),
            _ => None,
        });
        if let Some(region) = region
            && self.candidates.len() < 64
            && self
                .active
                .last()
                .is_none_or(|active| self.candidates[active.index].region != Region::ArticleBody)
        {
            self.flush();
            let index = self.candidates.len();
            self.candidates.push(Candidate {
                region,
                ..Candidate::default()
            });
            self.active.push(ActiveCandidate {
                tag: tag.name.clone(),
                depth: 1,
                index,
            });
            return true;
        }
        if let Some(active) = self
            .active
            .iter_mut()
            .rev()
            .find(|active| active.tag == tag.name)
        {
            active.depth += 1;
        }
        false
    }

    fn end_candidate(&mut self, name: &str) -> bool {
        if let Some(index) = self
            .active
            .iter()
            .rposition(|active| active.tag.as_ref() == name)
        {
            self.active[index].depth -= 1;
            if self.active[index].depth == 0 {
                self.flush();
                self.active.truncate(index);
                return true;
            }
        }
        false
    }

    fn flush(&mut self) {
        self.ruby = None;
        self.line_break = false;
        if self.web_article && !std::mem::take(&mut self.has_unlinked_prose) {
            self.running.clear();
            self.running_ruby.clear();
            return;
        }
        let mut paragraph = clean_paragraph(&self.running, std::mem::take(&mut self.running_ruby));
        self.running.clear();
        if self.wikipedia_featured
            && let Some(excerpt) = paragraph
                .text
                .strip_suffix(" (Full article...)")
                .or_else(|| {
                    paragraph
                        .text
                        .strip_suffix(".)")?
                        .rsplit_once(" (This article is part of a featured topic: ")
                        .map(|(excerpt, _)| excerpt)
                })
        {
            paragraph.text.truncate(excerpt.len());
            paragraph
                .ruby
                .retain(|ruby| ruby.span[1] <= paragraph.text.len());
        }
        if !paragraph.text.chars().any(char::is_alphanumeric)
            || matches!(self.publisher, Some(Publisher::Kbs))
                && paragraph.text.starts_with("[\u{c0ac}\u{c9c4} = ")
                && paragraph.text.ends_with(']')
        {
            return;
        }
        if self.prose_scope.is_some() {
            self.prose.append(paragraph);
        } else if let Some(active) = self.active.last() {
            self.candidates[active.index].append(paragraph);
        } else if let Some(candidate) = self
            .candidates
            .iter_mut()
            .find(|candidate| candidate.region == Region::Page)
        {
            candidate.append(paragraph);
        } else {
            let mut candidate = Candidate::default();
            candidate.append(paragraph);
            self.candidates.push(candidate);
        }
    }

    fn metadata(&mut self, tag: &Tag) {
        let kind = attr(tag, "property").or_else(|| attr(tag, "name"));
        if let (Some(kind), Some(value)) = (kind, attr(tag, "content")) {
            match kind {
                "og:title" if self.metadata_title.is_empty() => self.metadata_title = clean(value),
                "author" if self.author.is_empty() => self.author = clean(value),
                _ => {}
            }
        }
    }

    fn read_auxiliary(&mut self, auxiliary: Auxiliary) {
        let Some(text) = auxiliary.text else {
            return;
        };
        if auxiliary.tag == "button" {
            self.access_required |= text.contains(
                "\u{8a18}\u{4e8b}\u{306e}\u{7d9a}\u{304d}\u{3092}\u{898b}\u{308b}\u{306b}\u{306f}",
            ) && text
                .contains("\u{3054}\u{5229}\u{7528}\u{306b}\u{3042}\u{305f}\u{3063}\u{3066}");
        } else {
            metadata::collect(&mut self.structured, &text, self.destination.as_ref());
        }
    }
}

fn web_region(tag: &Tag) -> Option<Region> {
    if attr(tag, "itemprop").is_some_and(|properties| {
        properties
            .split_ascii_whitespace()
            .any(|item| item == "articleBody")
    }) {
        Some(Region::ArticleBody)
    } else {
        match attr(tag, "role").and_then(|roles| roles.split_ascii_whitespace().next()) {
            Some("main") => Some(Region::Main),
            Some("article") => Some(Region::Article),
            _ => None,
        }
    }
}

fn web_chrome(tag: &Tag, outside_region: bool) -> bool {
    let name = tag.name.as_ref();
    matches!(name, "button" | "figure" | "figcaption")
        || name == "header" && outside_region
        || attr(tag, "role")
            .and_then(|roles| roles.split_ascii_whitespace().next())
            .is_some_and(|role| {
                matches!(
                    role,
                    "banner" | "navigation" | "complementary" | "contentinfo" | "search"
                )
            })
}

impl Publisher {
    fn prose_region(self, tag: &Tag, in_article: bool) -> bool {
        match self {
            Self::Bbc => {
                in_article
                    && matches!(attr(tag, "data-testid"), Some("rich-text" | "subheadline"))
                    && matches!(tag.name.as_ref(), "div" | "section" | "h2")
            }
            Self::Nhk => {
                matches!(
                    attr(tag, "id"),
                    Some("js-article-body" | "js-article-body-live")
                ) || in_article && attr(tag, "itemprop") == Some("articleBody")
            }
            Self::Kbs => tag.name.as_ref() == "div" && has_class(tag, "body_txt"),
            Self::KoreanWikipedia => {
                tag.name.as_ref() == "section" && attr(tag, "data-mw-section-id") == Some("0")
            }
        }
    }

    fn chrome(self, tag: &Tag) -> bool {
        publisher_chrome(tag)
            || matches!(self, Self::KoreanWikipedia)
                && (tag.name.as_ref() == "table"
                    || attr(tag, "typeof") == Some("mw:Extension/ref")
                    || has_class(tag, "hatnote"))
    }
}

fn has_class(tag: &Tag, class: &str) -> bool {
    attr(tag, "class")
        .is_some_and(|classes| classes.split_ascii_whitespace().any(|name| name == class))
}

fn publisher_chrome(tag: &Tag) -> bool {
    matches!(
        tag.name.as_ref(),
        "button" | "figure" | "figcaption" | "time" | "h1"
    ) || matches!(
        attr(tag, "data-testid"),
        Some("byline" | "timestamp" | "topic-list" | "related-content" | "links")
    )
}

fn wikipedia_featured_chrome(tag: &Tag) -> bool {
    match (tag.name.as_ref(), attr(tag, "id")) {
        ("h1", Some("firstHeading")) | ("div", Some("mp-tfa-img")) => true,
        ("div", _) => attr(tag, "class").is_some_and(|classes| {
            classes
                .split_ascii_whitespace()
                .any(|class| matches!(class, "tfa-recent" | "tfa-footer" | "printfooter"))
        }),
        _ => false,
    }
}

fn attr<'a>(tag: &'a Tag, name: &str) -> Option<&'a str> {
    tag.attrs
        .iter()
        .find(|item| item.name.local.as_ref() == name)
        .map(|item| item.value.as_ref())
}

fn is_text_block(name: &str) -> bool {
    matches!(
        name,
        "p" | "li" | "blockquote" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "pre"
    )
}

fn ruby_boundary(name: &str) -> bool {
    is_text_block(name)
        || matches!(
            name,
            "head" | "title" | "body" | "main" | "article" | "div" | "section"
        )
}

fn is_void(name: &str) -> bool {
    matches!(
        name,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn clean(text: &str) -> String {
    let mut cleaner = Cleaner::default();
    cleaner.push(text);
    cleaner.text
}

#[derive(Default)]
struct Cleaner {
    text: String,
    space: bool,
}

impl Cleaner {
    fn push(&mut self, chunk: &str) {
        for character in chunk.chars() {
            if character.is_whitespace() {
                self.space = !self.text.is_empty();
            } else if !character.is_control() {
                self.flush_space();
                self.text.push(character);
            }
        }
    }

    fn flush_space(&mut self) {
        if self.space {
            self.text.push(' ');
            self.space = false;
        }
    }
}

fn clean_paragraph(raw: &str, mut ruby: Vec<RubyReading>) -> Paragraph {
    let mut cleaner = Cleaner::default();
    let mut previous = 0;
    ruby.retain_mut(|reading| {
        let [start, end] = reading.span;
        cleaner.push(&raw[previous..start]);
        previous = end;
        let base = &raw[start..end];
        if !base
            .chars()
            .any(|character| !character.is_whitespace() && !character.is_control())
        {
            cleaner.push(base);
            return false;
        }
        cleaner.flush_space();
        let start = cleaner.text.len();
        cleaner.push(base);
        reading.span = [start, cleaner.text.len()];
        true
    });
    cleaner.push(&raw[previous..]);
    let nfc = ComposingNormalizer::new_nfc();
    let text = nfc.normalize(&cleaner.text);
    if !ruby.is_empty() {
        let mut aligned = String::new();
        let boundaries: Vec<_> = cleaner
            .text
            .grapheme_indices(true)
            .map(|(offset, grapheme)| {
                let boundary = (offset, aligned.len());
                aligned.push_str(&nfc.normalize(grapheme));
                boundary
            })
            .chain([(cleaner.text.len(), text.len())])
            .collect();
        if aligned != text {
            ruby.clear();
        } else {
            ruby.retain_mut(|reading| {
                let [start, end] = reading.span.map(|offset| {
                    boundaries.binary_search_by_key(&offset, |(original, _)| *original)
                });
                if let (Ok(start), Ok(end)) = (start, end) {
                    reading.span = [boundaries[start].1, boundaries[end].1];
                    true
                } else {
                    false
                }
            });
        }
    }
    Paragraph {
        text: text.into_owned(),
        ruby,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_article_body_keeps_nested_prose_breaks_and_source_readings() {
        // Opening from the Aozora Bunko edition of I Am a Cat.
        let source = concat!(
            "<title>\u{543e}\u{8f29}\u{306f}\u{732b}\u{3067}\u{3042}\u{308b}</title>",
            "<div role='main'><p>Introduction to this edition</p>",
            "<div itemprop='description articleBody'><div>",
            "<ruby>\u{543e}\u{8f29}<rt>\u{308f}\u{304c}\u{306f}\u{3044}</rt></ruby>",
            "\u{306f}\u{732b}\u{3067}\u{3042}\u{308b}\u{3002}</div>",
            "\u{540d}\u{524d}\u{306f}\u{307e}\u{3060}\u{7121}\u{3044}\u{3002}<br> \n <br>",
            "<a href='#first'>\u{3069}\u{3053}</a>\u{3067}\u{751f}\u{308c}\u{305f}\u{304b}",
            "\u{3068}\u{3093}\u{3068}\u{898b}\u{5f53}\u{304c}\u{3064}\u{304b}\u{306c}\u{3002}",
            "</div><p>About the edition</p></div>",
        );
        let page = extract_web(source, None).unwrap();
        assert_eq!(
            page.body,
            concat!(
                "\u{543e}\u{8f29}\u{306f}\u{732b}\u{3067}\u{3042}\u{308b}\u{3002}\n\n",
                "\u{540d}\u{524d}\u{306f}\u{307e}\u{3060}\u{7121}\u{3044}\u{3002}\n\n",
                "\u{3069}\u{3053}\u{3067}\u{751f}\u{308c}\u{305f}\u{304b}\u{3068}\u{3093}\u{3068}",
                "\u{898b}\u{5f53}\u{304c}\u{3064}\u{304b}\u{306c}\u{3002}",
            )
        );
        assert_eq!(page.ruby.len(), 1);
        assert_eq!(page.ruby[0].span, [0, 6]);
        assert_eq!(page.ruby[0].reading, "\u{308f}\u{304c}\u{306f}\u{3044}");
    }

    #[test]
    fn web_main_landmark_prefers_prose_over_short_teasers_and_link_lists() {
        // https://www.gutenberg.org/ebooks/1342 (Pride and Prejudice, opening sentence)
        let source = concat!(
            "<title>Pride and Prejudice</title><header><p>Project Gutenberg</p></header>",
            "<div role='main'><div role='navigation'><p>Table of Contents</p></div>",
            "<article><p>Chapter II</p></article><p><a href='#next'>Next chapter</a></p>",
            "<section>It is a truth universally acknowledged, that a single man in possession of a good fortune, ",
            "must be in want of a wife.</section><figure><figcaption>Illustration</figcaption></figure></div>",
        );
        let page = extract_web(source, None).unwrap();
        assert_eq!(
            page.body,
            "It is a truth universally acknowledged, that a single man in possession of a good fortune, must be in want of a wife."
        );
        assert!(extract_web("<div role='main'><p><a href='/'>Home</a></p></div>", None).is_err());
    }

    #[test]
    fn web_article_metadata_follows_the_primary_entity_and_linked_byline() {
        let source = r##"<title>Public-domain library</title>
            <script type="application/ld+json">
            {"@context": "https://schema.org", "@graph": [
              {"@type": "BlogPosting", "headline": "Typee", "author": "Recommended author"},
              {"@type": "WebPage", "@id": "#page", "mainEntity": {"@id": "#opening"}},
              {"@type": ["Thing", "https://schema.org/NewsArticle"],
               "@id": "https://example.com/book#opening", "headline": "Moby-Dick",
               "author": [{"@id": "#melville"}, "Herman Melville"]},
              {"@type": "Person", "@id": "#melville", "name": "Herman Melville"}
            ]}</script>
            <article><h1>Moby-Dick</h1><p>Call me Ishmael.</p></article>"##;
        let destination = url::Url::parse("https://example.com/book").unwrap();
        let page = extract_web(source, Some(&destination)).unwrap();
        assert_eq!(page.title, "Moby-Dick");
        assert_eq!(page.author, "Herman Melville");
        assert_eq!(page.body, "Call me Ishmael.");
    }

    #[test]
    fn web_article_metadata_uses_matching_headlines_and_preserves_explicit_html() {
        let source = r#"<title>Library</title><meta property="og:title" content="Pride and Prejudice">
            <meta name="author" content="Jane Austen">
            <script type="application/ld+json">
            [{"@type": "Article", "headline": "Typee", "author": "Herman Melville"},
             {"@type": "Article", "headline": "Pride and Prejudice", "author": "Metadata byline"}]
            </script><article><h1>Pride and Prejudice</h1>
            <p>It is a truth universally acknowledged, that a single man in possession of a good fortune,
            must be in want of a wife.</p></article>"#;
        let page = extract_web(source, None).unwrap();
        assert_eq!(page.title, "Pride and Prejudice");
        assert_eq!(page.author, "Jane Austen");
        let without_author = source.replace(r#"<meta name="author" content="Jane Austen">"#, "");
        assert_eq!(
            extract_web(&without_author, None).unwrap().author,
            "Metadata byline"
        );
    }

    #[test]
    fn web_article_metadata_leaves_unrelated_or_ambiguous_attribution_unset() {
        let source = r#"<title>Moby-Dick</title>
            <script type="application/ld+json">
            {"@type": "Article", "url": "/other", "headline": "Typee", "author": "Different author"}
            </script><article><h1>Moby-Dick</h1><p>Call me Ishmael.</p></article>"#;
        let destination = url::Url::parse("https://example.com/book").unwrap();
        let page = extract_web(source, Some(&destination)).unwrap();
        assert_eq!(page.title, "Moby-Dick");
        assert!(page.author.is_empty());
        let ambiguous = source.replace(
            r#"{"@type": "Article", "url": "/other", "headline": "Typee", "author": "Different author"}"#,
            r#"[{"@type":"Article","headline":"Typee","author":"First"},
                {"@type":"Article","headline":"The Confidence-Man","author":"Second"}]"#,
        );
        let page = extract_web(&ambiguous, Some(&destination)).unwrap();
        assert_eq!(page.title, "Moby-Dick");
        assert!(page.author.is_empty());
        assert_eq!(page.body, "Call me Ishmael.");
    }

    #[test]
    fn extracts_semantic_article_and_metadata_without_reading_hidden_elements() {
        let source = r#"<!doctype html><html><head><meta name="author" content="A. Writer">
            <meta property="og:title" content="Research &amp; practice"><title>Document</title></head>
            <body><nav><p>News links</p></nav><main><p>Teaser</p><article>
            <h1>Research &amp; practice</h1><p>A <em>paragraph</em> with <ruby>visible<rt>ruby annotation</rt></ruby> text.</p>
            <script>var html = "<p>Executable text</p>";</script><p hidden>Hidden text</p>
            <p>Another paragraph.</p></article><aside><p>Skip sidebar.</p></aside></main></body></html>"#;
        let page = extract(source).unwrap();
        assert_eq!(page.title, "Research & practice");
        assert_eq!(page.author, "A. Writer");
        assert_eq!(
            page.body,
            "A paragraph with visible text.\n\nAnother paragraph."
        );
        assert!(page.ruby.is_empty());
    }

    fn reading_pairs(page: &Page) -> Vec<(&str, &str)> {
        page.ruby
            .iter()
            .map(|ruby| {
                (
                    &page.body[ruby.span[0]..ruby.span[1]],
                    ruby.reading.as_str(),
                )
            })
            .collect()
    }

    #[test]
    fn ruby_spans_follow_the_selected_nfc_body_and_ignore_fallback_punctuation() {
        let source = concat!(
            "<title>Source title</title>",
            "<main><p><ruby>\u{524d}<rt>\u{307e}\u{3048}</rt></ruby></p><article>",
            "<h1>Source title</h1><p>\u{feff}A\u{030a}  <ruby> \u{543e}\u{8f29}\n",
            "<rp>(</rp><rt>\u{308f}\u{304b}\u{3099}\u{306f}\u{3044}</rt><rp>)</rp></ruby>  .</p>",
            "<p><ruby>\u{732b}<rt>\u{306d}\u{3053}</rt></ruby></p></article></main>",
        );
        let page = extract(source).unwrap();
        assert_eq!(page.body, "\u{c5} \u{543e}\u{8f29} .\n\n\u{732b}");
        assert_eq!(
            reading_pairs(&page),
            vec![
                ("\u{543e}\u{8f29}", "\u{308f}\u{304c}\u{306f}\u{3044}"),
                ("\u{732b}", "\u{306d}\u{3053}"),
            ],
        );
    }

    #[test]
    fn ruby_keeps_unambiguous_legacy_groups_and_implicit_reading_ends() {
        let page = extract(concat!(
            "<p><ruby><rb>\u{65e5}</rb><rb>\u{672c}</rb>",
            "<rt>\u{306b}<rt>\u{307b}\u{3093}</ruby>",
            "<ruby><rb>\u{6f22}</rb><rt>\u{304b}\u{3093}</rt>",
            "<rb>\u{5b57}</rb><rt>\u{3058}</rt>",
            "<rtc><rt>second tier</rt></rtc></ruby></p>",
        ))
        .unwrap();
        assert_eq!(page.body, "\u{65e5}\u{672c}\u{6f22}\u{5b57}");
        assert_eq!(
            reading_pairs(&page),
            vec![
                ("\u{65e5}", "\u{306b}"),
                ("\u{672c}", "\u{307b}\u{3093}"),
                ("\u{6f22}", "\u{304b}\u{3093}"),
                ("\u{5b57}", "\u{3058}"),
            ],
        );
    }

    #[test]
    fn ruby_drops_ambiguous_and_split_grapheme_annotations_without_losing_body_text() {
        let page = extract(concat!(
            "<p><ruby>\u{732b}<rt>\u{306d}\u{3053}</rt><rt>\u{3073}\u{3087}\u{3046}</rt></ruby>",
            "<ruby><ruby>\u{72ac}<rt>\u{3044}\u{306c}</ruby>\u{9ce5}<rt>alternate</rt></ruby>",
            "<ruby>\u{304b}<rt>\u{304b}</rt></ruby>\u{3099}",
            "<ruby>\u{6f22}<rt hidden>\u{304b}\u{3093}</rt>\u{5b57}<rt>\u{3058}</rt></ruby>",
            "<ruby>\u{6c34}<rt/>\u{706b}<rt>\u{3072}</rt></ruby></p>",
        ))
        .unwrap();
        assert_eq!(
            page.body,
            "\u{732b}\u{72ac}\u{9ce5}\u{304c}\u{6f22}\u{5b57}\u{6c34}\u{706b}"
        );
        assert_eq!(
            reading_pairs(&page),
            vec![("\u{5b57}", "\u{3058}"), ("\u{706b}", "\u{3072}")],
        );
    }

    #[test]
    fn reads_paragraphs_without_article_tag_and_ignores_incomplete_pages() {
        let page = extract("<title>Unadorned page</title><p>The passage.</p>").unwrap();
        assert_eq!(page.title, "Unadorned page");
        assert_eq!(page.body, "The passage.");
        assert!(
            extract("<head><title>Empty</title></head><body><script>Loading.</script></body>")
                .is_err()
        );
    }

    #[test]
    fn bbc_collects_body_components_in_order_and_keeps_structured_byline() {
        let source = r#"<head><meta property="og:title" content="Source headline">
            <script type="application/ld+json">{"@type":"ReportageNewsArticle","author":[
              {"name":"A. Writer"},{"name":"B. Reporter"}]}</script></head><main>
            <article><h1>Visible headline</h1><div data-testid="byline">By A. Writer</div>
            <time>December 7</time>
            <figure><div>Image source</div><figcaption>Image caption</figcaption></figure>
            <div data-testid="rich-text"><div><p>The first paragraph.</p></div></div>
            <div data-testid="subheadline"><h2>A section heading</h2></div>
            <div data-testid="rich-text"><p>The second paragraph has an <a href="/example">inline link</a>.</p></div>
            <div data-testid="topic-list"><h2>Related topics</h2><p>Unrelated headline</p></div>
            </article><div data-testid="rich-text"><p>Other stories.</p></div></main>"#;
        let page = Publisher::Bbc.extract(source, None).unwrap();
        assert_eq!(page.author, "A. Writer, B. Reporter");
        assert_eq!(page.title, "Source headline");
        assert_eq!(
            page.body,
            "The first paragraph.\n\nA section heading\n\nThe second paragraph has an inline link."
        );
    }

    #[test]
    fn kbs_keeps_body_text_and_discards_recommendations_and_controls() {
        let page = Publisher::Kbs
            .extract(concat!(
                "<head><meta property='og:title' content='Source headline'></head>",
                "<section><h1>Source headline</h1><div class='func_menu'><p>Share and print</p></div>",
                "<div class='body_txt fr-view'><div>First paragraph.<br><br>",
                "Second paragraph with an <a href='/details'>inline link</a>.</div>",
                "<div>[\u{c0ac}\u{c9c4} = Image credit]</div></div>",
                "<section><p>Recommended story.</p></section></section>",
            ), None)
            .unwrap();
        assert_eq!(page.title, "Source headline");
        assert_eq!(
            page.body,
            "First paragraph.\n\nSecond paragraph with an inline link."
        );
        assert!(
            Publisher::Kbs
                .extract("<p>Recommended story.</p>", None)
                .is_err()
        );
    }

    #[test]
    fn korean_wikipedia_reads_the_lead_below_the_main_title() {
        let page = Publisher::KoreanWikipedia
            .extract(concat!(
                "<main><h1>Article title</h1>",
                "<section data-mw-section-id='0'><div class='hatnote'><p>Other meanings.</p></div>",
                "<table><tr><td>Infobox</td></tr></table>",
                "<p>The first sentence.<sup typeof='mw:Extension/ref'>[1]</sup></p>",
                "<p>The second sentence.</p></section>",
                "<section data-mw-section-id='1'><p>Further history.</p></section></main>",
            ), None)
            .unwrap();
        assert_eq!(page.body, "The first sentence.\n\nThe second sentence.");
        assert_eq!(page.author, "Wikipedia contributors");
    }

    #[test]
    fn nhk_continuation_gate_keeps_a_teaser_out_of_the_library() {
        let source = concat!(
            "<main><h1>Source headline</h1><p>Only a teaser.</p><button>",
            "\u{8a18}\u{4e8b}\u{306e}\u{7d9a}\u{304d}\u{3092}\u{898b}\u{308b}\u{306b}\u{306f}<span>",
            "\u{3054}\u{5229}\u{7528}\u{306b}\u{3042}\u{305f}\u{3063}\u{3066}</span>",
            "</button><p>Another headline</p></main>",
        );
        assert_eq!(
            Publisher::Nhk.extract(source, None).err().unwrap().code,
            "article_access_required"
        );
        assert!(
            Publisher::Nhk
                .extract("<main><p>News listings</p></main>", None)
                .is_err()
        );
        let public = Publisher::Nhk.extract(
            r#"<main><h1>Title</h1><div id="js-article-body"><p>Main text.</p><button>Share</button>
              <p>Second paragraph.</p></div><p>Other listings.</p></main>"#,
            None,
        ).unwrap();
        assert_eq!(public.body, "Main text.\n\nSecond paragraph.");
    }

    #[test]
    fn wikipedia_featured_extracts_reading_prose_without_publisher_navigation() {
        let source = r#"<head><title>November 28 Wikipedia featured article - Wikipedia</title></head>
            <main><h1 id="firstHeading">November 28 Wikipedia featured article</h1>
            <div class="mw-parser-output"><div id="mp-tfa-img"><div>Illustration caption</div></div>
            <p>The <i>featured</i> excerpt starts here. <i>(<a href="/wiki/Article">Full&nbsp;article...</a>)</i></p>
            <p>Another sentence contains (a helpful aside). <i>(<b>This&nbsp;article</b> is part of a
            <a href="/wiki/Topic">featured topic</a>: An example topic.)</i></p>
            <div class="hlist tfa-recent">Recently featured:<ul><li>Other pages</li></ul></div></div>
            <div class="hlist tfa-footer noprint"><ul><li>Archive</li></ul></div>
            <div class="printfooter">Retrieved from the original page</div></main>"#;
        let page = extract_wikipedia_featured(source).unwrap();
        assert_eq!(page.title, "November 28 Wikipedia featured article");
        assert_eq!(page.author, "Wikipedia contributors");
        assert_eq!(
            page.body,
            "The featured excerpt starts here.\n\nAnother sentence contains (a helpful aside)."
        );
        assert!(extract(source).unwrap().body.contains("Recently featured:"));
    }
}
