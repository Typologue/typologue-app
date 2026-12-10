pub mod feeds;
mod html;
pub(crate) mod korean;
pub(crate) mod network;
pub(crate) mod offline;
#[cfg(test)]
mod tests;
pub(crate) mod text;

use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use icu_normalizer::ComposingNormalizer;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    Failure, Result,
    pack::{Lesson, LessonView, Track},
    practice::{Checkpoint, Selection},
};

const MAX_CONTENT_BYTES: usize = 16 * 1024;
const MAX_TITLE_CHARS: usize = 160;
const MAX_FILENAME_BYTES: usize = 255;
const MAX_EPUB_CHAPTER_BYTES: usize = 512 * 1024;
const FIRST_REVISION: u32 = 1;
const ID_PREFIX: &str = "local-";
const CANONICALIZATION: &str = "nfc-lf-v1";
const INPUT_PROFILE: &str = "local-typing-v1";
const REMOTE_INPUT_PROFILE: &str = "remote-typing-v1";
const JAPANESE_INPUT_PROFILE: &str = "local-typing-ja-v2";
const IPADIC_READING_PROFILE: &str = "local-typing-ipadic-6.2.0-v1";
const IPADIC_LEXICAL_PROFILE: &str = "local-typing-ipadic-6.2.0-v2";
const IPADIC_INPUT_PROFILE: &str = "local-typing-ipadic-6.2.0-v3";
pub const CHECKPOINT_SCOPE: &str = "@local-articles";

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportRequest {
    request_id: String,
    pub language: String,
    title: Option<String>,
    source: ImportSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    edit: Option<EditRevision>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct EditRevision {
    article_id: String,
    expected_revision: u32,
}

#[derive(Deserialize, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
enum ImportSource {
    Text {
        text: String,
    },
    File {
        name: String,
        base64: String,
    },
    Epub {
        name: String,
        chapter: String,
        xhtml: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        chapter_title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        publication_author: Option<String>,
    },
    Url {
        url: String,
    },
    Feed {
        source_id: String,
        item_id: String,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadRequest {
    pub article_id: String,
    pub revision: Option<u32>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    article_id: String,
    revision: u32,
    selection: Selection,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
enum Origin {
    Text,
    File {
        filename: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        chapter: Option<String>,
    },
    Url {
        url: String,
        final_url: String,
    },
    Feed {
        #[serde(flatten)]
        feed: FeedAttribution,
        external_id: Option<String>,
        url: String,
        final_url: String,
    },
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedAttribution {
    source_id: String,
    item_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) source_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    difficulty: Option<String>,
    published_at: Option<i64>,
}

enum Extraction {
    Plain,
    Markdown,
    Html,
    WebHtml,
    PublisherHtml,
}

impl Extraction {
    fn profile(&self, with_ruby: bool) -> &'static str {
        match (self, with_ruby) {
            (Self::Plain, false) => "plain-text-v1",
            (Self::Plain, true) => "plain-text-ruby-v2",
            (Self::Markdown, _) => "markdown-blocks-v1",
            (Self::Html, false) => "semantic-html-v1",
            (Self::PublisherHtml, false) => "publisher-html-v1",
            (Self::Html, true) => "semantic-html-ruby-v2",
            (Self::WebHtml, false) => "readable-web-v2",
            (Self::WebHtml, true) => "readable-web-ruby-v3",
            (Self::PublisherHtml, true) => "publisher-html-ruby-v2",
        }
    }
}

struct SourceText {
    origin: Origin,
    source: &'static str,
    title: Option<String>,
    author: String,
    body: String,
    ruby: Vec<text::RubyReading>,
    extraction: Extraction,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Article {
    pub article_id: String,
    pub revision: u32,
    origin: Origin,
    created_at: u64,
    body: String,
    blocks: Vec<text::Block>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    source_ruby: Vec<text::RubyReading>,
    content_digest: String,
    canonicalization: String,
    extraction_profile: String,
    input_profile: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    removed_sentence_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    imported_title: Option<String>,
    pub lesson: Lesson,
    #[serde(skip)]
    pub(crate) practice_parse_id: std::sync::OnceLock<String>,
}

impl Article {
    pub(crate) fn practice_parse_provenance(&self) -> (&str, &str, &str) {
        (
            &self.content_digest,
            &self.canonicalization,
            &self.input_profile,
        )
    }

    pub(crate) fn enrich_pinned_japanese(&mut self, pack: &crate::pack::Pack) -> Result<()> {
        if self.input_profile == IPADIC_READING_PROFILE
            && self.lesson.target == "ja"
            && let Some(segmenter) = pack.japanese_morphology()
        {
            self.practice_parse_id.take();
            for sentence in &mut self.lesson.sentences {
                text::enrich_pinned_japanese(sentence, segmenter)?;
            }
        }
        Ok(())
    }

    pub(crate) fn validate_transfer(&self, request_id: &str) -> Result<()> {
        let id = match &self.origin {
            Origin::Feed { feed, .. } => {
                validate_feed_reference(&feed.source_id, &feed.item_id)?;
                if !feed
                    .source_name
                    .as_deref()
                    .is_none_or(|name| valid_label(name, 120))
                    || !feed
                        .difficulty
                        .as_deref()
                        .is_none_or(|level| valid_label(level, 80))
                {
                    return Err(Failure::invalid("invalid saved feed attribution"));
                }
                feed_article_id(&feed.source_id, &feed.item_id)?
            }
            _ => format!("{ID_PREFIX}{}", fingerprint(&request_id)?),
        };
        let origin = match &self.origin {
            Origin::Text => "local-text",
            Origin::File { filename, chapter } => {
                if !valid_filename(filename)
                    || chapter
                        .as_deref()
                        .is_some_and(|path| !valid_epub_chapter(filename, path))
                {
                    return Err(Failure::invalid("invalid imported filename in backup"));
                }
                "local-file"
            }
            Origin::Url { url, final_url } | Origin::Feed { url, final_url, .. } => {
                network::validate_url(url)?;
                network::validate_url(final_url)?;
                if matches!(self.origin, Origin::Url { .. }) {
                    "local-url"
                } else {
                    "local-feed"
                }
            }
        };
        let ruby_profile = matches!(
            self.extraction_profile.as_str(),
            "plain-text-ruby-v2"
                | "semantic-html-ruby-v2"
                | "publisher-html-ruby-v2"
                | "readable-web-ruby-v3"
        );
        if id != self.article_id
            || id != self.lesson.id
            || self.revision < FIRST_REVISION
            || self.lesson.revision != self.revision
            || self.lesson.source != origin
            || self.canonicalization != CANONICALIZATION
            || !(matches!(
                self.input_profile.as_str(),
                INPUT_PROFILE | REMOTE_INPUT_PROFILE
            ) || (self.lesson.target == "ja"
                && matches!(
                    self.input_profile.as_str(),
                    JAPANESE_INPUT_PROFILE
                        | IPADIC_READING_PROFILE
                        | IPADIC_LEXICAL_PROFILE
                        | IPADIC_INPUT_PROFILE
                )))
            || !matches!(
                self.extraction_profile.as_str(),
                "plain-text-v1"
                    | "plain-text-ruby-v2"
                    | "markdown-blocks-v1"
                    | "semantic-html-v1"
                    | "publisher-html-v1"
                    | "semantic-html-ruby-v2"
                    | "publisher-html-ruby-v2"
                    | "readable-web-v2"
                    | "readable-web-ruby-v3"
            )
            || (self.extraction_profile == "plain-text-ruby-v2"
                && (self.revision == FIRST_REVISION
                    || !matches!(
                        self.origin,
                        Origin::File {
                            chapter: Some(_),
                            ..
                        }
                    )))
            || (matches!(
                self.extraction_profile.as_str(),
                "readable-web-v2" | "readable-web-ruby-v3"
            ) && !matches!(self.origin, Origin::Url { .. } | Origin::Feed { .. }))
            || !matches!(self.lesson.target.as_str(), "ja" | "en" | "ko")
            || !valid_label(&self.lesson.title, MAX_TITLE_CHARS)
            || self.lesson.summary.is_some()
            || self
                .imported_title
                .as_deref()
                .is_some_and(|title| !valid_label(title, MAX_TITLE_CHARS))
        {
            return Err(Failure::invalid(
                "invalid imported article metadata in backup",
            ));
        }
        if let Some(count) = self.removed_sentence_count {
            if count == 0
                || count > MAX_CONTENT_BYTES
                || !matches!(self.origin, Origin::Url { .. } | Origin::Feed { .. })
                || !self.body.is_empty()
                || !self.blocks.is_empty()
                || !self.source_ruby.is_empty()
                || !self.lesson.sentences.is_empty()
                || self.content_digest.len() != 64
                || !self
                    .content_digest
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit())
            {
                return Err(Failure::invalid(
                    "invalid removed article revision in backup",
                ));
            }
            return Ok(());
        }
        let digest = content_fingerprint(
            &self.canonicalization,
            &self.extraction_profile,
            &self.lesson.target,
            &self.lesson.title,
            &self.body,
            &self.blocks,
            &self.source_ruby,
        )?;
        if ruby_profile == self.source_ruby.is_empty()
            || (ruby_profile
                && (self.lesson.target != "ja"
                    || !matches!(
                        self.origin,
                        Origin::Url { .. }
                            | Origin::Feed { .. }
                            | Origin::File {
                                chapter: Some(_),
                                ..
                            }
                    )
                    || !text::valid_ruby_readings(&self.body, &self.source_ruby)))
            || self.content_digest != digest
            || !text::Block::validate_sequence(&self.blocks, &self.body, &self.lesson.sentences)
            || !self.lesson.sentences.iter().all(|sentence| {
                crate::pack::valid_sentence(sentence, &self.lesson.target)
                    && sentence
                        .units
                        .iter()
                        .all(|unit| unit.gloss_senses.is_empty())
            })
            || !self
                .lesson
                .sentences
                .iter()
                .any(|line| line.units.iter().any(|unit| !unit.keys.is_empty()))
            || self
                .lesson
                .sentences
                .iter()
                .any(|line| !line.grammar.is_empty() || !line.translations.is_empty())
        {
            return Err(Failure::invalid("invalid imported article in backup"));
        }
        Ok(())
    }
}

impl Article {
    pub fn source_url(&self) -> Option<&str> {
        match &self.origin {
            Origin::Url { final_url, .. } | Origin::Feed { final_url, .. } => Some(final_url),
            Origin::Text | Origin::File { .. } => None,
        }
    }

    pub fn feed_attribution(&self) -> Option<&FeedAttribution> {
        match &self.origin {
            Origin::Feed { feed, .. } => Some(feed),
            _ => None,
        }
    }
}

impl Origin {
    fn public_urls(&self) -> Option<PublicUrls> {
        match self {
            Self::Url { url, final_url } | Self::Feed { url, final_url, .. } => Some(PublicUrls {
                requested: url.clone(),
                resolved: final_url.clone(),
            }),
            Self::Text | Self::File { .. } => None,
        }
    }
}

#[derive(Serialize)]
pub struct PublicUrls {
    requested: String,
    resolved: String,
}

pub struct Summary {
    pub id: String,
    pub revision: u32,
    pub import_order: i64,
    pub target: String,
    pub title: String,
    pub author: String,
    pub source: String,
    pub feed: Option<FeedAttribution>,
    pub source_urls: Option<PublicUrls>,
    pub sentence_count: usize,
    pub checkpoint: Checkpoint,
    pub has_portions: bool,
    pub historical: bool,
}

#[derive(Serialize)]
pub struct LoadedArticle<'a> {
    #[serde(flatten)]
    article: &'a Article,
    checkpoint: Checkpoint,
}

impl ImportRequest {
    fn validate(&self) -> Result<()> {
        if self.edit.as_ref().is_some_and(|edit| {
            !is_local_id(&edit.article_id)
                || edit.expected_revision < FIRST_REVISION
                || !matches!(self.source, ImportSource::Text { .. })
        }) {
            return Err(Failure::invalid("invalid article revision request"));
        }
        if self.request_id.is_empty()
            || self.request_id.len() > 128
            || !self
                .request_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err(Failure::invalid("invalid article import request ID"));
        }
        if self.title.as_ref().is_some_and(|title| {
            title.chars().count() > MAX_TITLE_CHARS || title.chars().any(char::is_control)
        }) {
            return Err(Failure::invalid("invalid article title"));
        }
        match &self.source {
            ImportSource::Text { text } if text.len() > MAX_CONTENT_BYTES => {
                Err(Failure::invalid("article text exceeds 16 KiB"))
            }
            ImportSource::File { name, base64 } => {
                if !valid_filename(name) {
                    return Err(Failure::invalid("expected a local article filename"));
                }
                if base64.len() > MAX_CONTENT_BYTES.div_ceil(3) * 4 {
                    return Err(Failure::invalid("article file exceeds 16 KiB"));
                }
                Ok(())
            }
            ImportSource::Epub {
                name,
                chapter,
                xhtml,
                chapter_title,
                publication_author,
            } => {
                if !valid_filename(name)
                    || !valid_epub_chapter(name, chapter)
                    || xhtml.len() > MAX_EPUB_CHAPTER_BYTES
                {
                    return Err(Failure::invalid("invalid or oversize EPUB chapter"));
                }
                if [chapter_title, publication_author]
                    .into_iter()
                    .flatten()
                    .any(|value| !valid_label(value, MAX_TITLE_CHARS))
                {
                    return Err(Failure::invalid("invalid EPUB metadata"));
                }
                Ok(())
            }
            ImportSource::Url { url } => network::validate_url(url).map(|_| ()),
            ImportSource::Feed { source_id, item_id } => {
                validate_feed_reference(source_id, item_id)
            }
            _ => Ok(()),
        }
    }

    fn prepare(&self, track: &Track, app: &crate::Application, id: String) -> Result<Article> {
        let content = self.source.read(app, track)?;
        Self::prepare_content(track, app, id, content, self.imported_title())
    }

    fn imported_title(&self) -> Option<&str> {
        self.title
            .as_deref()
            .map(str::trim)
            .filter(|title| !title.is_empty())
    }

    fn prepare_edit(
        &self,
        track: &Track,
        app: &crate::Application,
        mut previous: Article,
    ) -> Result<Option<Article>> {
        let ImportSource::Text { text } = &self.source else {
            return Err(Failure::invalid("expected text for an article revision"));
        };
        let normalized = canonical_body(text)?;
        let imported_title = self.imported_title();
        if normalized == previous.body {
            let title = canonical_title(
                imported_title.unwrap_or_else(|| previous.lesson.sentences[0].text.trim()),
            );
            if title == previous.lesson.title {
                return Ok(None);
            }
            previous.content_digest = content_fingerprint(
                &previous.canonicalization,
                &previous.extraction_profile,
                &track.target,
                &title,
                &previous.body,
                &previous.blocks,
                &previous.source_ruby,
            )?;
            previous.imported_title = imported_title.map(|_| title.clone());
            previous.lesson.title = title;
            previous.created_at = article_timestamp()?;
            return Ok(Some(previous));
        }
        let ruby = text::rebase_ruby_on_unchanged_lines(
            &previous.body,
            &normalized,
            &previous.source_ruby,
        );
        let content = SourceText {
            source: if matches!(previous.origin, Origin::File { .. }) {
                "local-file"
            } else {
                "local-text"
            },
            origin: previous.origin,
            title: None,
            author: previous.lesson.author,
            body: normalized,
            ruby,
            extraction: Extraction::Plain,
        };
        Self::prepare_content(track, app, previous.article_id, content, imported_title).map(Some)
    }

    fn prepare_content(
        track: &Track,
        app: &crate::Application,
        id: String,
        content: SourceText,
        imported_title: Option<&str>,
    ) -> Result<Article> {
        let normalized = canonical_body(&content.body)?;
        let nfc = ComposingNormalizer::new_nfc();
        let mut source_ruby = content.ruby;
        if track.target != "ja" || normalized != content.body {
            source_ruby.clear();
        } else {
            text::retain_valid_ruby_readings(&normalized, &mut source_ruby);
        }
        let extraction_profile = content.extraction.profile(!source_ruby.is_empty());
        let dictionary = if track.target == "ja" {
            Some(app.pack.dictionary_for("ja")?)
        } else {
            None
        };
        let morphology = if track.target == "ja" {
            app.pack.japanese_morphology()
        } else {
            None
        };
        let route = crate::remote_llm::route(&*app.storage()?, "segmentationTokenization")?;
        let parse = |route| {
            text::parse_import(
                &normalized,
                &track.target,
                matches!(content.extraction, Extraction::Markdown),
                dictionary.as_ref(),
                morphology,
                &source_ruby,
                route,
            )
        };
        let local_profile = if morphology.is_some() {
            IPADIC_INPUT_PROFILE
        } else if track.target == "ja" {
            JAPANESE_INPUT_PROFILE
        } else {
            INPUT_PROFILE
        };
        let ((body, blocks, sentences), input_profile) = match route.as_ref() {
            Some(route) => match parse(Some(route)) {
                Ok(parsed) => (parsed, REMOTE_INPUT_PROFILE),
                Err(_) if route.fallback_to_local => (parse(None)?, local_profile),
                Err(error) => return Err(error),
            },
            None => (parse(None)?, local_profile),
        };
        let proposed_title = imported_title
            .or(content
                .title
                .as_deref()
                .map(str::trim)
                .filter(|title| !title.is_empty()))
            .unwrap_or_else(|| sentences[0].text.trim());
        let title = canonical_title(proposed_title);
        let content_digest = content_fingerprint(
            CANONICALIZATION,
            extraction_profile,
            &track.target,
            &title,
            &body,
            &blocks,
            &source_ruby,
        )?;
        let created_at = article_timestamp()?;
        let lesson = Lesson {
            id: id.clone(),
            revision: FIRST_REVISION,
            target: track.target.clone(),
            title,
            author: nfc
                .normalize(&content.author)
                .chars()
                .take(MAX_TITLE_CHARS)
                .collect(),
            source: content.source.into(),
            level: String::new(),
            summary: None,
            sentences,
        };
        Ok(Article {
            article_id: id,
            revision: FIRST_REVISION,
            origin: content.origin,
            created_at,
            body,
            blocks,
            source_ruby,
            content_digest,
            canonicalization: CANONICALIZATION.into(),
            extraction_profile: extraction_profile.into(),
            input_profile: input_profile.into(),
            removed_sentence_count: None,
            imported_title: imported_title.map(|_| lesson.title.clone()),
            lesson,
            practice_parse_id: Default::default(),
        })
    }
}

fn canonical_body(body: &str) -> Result<String> {
    if body.len() > MAX_CONTENT_BYTES {
        return Err(Failure::invalid("article text exceeds 16 KiB"));
    }
    let line_normalized = body
        .strip_prefix('\u{feff}')
        .unwrap_or(body)
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let normalizer = ComposingNormalizer::new_nfc();
    let normalized = normalizer.normalize(&line_normalized);
    if normalized
        .chars()
        .any(|character| character.is_control() && !matches!(character, '\t' | '\n'))
    {
        return Err(Failure::invalid(
            "article contains unsupported control characters",
        ));
    }
    Ok(normalized.into_owned())
}

fn canonical_title(title: &str) -> String {
    ComposingNormalizer::new_nfc()
        .normalize(title)
        .chars()
        .take(MAX_TITLE_CHARS)
        .collect()
}

fn article_timestamp() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(Failure::storage)?
        .as_millis() as u64)
}

