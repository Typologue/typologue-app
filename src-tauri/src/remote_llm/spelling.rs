use icu_normalizer::ComposingNormalizer;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    Application, Failure, Result,
    articles::{korean, text},
    pack::Track,
    review::WordLookup,
};

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    language: String,
    surface: String,
    context_sentence: Option<String>,
    reading_hint: Option<String>,
    reference_language: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Spelling {
    reading: Option<String>,
    romaji: Option<String>,
    pronunciation: Option<String>,
    keys: Vec<String>,
    gloss: Option<String>,
}

fn bounded(text: &str, limit: usize) -> bool {
    !text.trim().is_empty() && text.len() <= limit && !text.chars().any(char::is_control)
}

impl Request {
    fn normalize(&mut self, app: &Application) -> Result<()> {
        if !matches!(self.language.as_str(), "ja" | "en" | "ko")
            || !bounded(&self.surface, 256)
            || self.surface.trim().chars().any(char::is_whitespace)
            || self
                .reading_hint
                .as_deref()
                .is_some_and(|v| !bounded(v, 512))
            || self
                .context_sentence
                .as_deref()
                .is_some_and(|v| !bounded(v, 2048))
        {
            return Err(Failure::invalid("invalid word spelling request"));
        }
        let normalize = |v: &str| {
            ComposingNormalizer::new_nfc()
                .normalize(v.trim())
                .into_owned()
        };
        self.surface = normalize(&self.surface);
        self.reading_hint = self.reading_hint.as_deref().map(normalize);
        let reference = self.reference_language.as_deref().unwrap_or_else(|| {
            app.pack
                .tracks()
                .iter()
                .find(|t| t.target == self.language)
                .map_or("en", |t| t.reference.as_str())
        });
        self.reference_language = Some(
            match reference {
                "zh" => "zh-CN",
                "en" | "ja" | "ko" | "zh-CN" => reference,
                _ => return Err(Failure::invalid("invalid spelling reference language")),
            }
            .to_owned(),
        );
        Ok(())
    }

    fn cached(&self, db: &Connection, fingerprint: &str) -> Result<Option<Spelling>> {
        let stored: Option<String> = db
            .query_row(
                "SELECT value FROM word_spelling_cache WHERE language=?1 AND surface=?2
             AND reading_hint=?3 AND reference_language=?4 AND provider_fingerprint=?5",
                params![
                    self.language,
                    self.surface,
                    self.reading_hint.as_deref().unwrap_or(""),
                    self.reference_language,
                    fingerprint
                ],
                |r| r.get(0),
            )
            .optional()
            .map_err(Failure::storage)?;
        stored
            .map(|payload| {
                let value: Spelling = serde_json::from_str(&payload).map_err(Failure::storage)?;
                value.validate(&self.language)
            })
            .transpose()
    }

    fn store(
        &self,
        app: &Application,
        generation: u64,
        fingerprint: &str,
        value: &Spelling,
    ) -> Result<()> {
        let mut db = app.storage()?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(Failure::storage)?;
        crate::backup::require_generation(&tx, generation)?;
        tx.execute(
            "INSERT INTO word_spelling_cache
             (language,surface,reading_hint,reference_language,provider_fingerprint,value)
             VALUES (?1,?2,?3,?4,?5,?6)
             ON CONFLICT(language,surface,reading_hint,reference_language,provider_fingerprint)
             DO UPDATE SET value=excluded.value",
            params![
                self.language,
                self.surface,
                self.reading_hint.as_deref().unwrap_or(""),
                self.reference_language,
                fingerprint,
                serde_json::to_string(value).map_err(Failure::storage)?
            ],
        )
        .map_err(Failure::storage)?;
        tx.commit().map_err(Failure::storage)
    }

