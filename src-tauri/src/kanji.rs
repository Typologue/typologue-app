use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::{Address, Application, Failure, Result};

const SOURCE: &str = "kanjidic2";
const DICTIONARY_VERSION: u32 = 11;

#[derive(Default, Serialize)]
pub(crate) struct CharacterLookup {
    entries: Vec<Character>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<Credit>,
}

#[derive(Serialize)]
struct Credit {
    name: String,
    edition: String,
    url: String,
}

#[derive(Serialize)]
struct Character {
    character: String,
    #[serde(flatten)]
    data: CharacterData,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct CharacterData {
    stroke_count: u32,
    on_readings: Vec<String>,
    kun_readings: Vec<String>,
    name_readings: Vec<String>,
    meanings: Vec<String>,
}

impl Application {
    pub(crate) fn lookup_kanji(&self, address: &Address) -> Result<CharacterLookup> {
        let (track, found) = self.find(&address.selection)?;
        let lesson = found.view();
        let unit = lesson
            .sentences
            .get(address.sentence)
            .and_then(|sentence| sentence.units.get(address.unit?))
            .ok_or_else(|| Failure::invalid("invalid kanji lookup address"))?;
        if track.target != "ja" {
            return Ok(CharacterLookup::default());
        }
        let Some(source) = self.pack.sources().get(SOURCE) else {
            return Ok(CharacterLookup::default());
        };
        let db = self.pack.dictionary_for("ja")?;
        let version: u32 = db
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(Failure::pack)?;
        if version < DICTIONARY_VERSION {
            return Ok(CharacterLookup::default());
        }
        let entries = written_characters(&db, &unit.text)?;
        if entries.is_empty() {
            return Ok(CharacterLookup::default());
        }
        let edition = db
            .query_row(
                "SELECT edition FROM classification_editions WHERE source = ?1",
                [SOURCE],
                |row| row.get::<_, String>(0),
            )
            .map_err(Failure::pack)?;
        Ok(CharacterLookup {
            entries,
            source: Some(Credit {
                name: source.name.clone(),
                edition,
                url: source.url.clone(),
            }),
        })
    }
}

fn written_characters(db: &Connection, surface: &str) -> Result<Vec<Character>> {
    let mut statement = db
        .prepare("SELECT data FROM kanjidic_characters WHERE character = ?1")
        .map_err(Failure::pack)?;
    let mut seen = HashSet::new();
    let mut entries = Vec::new();
    for scalar in surface.chars().filter(|&scalar| seen.insert(scalar)) {
        let character = scalar.to_string();
        if let Some(data) = statement
            .query_row([&character], |row| row.get::<_, String>(0))
            .optional()
            .map_err(Failure::pack)?
        {
            entries.push(Character {
                character,
                data: serde_json::from_str(&data).map_err(Failure::pack)?,
            });
        }
    }
    Ok(entries)
}