impl ImportSource {
    fn article_id(&self, request_id: &str) -> Result<String> {
        match self {
            Self::Feed { source_id, item_id } => feed_article_id(source_id, item_id),
            _ => Ok(format!("{ID_PREFIX}{}", fingerprint(&request_id)?)),
        }
    }

    fn read(&self, app: &crate::Application, track: &Track) -> Result<SourceText> {
        match self {
            Self::Text { text } => Ok(SourceText {
                origin: Origin::Text,
                source: "local-text",
                title: None,
                author: String::new(),
                body: text.clone(),
                ruby: Vec::new(),
                extraction: Extraction::Plain,
            }),
            Self::File { name, base64 } => {
                let path = Path::new(name);
                let extension = path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .map(str::to_ascii_lowercase);
                let extraction = match extension.as_deref() {
                    Some("md" | "markdown") => Extraction::Markdown,
                    Some("txt") => Extraction::Plain,
                    _ => {
                        return Err(Failure::invalid(
                            "expected a .txt, .md, or .markdown article file",
                        ));
                    }
                };
                let bytes = STANDARD
                    .decode(base64)
                    .map_err(|_| Failure::invalid("invalid file data"))?;
                let body = String::from_utf8(bytes)
                    .map_err(|_| Failure::invalid("expected a UTF-8 article file"))?;
                Ok(SourceText {
                    origin: Origin::File {
                        filename: name.clone(),
                        chapter: None,
                    },
                    source: "local-file",
                    title: path
                        .file_stem()
                        .and_then(|stem| stem.to_str())
                        .map(str::to_owned),
                    author: String::new(),
                    body,
                    ruby: Vec::new(),
                    extraction,
                })
            }
            Self::Epub {
                name,
                chapter,
                xhtml,
                chapter_title,
                publication_author,
            } => {
                let page = html::extract(xhtml)?;
                let title = if let Some(chapter_title) = chapter_title {
                    Some(chapter_title.trim().to_owned())
                } else if !page.title.is_empty() {
                    Some(page.title)
                } else {
                    Path::new(chapter)
                        .file_stem()
                        .and_then(|stem| stem.to_str())
                        .map(str::to_owned)
                };
                let author = if page.author.is_empty() {
                    publication_author
                        .as_deref()
                        .unwrap_or_default()
                        .trim()
                        .to_owned()
                } else {
                    page.author
                };
                Ok(SourceText {
                    origin: Origin::File {
                        filename: name.clone(),
                        chapter: Some(chapter.clone()),
                    },
                    source: "local-file",
                    title,
                    author,
                    body: page.body,
                    ruby: page.ruby,
                    extraction: Extraction::Html,
                })
            }
            Self::Url { url } => {
                let (url, final_url, page, extraction) = fetch_page(app, url)?;
                Ok(SourceText {
                    origin: Origin::Url { url, final_url },
                    source: "local-url",
                    title: Some(page.title),
                    author: page.author,
                    body: page.body,
                    ruby: page.ruby,
                    extraction,
                })
            }
            Self::Feed { source_id, item_id } => {
                let (source, item) = {
                    let db = app.storage()?;
                    feeds::find_item(&db, source_id, item_id)?
                        .ok_or_else(|| Failure::invalid("feed item is no longer available"))?
                };
                if item.language != track.target {
                    return Err(Failure::invalid("feed item is outside the study language"));
                }
                let (url, final_url, page, extraction) = fetch_page(app, &item.url)?;
                Ok(SourceText {
                    origin: Origin::Feed {
                        feed: source.attribution(&item),
                        external_id: item.external_id,
                        url,
                        final_url,
                    },
                    source: "local-feed",
                    title: Some(if page.title.is_empty() {
                        item.title
                    } else {
                        page.title
                    }),
                    author: page.author,
                    body: page.body,
                    ruby: page.ruby,
                    extraction,
                })
            }
        }
    }
}