    fn local(&self, app: &Application) -> Result<Spelling> {
        let track = Track {
            target: self.language.clone(),
            reference: self.reference_language.clone().unwrap_or_default(),
            id: String::new(),
        };
        let dict = app.pack.dictionary()?;
        let mut lookup = WordLookup::new(
            &dict,
            &track,
            app.pack.levels(),
            app.pack.grammar_catalogs(),
        )?;
        let mut unit = text::unit(&self.surface, None);
        unit.reading.clone_from(&self.reading_hint);
        let sense = lookup.senses(&unit, None, &[])?.into_iter().find(|s| {
            self.language != "ja"
                || self.reading_hint.as_deref().is_none_or(|hint| {
                    s.reading
                        .chars()
                        .map(text::hiragana)
                        .eq(hint.chars().map(text::hiragana))
                })
        });
        let reading = self.reading_hint.clone().or_else(|| {
            sense
                .as_ref()
                .map(|s| &s.reading)
                .filter(|s| !s.is_empty())
                .cloned()
        });
        let mut result = Spelling {
            reading,
            romaji: None,
            pronunciation: None,
            keys: Vec::new(),
            gloss: sense.map(|s| s.gloss).filter(|s| !s.is_empty()),
        };
        if self.language == "ja" {
            let kana = result.reading.as_deref().unwrap_or(&self.surface);
            if text::supported_kana_reading(kana) {
                let local = text::kana_spelling(&self.surface, kana)?;
                result.keys = local.keys;
                result.romaji = local.romaji;
                result.reading = Some(kana.into());
            } else if let Some(segmenter) = app.pack.japanese_morphology() {
                let units = text::japanese_grammar_units(&self.surface, segmenter)?;
                if units.iter().all(|u| !u.keys.is_empty()) {
                    result.keys = vec![units.iter().map(|u| u.keys[0].as_str()).collect()];
                    let reading: String = units
                        .iter()
                        .map(|u| u.reading.as_deref().unwrap_or(&u.text))
                        .collect();
                    if text::supported_kana_reading(&reading) {
                        result.romaji = text::kana_spelling(&self.surface, &reading)?.romaji;
                        result.reading = Some(reading);
                    }
                }
            }
        } else {
            result.pronunciation.clone_from(&result.reading);
        }
        if result.keys.is_empty() {
            result.keys = vec![
                normalize_key(&self.language, &self.surface)
                    .ok_or_else(|| Failure::missing("no local spelling for this word"))?,
            ];
        }
        result.validate(&self.language)
    }

    fn local_with_web_dict(&self, app: &Application) -> Result<Option<(Spelling, String)>> {
        let harness = app.pack.harness();
        let query = self
            .context_sentence
            .as_deref()
            .and_then(|ctx| harness.matching_cue(&self.language, ctx, &self.surface, &[]))
            .and_then(|cue| cue.web_query.as_deref())
            .unwrap_or(&self.surface);
        let db = app.storage()?;
        let Some(entry) =
            crate::local_agent::web_dict::lookup(&db, harness, &self.language, query)?
        else {
            return Ok(None);
        };
        // Deterministic field pinning: reading, romaji, IPA, and typing keys come directly
        // from the structured public dictionary response and pack romaji rules.
        let mut reading = self.reading_hint.clone().or_else(|| entry.reading.clone());
        let mut romaji = None;
        let mut pronunciation = entry.pronunciation.clone();
        let mut keys = Vec::new();
        if self.language == "ja" {
            if let Some(kana) = reading.as_deref()
                && text::supported_kana_reading(kana)
                && let Ok(local) = text::kana_spelling(&entry.headword, kana)
            {
                keys = local.keys;
                romaji = local.romaji;
                reading = Some(kana.to_owned());
            }
        } else if pronunciation.is_none() {
            pronunciation.clone_from(&reading);
        }
        if keys.is_empty()
            && let Some(norm) = normalize_key(&self.language, &self.surface)
        {
            keys.push(norm);
        }
        if keys.is_empty() {
            return Ok(None);
        }
        let gloss = (!entry.definitions.is_empty()).then(|| entry.definitions.join("; "));
        let spelling = Spelling {
            reading,
            romaji,
            pronunciation,
            keys,
            gloss,
        }
        .validate(&self.language)?;
        Ok(Some((spelling, entry.source_label)))
    }
}

fn normalize_key(language: &str, proposed: &str) -> Option<String> {
    if !bounded(proposed, 512) {
        return None;
    }
    let normalized = ComposingNormalizer::new_nfc().normalize(proposed.trim());
    let raw = normalized.as_ref();
    if language == "ja" && text::supported_kana_reading(raw) {
        return text::japanese_keys(raw).into_iter().next();
    }
    if language == "ko"
        && let Some((word, keys)) = korean::leading_word(raw)
    {
        return (word == raw).then_some(keys);
    }
    let valid = raw.bytes().any(|c| c.is_ascii_alphanumeric())
        && raw
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'\''));
    valid.then(|| {
        if language == "ko" {
            raw.to_owned()
        } else {
            raw.to_ascii_lowercase()
        }
    })
}

