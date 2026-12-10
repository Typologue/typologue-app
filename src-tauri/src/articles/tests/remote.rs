use super::*;
use crate::remote_llm::wire::mock;

fn configure(app: &Application, endpoint: &str, task: &str) -> Value {
    invoke(
        app,
        "saveRemoteProviderProfile",
        json!({
            "profile":{"id":"gateway","name":"Local gateway","protocol":"openai_compatible",
                       "baseUrl":endpoint,"defaultModel":"reader","maxOutputTokens":4096},
            "apiKey":"mock-test-key"
        }),
    )
    .unwrap();
    let mut routes = invoke(app, "getTaskModelRoutes", json!({})).unwrap();
    routes["routes"][task] = json!({"kind":"remote","profileId":"gateway"});
    invoke(app, "saveTaskModelRoutes", routes).unwrap()
}

#[test]
fn remote_import_pins_exact_source_units_and_rejects_a_truncated_passage() {
    const WORD: &str = "\u{9152}\u{8535}";
    const KANA: &str = "\u{3055}\u{304b}\u{3050}\u{3089}";
    let source = format!("{WORD}\u{3002}");
    let expected = source.clone();
    let mut count = 0;
    let workspace = Workspace::create();
    let Some(app) = workspace.open() else {
        return;
    };
    let (url, server) = mock::serve(3, move |request| {
        count += 1;
        let payload: Value = serde_json::from_str(&request.body).unwrap();
        assert_eq!(
            payload["response_format"]["json_schema"]["name"],
            "segmentation_tokenization"
        );
        assert_eq!(payload["max_completion_tokens"], 2048);
        let input: Value =
            serde_json::from_str(payload["messages"][1]["content"].as_str().unwrap()).unwrap();
        assert_eq!(input, json!({"text":expected,"language":"ja"}));
        let token = |word: &str, reading: Option<&str>, romaji: Option<&str>| {
            json!({
                "text":word,"reading":reading,"romaji":romaji,"pronunciation":null
            })
        };
        let mut units = vec![token(WORD, Some(KANA), Some("sakagura"))];
        let text = if count == 1 {
            units.push(token("\u{3002}", None, None));
            &expected
        } else {
            WORD
        };
        (
            200,
            mock::openai(json!({"sentences":[{"text":text,"speaker":"Reader","units":units}]})),
        )
    });
    let mut config = configure(&app, &url, "segmentationTokenization");
    let import = |id| {
        invoke(
            &app,
            "importArticle",
            json!({
                "language":"ja", "requestId":id,"source":{"kind":"text","text":source}
            }),
        )
    };
    let result = import("segmented").unwrap();
    let saved = load(
        &app.storage().unwrap(),
        result["articleId"].as_str().unwrap(),
        Some(1),
    )
    .unwrap()
    .unwrap();
    assert_eq!(saved.input_profile, REMOTE_INPUT_PROFILE);
    saved.validate_transfer("segmented").unwrap();
    let sentence = &saved.lesson.sentences[0];
    assert_eq!(sentence.text, source);
    assert_eq!(sentence.speaker.as_deref(), Some("Reader"));
    assert_eq!(sentence.units[0].text, WORD);
    assert_eq!(sentence.units[0].keys, ["sakagura"]);
    assert_eq!(sentence.units[0].reading.as_deref(), Some(KANA));
    assert_eq!(import("segmented").unwrap(), result);
    let other = import("fallback").unwrap();
    let fallback = load(
        &app.storage().unwrap(),
        other["articleId"].as_str().unwrap(),
        Some(1),
    )
    .unwrap()
    .unwrap();
    let expected_profile = if app.pack.japanese_morphology().is_some() {
        IPADIC_INPUT_PROFILE
    } else {
        JAPANESE_INPUT_PROFILE
    };
    assert_eq!(fallback.input_profile, expected_profile);
    assert_eq!(fallback.lesson.sentences[0].speaker, None);
    assert_eq!(fallback.lesson.sentences[0].text, source);
    config["fallbackToLocal"] = false.into();
    invoke(&app, "saveTaskModelRoutes", config).unwrap();
    assert!(import("invalid-remote").is_err());
    server.join().unwrap();
}