fn valid_label(text: &str, limit: usize) -> bool {
    !text.trim().is_empty() && text.chars().count() <= limit && !text.chars().any(char::is_control)
}

fn valid_filename(filename: &str) -> bool {
    !filename.is_empty()
        && filename.len() <= MAX_FILENAME_BYTES
        && !filename
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\'))
}

fn valid_epub_chapter(filename: &str, chapter: &str) -> bool {
    Path::new(filename)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("epub"))
        && chapter.len() <= 512
        && !chapter.chars().any(|c| c.is_control() || c == '\\')
        && chapter
            .split('/')
            .all(|part| !part.is_empty() && !matches!(part, "." | ".."))
}

fn validate_feed_reference(source_id: &str, item_id: &str) -> Result<()> {
    if source_id.is_empty()
        || source_id.len() > 128
        || !source_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        || item_id.len() != 64
        || !item_id.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(Failure::invalid("invalid cached feed item reference"));
    }
    Ok(())
}

fn feed_article_id(source_id: &str, item_id: &str) -> Result<String> {
    Ok(format!(
        "{ID_PREFIX}{}",
        fingerprint(&("feed", source_id, item_id))?
    ))
}

fn wikipedia_featured_page(url: &url::Url) -> bool {
    let (language, local_path) = match url.host_str() {
        Some("en.wikipedia.org") => ("en", "/wiki/Special:FeedItem/featured/"),
        Some("ja.wikipedia.org") => (
            "ja",
            "/wiki/%E7%89%B9%E5%88%A5:%E3%83%95%E3%82%A3%E3%83%BC%E3%83%89%E9%A0%85%E7%9B%AE/featured/",
        ),
        _ => return false,
    };
    url.path()
        .strip_prefix(local_path)
        .or_else(|| url.path().strip_prefix("/wiki/Special:FeedItem/featured/"))
        .and_then(|path| path.split_once('/'))
        .is_some_and(|(date, suffix)| {
            suffix == language && date.len() == 14 && date.bytes().all(|byte| byte.is_ascii_digit())
        })
}

