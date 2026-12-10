use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{Application, Failure, Result, backup, pack::Track, practice::InputMode};

type Fields = Map<String, Value>;
const REFERENCE_TAGS: &[&str] = &["zh-CN", "en", "ja", "ko"];
const BOOLEAN_FIELDS: &[&str] = &[
    "stats",
    "summary",
    "hideSoftKeyboard",
    "autoSkipPunctuation",
    "hapticFeedback",
    "showStudyGrammar",
    "showStudyWords",
];

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preferences {
    shared: Fields,
    reference_languages: Vec<String>,
    language_profiles: BTreeMap<String, Value>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Saved {
    version: u64,
    #[serde(flatten)]
    values: Preferences,
}

#[derive(Deserialize)]
pub struct Read {
    language: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Update {
    scope: String,
    expected_version: u64,
    changes: Fields,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct View {
    #[serde(flatten)]
    saved: Saved,
    language: String,
    profile: Fields,
    effective_reference_languages: Vec<String>,
    inherits_reference_languages: bool,
    supported_controls: &'static [&'static str],
}

fn fields(value: Value) -> Fields {
    value
        .as_object()
        .expect("preference object literal")
        .clone()
}

fn display_controls(language: &str) -> &'static [&'static str] {
    match language {
        "ja" => &["showFurigana", "showRomajiOnKana"],
        "en" => &["showIPA"],
        _ => &[],
    }
}

impl Default for Preferences {
    fn default() -> Self {
        let defaults: Value =
            serde_json::from_str(include_str!("../../shared/configs/default_settings.json"))
                .expect("preference defaults");
        let mut shared = fields(json!({
            "appearance": "system", "pace": "cpm", "shortcuts": defaults["typing"]["shortcuts"],
        }));
        for &field in BOOLEAN_FIELDS {
            shared.insert(field.into(), Value::Bool(true));
        }
        Self {
            shared,
            reference_languages: ["zh-CN", "en", "ja"].map(str::to_owned).into(),
            language_profiles: BTreeMap::from([
                (
                    "ja".into(),
                    json!({
                        "display": {"showFurigana": true, "showRomajiOnKana": true},
                        "typing": {"inputMode": "direct", "lenientRomajiMatching": true}
                    }),
                ),
                ("en".into(), json!({"display": {"showIPA": true}})),
            ]),
        }
    }
}

fn canonical_tag(value: &Value) -> Option<&str> {
    match value.as_str()? {
        "zh" => Some("zh-CN"),
        tag if REFERENCE_TAGS.contains(&tag) => Some(tag),
        _ => None,
    }
}

fn references(value: Value, maximum: usize, legacy: bool) -> Result<Vec<String>> {
    let Value::Array(values) = value else {
        return Err(Failure::invalid("reference languages must be an array"));
    };
    let mut result = Vec::new();
    for value in &values {
        match canonical_tag(value) {
            Some(tag) if !result.iter().any(|item| item == tag) => result.push(tag.into()),
            _ if legacy => (),
            _ => return Err(Failure::invalid("invalid or duplicate reference language")),
        }
        if result.len() > maximum {
            return Err(Failure::invalid("too many reference languages"));
        }
    }
    Ok(result)
}

fn assign(group: &mut Fields, name: &str, changed: Fields) {
    let mut previous = group
        .remove(name)
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();
    previous.extend(changed);
    group.insert(name.into(), Value::Object(previous));
}

impl Preferences {
    pub(crate) fn from_legacy(study: &Value) -> Self {
        let mut result = Self::default();
        for (key, value) in &mut result.shared {
            if let Some(saved) = study.get(key).filter(|saved| valid_shared(key, saved)) {
                *value = saved.clone();
            }
        }
        if let Some(order) = study
            .get("referenceLanguages")
            .or_else(|| study.get("order"))
            && let Ok(order) = references(order.clone(), REFERENCE_TAGS.len(), true)
        {
            result.reference_languages = order;
        } else {
            let mut earlier = Vec::new();
            earlier.extend(study.get("nativeLanguage").cloned());
            for field in [
                study.get("additionalNativeLanguages"),
                study.pointer("/articleAnalysis/translateSummaryTo"),
            ] {
                if let Some(values) = field.and_then(Value::as_array) {
                    earlier.extend(values.iter().cloned());
                }
            }
            if !earlier.is_empty()
                && let Ok(order) = references(Value::Array(earlier), REFERENCE_TAGS.len(), true)
            {
                result.reference_languages = order;
            }
        }
        for (language, group, current, legacy) in [
            ("ja", "display", "showFurigana", "kana"),
            ("ja", "display", "showRomajiOnKana", "romaji"),
            ("ja", "typing", "inputMode", "japaneseInputMode"),
            ("ja", "typing", "lenientRomajiMatching", "lenientRomaji"),
            ("en", "display", "showIPA", "ipa"),
        ] {
            if let Some(value) = study
                .get(legacy)
                .filter(|value| valid_profile_field(language, group, current, value))
            {
                assign(
                    result.profile_fields(language),
                    group,
                    Fields::from_iter([(current.into(), value.clone())]),
                );
            }
        }
        if let Some(profiles) = study.get("languageProfiles").and_then(Value::as_object) {
            for (language, profile) in profiles {
                if let Some(profile) = profile.as_object() {
                    let merged = result.profile_fields(language);
                    for (key, value) in profile {
                        if matches!(key.as_str(), "display" | "typing") {
                            if let Some(group) = value.as_object() {
                                let mut group = group.clone();
                                if language == "ja" || language == "en" {
                                    group.retain(|field, value| {
                                        !known_profile_field(language, key, field)
                                            || valid_profile_field(language, key, field, value)
                                    });
                                }
                                assign(merged, key, group);
                            }
                        } else {
                            merged.insert(key.clone(), value.clone());
                        }
                    }
                } else if !REFERENCE_TAGS.contains(&language.as_str()) {
                    result
                        .language_profiles
                        .insert(language.clone(), profile.clone());
                }
            }
        }
        for language in REFERENCE_TAGS
            .iter()
            .filter(|&&language| language != "zh-CN")
        {
            let canonical = result
                .language_profiles
                .get(*language)
                .and_then(|p| p.get("referenceLanguages"));
            let prior = canonical.or_else(|| {
                study
                    .get("profiles")
                    .and_then(|profiles| profiles.get(*language))
            });
            let selection = prior.and_then(|value| references(value.clone(), 2, true).ok());
            result.replace_profile_references(language, selection);
        }
        result.prune();
        result
    }

    fn profile_fields(&mut self, language: &str) -> &mut Fields {
        let profile = self
            .language_profiles
            .entry(language.into())
            .or_insert_with(|| json!({}));
        if !profile.is_object() {
            *profile = json!({});
        }
        profile.as_object_mut().expect("profile object")
    }

    fn replace_profile_references(&mut self, language: &str, value: Option<Vec<String>>) {
        if let Some(selection) = value {
            self.profile_fields(language)
                .insert("referenceLanguages".into(), json!(selection));
        } else if let Some(profile) = self
            .language_profiles
            .get_mut(language)
            .and_then(Value::as_object_mut)
        {
            profile.remove("referenceLanguages");
        }
    }

    fn prune(&mut self) {
        for (language, profile) in &mut self.language_profiles {
            if let Some(list) = profile
                .get_mut("referenceLanguages")
                .and_then(Value::as_array_mut)
            {
                list.retain(|tag| {
                    canonical_tag(tag).is_some_and(|tag| {
                        tag != language && self.reference_languages.iter().any(|item| item == tag)
                    })
                });
            }
        }
    }

    fn custom_references(&self, language: &str) -> Option<&[Value]> {
        self.language_profiles
            .get(language)?
            .get("referenceLanguages")?
            .as_array()
            .map(Vec::as_slice)
    }

    fn effective<'a>(&'a self, language: &str, tracks: &[Track]) -> Vec<&'a str> {
        let available = |tag: &&str| {
            *tag != language
                && tracks
                    .iter()
                    .any(|track| track.target == language && track.reference == *tag)
        };
        match self.custom_references(language) {
            Some(custom) => custom
                .iter()
                .filter_map(canonical_tag)
                .filter(available)
                .take(2)
                .collect(),
            None => self
                .reference_languages
                .iter()
                .map(String::as_str)
                .filter(available)
                .take(2)
                .collect(),
        }
    }

    pub(crate) fn project_legacy(&self, study: &mut Fields) {
        study.remove("nativeLanguage");
        study.remove("additionalNativeLanguages");
        if let Some(analysis) = study
            .get_mut("articleAnalysis")
            .and_then(Value::as_object_mut)
        {
            analysis.remove("translateSummaryTo");
        }
        study.extend(self.shared.clone());
        study.insert("order".into(), json!(self.reference_languages));
        study.insert("referenceLanguages".into(), json!(self.reference_languages));
        study.insert("languageProfiles".into(), json!(self.language_profiles));
        let profiles: Fields = self
            .language_profiles
            .iter()
            .filter_map(|(language, profile)| {
                profile
                    .get("referenceLanguages")
                    .map(|value| (language.clone(), value.clone()))
            })
            .collect();
        study.insert("profiles".into(), Value::Object(profiles));
        for (language, group, field, alias) in [
            ("ja", "display", "showFurigana", "kana"),
            ("ja", "display", "showRomajiOnKana", "romaji"),
            ("ja", "typing", "inputMode", "japaneseInputMode"),
            ("ja", "typing", "lenientRomajiMatching", "lenientRomaji"),
            ("en", "display", "showIPA", "ipa"),
        ] {
            if let Some(value) = self
                .language_profiles
                .get(language)
                .and_then(|p| p.get(group))
                .and_then(|p| p.get(field))
            {
                study.insert(alias.into(), value.clone());
            }
        }
    }

    fn set_references(&mut self, language: &str, value: Value) -> Result<()> {
        let value = if value.is_null() {
            None
        } else {
            let values = references(value, 2, false)?;
            if values
                .iter()
                .any(|tag| tag == language || !self.reference_languages.contains(tag))
            {
                return Err(Failure::invalid(
                    "reference language is outside the shared library",
                ));
            }
            Some(values)
        };
        self.replace_profile_references(language, value);
        Ok(())
    }

    fn apply(&mut self, tracks: &[Track], scope: &str, mut changes: Fields) -> Result<()> {
        if scope == "shared" {
            if let Some(order) = changes.remove("referenceLanguages") {
                self.reference_languages = references(order, REFERENCE_TAGS.len(), false)?;
                self.prune();
            }
            if let Some(profiles) = changes.remove("profileReferences") {
                let Value::Object(profiles) = profiles else {
                    return Err(Failure::invalid("invalid profile reference updates"));
                };
                for (language, value) in profiles {
                    check_language(tracks, &language)?;
                    self.set_references(&language, value)?;
                }
            }
            for (key, value) in changes {
                if !valid_shared(&key, &value) {
                    return Err(Failure::invalid("invalid shared study preference"));
                }
                self.shared.insert(key, value);
            }
        } else {
            check_language(tracks, scope)?;
            for (key, value) in changes {
                if key == "referenceLanguages" {
                    self.set_references(scope, value)?;
                } else if let Value::Object(group) = value
                    && matches!(key.as_str(), "display" | "typing")
                    && group
                        .iter()
                        .all(|(field, value)| valid_profile_field(scope, &key, field, value))
                {
                    assign(self.profile_fields(scope), &key, group);
                } else {
                    return Err(Failure::invalid("unsupported language preference"));
                }
            }
        }
        Ok(())
    }
}

