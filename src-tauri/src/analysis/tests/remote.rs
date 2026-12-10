use super::*;
use crate::remote_llm::wire::mock;

struct Offline;

impl Platform for Offline {
    fn name(&self) -> &'static str {
        "offline-test"
    }
    fn native_speech_available(&self, language: &str) -> bool {
        language == "en"
    }
    fn synthesize_speech(&self, _: &str, text: &str) -> Result<Vec<u8>> {
        Ok(text.as_bytes().to_vec())
    }
    fn voice(&self, clip: Vec<u8>) -> Result<Vec<u8>> {
        Ok(clip)
    }
}

const SOURCE: &str = "On Monday the trail measured 3 miles.";
const TRANSLATED: &str =
    "\u{661f}\u{671f}\u{4e00}\u{5c0f}\u{8def}\u{957f}3\u{82f1}\u{91cc}\u{3002}";

fn install(app: &Application, url: &str) {
    invoke(
        app,
        "saveRemoteProviderProfile",
        json!({
            "profile": {"id":"fixture","name":"Fixture","protocol":"openai_compatible",
                "baseUrl":url,"defaultModel":"first"},
            "apiKey":"fixture-key"
        }),
    );
}

fn route(app: &Application, task: &str, model: &str, reasoning: &str, fallback: bool) {
    invoke(
        app,
        "saveTaskModelRoutes",
        json!({
            "fallbackToLocal": fallback,
            "routes": {(task): {"kind":"remote", "profileId":"fixture", "model":model, "reasoningControl":reasoning}}
        }),
    );
}

fn open(workspace: &Workspace, platform: Arc<dyn Platform>) -> Option<Application> {
    let pack = crate::optional_starter_pack()?;
    Some(Application::open_with_platform(&pack, &workspace.0, platform).unwrap())
}

fn import(app: &Application, language: &str, text: &str) -> Value {
    invoke(
        app,
        "importArticle",
        json!({"requestId":format!("routing-{language}"), "language":language,
        "source":{"kind":"text","text":text}}),
    )["selection"]
        .clone()
}

fn ready(app: &Application, get: impl Fn() -> Value) -> Value {
    for _ in 0..6 {
        let row = get();
        if row["state"] != "pending" {
            return row;
        }
        assert_eq!(
            invoke(app, "waitForAnalysis", row["cursor"].clone())["changed"],
            true
        );
    }
    panic!("analysis did not settle")
}

fn translate(app: &Application, selection: &Value) -> Value {
    ready(app, || {
        invoke(
            app,
            "sentenceTranslations",
            json!({
                "source": {"kind":"study","selection":selection},"reference":"zh-CN","indexes":[0]
            }),
        )[0]
        .clone()
    })
}

fn summary(app: &Application, selection: &Value) -> Value {
    ready(app, || {
        invoke(
            app,
            "overviewAnalysis",
            json!({
                "selection":selection,"references":["zh-CN"]
            }),
        )
    })
}

fn contextual(app: &Application, selection: &Value) -> Value {
    ready(app, || {
        invoke(
            app,
            "contextualSentenceCards",
            json!({
                "selection":selection,"reference":"zh-CN","schedule":true,"sentence":0
            }),
        )[0]
        .clone()
    })
}

