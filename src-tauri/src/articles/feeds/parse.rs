use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime};
use quick_xml::{
    Reader, XmlVersion,
    escape::unescape,
    events::{BytesRef, BytesStart, Event},
};
use serde::Deserialize;
use url::Url;

use crate::{Failure, Result, articles::network::MAX_URL_BYTES};

use super::public_article_url;

#[derive(Default)]
pub struct Record {
    pub title: String,
    pub link: String,
    pub external: String,
    pub published_at: Option<i64>,
}

#[derive(Clone, Copy)]
enum Field {
    Title,
    Link,
    External,
    Published,
    DateFallback,
}

pub fn xml(body: &str, document_url: &Url) -> Result<Vec<Record>> {
    let mut reader = Reader::from_str(body);
    let mut found_feed = false;
    let mut atom = false;
    let mut feed_base = None;
    let mut entry_base = None;
    let mut text_link_base = None;
    let mut depth: usize = 0;
    let mut current = None;
    let mut pending = None;
    let mut records = Vec::new();
    loop {
        match reader.read_event().map_err(invalid_feed)? {
            Event::Start(tag) => {
                depth += 1;
                let local = tag.local_name();
                let name = local.as_ref();
                if depth == 1 {
                    found_feed = matches!(name, "rss" | "feed" | "RDF");
                    if !found_feed {
                        return Err(invalid_feed("expected an RSS or Atom feed"));
                    }
                    atom = name == "feed";
                    feed_base = element_base(&tag, Some(document_url), atom)?;
                } else if current.is_none() && matches!(name, "entry" | "item") {
                    entry_base = element_base(&tag, feed_base.as_ref(), atom)?;
                    current = Some((depth, Record::default()));
                } else if let Some((item_depth, record)) = &mut current
                    && depth == *item_depth + 1
                {
                    if name == "link" {
                        text_link_base = element_base(&tag, entry_base.as_ref(), atom)?;
                        if alternate_link(&tag, text_link_base.as_ref(), atom, record)? {
                            continue;
                        }
                    }
                    if let Some(field) = field(name, atom) {
                        pending = Some((depth, field, String::new()));
                    }
                }
            }
            Event::Empty(tag) => {
                if let Some((item_depth, record)) = &mut current
                    && depth == *item_depth
                    && tag.local_name().as_ref() == "link"
                {
                    let base = element_base(&tag, entry_base.as_ref(), atom)?;
                    alternate_link(&tag, base.as_ref(), atom, record)?;
                }
            }
            Event::Text(text) => {
                if let Some((_, _, value)) = &mut pending {
                    value.push_str(&text.xml10_content());
                }
            }
            Event::CData(text) => {
                if let Some((_, field, value)) = &mut pending {
                    let text = text.xml10_content();
                    if matches!(field, Field::Title) {
                        append_cdata_title(value, &text);
                    } else {
                        value.push_str(&text);
                    }
                }
            }
            Event::GeneralRef(reference) => {
                if let Some((_, _, value)) = &mut pending {
                    value.push(entity(&reference)?);
                }
            }
            Event::End(_) => {
                if pending
                    .as_ref()
                    .is_some_and(|(start, _, _)| *start == depth)
                    && let Some((_, field, value)) = pending.take()
                    && let Some((_, record)) = &mut current
                {
                    match field {
                        Field::Title => record.title = value,
                        Field::Link if record.link.is_empty() => {
                            record.link = resolve_link(text_link_base.as_ref(), &value, atom)
                        }
                        Field::External => record.external = value,
                        Field::Published => {
                            record.published_at = date(&value).or(record.published_at)
                        }
                        Field::DateFallback if record.published_at.is_none() => {
                            record.published_at = date(&value)
                        }
                        _ => {}
                    }
                }
                if current.as_ref().is_some_and(|(start, _)| *start == depth)
                    && let Some((_, record)) = current.take()
                {
                    records.push(record);
                }
                depth = depth.saturating_sub(1);
            }
            Event::DocType(_) => return Err(invalid_feed("feed document types are unsupported")),
            Event::Eof => break,
            _ => {}
        }
    }
    if !found_feed || depth != 0 {
        return Err(invalid_feed("incomplete RSS or Atom feed"));
    }
    Ok(records)
}

fn append_cdata_title(title: &mut String, source: &str) {
    for part in source.split_inclusive(';') {
        if let Some(index) = part.rfind('&')
            && let Ok(decoded) = unescape(&part[index..])
        {
            title.push_str(&part[..index]);
            title.push_str(&decoded);
        } else {
            title.push_str(part);
        }
    }
}

