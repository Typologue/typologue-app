use serde_json::{Map, Value, json};

use crate::{Failure, Result};

fn object(fields: &[(&str, Value)]) -> Value {
    let properties: Map<String, Value> =
        fields.iter().cloned().map(|(k, v)| (k.into(), v)).collect();
    json!({"type":"object", "properties":properties, "additionalProperties":false,
        "required": fields.iter().map(|(name,_)| name).collect::<Vec<_>>()})
}

fn array(items: Value) -> Value {
    json!({"type":"array","items":items})
}

pub(super) struct Task {
    pub schema: Value,
    pub instruction: &'static str,
    pub limit: u32,
}

pub(super) fn task(name: &str) -> Result<Task> {
    let string = || json!({"type":"string"});
    let nullable = || json!({"type":["string","null"]});
    let integer = || json!({"type":"integer"});
    let (schema, instruction, limit) = match name {
        "connection_probe" => (
            object(&[("ok", json!({"type":"boolean"}))]),
            "Return ok set to true.",
            32,
        ),
        "sentence_translation" => (
            object(&[("translation", string())]),
            "Translate the supplied sentence into the requested language. Preserve quantities, units, dates, and speakers.",
            256,
        ),
        "article_summary" => (
            object(&[
                ("summary", string()),
                ("citations", array(integer())),
                (
                    "translations",
                    array(object(&[("language", string()), ("text", string())])),
                ),
            ]),
            "Summarize the supplied passage in one sentence in its language. Cite supporting 1-based line numbers. Translate the summary into each requested reference language. Preserve speaker attribution, quantities and weekdays.",
            512,
        ),
        "contextual_analysis" => (
            object(&[
                (
                    "wordSelections",
                    array(object(&[
                        ("unitIndex", integer()),
                        ("entryId", string()),
                        ("note", string()),
                    ])),
                ),
                (
                    "grammarNotes",
                    array(object(&[
                        ("anchorStart", integer()),
                        ("anchorEnd", integer()),
                        ("constructionId", nullable()),
                        ("form", string()),
                        ("explanation", string()),
                    ])),
                ),
            ]),
            "Select at most one supplied entry per unit. Explain grammar using exact half-open unit spans and supplied construction IDs. Write notes in the requested language.",
            512,
        ),
        "segmentation_tokenization" => (
            object(&[(
                "sentences",
                array(object(&[
                    ("text", string()),
                    ("speaker", nullable()),
                    (
                        "units",
                        array(object(&[
                            ("text", string()),
                            ("reading", nullable()),
                            ("romaji", nullable()),
                            ("pronunciation", nullable()),
                        ])),
                    ),
                ])),
            )]),
            "Split the source into sentences and typing units. Copy the exact source text in order including punctuation. Supply appropriate readings and pronunciations.",
            2048,
        ),
        "word_spelling" => (
            object(&[
                ("reading", nullable()),
                ("romaji", nullable()),
                ("pronunciation", nullable()),
                ("keys", array(string())),
                ("gloss", nullable()),
            ]),
            "Give the reading, pronunciation and nonempty valid typing keys for the supplied word in its context. Use the reference language for its gloss.",
            256,
        ),
        _ => return Err(Failure::invalid("unknown structured output task")),
    };
    Ok(Task {
        schema,
        instruction,
        limit,
    })
}

// Gemini responseSchema uses its OpenAPI Schema representation.
pub(super) fn gemini(schema: &Value) -> Value {
    let nullable = schema["type"].is_array();
    let ty = if nullable {
        "string"
    } else {
        schema["type"].as_str().expect("schema type")
    };
    let mut result = json!({"type": ty.to_ascii_uppercase()});
    if nullable {
        result["nullable"] = true.into();
    }
    if let Some(properties) = schema["properties"].as_object() {
        result["properties"] = properties
            .iter()
            .map(|(k, v)| (k.clone(), gemini(v)))
            .collect::<Map<_, _>>()
            .into();
        result["required"] = schema["required"].clone();
    }
    if let Some(items) = schema.get("items") {
        result["items"] = gemini(items);
    }
    result
}

// Check the closed, required subset emitted above even when a gateway accepts
// a schema parameter but ignores it at generation time.
pub(super) fn accepts(schema: &Value, value: &Value) -> bool {
    match schema["type"].as_str() {
        Some("object") => value.as_object().is_some_and(|fields| {
            let properties = schema["properties"].as_object().expect("object schema");
            fields.len() == properties.len()
                && properties
                    .iter()
                    .all(|(key, s)| fields.get(key).is_some_and(|v| accepts(s, v)))
        }),
        Some("array") => value
            .as_array()
            .is_some_and(|items| items.iter().all(|v| accepts(&schema["items"], v))),
        Some("string") => value.is_string(),
        Some("integer") => value.is_i64() || value.is_u64(),
        Some("boolean") => value.is_boolean(),
        None => schema["type"].is_array() && (value.is_string() || value.is_null()),
        _ => false,
    }
}
