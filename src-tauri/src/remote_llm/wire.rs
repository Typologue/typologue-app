pub(crate) mod http;
#[cfg(all(
    feature = "desktop-shell",
    any(target_os = "ios", target_os = "android")
))]
mod mobile;
mod schema;

use std::{collections::BTreeSet, time::Instant};

use serde_json::{Value, json};
use url::Url;

use super::{Profile, connection, oauth, profile, validate_url};
use crate::{Application, Failure, Result};

fn endpoint(profile: &Profile, segments: &[&str]) -> Result<Url> {
    let mut url = validate_url(&profile.base_url)?;
    let mut path = url
        .path_segments_mut()
        .map_err(|_| Failure::invalid("invalid provider base URL"))?;
    path.pop_if_empty();
    for segment in segments {
        path.push(segment);
    }
    drop(path);
    Ok(url)
}

fn headers(profile: &Profile, secret: &str) -> Result<Vec<(&'static str, String)>> {
    if secret.is_empty() || secret.len() > 16384 || !secret.bytes().all(|b| matches!(b, 33..=126)) {
        return Err(Failure::missing("configure a valid provider credential"));
    }
    let header = match (profile.auth_mode.as_str(), profile.protocol.as_str()) {
        ("api_key", "anthropic") => ("x-api-key", secret.into()),
        ("api_key", "gemini") => ("x-goog-api-key", secret.into()),
        _ => ("Authorization", format!("Bearer {secret}")),
    };
    let mut headers = vec![header];
    if profile.protocol == "anthropic" {
        headers.push(("anthropic-version", "2023-06-01".into()));
    }
    Ok(headers)
}

fn structured_text(text: Option<&str>) -> Result<Value> {
    text.and_then(|s| serde_json::from_str(s).ok())
        .ok_or_else(|| Failure::inference("provider did not return structured JSON"))
}

fn anthropic_content(response: &Value) -> Result<impl Iterator<Item = &Value>> {
    let blocks = response["content"]
        .as_array()
        .ok_or_else(|| Failure::inference("missing provider output"))?;
    Ok(blocks
        .iter()
        .filter(|b| !matches!(b["type"].as_str(), Some("thinking" | "redacted_thinking"))))
}

fn structured_parts<'a>(parts: impl Iterator<Item = &'a Value>) -> Result<Value> {
    let mut text = String::new();
    for part in parts {
        text.push_str(
            part["text"]
                .as_str()
                .ok_or_else(|| Failure::inference("expected structured text output"))?,
        );
    }
    structured_text(Some(&text))
}

pub(super) fn generate(
    profile: &Profile,
    model: &str,
    reasoning: &str,
    secret: &str,
    name: &str,
    input: &Value,
) -> Result<Value> {
    if !profile.enabled {
        return Err(Failure::missing("provider profile is disabled"));
    }
    let task = schema::task(name)?;
    let limit = profile.max_output_tokens.min(task.limit);
    let tier = ["off", "minimal", "low", "medium", "high"]
        .iter()
        .position(|&s| s == reasoning)
        .ok_or_else(|| Failure::invalid("invalid reasoning control"))?;
    let headers = headers(profile, secret)?;
    let content = serde_json::to_string(input).map_err(Failure::invalid)?;
    let post = |url: &Url, body: &Value| {
        http::request(
            url,
            &headers,
            Some(("application/json", &body.to_string())),
            profile.timeout_ms,
        )
    };
    let value = match profile.protocol.as_str() {
        "openai_compatible" => {
            let url = endpoint(profile, &["chat", "completions"])?;
            let body = json!({
                "model": model,
                "messages": [
                    {"role": "system", "content": task.instruction},
                    {"role": "user", "content": content}
                ],
                "max_completion_tokens": limit,
                "reasoning_effort": if tier == 0 { "none" } else { reasoning },
                "response_format": {
                    "type": "json_schema",
                    "json_schema": {"name": name, "strict": true, "schema": task.schema}
                }
            });
            let response = post(&url, &body)?.success()?;
            structured_text(
                response
                    .pointer("/choices/0/message/content")
                    .and_then(Value::as_str),
            )?
        }
        "anthropic" => {
            let url = endpoint(profile, &["messages"])?;
            let budget = [0, 1024, 2048, 4096, 8192][tier];
            let thinking = if tier == 0 {
                json!({"type":"disabled"})
            } else {
                json!({"type":"enabled","budget_tokens":budget})
            };
            // Anthropic counts thinking against max_tokens and requires that
            // the combined budget exceed budget_tokens when thinking is on.
            let mut body = json!({
                "model": model,
                "system": task.instruction,
                "messages": [{"role": "user", "content": content}],
                "max_tokens": limit + budget,
                "thinking": thinking,
                "output_config": {"format": {"type": "json_schema", "schema": task.schema}}
            });
            let first = post(&url, &body)?;
            let message = first.body.to_string().to_ascii_lowercase();
            if matches!(first.status, 400 | 422)
                && (first.body.is_null()
                    || [
                        "output_config",
                        "output config",
                        "output format",
                        "json_schema",
                    ]
                    .iter()
                    .any(|field| message.contains(field)))
            {
                body.as_object_mut()
                    .expect("request")
                    .remove("output_config");
                body["tools"] = json!([{"name":name,"description":task.instruction,"input_schema":task.schema}]);
                body["tool_choice"] = json!({"type":"tool","name":name});
                let response = post(&url, &body)?.success()?;
                let mut blocks = anthropic_content(&response)?;
                let tool = blocks
                    .next()
                    .filter(|b| b["type"] == "tool_use" && b["name"] == name)
                    .ok_or_else(|| Failure::inference("provider did not call the required tool"))?;
                if blocks.next().is_some() {
                    return Err(Failure::inference("unexpected provider tool response"));
                }
                Ok(tool["input"].clone())
            } else {
                let response = first.success()?;
                structured_parts(anthropic_content(&response)?)
            }?
        }
        "gemini" => {
            let model = model.strip_prefix("models/").unwrap_or(model);
            let url = endpoint(profile, &["models", &format!("{model}:generateContent")])?;
            let thinking_budget = [0, 256, 1024, 4096, 8192][tier];
            let body = json!({
                "systemInstruction": {"parts": [{"text": task.instruction}]},
                "contents": [{"role": "user", "parts": [{"text": content}]}],
                "generationConfig": {
                    "responseMimeType": "application/json",
                    "responseSchema": schema::gemini(&task.schema),
                    "thinkingConfig": {"thinkingBudget": thinking_budget},
                    "maxOutputTokens": limit
                }
            });
            let response = post(&url, &body)?.success()?;
            let parts = response
                .pointer("/candidates/0/content/parts")
                .and_then(Value::as_array)
                .ok_or_else(|| Failure::inference("missing provider output"))?;
            structured_parts(parts.iter().filter(|part| part["thought"] != true))?
        }
        _ => return Err(Failure::invalid("unknown provider protocol")),
    };
    if !schema::accepts(&task.schema, &value) || (name == "connection_probe" && value["ok"] != true)
    {
        return Err(Failure::inference(
            "provider response failed structured output validation",
        ));
    }
    Ok(value)
}