fn field(name: &str, atom: bool) -> Option<Field> {
    match name {
        "title" => Some(Field::Title),
        "link" => Some(Field::Link),
        "id" | "guid" => Some(Field::External),
        "published" if atom => Some(Field::Published),
        "published" | "updated" | "pubDate" | "date" => Some(Field::DateFallback),
        _ => None,
    }
}

fn element_base(tag: &BytesStart<'_>, inherited: Option<&Url>, atom: bool) -> Result<Option<Url>> {
    if atom && let Some(attribute) = tag.try_get_attribute("xml:base").map_err(invalid_feed)? {
        return Ok(attribute
            .normalized_value(XmlVersion::Implicit1_0)
            .ok()
            .and_then(|value| resolve_reference(inherited, &value)));
    }
    Ok(inherited.cloned())
}

fn resolve_reference(base: Option<&Url>, reference: &str) -> Option<Url> {
    let reference = reference.trim();
    if reference.len() > MAX_URL_BYTES || reference.chars().any(char::is_control) {
        return None;
    }
    let url = match base {
        Some(base) => base.join(reference),
        None => Url::parse(reference),
    }
    .ok()?;
    (url.as_str().len() <= MAX_URL_BYTES).then_some(url)
}

fn resolve_link(base: Option<&Url>, reference: &str, atom: bool) -> String {
    if reference.trim().is_empty() {
        return String::new();
    }
    let Some(address) = resolve_reference(base, reference) else {
        return String::new();
    };
    let eligible = if atom {
        public_article_url(address)
    } else {
        Some(address)
    };
    eligible.map(Into::into).unwrap_or_default()
}

fn alternate_link(
    tag: &BytesStart<'_>,
    base: Option<&Url>,
    atom: bool,
    record: &mut Record,
) -> Result<bool> {
    let Some(href) = tag.try_get_attribute("href").map_err(invalid_feed)? else {
        return Ok(false);
    };
    let relation = tag.try_get_attribute("rel").map_err(invalid_feed)?;
    if record.link.is_empty()
        && relation
            .as_ref()
            .is_none_or(|item| item.value.as_ref() == "alternate")
    {
        let href = href
            .normalized_value(XmlVersion::Implicit1_0)
            .map_err(invalid_feed)?;
        record.link = resolve_link(base, &href, atom);
    }
    Ok(true)
}

fn entity(reference: &BytesRef<'_>) -> Result<char> {
    if let Some(character) = reference.resolve_char_ref().map_err(invalid_feed)? {
        return Ok(character);
    }
    match reference.as_ref() {
        "amp" => Ok('&'),
        "lt" => Ok('<'),
        "gt" => Ok('>'),
        "apos" => Ok('\''),
        "quot" => Ok('"'),
        _ => Err(invalid_feed("unknown feed entity")),
    }
}

#[derive(Deserialize)]
struct NhkItem {
    news_id: String,
    title: String,
    #[serde(default)]
    news_prearranged_time: String,
}

pub fn nhk(body: &str) -> Result<Vec<Record>> {
    let days: Vec<std::collections::BTreeMap<String, Vec<NhkItem>>> =
        serde_json::from_str(body).map_err(invalid_feed)?;
    let mut records = Vec::new();
    for day in days {
        for group in day.into_values().rev() {
            for item in group {
                if !item.news_id.is_empty()
                    && item.news_id.len() <= 64
                    && item
                        .news_id
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                {
                    let published_at = date(&item.news_prearranged_time).or_else(|| {
                        let local = NaiveDateTime::parse_from_str(
                            &item.news_prearranged_time,
                            "%Y-%m-%d %H:%M:%S",
                        )
                        .ok()?;
                        local
                            .and_local_timezone(FixedOffset::east_opt(9 * 3600)?)
                            .single()
                            .map(|date| date.timestamp_millis())
                    });
                    records.push(Record {
                        title: item.title,
                        link: format!("{0}/{0}.html", item.news_id),
                        external: item.news_id,
                        published_at,
                    });
                }
            }
        }
    }
    records.sort_by_key(|item| std::cmp::Reverse(item.published_at));
    Ok(records)
}

#[derive(Deserialize)]
struct WikipediaCategory {
    query: WikipediaCategoryQuery,
}

#[derive(Deserialize)]
struct WikipediaCategoryQuery {
    categorymembers: Vec<WikipediaPage>,
}