#[test]
fn unfamiliar_spelling_reuses_the_configured_model_cache_and_falls_back_to_dictionary() {
    let workspace = Workspace::create();
    let Some(app) = workspace.open() else {
        return;
    };
    let (url, server) = mock::serve(3, |request| {
        let payload: Value = serde_json::from_str(&request.body).unwrap();
        assert_eq!(
            payload["response_format"]["json_schema"]["name"],
            "word_spelling"
        );
        assert_eq!(payload["max_completion_tokens"], 256);
        let input: Value =
            serde_json::from_str(payload["messages"][1]["content"].as_str().unwrap()).unwrap();
        assert_eq!(input["contextSentence"], "Here I am.");
        let keys = if payload["model"] == "reader" {
            json!([" AM "])
        } else {
            json!([" "])
        };
        (
            200,
            mock::openai(
                json!({"keys":keys,"reading":null,"romaji":null,"pronunciation":null,"gloss":"remote gloss"}),
            ),
        )
    });
    let mut config = configure(&app, &url, "wordSpelling");
    let resolve = || {
        invoke(
            &app,
            "resolveWordSpelling",
            json!({"language":"en","surface":"am",
        "contextSentence":"Here I am.","referenceLanguage":"zh"}),
        )
    };
    let first = resolve().unwrap();
    assert_eq!(first["source"], "remote");
    assert_eq!(first["keys"], json!(["am"]));
    assert_eq!(resolve().unwrap()["source"], "cache");
    config["routes"]["wordSpelling"]["model"] = "alternate".into();
    invoke(&app, "saveTaskModelRoutes", config.clone()).unwrap();
    let fallback = resolve().unwrap();
    assert_eq!(fallback["source"], "local");
    assert_eq!(fallback["keys"], json!(["am"]));
    assert!(fallback["gloss"].is_string());
    assert_ne!(fallback["gloss"], first["gloss"]);
    config["fallbackToLocal"] = false.into();
    invoke(&app, "saveTaskModelRoutes", config.clone()).unwrap();
    assert!(resolve().is_err());
    config["routes"]["wordSpelling"]["model"] = "reader".into();
    invoke(&app, "saveTaskModelRoutes", config).unwrap();
    assert_eq!(resolve().unwrap()["gloss"], first["gloss"]);
    server.join().unwrap();
}

#[test]
fn restore_during_a_provider_request_discards_spelling_and_import_results() {
    let workspace = Workspace::create();
    let Some(app) = workspace.open() else {
        return;
    };
    let Some(restoring_app) = workspace.open() else {
        return;
    };
    let restoring = std::sync::Arc::new(restoring_app);
    let backup = export_article_backup(&restoring);
    for (task, operation, input, output) in [
        (
            "wordSpelling",
            "resolveWordSpelling",
            json!({"language":"en","surface":"test"}),
            json!({"keys":["test"],"reading":null,"romaji":null,"pronunciation":null,"gloss":null}),
        ),
        (
            "segmentationTokenization",
            "importArticle",
            json!({"language":"en","requestId":"interrupted","source":{"kind":"text","text":"test"}}),
            json!({"sentences":[{"text":"test","speaker":null,"units":[
                {"text":"test","reading":null,"romaji":null,"pronunciation":null}]}]}),
        ),
    ] {
        let stage = stage_article_backup(&restoring, &backup).unwrap();
        let restoring = std::sync::Arc::clone(&restoring);
        let (url, server) = mock::serve(1, move |_| {
            invoke(&restoring, "restoreBackup", json!({"token":stage["token"]})).unwrap();
            (200, mock::openai(output.clone()))
        });
        configure(&app, &url, task);
        let error = invoke(&app, operation, input).unwrap_err();
        server.join().unwrap();
        assert_eq!(error.code, "revision_changed");
        let db = app.storage().unwrap();
        let rows: i64 = db
            .query_row(
                "SELECT (SELECT count(*) FROM word_spelling_cache)
                      + (SELECT count(*) FROM imported_articles)",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(rows, 0);
    }
}