impl Spelling {
    fn validate(mut self, language: &str) -> Result<Self> {
        let invalid = || Failure::inference("provider returned invalid spelling or typing keys");
        if [&self.reading, &self.romaji, &self.pronunciation]
            .into_iter()
            .flatten()
            .any(|v| !bounded(v, 512))
            || self.gloss.as_deref().is_some_and(|v| !bounded(v, 2048))
            || self.keys.is_empty()
            || self.keys.len() > 64
        {
            return Err(invalid());
        }
        let mut keys = Vec::new();
        for key in &self.keys {
            let normalized = normalize_key(language, key).ok_or_else(invalid)?;
            if !keys.contains(&normalized) {
                keys.push(normalized);
            }
        }
        self.keys = keys;
        Ok(self)
    }

    fn response(&self, source: &str) -> Result<Value> {
        let mut response = serde_json::to_value(self).map_err(Failure::storage)?;
        response["source"] = source.into();
        Ok(response)
    }
}

pub fn resolve(app: &Application, mut request: Request) -> Result<Value> {
    request.normalize(app)?;
    let (pack, revision) = app.pack.identity();
    let local = format!("local-dictionary-v1:{pack}:{revision}");
    let (generation, route, web_lookup) = {
        let mut db = app.storage()?;
        let tx = db.transaction().map_err(Failure::storage)?;
        let generation = crate::backup::generation(&tx)?;
        let route = super::route(&tx, "wordSpelling")?;
        let web_lookup = super::local_agent_web_lookup(&tx)?;
        let fingerprint = route.as_ref().map_or(local.as_str(), |r| &r.fingerprint);
        if let Some(hit) = request.cached(&tx, fingerprint)? {
            let incomplete_local = route.is_none()
                && web_lookup
                && (hit.gloss.is_none() || (request.language == "ja" && hit.reading.is_none()));
            if !incomplete_local {
                return hit.response("cache");
            }
        }
        tx.commit().map_err(Failure::storage)?;
        (generation, route, web_lookup)
    };
    if let Some(route) = route {
        let input = serde_json::to_value(&request).map_err(Failure::invalid)?;
        let remote = route.call(&input).and_then(|value| {
            let spelling: Spelling = serde_json::from_value(value)
                .map_err(|_| Failure::inference("provider returned an invalid spelling"))?;
            spelling.validate(&request.language)
        });
        match remote {
            Ok(spelling) => {
                request.store(app, generation, &route.fingerprint, &spelling)?;
                return spelling.response("remote");
            }
            Err(error) if !route.fallback_to_local => return Err(error),
            Err(_) => (),
        }
        let mut db = app.storage()?;
        let tx = db.transaction().map_err(Failure::storage)?;
        crate::backup::require_generation(&tx, generation)?;
        if let Some(hit) = request.cached(&tx, &local)? {
            return hit.response("cache");
        }
    }
    let local_res = request.local(app);
    let needs_web = match &local_res {
        Err(_) => true,
        Ok(s) => {
            s.gloss.is_none()
                || (request.language == "ja" && s.reading.is_none())
                || request
                    .context_sentence
                    .as_deref()
                    .and_then(|ctx| {
                        app.pack.harness().matching_cue(
                            &request.language,
                            ctx,
                            &request.surface,
                            &[],
                        )
                    })
                    .and_then(|cue| cue.web_query.as_deref())
                    .is_some()
        }
    };
    if web_lookup
        && needs_web
        && let Ok(Some((web_spelling, source_label))) = request.local_with_web_dict(app)
    {
        let web_fp = format!("local-web-dict-v1:{source_label}:{pack}:{revision}");
        request.store(app, generation, &web_fp, &web_spelling)?;
        return web_spelling.response(&source_label);
    }
    let spelling = local_res?;
    request.store(app, generation, &local, &spelling)?;
    spelling.response("local")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_and_normalizes_language_typing_keys() {
        assert_eq!(normalize_key("ja", " SHI ").as_deref(), Some("shi"));
        assert_eq!(normalize_key("ja", "\u{3057}").as_deref(), Some("shi"));
        assert_eq!(normalize_key("ko", "\u{ae4c}").as_deref(), Some("Rk"));
        assert_eq!(normalize_key("ko", "Rk").as_deref(), Some("Rk"));
        for bad in ["", " ", "word\n", "a b", "<word>", "--", "\u{6f22}"] {
            assert!(normalize_key("en", bad).is_none());
        }
    }
}