fn fetch_page(
    app: &crate::Application,
    raw_url: &str,
) -> Result<(String, String, html::Page, Extraction)> {
    let requested = network::validate_url(raw_url)?;
    let (destination, response) = network::fetch(app.platform.as_ref(), requested.clone())?;
    let (page, extraction) = match response.media_type.as_str() {
        "text/html" | "application/xhtml+xml" | "" => {
            if let Some(publisher) = html::Publisher::of(&destination) {
                (
                    publisher.extract(&response.body, Some(&destination))?,
                    Extraction::PublisherHtml,
                )
            } else if wikipedia_featured_page(&destination) {
                (
                    html::extract_wikipedia_featured(&response.body)?,
                    Extraction::Html,
                )
            } else {
                (
                    html::extract_web(&response.body, Some(&destination))?,
                    Extraction::WebHtml,
                )
            }
        }
        "text/plain" => (
            html::Page {
                title: String::new(),
                author: String::new(),
                body: response.body,
                ruby: Vec::new(),
            },
            Extraction::Plain,
        ),
        _ => {
            return Err(Failure::invalid(
                "the URL must return a public HTML or text article",
            ));
        }
    };
    Ok((requested.into(), destination.into(), page, extraction))
}

pub fn can_import_url(platform: &dyn crate::platform::Platform) -> bool {
    network::available(platform)
}