#[test]
fn remote_outputs_follow_routes_without_local_models_and_survive_reopen() {
    let (url, server) = mock::serve(5, |request| {
        let body: Value = serde_json::from_str(&request.body).unwrap();
        let input: Value =
            serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap();
        let name = body["response_format"]["json_schema"]["name"]
            .as_str()
            .unwrap();
        let output = match name {
            "sentence_translation" => {
                assert_eq!(
                    input,
                    json!({"sourceLanguage":"en","targetLanguage":"zh-CN","sentence":SOURCE})
                );
                json!({"translation":TRANSLATED})
            }
            "article_summary" => {
                assert_eq!(input["lines"], json!([{"line":1,"text":SOURCE}]));
                assert_eq!(input["referenceLanguages"], json!(["zh-CN"]));
                json!({"summary":"The trail was 3 miles long on Monday.","citations":[1],
                    "translations":[{"language":"zh-CN","text":TRANSLATED}]})
            }
            "contextual_analysis" => {
                let candidates = input["candidates"].as_array().unwrap();
                let word = candidates.iter().find(|c| c["kind"] == "word").unwrap();
                let grammar = candidates.iter().find(|c| c["kind"] == "grammar").unwrap();
                json!({
                    "wordSelections":[{"unitIndex":word["unitIndex"], "entryId":word["entryId"], "note":"\u{5bb6}\u{732b}\u{3002}"}],
                    "grammarNotes":[{"anchorStart":grammar["anchorStart"], "anchorEnd":grammar["anchorEnd"],
                        "constructionId":grammar["constructionId"],"form":grammar["form"],
                        "explanation":"\u{8868}\u{793a}\u{5224}\u{65ad}\u{3002}"}]
                })
            }
            _ => panic!("unexpected task {name}"),
        };
        (200, mock::openai(output))
    });
    let workspace = Workspace::create();
    let Some(app) = open(&workspace, Arc::new(Offline)) else {
        return;
    };
    let article = import(&app, "en", SOURCE);
    let japanese = import(&app, "ja", "\u{732b}\u{3067}\u{3059}\u{3002}");
    install(&app, &url);
    for task in [
        "sentenceTranslation",
        "articleSummary",
        "contextualAnalysis",
    ] {
        route(&app, task, "first", "off", false);
    }
    let translation = translate(&app, &article);
    assert_eq!(translation["text"], TRANSLATED);
    assert_eq!(
        translation["provenance"],
        json!({"kind":"remoteModel","model":"first"})
    );
    let overview = summary(&app, &article);
    assert_eq!(overview["summary"]["evidence"], json!([0]));
    assert_eq!(overview["summary"]["translations"]["zh-CN"], TRANSLATED);
    let cards = contextual(&app, &japanese);
    assert_eq!(cards["state"], "ready");
    assert!(cards["grammar"][0]["explanation"].is_string());
    assert_eq!(
        cards["grammar"][0]["note"],
        "\u{8868}\u{793a}\u{5224}\u{65ad}\u{3002}"
    );
    assert!(
        cards["words"]
            .as_array()
            .unwrap()
            .iter()
            .any(|word| !word["selected"].is_null()
                && !word["senses"].as_array().unwrap().is_empty())
    );
    route(&app, "sentenceTranslation", "second", "off", false);
    assert_eq!(translate(&app, &article)["provenance"]["model"], "second");
    route(&app, "sentenceTranslation", "first", "low", false);
    assert_eq!(translate(&app, &article)["text"], TRANSLATED);
    server.join().unwrap();
    route(&app, "sentenceTranslation", "first", "off", false);
    app.shutdown().unwrap();
    let Some(reopened) = open(&workspace, Arc::new(Offline)) else {
        return;
    };
    assert_eq!(translate(&reopened, &article), translation);
    assert_eq!(summary(&reopened, &article), overview);
    assert_eq!(contextual(&reopened, &japanese), cards);
    reopened.shutdown().unwrap();
}

