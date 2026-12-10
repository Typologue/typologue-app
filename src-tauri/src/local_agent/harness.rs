use std::{fs, path::Path};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::Url;

use crate::{Failure, Result};

const MAX_HARNESS_BYTES: u64 = 512 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HarnessBundle {
    pub schema_version: u32,
    #[serde(default)]
    pub model_profiles: Vec<ModelProfile>,
    #[serde(default)]
    pub wsd_cues: Vec<WsdCueRule>,
    #[serde(default)]
    pub fact_rules: FactRules,
    #[serde(default)]
    pub web_sources: Vec<WebDictSource>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ModelProfile {
    pub tier: String,
    pub chat_template: String,
    pub enable_wsd: bool,
    pub enable_translation_repair: bool,
    pub enable_web_agent: bool,
    pub max_context: u32,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WsdCueRule {
    pub id: String,
    pub language: String,
    #[serde(default)]
    pub construction_id: Option<String>,
    #[serde(default)]
    pub surface_contains: Option<String>,
    #[serde(default)]
    pub context_contains: Option<String>,
    #[serde(default)]
    pub preferred_entry: Option<String>,
    pub cue: String,
    #[serde(default)]
    pub web_query: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FactRules {
    #[serde(default)]
    pub entities: Vec<EntityRule>,
    #[serde(default)]
    pub numerals: Vec<NumeralRule>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EntityRule {
    pub source_language: String,
    pub target_language: String,
    pub source: String,
    pub accepted: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NumeralRule {
    pub language: String,
    pub source_token: String,
    pub canonical: String,
    pub accepted_en: Vec<String>,
    pub accepted_zh: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WebDictSource {
    pub id: String,
    pub label: String,
    pub license: String,
    pub languages: Vec<String>,
    pub parser: String,
    pub endpoint_prefix: String,
    #[serde(default)]
    pub query_param: Option<String>,
}

impl HarnessBundle {
    pub(crate) fn open(path: &Path, expected_bytes: u64, expected_sha256: &str) -> Result<Self> {
        if expected_bytes == 0 || expected_bytes > MAX_HARNESS_BYTES {
            return Err(Failure::pack("harness payload exceeds size limit"));
        }
        let raw = fs::read(path).map_err(Failure::pack)?;
        if raw.len() as u64 != expected_bytes {
            return Err(Failure::pack("harness payload byte length mismatch"));
        }
        let digest = format!("{:x}", Sha256::digest(&raw));
        if digest != expected_sha256 {
            return Err(Failure::pack("harness payload checksum mismatch"));
        }
        let bundle: Self = serde_json::from_slice(&raw).map_err(Failure::pack)?;
        bundle.validate()?;
        Ok(bundle)
    }

    pub(crate) fn validate(&self) -> Result<()> {
        if self.schema_version != 1 {
            return Err(Failure::pack("unsupported harness schema version"));
        }
        if self.web_sources.len() > 32 || self.wsd_cues.len() > 512 {
            return Err(Failure::pack("harness rule count exceeds limit"));
        }
        for source in &self.web_sources {
            if source.id.is_empty()
                || source.label.is_empty()
                || source.languages.is_empty()
                || !matches!(
                    source.parser.as_str(),
                    "jisho_api" | "free_dict_en" | "wiktionary_rest" | "tatoeba_api"
                )
            {
                return Err(Failure::pack("invalid harness web dictionary source"));
            }
            let url = Url::parse(&source.endpoint_prefix)
                .map_err(|_| Failure::pack("invalid harness web source URL"))?;
            if url.scheme() != "https" || url.host().is_none() || url.fragment().is_some() {
                return Err(Failure::pack(
                    "harness web dictionary source must use HTTPS",
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn matching_cue(
        &self,
        language: &str,
        sentence: &str,
        surface: &str,
        constructions: &[&str],
    ) -> Option<&WsdCueRule> {
        self.wsd_cues.iter().find(|rule| {
            rule.language == language
                && rule
                    .construction_id
                    .as_deref()
                    .is_none_or(|cid| constructions.contains(&cid))
                && rule
                    .surface_contains
                    .as_deref()
                    .is_none_or(|sub| surface.contains(sub))
                && rule
                    .context_contains
                    .as_deref()
                    .is_none_or(|ctx| sentence.contains(ctx))
        })
    }

    pub(crate) fn web_sources_for(&self, language: &str) -> Vec<&WebDictSource> {
        self.web_sources
            .iter()
            .filter(|src| src.languages.iter().any(|lang| lang == language))
            .collect()
    }

    pub(crate) fn builtin_default() -> Self {
        Self {
            schema_version: 1,
            model_profiles: vec![
                ModelProfile {
                    tier: "sub_1b".into(),
                    chat_template: "chatml".into(),
                    enable_wsd: false,
                    enable_translation_repair: true,
                    enable_web_agent: false,
                    max_context: 1024,
                },
                ModelProfile {
                    tier: "compact_2b".into(),
                    chat_template: "chatml".into(),
                    enable_wsd: true,
                    enable_translation_repair: true,
                    enable_web_agent: true,
                    max_context: 1536,
                },
                ModelProfile {
                    tier: "standard_4b".into(),
                    chat_template: "chatml".into(),
                    enable_wsd: true,
                    enable_translation_repair: true,
                    enable_web_agent: true,
                    max_context: 2048,
                },
            ],
            wsd_cues: vec![
                WsdCueRule {
                    id: "ja-benefactive-kureru".into(),
                    language: "ja".into(),
                    construction_id: Some(
                        "typologue-japanese-constructions:benefactive-te-kureru".into(),
                    ),
                    surface_contains: Some("\u{304f}\u{308c}".into()),
                    context_contains: None,
                    preferred_entry: Some("1269130:3".into()),
                    cue: "Auxiliary verb after te-form expressing a favor for the speaker".into(),
                    web_query: None,
                },
                WsdCueRule {
                    id: "ja-lock-door".into(),
                    language: "ja".into(),
                    construction_id: None,
                    surface_contains: Some("\u{304b}\u{3051}".into()),
                    context_contains: Some("\u{9375}\u{3092}".into()),
                    preferred_entry: Some("1207610:10".into()),
                    cue: "Idiom kagi o kakeru meaning to lock a door".into(),
                    web_query: Some("\u{9375}\u{3092}\u{304b}\u{3051}\u{308b}".into()),
                },
                WsdCueRule {
                    id: "ja-hangup-phone".into(),
                    language: "ja".into(),
                    construction_id: None,
                    surface_contains: Some("\u{5207}".into()),
                    context_contains: Some("\u{96fb}\u{8a71}\u{3092}".into()),
                    preferred_entry: Some("1384830:4".into()),
                    cue: "Idiom denwa o kiru meaning to hang up a phone call".into(),
                    web_query: Some("\u{96fb}\u{8a71}\u{3092}\u{5207}\u{308b}".into()),
                },
                WsdCueRule {
                    id: "ja-feign-innocence".into(),
                    language: "ja".into(),
                    construction_id: None,
                    surface_contains: Some("\u{304b}\u{3076}".into()),
                    context_contains: Some("\u{732b}\u{3092}".into()),
                    preferred_entry: None,
                    cue: "Idiom neko o kaburu meaning to feign innocence or friendliness".into(),
                    web_query: Some("\u{732b}\u{3092}\u{304b}\u{3076}\u{308b}".into()),
                },
                WsdCueRule {
                    id: "ko-desire-verb".into(),
                    language: "ko".into(),
                    construction_id: Some("typologue-korean-expressions:desire-go-sipda".into()),
                    surface_contains: None,
                    context_contains: None,
                    preferred_entry: None,
                    cue: "Verb stem before -go sipda desire construction, not a noun homograph"
                        .into(),
                    web_query: None,
                },
                WsdCueRule {
                    id: "ko-prohibition-verb".into(),
                    language: "ko".into(),
                    construction_id: Some(
                        "typologue-korean-expressions:prohibition-ji-malda".into(),
                    ),
                    surface_contains: None,
                    context_contains: None,
                    preferred_entry: None,
                    cue: "Verb stem in -ji malda prohibition construction, not a noun".into(),
                    web_query: None,
                },
                WsdCueRule {
                    id: "en-negated-verb".into(),
                    language: "en".into(),
                    construction_id: None,
                    surface_contains: None,
                    context_contains: Some("did not ".into()),
                    preferred_entry: None,
                    cue: "Main verb following did not negation".into(),
                    web_query: None,
                },
            ],
            fact_rules: FactRules {
                entities: vec![
                    EntityRule {
                        source_language: "ja".into(),
                        target_language: "en".into(),
                        source: "\u{7530}\u{4e2d}".into(),
                        accepted: vec!["tanaka".into()],
                    },
                    EntityRule {
                        source_language: "ja".into(),
                        target_language: "en".into(),
                        source: "\u{7f8e}\u{54b2}".into(),
                        accepted: vec!["misaki".into()],
                    },
                    EntityRule {
                        source_language: "ja".into(),
                        target_language: "en".into(),
                        source: "\u{30e6}\u{30ad}".into(),
                        accepted: vec!["yuki".into()],
                    },
                    EntityRule {
                        source_language: "ja".into(),
                        target_language: "en".into(),
                        source: "\u{30df}\u{30ca}".into(),
                        accepted: vec!["mina".into()],
                    },
                    EntityRule {
                        source_language: "ko".into(),
                        target_language: "en".into(),
                        source: "\u{bbfc}\u{c544}".into(),
                        accepted: vec!["mina".into(), "min-a".into()],
                    },
                    EntityRule {
                        source_language: "ko".into(),
                        target_language: "en".into(),
                        source: "\u{c9c0}\u{c218}".into(),
                        accepted: vec!["jisu".into(), "jisoo".into(), "ji-su".into()],
                    },
                    EntityRule {
                        source_language: "en".into(),
                        target_language: "zh-CN".into(),
                        source: "Mina".into(),
                        accepted: vec![
                            "\u{7c73}\u{5a1c}".into(),
                            "\u{7f8e}\u{5a1c}".into(),
                            "mina".into(),
                        ],
                    },
                    EntityRule {
                        source_language: "en".into(),
                        target_language: "zh-CN".into(),
                        source: "Priya".into(),
                        accepted: vec![
                            "\u{666e}\u{91cc}\u{4e9a}".into(),
                            "\u{666e}\u{91cc}\u{96c5}".into(),
                            "\u{666e}\u{91cc}\u{5a05}".into(),
                            "\u{666e}\u{4e3d}\u{4e9a}".into(),
                            "priya".into(),
                        ],
                    },
                ],
                numerals: vec![
                    NumeralRule {
                        language: "ja".into(),
                        source_token: "\u{4e09}\u{518a}".into(),
                        canonical: "3".into(),
                        accepted_en: vec!["3".into(), "three".into()],
                        accepted_zh: vec!["3".into(), "\u{4e09}".into()],
                    },
                    NumeralRule {
                        language: "ja".into(),
                        source_token: "\u{4e8c}\u{518a}".into(),
                        canonical: "2".into(),
                        accepted_en: vec!["2".into(), "two".into()],
                        accepted_zh: vec!["2".into(), "\u{4e24}".into(), "\u{4e8c}".into()],
                    },
                    NumeralRule {
                        language: "ko".into(),
                        source_token: "\u{c5f4}\u{c138}".into(),
                        canonical: "13".into(),
                        accepted_en: vec!["13".into(), "thirteen".into()],
                        accepted_zh: vec!["13".into(), "\u{5341}\u{4e09}".into()],
                    },
                    NumeralRule {
                        language: "ko".into(),
                        source_token: "\u{b450} \u{ad8c}".into(),
                        canonical: "2".into(),
                        accepted_en: vec!["2".into(), "two".into()],
                        accepted_zh: vec!["2".into(), "\u{4e24}".into(), "\u{4e8c}".into()],
                    },
                    NumeralRule {
                        language: "en".into(),
                        source_token: "thirteen".into(),
                        canonical: "13".into(),
                        accepted_en: vec!["13".into(), "thirteen".into()],
                        accepted_zh: vec!["13".into(), "\u{5341}\u{4e09}".into()],
                    },
                    NumeralRule {
                        language: "en".into(),
                        source_token: "two".into(),
                        canonical: "2".into(),
                        accepted_en: vec!["2".into(), "two".into()],
                        accepted_zh: vec!["2".into(), "\u{4e24}".into(), "\u{4e8c}".into()],
                    },
                ],
            },
            web_sources: vec![
                WebDictSource {
                    id: "jisho_api".into(),
                    label: "Jisho.org (JMdict / EDRDG)".into(),
                    license: "CC BY-SA 4.0 (JMdict / EDRDG)".into(),
                    languages: vec!["ja".into()],
                    parser: "jisho_api".into(),
                    endpoint_prefix: "https://jisho.org/api/v1/search/words".into(),
                    query_param: Some("keyword".into()),
                },
                WebDictSource {
                    id: "free_dict_en".into(),
                    label: "Free Dictionary API".into(),
                    license: "CC BY-SA 3.0 / 4.0".into(),
                    languages: vec!["en".into()],
                    parser: "free_dict_en".into(),
                    endpoint_prefix: "https://api.dictionaryapi.dev/api/v2/entries/en/".into(),
                    query_param: None,
                },
                WebDictSource {
                    id: "wiktionary_en_rest".into(),
                    label: "Wiktionary (EN)".into(),
                    license: "CC BY-SA 4.0".into(),
                    languages: vec!["ja".into(), "en".into(), "ko".into()],
                    parser: "wiktionary_rest".into(),
                    endpoint_prefix: "https://en.wiktionary.org/api/rest_v1/page/definition/"
                        .into(),
                    query_param: None,
                },
                WebDictSource {
                    id: "wiktionary_ja_rest".into(),
                    label: "Wiktionary (JA)".into(),
                    license: "CC BY-SA 4.0".into(),
                    languages: vec!["ja".into()],
                    parser: "wiktionary_rest".into(),
                    endpoint_prefix: "https://ja.wiktionary.org/api/rest_v1/page/definition/"
                        .into(),
                    query_param: None,
                },
                WebDictSource {
                    id: "wiktionary_ko_rest".into(),
                    label: "Wiktionary (KO)".into(),
                    license: "CC BY-SA 4.0".into(),
                    languages: vec!["ko".into()],
                    parser: "wiktionary_rest".into(),
                    endpoint_prefix: "https://ko.wiktionary.org/api/rest_v1/page/definition/"
                        .into(),
                    query_param: None,
                },
                WebDictSource {
                    id: "tatoeba_examples".into(),
                    label: "Tatoeba".into(),
                    license: "CC BY 2.0 FR".into(),
                    languages: vec!["ja".into(), "en".into(), "ko".into()],
                    parser: "tatoeba_api".into(),
                    endpoint_prefix: "https://tatoeba.org/en/api_v0/search".into(),
                    query_param: Some("query".into()),
                },
            ],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_file(name: &str) -> std::path::PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("typologue-harness-{name}-{stamp}.json"))
    }

    #[test]
    fn builtin_default_validates_and_matches_cues() {
        let bundle = HarnessBundle::builtin_default();
        bundle.validate().unwrap();
        assert_eq!(bundle.web_sources_for("ja").len(), 4);
        assert_eq!(bundle.web_sources_for("ko").len(), 3);
        let cue = bundle
            .matching_cue(
                "ja",
                "\u{30df}\u{30ca}\u{306f}\u{30c9}\u{30a2}\u{306b}\u{9375}\u{3092}\u{304b}\u{3051}\u{305f}\u{3002}",
                "\u{304b}\u{3051}",
                &[],
            )
            .unwrap();
        assert_eq!(cue.id, "ja-lock-door");
        assert_eq!(cue.preferred_entry.as_deref(), Some("1207610:10"));
    }

    #[test]
    fn open_verifies_sha256_and_rejects_non_https_sources() {
        let mut bundle = HarnessBundle::builtin_default();
        let bytes = serde_json::to_vec(&bundle).unwrap();
        let sha = format!("{:x}", Sha256::digest(&bytes));
        let path = temp_file("valid");
        fs::write(&path, &bytes).unwrap();
        let loaded = HarnessBundle::open(&path, bytes.len() as u64, &sha).unwrap();
        assert_eq!(loaded.web_sources.len(), bundle.web_sources.len());
        assert!(HarnessBundle::open(&path, bytes.len() as u64, "badsha").is_err());
        let _ = fs::remove_file(&path);

        bundle.web_sources[0].endpoint_prefix = "http://example.com/dict".into();
        let bad_bytes = serde_json::to_vec(&bundle).unwrap();
        let bad_sha = format!("{:x}", Sha256::digest(&bad_bytes));
        let bad_path = temp_file("bad-http");
        fs::write(&bad_path, &bad_bytes).unwrap();
        assert!(HarnessBundle::open(&bad_path, bad_bytes.len() as u64, &bad_sha).is_err());
        let _ = fs::remove_file(&bad_path);
    }
}