pub fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS imported_articles (
             id TEXT PRIMARY KEY,
             request_id TEXT NOT NULL UNIQUE,
             request_hash TEXT NOT NULL,
             current_revision INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS imported_article_revisions (
             article TEXT NOT NULL REFERENCES imported_articles(id),
             revision INTEGER NOT NULL,
             target TEXT NOT NULL,
             title TEXT NOT NULL,
             source TEXT NOT NULL,
             sentence_count INTEGER NOT NULL,
             record TEXT NOT NULL,
             PRIMARY KEY (article, revision)
         );
         CREATE TABLE IF NOT EXISTS article_import_requests (
             id TEXT PRIMARY KEY,
             fingerprint TEXT NOT NULL,
             article TEXT NOT NULL,
             revision INTEGER NOT NULL,
             FOREIGN KEY (article, revision) REFERENCES imported_article_revisions(article, revision)
         );
         INSERT OR IGNORE INTO article_import_requests(id, fingerprint, article, revision)
         SELECT a.request_id, a.request_hash, a.id, MIN(r.revision)
         FROM imported_articles a JOIN imported_article_revisions r ON a.id = r.article GROUP BY a.id;",
    )
    .map_err(Failure::storage)?;
    feeds::initialize(db)
}

pub fn is_local_id(id: &str) -> bool {
    id.strip_prefix(ID_PREFIX)
        .is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

pub fn import(app: &crate::Application, request: ImportRequest) -> Result<ImportResult> {
    request.validate()?;
    let track = app
        .pack
        .tracks()
        .iter()
        .find(|track| track.target == request.language)
        .ok_or_else(|| Failure::invalid("unsupported article language"))?;
    let hash = fingerprint(&request)?;
    let id = match &request.edit {
        Some(edit) => edit.article_id.clone(),
        None => request.source.article_id(&request.request_id)?,
    };
    let (generation, editable) = {
        let mut db = app.storage()?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(Failure::storage)?;
        if let Some(result) = prior_import(&tx, &request, &hash, track, &id)? {
            tx.commit().map_err(Failure::storage)?;
            return Ok(result);
        }
        let editable = request
            .edit
            .as_ref()
            .map(|edit| load_for_edit(&tx, edit, track))
            .transpose()?;
        let generation = crate::backup::generation(&tx)?;
        tx.commit().map_err(Failure::storage)?;
        (generation, editable)
    };
    let prepared = match editable {
        Some(previous) => request.prepare_edit(track, app, previous),
        None => request.prepare(track, app, id.clone()).map(Some),
    };
    let mut db = app.storage()?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(Failure::storage)?;
    crate::backup::require_generation(&tx, generation)?;
    if let Some(result) = prior_import(&tx, &request, &hash, track, &id)? {
        tx.commit().map_err(Failure::storage)?;
        return Ok(result);
    }
    if let Some(edit) = &request.edit {
        ensure_edit_revision(&tx, edit)?;
    }
    let Some(mut article) = prepared? else {
        let edit = request.edit.expect("only a no-op edit omits its article");
        remember(&tx, &request.request_id, &hash, &id, edit.expected_revision)?;
        tx.commit().map_err(Failure::storage)?;
        return Ok(result(id, edit.expected_revision, track));
    };
    if let Some(edit) = &request.edit {
        article.revision = edit
            .expected_revision
            .checked_add(1)
            .ok_or_else(|| Failure::storage("article revision limit reached"))?;
        article.lesson.revision = article.revision;
        tx.execute(
            "UPDATE imported_articles SET current_revision = ?1 WHERE id = ?2",
            params![article.revision, article.article_id],
        )
        .map_err(Failure::storage)?;
    } else {
        tx.execute(
            "INSERT INTO imported_articles(id, request_id, request_hash, current_revision) VALUES (?1, ?2, ?3, ?4)",
            params![article.article_id, request.request_id, hash, article.revision],
        ).map_err(Failure::storage)?;
    }
    let record = serde_json::to_string(&article).map_err(Failure::storage)?;
    tx.execute(
        "INSERT INTO imported_article_revisions(article, revision, target, title, source, sentence_count, record)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![article.article_id, article.revision, article.lesson.target, article.lesson.title,
            article.lesson.source, article.lesson.sentences.len(), record],
    ).map_err(Failure::storage)?;
    let lesson = LessonView::from(&article.lesson);
    Checkpoint::initial(&lesson, 0).save(&tx, &lesson, CHECKPOINT_SCOPE)?;
    remember(
        &tx,
        &request.request_id,
        &hash,
        &article.article_id,
        article.revision,
    )?;
    tx.commit().map_err(Failure::storage)?;
    Ok(result(article.article_id, article.revision, track))
}