#[test]
fn rejects_changed_units_and_weekdays_and_keeps_local_fallback_out_of_remote_cache() {
    let mut calls = 0;
    let (url, server) = mock::serve(2, move |_| {
        calls += 1;
        let changed = if calls == 1 {
            TRANSLATED.replace("\u{82f1}\u{91cc}", "\u{516c}\u{91cc}")
        } else {
            TRANSLATED.replace("\u{4e00}", "\u{4e8c}")
        };
        (200, mock::openai(json!({"translation":changed})))
    });
    let (prompts, local) = channel();
    let (answers, responses) = channel();
    let workspace = Workspace::create();
    let Some(app) = open(
        &workspace,
        Arc::new(Provider {
            prompts,
            responses: Mutex::new(responses),
        }),
    ) else {
        return;
    };
    let article = import(&app, "en", SOURCE);
    install(&app, &url);
    route(&app, "sentenceTranslation", "bad-unit", "off", false);
    assert_eq!(translate(&app, &article)["state"], "failed");
    assert!(local.try_recv().is_err());
    route(&app, "sentenceTranslation", "bad-day", "off", true);
    answers
        .send(json!({"text":TRANSLATED}).to_string())
        .unwrap();
    let translation = translate(&app, &article);
    assert_eq!(translation["provenance"]["kind"], "localModel");
    assert_eq!(translation["text"], TRANSLATED);
    assert_eq!(overview_input(&local.try_recv().unwrap()), SOURCE);
    server.join().unwrap();
    assert_eq!(
        app.storage()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM article_analysis WHERE kind='sentence_translation'",
                [],
                |r| r.get::<_, u64>(0)
            )
            .unwrap(),
        1
    );
    for (id, enabled) in [("fixture", false), ("without-key", true)] {
        invoke(
            &app,
            "saveRemoteProviderProfile",
            json!({
                "profile":{"id":id,"name":id,"enabled":enabled,"protocol":"openai_compatible",
                           "baseUrl":url,"defaultModel":"first"}
            }),
        );
        invoke(
            &app,
            "saveTaskModelRoutes",
            json!({
                "fallbackToLocal":true,
                "routes":{"sentenceTranslation":{"kind":"remote","profileId":id}}
            }),
        );
        assert_eq!(translate(&app, &article), translation);
    }
    assert!(local.try_recv().is_err());
    app.shutdown().unwrap();
}

#[test]
fn rejects_unbacked_remote_summaries_and_contextual_selections() {
    let (url, server) = mock::serve(7, |request| {
        let body: Value = serde_json::from_str(&request.body).unwrap();
        let input: Value =
            serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap();
        let mode = body["model"].as_str().unwrap();
        let output = if mode.starts_with("summary-") {
            json!({"summary":if mode == "summary-unsupported-day" {"The trail was 3 miles long on Tuesday."}else{"The trail was 3 miles long on Monday."},
                "citations":if mode=="summary-citation"{vec![2]}else{vec![1]},
                "translations":[{"language":"zh-CN","text":if matches!(mode,"summary-day" | "summary-unsupported-day") {TRANSLATED.replace("\u{4e00}","\u{4e8c}")} else {TRANSLATED.replace('3',"4")}}]})
        } else {
            let candidates = input["candidates"].as_array().unwrap();
            let mut words = Vec::new();
            let mut grammar = Vec::new();
            if mode == "wrong-anchor" {
                let rule = candidates.iter().find(|c| c["kind"] == "grammar").unwrap();
                grammar.push(json!({"anchorStart":rule["anchorStart"],"anchorEnd":999,
                    "constructionId":rule["constructionId"],"form":rule["form"],"explanation":"\u{5224}\u{65ad}\u{3002}"}));
            } else {
                let word = candidates.iter().find(|c| c["kind"] == "word").unwrap();
                words.push(json!({"unitIndex":word["unitIndex"],"entryId":if mode == "wrong-entry" {json!("unknown")}else{word["entryId"].clone()},
                    "note":"\u{5bb6}\u{732b}\u{3002}"}));
                if mode == "duplicate" {
                    words.push(words[0].clone());
                }
            }
            json!({"wordSelections":words,"grammarNotes":grammar})
        };
        (200, mock::openai(output))
    });
    let workspace = Workspace::create();
    let Some(app) = open(&workspace, Arc::new(Offline)) else {
        return;
    };
    let article = import(&app, "en", SOURCE);
    let japanese = import(&app, "ja", "\u{732b}\u{3067}\u{3059}\u{3002}");
    install(&app, &url);
    for model in [
        "summary-citation",
        "summary-day",
        "summary-unsupported-day",
        "summary-number",
    ] {
        route(&app, "articleSummary", model, "off", false);
        assert_eq!(summary(&app, &article)["state"], "failed");
    }
    for model in ["wrong-entry", "duplicate", "wrong-anchor"] {
        route(&app, "contextualAnalysis", model, "off", false);
        let row = contextual(&app, &japanese);
        assert_eq!(row["state"], "failed");
        assert!(row["grammar"][0]["note"].is_null());
    }
    server.join().unwrap();
    app.shutdown().unwrap();
}