pub(crate) fn probe(app: &Application, id: &str, model: Option<&str>) -> Result<Value> {
    let db = connection(app)?;
    let p = profile(&db, id)?;
    let model = model.unwrap_or(&p.default_model);
    if !super::profiles::valid_model(model) {
        return Err(Failure::invalid("invalid probe model"));
    }
    let started = Instant::now();
    let result = oauth::credential(&db, &p).and_then(|secret| {
        generate(
            &p,
            model,
            &p.reasoning_control,
            &secret,
            "connection_probe",
            &json!({}),
        )
    });
    let ok = result.is_ok();
    let mut reply = json!({"ok":ok, "latencyMs":started.elapsed().as_millis() as u64,
        "structuredOutputVerified":ok,"modelUsed":model});
    if let Err(err) = result {
        reply["error"] = err.detail.into();
    }
    Ok(reply)
}

pub(super) fn models(profile: &Profile, secret: &str) -> Result<Vec<String>> {
    let headers = headers(profile, secret)?;
    let base = endpoint(profile, &["models"])?;
    let mut url = base.clone();
    let mut result = BTreeSet::new();
    for _ in 0..32 {
        let body = http::request(&url, &headers, None, profile.timeout_ms)?.success()?;
        let gemini = profile.protocol == "gemini";
        let list = body[if gemini { "models" } else { "data" }]
            .as_array()
            .ok_or_else(|| Failure::inference("invalid provider model list"))?;
        for item in list {
            let id = item[if gemini { "name" } else { "id" }]
                .as_str()
                .ok_or_else(|| Failure::inference("invalid provider model ID"))?;
            let name = if gemini {
                id.strip_prefix("models/").unwrap_or(id)
            } else {
                id
            };
            if !super::profiles::valid_model(name) {
                return Err(Failure::inference("invalid provider model ID"));
            }
            result.insert(name.to_string());
        }
        let next = if gemini {
            body["nextPageToken"].as_str().map(|s| ("pageToken", s))
        } else if body["has_more"] == true {
            body["last_id"].as_str().map(|s| ("after_id", s))
        } else {
            None
        };
        let Some((key, value)) = next.filter(|(_, value)| !value.is_empty()) else {
            return Ok(result.into_iter().collect());
        };
        url = base.clone();
        url.query_pairs_mut().append_pair(key, value);
    }
    Err(Failure::inference(
        "provider model list exceeded the page limit",
    ))
}

pub(crate) fn fetch(app: &Application, id: &str) -> Result<Value> {
    let db = connection(app)?;
    let p = profile(&db, id)?;
    let secret = oauth::credential(&db, &p)?;
    Ok(json!({"models":models(&p,&secret)?}))
}

#[cfg(test)]
pub(crate) mod mock;
#[cfg(test)]
mod tests;