fn ensure_edit_revision(db: &Connection, edit: &EditRevision) -> Result<()> {
    let revision = db
        .query_row(
            "SELECT current_revision FROM imported_articles WHERE id = ?1",
            [&edit.article_id],
            |row| row.get::<_, u32>(0),
        )
        .optional()
        .map_err(Failure::storage)?
        .ok_or_else(|| Failure::invalid("editable article is unavailable"))?;
    if revision != edit.expected_revision {
        return Err(Failure::new(
            "revision_changed",
            true,
            "article has a newer revision",
        ));
    }
    Ok(())
}

fn load_for_edit(db: &Connection, edit: &EditRevision, track: &Track) -> Result<Article> {
    ensure_edit_revision(db, edit)?;
    let mut article = load(db, &edit.article_id, Some(edit.expected_revision))?
        .ok_or_else(|| Failure::invalid("editable article is unavailable"))?;
    if article.lesson.target != track.target
        || !matches!(article.origin, Origin::Text | Origin::File { .. })
    {
        return Err(Failure::invalid(
            "article is outside the editable local collection",
        ));
    }
    if article.revision > FIRST_REVISION
        && matches!(article.origin, Origin::Text)
        && let Some(first) = load(db, &edit.article_id, Some(FIRST_REVISION))?
        && matches!(first.origin, Origin::File { .. })
    {
        // Earlier edits of imported files stored their revisions as local text.
        article.origin = first.origin;
        article.lesson.source = first.lesson.source;
        article.lesson.author = first.lesson.author;
    }
    Ok(article)
}