fn known_profile_field(language: &str, group: &str, field: &str) -> bool {
    (group == "display" && display_controls(language).contains(&field))
        || (language == "ja"
            && group == "typing"
            && matches!(field, "inputMode" | "lenientRomajiMatching"))
}

fn valid_profile_field(language: &str, group: &str, field: &str, value: &Value) -> bool {
    known_profile_field(language, group, field)
        && if field == "inputMode" {
            InputMode::deserialize(value).is_ok()
        } else {
            value.is_boolean()
        }
}

fn valid_shared(key: &str, value: &Value) -> bool {
    match key {
        "appearance" => matches!(value.as_str(), Some("system" | "light" | "dark")),
        "pace" => matches!(value.as_str(), Some("cpm" | "wpm")),
        "shortcuts" => value.as_object().is_some_and(|map| {
            let required = [
                "retrySentence",
                "speakSentence",
                "speakWord",
                "toggleTranslation",
                "skipWord",
            ];
            let mut seen = BTreeSet::new();
            map.len() == required.len()
                && required.iter().all(|action| {
                    map.get(*action)
                        .and_then(Value::as_str)
                        .is_some_and(|binding| {
                            backup::valid_shortcut(binding) && seen.insert(binding)
                        })
                })
        }),
        key => BOOLEAN_FIELDS.contains(&key) && value.is_boolean(),
    }
}