#[derive(Deserialize)]
struct WikipediaPage {
    pageid: u64,
    ns: u32,
    title: String,
}

pub fn wikipedia_category(body: &str) -> Result<Vec<Record>> {
    let page: WikipediaCategory = serde_json::from_str(body).map_err(invalid_feed)?;
    Ok(page
        .query
        .categorymembers
        .into_iter()
        .filter(|item| item.ns == 0 && item.pageid > 0)
        .map(|item| Record {
            title: item.title,
            link: format!("/?curid={}", item.pageid),
            external: item.pageid.to_string(),
            published_at: None,
        })
        .collect())
}

fn date(value: &str) -> Option<i64> {
    let value = value.trim();
    DateTime::parse_from_rfc3339(value)
        .or_else(|_| DateTime::parse_from_rfc2822(value))
        .ok()
        .map(|date| date.timestamp_millis())
        .or_else(|| {
            NaiveDate::parse_from_str(value, "%Y-%m-%d")
                .ok()?
                .and_hms_opt(0, 0, 0)
                .map(|date| date.and_utc().timestamp_millis())
        })
}

fn invalid_feed(detail: impl std::fmt::Display) -> Failure {
    Failure::new("invalid_feed", true, detail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rss_and_atom_resolve_title_ids_links_and_dates() {
        let address = Url::parse("https://example.com/feeds/current.xml").unwrap();
        let rss = xml("<rss version='2.0'><channel><item><title>A &amp; B</title><link>/a</link><guid>story-1</guid><pubDate>Thu, 01 Jan 1970 00:00:01 GMT</pubDate></item></channel></rss>", &address).unwrap();
        assert_eq!(rss[0].title, "A & B");
        assert_eq!(rss[0].link, "https://example.com/a");
        assert_eq!(rss[0].external, "story-1");
        assert_eq!(rss[0].published_at, Some(1000));
        assert_eq!(date("1970-01-02"), Some(86_400_000));
        assert_eq!(date("1970-02-30"), None);
        let atom = xml("<feed xmlns='http://www.w3.org/2005/Atom'><entry><title><![CDATA[Story]]></title><id>tag:example.com,1970:item</id><link rel='self' href='/api'/><link rel='alternate' href='/article?q=one&amp;r=two'/><updated>1970-01-01T00:00:02Z</updated></entry></feed>", &address).unwrap();
        assert_eq!(atom[0].title, "Story");
        assert_eq!(atom[0].link, "https://example.com/article?q=one&r=two");
        assert_eq!(atom[0].external, "tag:example.com,1970:item");
        assert_eq!(atom[0].published_at, Some(2000));
        assert!(xml("<html><body /></html>", &address).is_err());
        assert!(xml("<rss><channel>", &address).is_err());
        assert!(
            xml(
                "<!DOCTYPE feed [<!ENTITY e SYSTEM 'file:///etc/hosts'>]><feed>&e;</feed>",
                &address
            )
            .is_err(),
        );
    }

    #[test]
    fn atom_prefers_explicit_publication_time_in_either_field_order() {
        let url = Url::parse("https://example.com/feeds/index.atom").unwrap();
        let entries = xml(
            r#"<feed xmlns="http://www.w3.org/2005/Atom">
                <entry><updated>1970-01-04T00:00:00Z</updated><published>1970-01-02T00:00:00Z</published></entry>
                <entry><published>1970-01-02T00:00:00Z</published><updated>1970-01-04T00:00:00Z</updated></entry>
                <entry><updated>1970-01-03T00:00:00Z</updated><published>unknown</published></entry>
                <entry><updated>1970-01-04T00:00:00Z</updated></entry>
            </feed>"#,
            &url,
        )
        .unwrap();
        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.published_at)
                .collect::<Vec<_>>(),
            [
                Some(86_400_000),
                Some(86_400_000),
                Some(172_800_000),
                Some(259_200_000)
            ]
        );
    }

    #[test]
    fn atom_alternate_links_inherit_scoped_xml_bases() {
        let address = Url::parse("https://example.com/redirect/feeds/index.atom").unwrap();
        let feed = xml(
            r#"<feed xmlns="http://www.w3.org/2005/Atom" xml:base="../news/">
              <entry xml:base="2026/">
                <id>urn:one</id>
                <link xml:base="feature/" rel="alternate" href="report.html"/>
              </entry>
              <entry>
                <id>urn:two</id>
                <link xml:base="https://publisher.example/features/" href="story.html"></link>
              </entry>
              <entry xml:base="https://publisher.example/">
                <id>urn:three</id>
                <link xml:base="" href="https://another.example/article"/>
              </entry>
              <entry>
                <id>urn:four</id>
                <link href="sibling.html"/>
              </entry>
            </feed>"#,
            &address,
        )
        .unwrap();
        let entries: Vec<_> = feed
            .iter()
            .map(|item| (item.external.as_str(), item.link.as_str()))
            .collect();
        assert_eq!(
            entries,
            [
                (
                    "urn:one",
                    "https://example.com/redirect/news/2026/feature/report.html"
                ),
                ("urn:two", "https://publisher.example/features/story.html"),
                ("urn:three", "https://another.example/article"),
                ("urn:four", "https://example.com/redirect/news/sibling.html"),
            ]
        );
    }

    #[test]
    fn malformed_atom_xml_base_only_blocks_dependent_links() {
        let address = Url::parse("https://example.com/feeds/index.atom").unwrap();
        let feed = xml(
            r#"<feed xmlns="http://www.w3.org/2005/Atom" xml:base="https://publisher.example/news/">
              <entry xml:base="https://[bad">
                <link href="report.html"/>
              </entry>
              <entry xml:base="https://[bad">
                <link href="https://other.example/absolute.html"/>
              </entry>
              <entry>
                <link xml:base="https://[bad" href="ignored.html"/>
                <link href="sibling.html"/>
              </entry>
            </feed>"#,
            &address,
        )
        .unwrap();
        assert!(feed[0].link.is_empty());
        assert_eq!(feed[1].link, "https://other.example/absolute.html");
        assert_eq!(feed[2].link, "https://publisher.example/news/sibling.html");
    }

    #[test]
    fn atom_alternates_skip_policy_rejected_urls() {
        let address = Url::parse("https://example.com/feeds/index.atom").unwrap();
        let feed = xml(
            r#"<feed xmlns="http://www.w3.org/2005/Atom">
              <entry xml:base="https://127.0.0.1/private/">
                <id>urn:fallback</id>
                <link rel="alternate" type="text/plain" href="internal.html"/>
                <link rel="alternate" type="text/html" href="http://publisher.example/fallback.html"/>
              </entry>
              <entry xml:base="https://127.0.0.1/private/">
                <id>urn:rejected</id>
                <link href="internal.html"/>
              </entry>
            </feed>"#,
            &address,
        )
        .unwrap();
        assert_eq!(feed[0].external, "urn:fallback");
        assert_eq!(feed[0].link, "https://publisher.example/fallback.html");
        assert_eq!(feed[1].external, "urn:rejected");
        assert!(feed[1].link.is_empty());
    }

    #[test]
    fn wikipedia_category_preserves_page_identity_without_a_publication_date() {
        let source = r#"{"query":{"categorymembers":[
            {"pageid":1928,"ns":0,"title":"First article"},
            {"pageid":98,"ns":14,"title":"Category:Other"},
            {"pageid":0,"ns":0,"title":"Missing page"}]}}"#;
        let items = wikipedia_category(source).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "First article");
        assert_eq!(items[0].link, "/?curid=1928");
        assert_eq!(items[0].external, "1928");
        assert_eq!(items[0].published_at, None);
        assert!(wikipedia_category(r#"{"error":{"code":"unavailable"}}"#).is_err());
    }

    #[test]
    fn cdata_headlines_decode_entities_without_changing_links_or_raw_ampersands() {
        let address = Url::parse("https://example.com/feeds/index.xml").unwrap();
        let feed = xml(
            concat!(
                "<rss><channel><item><title><![CDATA[Arts & Culture: &#039;Film&#039; &unknown;]]></title>",
                "<link><![CDATA[https://example.com/news?a=1&b=2]]></link>",
                "</item></channel></rss>",
            ),
            &address,
        )
        .unwrap();
        assert_eq!(feed[0].title, "Arts & Culture: 'Film' &unknown;");
        assert_eq!(feed[0].link, "https://example.com/news?a=1&b=2");
    }

    #[test]
    fn nhk_dates_and_paths_follow_easy_source_conventions() {
        let source = r#"[{"1970-01-01":[{"news_id":"k001","title":"Headline","news_prearranged_time":"1970-01-01 09:00:03"},{"news_id":"../other","title":"Invalid"}]}]"#;
        let items = nhk(source).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].link, "k001/k001.html");
        assert_eq!(items[0].published_at, Some(3000));
    }
}
