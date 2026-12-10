mod parse;

use std::{collections::HashSet, sync::OnceLock};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use super::{FeedAttribution, fingerprint, network, valid_label};
use crate::{Application, Failure, Result};

const MAX_SOURCES_PER_REFRESH: usize = 4;
const MAX_ITEMS: usize = 80;

#[derive(Deserialize)]
struct Configuration {
    sources: Vec<Source>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    id: String,
    lang: String,
    name: String,
    #[serde(rename = "type")]
    kind: Kind,
    url: String,
    difficulty: String,
    has_native_ruby: bool,
    enabled: bool,
}

impl Source {
    pub(super) fn attribution(&self, item: &Item) -> FeedAttribution {
        FeedAttribution {
            source_id: item.source_id.clone(),
            item_id: item.item_id.clone(),
            source_name: Some(self.name.clone()),
            difficulty: (!self.difficulty.is_empty()).then(|| self.difficulty.clone()),
            published_at: item.published_at,
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Rss,
    Atom,
    JsonFeed,
    WikipediaCategory,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListRequest {
    language: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheRequest {
    language: Option<String>,
    source_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshRequest {
    source_ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveRequest {
    id: Option<String>,
    name: String,
    url: String,
    language: String,
    enabled: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    source_id: String,
    item_id: String,
    pub(super) external_id: Option<String>,
    pub(super) language: String,
    pub(super) title: String,
    pub(super) url: String,
    pub(super) published_at: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshResult {
    items: Vec<Item>,
    statuses: Vec<SourceStatus>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SourceStatus {
    source_id: String,
    error: Option<Failure>,
}

fn configured() -> Result<&'static [Source]> {
    static CONFIG: OnceLock<serde_json::Result<Configuration>> = OnceLock::new();
    let config = CONFIG
        .get_or_init(|| {
            serde_json::from_str(include_str!("../../../shared/configs/rss_sources.json"))
        })
        .as_ref()
        .map_err(Failure::pack)?;
    Ok(&config.sources)
}

pub fn list(db: &Connection, request: ListRequest) -> Result<Vec<Source>> {
    Ok(effective_sources(db)?
        .into_iter()
        .filter(|source| {
            request
                .language
                .as_ref()
                .is_none_or(|language| source.lang == *language)
        })
        .collect())
}

fn effective_sources(db: &Connection) -> Result<Vec<Source>> {
    let mut sources = configured()?.to_vec();
    let mut statement = db
        .prepare("SELECT value FROM feed_source_preferences ORDER BY rowid")
        .map_err(Failure::storage)?;
    let mut rows = statement.query([]).map_err(Failure::storage)?;
    while let Some(row) = rows.next().map_err(Failure::storage)? {
        let value: String = row.get(0).map_err(Failure::storage)?;
        let source: Source = serde_json::from_str(&value).map_err(Failure::storage)?;
        if let Some(index) = sources.iter().position(|default| source.id == default.id) {
            sources[index] = source;
        } else {
            sources.push(source);
        }
    }
    Ok(sources)
}

pub(crate) fn validate_transfer(db: &Connection) -> Result<()> {
    let mut query = db
        .prepare("SELECT id, value FROM feed_source_preferences")
        .map_err(Failure::invalid)?;
    let mut rows = query.query([]).map_err(Failure::invalid)?;
    while let Some(row) = rows.next().map_err(Failure::invalid)? {
        let id: String = row.get(0).map_err(Failure::invalid)?;
        let value: String = row.get(1).map_err(Failure::invalid)?;
        let source: Source = serde_json::from_str(&value).map_err(Failure::invalid)?;
        if id != source.id
            || !matches!(source.lang.as_str(), "ja" | "en" | "ko")
            || source.name.trim().is_empty()
            || source.name.chars().count() > 120
            || source.name.chars().any(char::is_control)
        {
            return Err(Failure::invalid("invalid feed settings in backup"));
        }
        network::validate_url(&source.url)?;
    }
    Ok(())
}

fn find_source(db: &Connection, id: &str) -> Result<Option<Source>> {
    let record: Option<String> = db
        .query_row(
            "SELECT value FROM feed_source_preferences WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .optional()
        .map_err(Failure::storage)?;
    match record {
        Some(value) => serde_json::from_str(&value)
            .map(Some)
            .map_err(Failure::storage),
        None => Ok(configured()?.iter().find(|source| source.id == id).cloned()),
    }
}

pub fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS feed_source_preferences (
             id TEXT PRIMARY KEY,
             value TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS feed_previews (
             source TEXT NOT NULL,
             item TEXT NOT NULL,
             language TEXT NOT NULL,
             position INTEGER NOT NULL,
             value TEXT NOT NULL,
             PRIMARY KEY (source, item)
         );",
    )
    .map_err(Failure::storage)
}

pub fn save(db: &mut Connection, request: SaveRequest) -> Result<Source> {
    if !matches!(request.language.as_str(), "ja" | "en" | "ko") {
        return Err(Failure::invalid("unsupported feed language"));
    }
    let name = request.name.trim();
    if !valid_label(name, 120) {
        return Err(Failure::invalid("invalid feed name"));
    }
    let url = network::validate_url(&request.url)?.to_string();
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(Failure::storage)?;
    let mut source = if let Some(id) = request.id {
        find_source(&tx, &id)?.ok_or_else(|| Failure::invalid("unknown feed source"))?
    } else {
        let id = tx
            .query_row(
                "SELECT 'custom-' || lower(hex(randomblob(16)))",
                [],
                |row| row.get(0),
            )
            .map_err(Failure::storage)?;
        Source {
            id,
            lang: request.language.clone(),
            name: String::new(),
            kind: Kind::Rss,
            url: url.clone(),
            difficulty: String::new(),
            has_native_ruby: false,
            enabled: true,
        }
    };
    if source.url != url || source.lang != request.language {
        tx.execute("DELETE FROM feed_previews WHERE source = ?1", [&source.id])
            .map_err(Failure::storage)?;
        source.difficulty.clear();
    }
    if source.url != url {
        source.kind = Kind::Rss;
        source.has_native_ruby = false;
    }
    source.lang = request.language;
    source.name = name.into();
    source.url = url;
    source.enabled = request.enabled;
    let record = serde_json::to_string(&source).map_err(Failure::storage)?;
    tx.execute(
        "INSERT INTO feed_source_preferences(id, value) VALUES (?1, ?2)
         ON CONFLICT(id) DO UPDATE SET value = excluded.value",
        params![source.id, record],
    )
    .map_err(Failure::storage)?;
    tx.commit().map_err(Failure::storage)?;
    Ok(source)
}

pub fn cached(db: &Connection, request: CacheRequest) -> Result<Vec<Item>> {
    let enabled: HashSet<_> = effective_sources(db)?
        .into_iter()
        .filter(|source| source.enabled)
        .map(|source| source.id)
        .collect();
    let mut statement = db.prepare(
        "SELECT source, value FROM feed_previews WHERE (?1 IS NULL OR language = ?1) AND (?2 IS NULL OR source = ?2)
         ORDER BY source, position",
    ).map_err(Failure::storage)?;
    let mut result = Vec::new();
    let mut rows = statement
        .query(params![request.language, request.source_id])
        .map_err(Failure::storage)?;
    while let Some(row) = rows.next().map_err(Failure::storage)? {
        let source: String = row.get(0).map_err(Failure::storage)?;
        if enabled.contains(&source) {
            let value: String = row.get(1).map_err(Failure::storage)?;
            result.push(serde_json::from_str(&value).map_err(Failure::storage)?);
        }
    }
    Ok(result)
}

pub(super) fn find_item(
    db: &Connection,
    source_id: &str,
    item_id: &str,
) -> Result<Option<(Source, Item)>> {
    let Some(source) = find_source(db, source_id)?.filter(|source| source.enabled) else {
        return Ok(None);
    };
    let record: Option<String> = db
        .query_row(
            "SELECT value FROM feed_previews WHERE source = ?1 AND item = ?2",
            params![source_id, item_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(Failure::storage)?;
    record
        .map(|value| {
            serde_json::from_str(&value)
                .map(|item| (source, item))
                .map_err(Failure::storage)
        })
        .transpose()
}

pub fn refresh(app: &Application, request: RefreshRequest) -> Result<RefreshResult> {
    if request.source_ids.is_empty() || request.source_ids.len() > MAX_SOURCES_PER_REFRESH {
        return Err(Failure::invalid(
            "select up to four feed sources to refresh",
        ));
    }
    let mut selected = Vec::new();
    {
        let db = app.storage()?;
        for id in request.source_ids {
            let source = find_source(&db, &id)?
                .filter(|source| source.enabled)
                .ok_or_else(|| Failure::invalid("unknown or disabled feed source"))?;
            if selected.iter().any(|other: &Source| other.id == id) {
                return Err(Failure::invalid("duplicate feed source"));
            }
            selected.push(source);
        }
    }
    let responses = std::thread::scope(|scope| {
        let jobs: Vec<_> = selected
            .iter()
            .map(|source| (source, scope.spawn(move || read(app, source))))
            .collect();
        jobs.into_iter()
            .map(|(source, job)| {
                (
                    source,
                    job.join().unwrap_or_else(|_| {
                        Err(Failure::new(
                            "network_failure",
                            true,
                            "feed retrieval worker stopped",
                        ))
                    }),
                )
            })
            .collect::<Vec<_>>()
    });
    let mut items = Vec::new();
    let mut statuses = Vec::new();
    for (source, response) in responses {
        let response = response.and_then(|fresh| {
            replace(&mut *app.storage()?, source, &fresh)?;
            Ok(fresh)
        });
        let error = match response {
            Ok(fresh) => {
                items.extend(fresh);
                None
            }
            Err(failure) => {
                items.extend(cached(
                    &*app.storage()?,
                    CacheRequest {
                        language: None,
                        source_id: Some(source.id.clone()),
                    },
                )?);
                Some(failure)
            }
        };
        statuses.push(SourceStatus {
            source_id: source.id.clone(),
            error,
        });
    }
    Ok(RefreshResult { items, statuses })
}

fn read(app: &Application, source: &Source) -> Result<Vec<Item>> {
    let (url, response) =
        network::fetch(app.platform.as_ref(), network::validate_url(&source.url)?)?;
    let raw = match source.kind {
        Kind::Rss | Kind::Atom => parse::xml(&response.body, &url)?,
        Kind::JsonFeed => parse::nhk(&response.body)?,
        Kind::WikipediaCategory => parse::wikipedia_category(&response.body)?,
    };
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    for item in raw {
        let Some(article) = article_url(&url, item.link.trim()) else {
            continue;
        };
        let title = item.title.split_whitespace().collect::<Vec<_>>().join(" ");
        if title.is_empty() || item.link.trim().is_empty() {
            continue;
        }
        let external = item.external.trim();
        let external_id =
            (!external.is_empty() && external.len() <= 512).then(|| external.to_owned());
        let item_id = fingerprint(&(
            &source.id,
            external_id.as_deref().unwrap_or(article.as_str()),
        ))?;
        if seen.insert(item_id.clone()) {
            items.push(Item {
                source_id: source.id.clone(),
                item_id,
                external_id,
                language: source.lang.clone(),
                title: title.chars().take(240).collect(),
                url: article.into(),
                published_at: item.published_at,
            });
        }
        if items.len() == MAX_ITEMS {
            break;
        }
    }
    Ok(items)
}

fn article_url(base: &url::Url, source: &str) -> Option<url::Url> {
    public_article_url(base.join(source).ok()?)
}

fn public_article_url(mut address: url::Url) -> Option<url::Url> {
    if address.scheme() == "http" && address.port_or_known_default() == Some(80) {
        address.set_scheme("https").ok()?;
    }
    network::validate_url(address.as_str()).ok()
}

fn replace(db: &mut Connection, source: &Source, items: &[Item]) -> Result<()> {
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(Failure::storage)?;
    let unchanged = find_source(&tx, &source.id)?.is_some_and(|current| {
        current.enabled && current.url == source.url && current.lang == source.lang
    });
    if !unchanged {
        return Err(Failure::new(
            "version_conflict",
            true,
            "feed settings changed during refresh",
        ));
    }
    tx.execute("DELETE FROM feed_previews WHERE source = ?1", [&source.id])
        .map_err(Failure::storage)?;
    for (position, item) in items.iter().enumerate() {
        let record = serde_json::to_string(item).map_err(Failure::storage)?;
        tx.execute(
            "INSERT INTO feed_previews(source, item, language, position, value) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![source.id, item.item_id, item.language, position, record],
        ).map_err(Failure::storage)?;
    }
    tx.commit().map_err(Failure::storage)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_lists_wikipedia_featured_as_an_english_atom_source_without_a_grade() {
        let db = Connection::open_in_memory().unwrap();
        initialize(&db).unwrap();
        let sources = list(
            &db,
            ListRequest {
                language: Some("en".into()),
            },
        )
        .unwrap();
        let source = sources
            .iter()
            .find(|source| source.id == "wikipedia_featured")
            .unwrap();
        assert_eq!(source.name, "Wikipedia Featured");
        assert!(matches!(source.kind, Kind::Atom));
        assert!(source.enabled && source.difficulty.is_empty() && !source.has_native_ruby);
        assert_eq!(
            source.url,
            "https://en.wikipedia.org/w/api.php?action=featuredfeed&feed=featured&feedformat=atom"
        );
    }

    #[test]
    fn catalog_lists_localized_featured_sources_and_korean_kbs() {
        let sources = configured().unwrap();
        for (id, language, kind, host) in [
            ("wikipedia_featured_ja", "ja", "atom", "ja.wikipedia.org"),
            (
                "wikipedia_featured_ko",
                "ko",
                "wikipedia_category",
                "ko.wikipedia.org",
            ),
            ("kbs_world_ko", "ko", "rss", "world.kbs.co.kr"),
        ] {
            let source = sources.iter().find(|source| source.id == id).unwrap();
            assert!(source.enabled && source.difficulty.is_empty());
            assert_eq!(source.lang, language);
            assert_eq!(serde_json::to_value(&source.kind).unwrap(), kind);
            assert_eq!(
                network::validate_url(&source.url).unwrap().host_str(),
                Some(host)
            );
        }
    }

    #[test]
    fn feed_article_links_promote_http_and_keep_public_https_boundary() {
        let base = network::validate_url("https://example.com/rss.xml").unwrap();
        let upgraded = article_url(&base, "http://example.com/article").unwrap();
        assert_eq!(upgraded.as_str(), "https://example.com/article");
        assert!(article_url(&base, "http://127.0.0.1/article").is_none());
        assert!(article_url(&base, "http://example.com:8080/article").is_none());
    }

    #[test]
    fn custom_feeds_keep_identity_and_invalidate_replaced_preview_sources() {
        let mut db = Connection::open_in_memory().unwrap();
        initialize(&db).unwrap();
        let source = save(
            &mut db,
            SaveRequest {
                id: None,
                name: "Example feed".into(),
                language: "en".into(),
                url: "https://example.com/feed.xml".into(),
                enabled: true,
            },
        )
        .unwrap();
        let item = Item {
            source_id: source.id.clone(),
            item_id: "example-item".into(),
            external_id: None,
            language: "en".into(),
            title: "Headline".into(),
            url: "https://example.com/article".into(),
            published_at: Some(1000),
        };
        replace(&mut db, &source, &[item]).unwrap();
        assert_eq!(
            cached(
                &db,
                CacheRequest {
                    language: None,
                    source_id: Some(source.id.clone())
                }
            )
            .unwrap()
            .len(),
            1
        );
        let updated = save(
            &mut db,
            SaveRequest {
                id: Some(source.id.clone()),
                name: "Updated feed".into(),
                language: "ja".into(),
                url: "https://example.com/new-feed.xml".into(),
                enabled: true,
            },
        )
        .unwrap();
        assert_eq!(updated.id, source.id);
        assert_eq!(
            find_source(&db, &source.id).unwrap().unwrap().name,
            "Updated feed"
        );
        assert!(
            cached(
                &db,
                CacheRequest {
                    language: None,
                    source_id: Some(source.id.clone())
                }
            )
            .unwrap()
            .is_empty()
        );
        assert_eq!(
            replace(&mut db, &source, &[]).unwrap_err().code,
            "version_conflict"
        );
        assert!(
            save(
                &mut db,
                SaveRequest {
                    id: Some(source.id),
                    name: "Wrong address".into(),
                    language: "en".into(),
                    url: "https://127.0.0.1/feed.xml".into(),
                    enabled: true
                }
            )
            .is_err()
        );
    }
}