#[test]
fn offline_summary_and_contextual_routes_use_the_local_model_on_provider_failure() {
    let (url, server) = mock::serve(2, |_| (503, json!({})));
    let (prompts, local) = channel();
    let (answers, responses) = channel();
    let workspace = Workspace::create();
    let Some(app) = open(
        &workspace,
        Arc::new(Provider {
            prompts,
            responses: Mutex::new(responses),
        }),
    ) else {
        return;
    };
    let article = import(&app, "en", SOURCE);
    let japanese = import(&app, "ja", "\u{732b}\u{3067}\u{3059}\u{3002}");
    install(&app, &url);
    route(&app, "articleSummary", "offline", "off", true);
    route(&app, "contextualAnalysis", "offline", "off", true);
    answers
        .send(json!({"text":"On Monday the trail was 3 miles long.", "evidence":[1]}).to_string())
        .unwrap();
    answers
        .send(json!({"text":TRANSLATED}).to_string())
        .unwrap();
    assert_eq!(
        summary(&app, &article)["summary"]["translations"]["zh-CN"],
        TRANSLATED
    );
    answers.send(json!({"cards":[]}).to_string()).unwrap();
    let cards = |schedule| {
        invoke(
            &app,
            "contextualSentenceCards",
            json!({
                "selection":japanese,"reference":"zh-CN","schedule":schedule,"sentence":0
            }),
        )[0]
        .clone()
    };
    let pending = cards(true);
    invoke(&app, "waitForAnalysis", pending["cursor"].clone());
    assert_eq!(cards(false)["state"], "ready");
    assert_eq!(local.try_iter().count(), 3);
    server.join().unwrap();
    app.shutdown().unwrap();
}

#[test]
fn remote_summary_cleanup_preserves_the_pinned_speech_and_drops_reference_translations() {
    let (url, server) = mock::serve(1, |_| {
        (
            200,
            mock::openai(json!({
                "summary":"The trail was 3 miles long on Monday.", "citations":[1],
                "translations":[{"language":"zh-CN","text":TRANSLATED}]
            })),
        )
    });
    let workspace = Workspace::create();
    let Some(app) = open(&workspace, Arc::new(Offline)) else {
        return;
    };
    let article = import(&app, "en", SOURCE);
    install(&app, &url);
    route(&app, "articleSummary", "first", "off", false);
    let ready = summary(&app, &article);
    let address = json!({"selection":article,"part":"summary","summaryDigest":ready["summary"]["speechDigest"]});
    let speech = invoke(&app, "speakOverview", address.clone());
    server.join().unwrap();
    let cleanup = |tier: &str| {
        let estimate = invoke(
            &app,
            "estimateAnalysisCleanup",
            json!({"articleId":article["lessonId"],"tier":tier}),
        );
        let trimmed = invoke(
            &app,
            "trimArticleAnalysis",
            json!({"articleId":article["lessonId"],"tier":tier,
            "mutationId":format!("remote-cleanup-{tier}"),"expectedGeneration":estimate["generation"]}),
        );
        assert!(trimmed["bytes"].as_u64().unwrap() > 0);
    };
    cleanup("slim");
    let slim = summary(&app, &article);
    assert_eq!(slim["summary"]["text"], ready["summary"]["text"]);
    assert_eq!(slim["summary"]["evidence"], ready["summary"]["evidence"]);
    assert_eq!(slim["translationStates"]["zh-CN"], "unavailable");
    assert_eq!(slim["summary"]["translations"], json!({}));
    assert_eq!(invoke(&app, "speakOverview", address), speech);
    cleanup("clear");
    assert_eq!(summary(&app, &article)["state"], "unavailable");
    app.shutdown().unwrap();
}