fn prior_import(
    db: &Connection,
    request: &ImportRequest,
    hash: &str,
    track: &Track,
    article_id: &str,
) -> Result<Option<ImportResult>> {
    let row: Option<(String, u32, String)> = db
        .query_row(
            "SELECT article, revision, fingerprint FROM article_import_requests WHERE id = ?1",
            [&request.request_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(Failure::storage)?;
    if let Some((id, revision, stored_hash)) = row {
        if stored_hash != hash {
            return Err(Failure::invalid(
                "article import request ID already used for different content",
            ));
        }
        offline::ensure_available(db, &id, revision)?;
        return Ok(Some(result(id, revision, track)));
    }
    let existing: Option<(String, u32, String)> = match &request.source {
        ImportSource::Url { url } => {
            let url = network::validate_url(url)?;
            db.query_row(
                "SELECT a.id, r.revision, r.target
                 FROM imported_articles a JOIN imported_article_revisions r
                   ON a.id = r.article AND a.current_revision = r.revision
                 WHERE r.target = ?1 AND r.source IN ('local-url', 'local-feed')
                   AND (json_extract(r.record, '$.origin.url') = ?2
                     OR json_extract(r.record, '$.origin.finalUrl') = ?2)
                 ORDER BY (r.sentence_count > 0) DESC,
                   (json_extract(r.record, '$.origin.url') = ?2) DESC, a.rowid DESC LIMIT 1",
                params![track.target, url.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
        }
        ImportSource::Feed { .. } => db.query_row(
            "SELECT a.id, r.revision, r.target FROM imported_articles a JOIN imported_article_revisions r
         ON a.id = r.article AND a.current_revision = r.revision WHERE a.id = ?1",
                [article_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional(),
        _ => return Ok(None),
    }.map_err(Failure::storage)?;
    let Some((id, revision, target)) = existing else {
        return Ok(None);
    };
    if target != track.target {
        return Err(Failure::invalid(
            "feed article is outside the study language",
        ));
    }
    offline::ensure_available(db, &id, revision)?;
    remember(db, &request.request_id, hash, &id, revision)?;
    Ok(Some(result(id, revision, track)))
}

fn remember(
    db: &Connection,
    request_id: &str,
    hash: &str,
    article: &str,
    revision: u32,
) -> Result<()> {
    db.execute(
        "INSERT INTO article_import_requests(id, fingerprint, article, revision) VALUES (?1, ?2, ?3, ?4)",
        params![request_id, hash, article, revision],
    ).map_err(Failure::storage)?;
    Ok(())
}

fn result(id: String, revision: u32, track: &Track) -> ImportResult {
    ImportResult {
        selection: Selection {
            track_id: track.id.clone(),
            lesson_id: id.clone(),
            revision,
        },
        article_id: id,
        revision,
    }
}

pub fn load(db: &Connection, id: &str, revision: Option<u32>) -> Result<Option<Article>> {
    let row: Option<String> = db.query_row(
        "SELECT r.record FROM imported_articles a JOIN imported_article_revisions r ON r.article = a.id
         AND r.revision = coalesce(?2, a.current_revision) WHERE a.id = ?1",
        params![id, revision], |row| row.get(0),
    ).optional().map_err(Failure::storage)?;
    if row.is_none() && revision.is_some() {
        let exists = db
            .query_row(
                "SELECT 1 FROM imported_articles WHERE id = ?1",
                [id],
                |_| Ok(()),
            )
            .optional()
            .map_err(Failure::storage)?
            .is_some();
        if exists {
            return Err(Failure::new(
                "revision_changed",
                false,
                "article revision is unavailable",
            ));
        }
    }
    row.map(|record| -> Result<Article> {
        let article: Article = serde_json::from_str(&record).map_err(Failure::storage)?;
        if article.removed_sentence_count.is_some() {
            return Err(offline::unavailable());
        }
        Ok(article)
    })
    .transpose()
}

pub fn summaries(db: &Connection) -> Result<Vec<Summary>> {
    let mut stmt = db.prepare(
        "WITH revisions AS (
          SELECT a.id, r.revision, r.target, r.title, r.source, r.sentence_count, c.value,
            EXISTS (SELECT 1 FROM work_portions p WHERE p.pack = ?1 AND p.work = a.id AND p.revision = r.revision) AS portions,
            r.revision <> a.current_revision AS historical, a.rowid AS imported,
            json_extract(r.record, '$.lesson.author') AS author,
            CASE WHEN r.source IN ('local-url', 'local-feed') THEN json_extract(r.record, '$.origin') END AS origin
         FROM imported_articles a
         JOIN imported_article_revisions r ON a.id = r.article
         LEFT JOIN checkpoints c ON c.pack = ?1 AND c.track = r.target AND c.lesson = a.id AND c.revision = r.revision
         WHERE r.sentence_count > 0
         )
         SELECT id, revision, target, title, source, sentence_count, value, portions, historical, author, origin, imported
         FROM revisions
         WHERE NOT historical OR portions OR coalesce(json_extract(value, '$.sequence'), 0) > 0
            OR json_extract(value, '$.sessionId') IS NOT NULL
         ORDER BY imported DESC, revision DESC",
    ).map_err(Failure::storage)?;
    let mut rows = stmt.query([CHECKPOINT_SCOPE]).map_err(Failure::storage)?;
    let mut summaries = Vec::new();
    while let Some(row) = rows.next().map_err(Failure::storage)? {
        let stored: Option<String> = row.get(6).map_err(Failure::storage)?;
        let checkpoint = stored
            .map(|value| serde_json::from_str(&value))
            .transpose()
            .map_err(Failure::storage)?
            .unwrap_or_default();
        let origin: Option<String> = row.get(10).map_err(Failure::storage)?;
        let origin = origin
            .map(|value| serde_json::from_str::<Origin>(&value))
            .transpose()
            .map_err(Failure::storage)?;
        let source_urls = origin.as_ref().and_then(Origin::public_urls);
        summaries.push(Summary {
            id: row.get(0).map_err(Failure::storage)?,
            revision: row.get(1).map_err(Failure::storage)?,
            import_order: row.get(11).map_err(Failure::storage)?,
            target: row.get(2).map_err(Failure::storage)?,
            title: row.get(3).map_err(Failure::storage)?,
            author: row
                .get::<_, Option<String>>(9)
                .map_err(Failure::storage)?
                .unwrap_or_default(),
            source: row.get(4).map_err(Failure::storage)?,
            feed: match origin {
                Some(Origin::Feed { feed, .. }) => Some(feed),
                _ => None,
            },
            source_urls,
            sentence_count: row.get(5).map_err(Failure::storage)?,
            checkpoint,
            has_portions: row.get(7).map_err(Failure::storage)?,
            historical: row.get(8).map_err(Failure::storage)?,
        });
    }
    Ok(summaries)
}

pub(super) fn current_records(db: &Connection, language: &str) -> Result<Vec<String>> {
    db.prepare(
        "SELECT r.record FROM imported_articles a JOIN imported_article_revisions r
         ON r.article = a.id AND r.revision = a.current_revision WHERE r.target = ?1 AND r.sentence_count > 0",
    )
    .map_err(Failure::storage)?
    .query_map([language], |row| row.get(0))
    .map_err(Failure::storage)?
    .collect::<std::result::Result<_, _>>()
    .map_err(Failure::storage)
}

pub(crate) fn append_portion_history(
    db: &Connection,
    history: &mut crate::works::PortionHistory,
) -> Result<()> {
    let mut statement = db.prepare(
        "SELECT DISTINCT work, revision FROM work_portions WHERE pack = ?1 ORDER BY work, revision",
    ).map_err(Failure::storage)?;
    let mut rows = statement
        .query([CHECKPOINT_SCOPE])
        .map_err(Failure::storage)?;
    while let Some(row) = rows.next().map_err(Failure::storage)? {
        let work: String = row.get(0).map_err(Failure::storage)?;
        let revision = row.get(1).map_err(Failure::storage)?;
        let article = load(db, &work, Some(revision))?
            .ok_or_else(|| Failure::storage("imported portion has no article"))?;
        crate::works::WorkView::unchaptered(&article.lesson).append_history(
            db,
            CHECKPOINT_SCOPE,
            history,
        )?;
    }
    Ok(())
}

pub fn with_checkpoint<'a>(db: &Connection, article: &'a Article) -> Result<LoadedArticle<'a>> {
    let lesson = LessonView::from(&article.lesson);
    let checkpoint = Checkpoint::load(db, &lesson, CHECKPOINT_SCOPE)?;
    Ok(LoadedArticle {
        article,
        checkpoint,
    })
}

fn content_fingerprint(
    canonicalization: &str,
    extraction: &str,
    target: &str,
    title: &str,
    body: &str,
    blocks: &[text::Block],
    ruby: &[text::RubyReading],
) -> Result<String> {
    let revision_blocks = blocks
        .iter()
        .map(text::Block::revision_shape)
        .collect::<Vec<_>>();
    let content = (
        canonicalization,
        extraction,
        target,
        title,
        body,
        revision_blocks,
    );
    if ruby.is_empty() {
        fingerprint(&content)
    } else {
        fingerprint(&(content, ruby))
    }
}

fn fingerprint(value: &impl Serialize) -> Result<String> {
    let data = serde_json::to_vec(value).map_err(Failure::storage)?;
    Ok(format!("{:x}", Sha256::digest(data)))
}