fn check_language(tracks: &[Track], language: &str) -> Result<()> {
    if !tracks.iter().any(|track| track.target == language) {
        return Err(Failure::invalid("unknown learning language"));
    }
    Ok(())
}

pub(crate) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS study_preferences (
        singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
        version INTEGER NOT NULL,
        value TEXT NOT NULL
    );",
    )
    .map_err(Failure::storage)
}

pub(crate) fn saved(db: &Connection) -> Result<Option<Saved>> {
    let row = db
        .query_row(
            "SELECT version, value FROM study_preferences WHERE singleton = 1",
            [],
            |row| Ok((row.get(0)?, row.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(Failure::storage)?;
    row.map(|(version, value)| {
        Ok(Saved {
            version,
            values: serde_json::from_str(&value).map_err(Failure::storage)?,
        })
    })
    .transpose()
}

impl Saved {
    pub(crate) fn values(&self) -> &Preferences {
        &self.values
    }

    fn view(self, language: String, tracks: &[Track]) -> View {
        let profile = self
            .values
            .language_profiles
            .get(&language)
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let effective_reference_languages = self
            .values
            .effective(&language, tracks)
            .into_iter()
            .map(str::to_owned)
            .collect();
        let inherits_reference_languages = self.values.custom_references(&language).is_none();
        let supported_controls = match language.as_str() {
            "ja" => &[
                "showFurigana",
                "showRomajiOnKana",
                "inputMode",
                "lenientRomajiMatching",
            ][..],
            tag => display_controls(tag),
        };
        View {
            saved: self,
            language,
            profile,
            effective_reference_languages,
            inherits_reference_languages,
            supported_controls,
        }
    }
}

fn store(db: &Connection, version: u64, values: Preferences) -> Result<Saved> {
    let value = serde_json::to_string(&values).map_err(Failure::storage)?;
    db.execute(
        "INSERT INTO study_preferences (singleton, version, value) VALUES (1, ?1, ?2)
        ON CONFLICT (singleton) DO UPDATE SET version = excluded.version, value = excluded.value",
        params![version, value],
    )
    .map_err(Failure::storage)?;
    Ok(Saved { version, values })
}

fn next_version(version: u64) -> Result<u64> {
    version
        .checked_add(1)
        .filter(|version| *version < (1_u64 << 53))
        .ok_or_else(|| Failure::storage("study preference version exhausted"))
}

pub(crate) fn restore(db: &Connection, study: &Value) -> Result<()> {
    let version = saved(db)?.map_or(0, |record| record.version);
    store(db, next_version(version)?, Preferences::from_legacy(study))?;
    Ok(())
}

impl Application {
    pub(crate) fn study_preferences(&self, request: Read) -> Result<View> {
        let tracks = self.pack.tracks();
        check_language(tracks, &request.language)?;
        let db = self.storage()?;
        let current = saved(&db)?.unwrap_or_else(|| Saved {
            version: 0,
            values: Preferences::default(),
        });
        Ok(current.view(request.language, tracks))
    }

    pub(crate) fn update_study_preferences(&self, request: Update) -> Result<Saved> {
        let mut db = self.storage()?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(Failure::storage)?;
        let mut prior = saved(&tx)?.unwrap_or_else(|| Saved {
            version: 0,
            values: Preferences::default(),
        });
        if prior.version != request.expected_version {
            return Err(Failure::new(
                "version_conflict",
                true,
                "study preferences changed",
            ));
        }
        prior
            .values
            .apply(self.pack.tracks(), &request.scope, request.changes)?;
        let updated = store(&tx, next_version(prior.version)?, prior.values)?;
        tx.commit().map_err(Failure::storage)?;
        Ok(updated)
    }

    pub(crate) fn migrate_study_preferences(&self, study: Value) -> Result<Saved> {
        if !study.is_object() {
            return Err(Failure::invalid("invalid legacy study preferences"));
        }
        let mut db = self.storage()?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(Failure::storage)?;
        let current = match saved(&tx)? {
            Some(current) => current,
            None => store(&tx, 1, Preferences::from_legacy(&study))?,
        };
        tx.commit().map_err(Failure::storage)?;
        Ok(current)
    }

    pub(crate) fn validate_saved_references(
        &self,
        db: &Connection,
        language: &str,
        references: &[String],
    ) -> Result<()> {
        if let Some(saved) = saved(db)? {
            let available = saved.values.effective(language, self.pack.tracks());
            if references
                .iter()
                .any(|reference| !available.contains(&reference.as_str()))
            {
                return Err(Failure::invalid(
                    "reference language is outside the saved study profile",
                ));
            }
        }
        Ok(())
    }
}
