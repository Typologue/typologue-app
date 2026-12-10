mod remote;

use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

use serde_json::{Value, json};

use super::*;
use crate::{Application, Request};

struct Workspace(PathBuf);

impl Workspace {
    fn create() -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let name = format!(
            "typologue-import-test-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(name);
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn open(&self) -> Option<Application> {
        let pack = crate::optional_starter_pack()?;
        Some(Application::open(&pack, &self.0).unwrap())
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn invoke(app: &Application, operation: &str, payload: Value) -> Result<Value> {
    let request: Request =
        serde_json::from_value(json!({"operation": operation, "payload": payload})).unwrap();
    app.dispatch(request)
}

fn export_article_backup(app: &Application) -> Value {
    invoke(
        app,
        "exportStudy",
        json!({"kind": "backup", "preferences": {"locale": "en", "study": {
            "target": "ja", "order": ["en"], "profiles": {}, "stats": true, "pace": "cpm",
            "kana": true, "romaji": true, "ipa": true, "summary": true, "hideSoftKeyboard": true,
            "shortcuts": {"retrySentence": "Tab", "speakSentence": "Alt+KeyS", "speakWord": "Alt+KeyW",
                "toggleTranslation": "Alt+KeyT", "skipWord": "Alt+KeyN"}
        }}}),
    )
    .unwrap()
}

fn stage_article_backup(app: &Application, backup: &Value) -> Result<Value> {
    invoke(
        app,
        "stageBackup",
        json!({"filename": backup["filename"], "base64": backup["base64"]}),
    )
}

#[test]
fn imported_loanword_morae_keep_the_pinned_plan_and_partial_checkpoint() {
    let workspace = Workspace::create();
    let Some(app) = workspace.open() else {
        return;
    };
    let source = "\u{30d1}\u{30fc}\u{30c6}\u{30a3}\u{30fc}\u{3002}";
    let import = |request_id| {
        invoke(
            &app,
            "importArticle",
            json!({
                "requestId": request_id, "language": "ja",
                "source": {"kind": "text", "text": source}
            }),
        )
        .unwrap()
    };
    let imported = import("loanword-tolerant");
    let selection = &imported["selection"];
    let saved = load(
        &app.storage().unwrap(),
        imported["articleId"].as_str().unwrap(),
        Some(1),
    )
    .unwrap()
    .unwrap();
    assert_eq!(saved.body, source);
    let expected_profile = if app.pack.japanese_morphology().is_some() {
        IPADIC_INPUT_PROFILE
    } else {
        JAPANESE_INPUT_PROFILE
    };
    assert_eq!(saved.input_profile, expected_profile);
    saved.validate_transfer("loanword-tolerant").unwrap();

    let opened = invoke(&app, "open", selection.clone()).unwrap();
    let line = &opened["lesson"]["sentences"][0];
    assert_eq!(line["text"], source);
    let ipadic = app.pack.japanese_morphology().is_some();
    if ipadic {
        assert_eq!(
            line["units"][0]["text"],
            "\u{30d1}\u{30fc}\u{30c6}\u{30a3}\u{30fc}"
        );
        let keys = line["units"][0]["keys"].as_array().unwrap();
        assert!(keys.iter().any(|k| k == "pa-ti-"));
        assert!(keys.iter().any(|k| k == "pa-thi-"));
    } else {
        assert_eq!(line["units"][2]["text"], "\u{30c6}\u{30a3}");
        assert_eq!(line["units"][2]["keys"], json!(["ti", "thi"]));
    }
    let strict = import("loanword-strict");
    let strict = invoke(
        &app,
        "beginPractice",
        json!({
            "selection": strict["selection"], "sessionId": "loanword-strict",
            "inputProfile": {"lenient": false}
        }),
    )
    .unwrap();
    if ipadic {
        assert_eq!(strict["inputKeys"][0][0], json!(["pa-ti-"]));
    } else {
        assert_eq!(strict["inputKeys"][0][2], json!(["ti"]));
    }

    let type_keys = |app: &Application, keys: &str, mut checkpoint: Value| {
        for key in keys.chars() {
            let result = invoke(
                app,
                "input",
                json!({"selection": selection, "sequence": checkpoint["sequence"], "key": key}),
            )
            .unwrap();
            assert_eq!(result["rejected"], false, "{key}: {result}");
            checkpoint = result["checkpoint"].clone();
        }
        checkpoint
    };
    let partial = type_keys(&app, "pa-th", opened["checkpoint"].clone());
    assert_eq!(partial["typed"], if ipadic { "pa-th" } else { "th" });
    drop(app);

    let Some(reopened) = workspace.open() else {
        return;
    };
    let same_run = invoke(&reopened, "open", selection.clone()).unwrap();
    assert_eq!(same_run["planId"], opened["planId"]);
    assert_eq!(same_run["lesson"], opened["lesson"]);
    assert_eq!(same_run["checkpoint"], partial);
    let completed = type_keys(&reopened, "i-", partial);
    assert_eq!(completed["complete"], true);
    assert_eq!(completed["errors"], 0);
}

#[test]
fn review_groups_unresolved_forms_and_keeps_their_pinned_occurrences() {
    let workspace = Workspace::create();
    let Some(app) = workspace.open() else {
        return;
    };
    let call = |operation, payload| invoke(&app, operation, payload).unwrap();
    let selection = call(
        "importArticle",
        json!({
            "requestId": "unresolved-review", "title": "Moby-Dick", "language": "en",
            "source": {"kind": "text", "text": "Call me Zorblax. Call me Zorblax."}
        }),
    )["selection"]
        .clone();
    let rows = call("reviewVocabulary", selection.clone());
    let words = rows.as_array().unwrap();
    let mut headwords: Vec<String> = words
        .iter()
        .map(|word| word["sense"]["headword"].as_str().unwrap().to_lowercase())
        .collect();
    headwords.dedup();
    assert_eq!(headwords, ["call", "me", "zorblax"]);
    let name = words.last().unwrap();
    assert_eq!(
        name["sense"],
        json!({
            "headword": "Zorblax", "reading": "", "gloss": "", "source": "", "entry": ""
        })
    );
    assert_eq!(name["occurrences"], json!([[0, 4], [1, 4]]));
    assert_eq!(name["unfamiliar"], false);
    let separate = call(
        "importArticle",
        json!({
            "requestId": "separate-word-observation", "language": "en",
            "source": {"kind": "text", "text": "I am Zorblax."}
        }),
    );
    let other_selection = separate["selection"].clone();
    let separate = call("reviewVocabulary", other_selection.clone());
    let separate = separate.as_array().unwrap();
    assert!(
        separate
            .iter()
            .any(|word| word["occurrences"] == json!([[0, 2]])
                && word["sense"]["source"] == "ecdict")
    );
    let same_form = separate
        .iter()
        .find(|word| word["sense"]["headword"] == "Zorblax")
        .unwrap();
    assert_ne!(same_form["id"], name["id"]);
    assert_eq!(
        call(
            "lookup",
            json!({"selection": selection, "sentence": 1, "unit": 4})
        ),
        json!([])
    );
    call(
        "setReviewUnfamiliar",
        json!({"selection": selection, "id": name["id"], "unfamiliar": true}),
    );

    let target =
        |sentence| json!({"kind": "word", "selection": selection, "sentence": sentence, "unit": 4});
    let elements = |scope, filters: Value| {
        let mut request = json!({"selection": selection, "kind": "word", "scope": scope});
        request
            .as_object_mut()
            .unwrap()
            .extend(filters.as_object().unwrap().clone());
        call("listArticleElements", request)["choices"]
            .as_array()
            .unwrap()
            .clone()
    };
    let current = elements("article", json!({}));
    let name_choice = current
        .iter()
        .find(|choice| choice["label"] == "Zorblax")
        .unwrap();
    assert!(name_choice["target"]["sense"].is_null());
    assert_eq!(name_choice["target"]["sentence"], 0);
    assert_eq!(name_choice["target"]["unit"], 4);
    assert!(
        !elements("article", json!({"wordGroup": "noun"}))
            .iter()
            .any(|choice| choice["label"] == "Zorblax")
    );
    assert!(elements("studied", json!({})).is_empty());
    for (selection, key) in [(&selection, "C"), (&other_selection, "I")] {
        assert_eq!(
            call(
                "input",
                json!({"selection": selection, "sequence": 0, "key": key})
            )["rejected"],
            false
        );
    }
    let studied = elements("studied", json!({"order": "form"}));
    let names: Vec<_> = studied
        .iter()
        .filter(|choice| choice["label"] == "Zorblax")
        .collect();
    assert_eq!(names.len(), 2);
    assert_eq!(names[0]["articleTitle"], "Moby-Dick");
    assert_eq!(names[0]["target"]["selection"], selection);
    assert_eq!(names[1]["target"]["selection"], other_selection);
    assert!(names.iter().all(|word| word["target"]["sense"].is_null()));
    assert!(
        !elements("studied", json!({"wordGroup": "noun"}))
            .iter()
            .any(|choice| choice["label"] == "Zorblax")
    );

    let item = call("getPersonalItem", target(0));
    assert_eq!(item["snapshot"]["label"], "Zorblax");
    assert!(item["snapshot"]["evidence"].is_null());
    assert_eq!(item["anchors"].as_array().unwrap().len(), 2);
    assert_eq!(call("getPersonalItem", target(1))["id"], item["id"]);
    assert_eq!(
        call("getPersonalItem", names[0]["target"].clone())["id"],
        item["id"]
    );
    assert_ne!(
        call("getPersonalItem", names[1]["target"].clone())["id"],
        item["id"]
    );
    let marked = call(
        "editPersonalItem",
        json!({
            "target": target(1), "action": "setFavorite", "favorite": true,
            "expectedVersion": item["version"], "mutationId": "unresolved-review-favorite"
        }),
    );
    call(
        "editPersonalItem",
        json!({
            "target": target(1), "action": "saveNote", "text": "Check the narrator's name.",
            "expectedVersion": marked["version"], "mutationId": "unresolved-review-note"
        }),
    );

    drop(app);
    let Some(reopened) = workspace.open() else {
        return;
    };
    let rows = invoke(&reopened, "reviewVocabulary", selection).unwrap();
    let reopened_name = rows.as_array().unwrap().last().unwrap();
    assert_eq!(reopened_name["id"], name["id"]);
    assert_eq!(reopened_name["unfamiliar"], true);
    let restored = invoke(
        &reopened,
        "getPersonalItem",
        json!({"kind": "saved", "id": item["id"]}),
    )
    .unwrap();
    assert_eq!(restored["favorite"], true);
    assert_eq!(restored["notes"][0]["text"], "Check the narrator's name.");
    assert_eq!(restored["anchors"].as_array().unwrap().len(), 2);
}

#[test]
fn discover_details_follow_current_source_and_use_the_same_estimate_as_daily_study() {
    let workspace = Workspace::create();
    let Some(app) = workspace.open() else {
        return;
    };
    let call = |operation, payload| invoke(&app, operation, payload).unwrap();
    let mut source = json!({"kind": "text", "text": "Call me Ishmael."});
    let article = call(
        "importArticle",
        json!({
            "requestId": "discover-create", "language": "en", "title": "Moby-Dick", "source": source,
        }),
    );
    source["text"] = json!(concat!(
        "Call me Ishmael. Some years ago ",
        "- never mind how long precisely - having little or no money in my purse, ",
        "and nothing particular to interest me on shore, ",
        "I thought I would sail about a little and see the watery part of the world.",
    ));
    let updated = call(
        "importArticle",
        json!({
            "requestId": "discover-edit", "language": "en", "title": "Moby-Dick", "source": source,
            "edit": {"articleId": article["articleId"], "expectedRevision": article["revision"]},
        }),
    );
    let before = call("listPracticeSessions", json!({}));
    let discoveries = call(
        "listDiscoverDetails",
        json!({"language": "en", "unit": "words"}),
    );
    let rows = discoveries.as_array().unwrap();
    let matching: Vec<_> = rows
        .iter()
        .filter(|row| row["articleId"] == article["articleId"])
        .collect();
    assert_eq!(matching.len(), 1);
    let row = matching[0];
    assert_eq!(row["kind"], "lesson");
    assert_eq!(row["revision"], updated["revision"]);
    let preview = call(
        "discoverPreview",
        json!({
            "articleId": updated["articleId"], "revision": updated["revision"],
            "kind": "lesson", "trackId": "en-zh-CN",
        }),
    );
    assert_eq!(row["characters"], preview["characters"]);
    assert_eq!(row["opening"], "Call me Ishmael.");
    assert_eq!(row["opening"], preview["opening"][0]);
    assert_eq!(
        row["estimate"],
        call(
            "estimateStudyTime",
            json!({
                "language": "en", "unit": "words", "quantity": preview["words"],
            })
        )
    );
    let japanese = call(
        "listDiscoverDetails",
        json!({"language": "ja", "unit": "characters"}),
    );
    assert!(
        japanese
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["kind"] == "work"
                && row["articleId"] == "miyazawa-the-cat-office"
                && row["characters"] == 6210)
    );
    assert_eq!(call("listPracticeSessions", json!({})), before);
}

#[test]
fn related_dictionary_words_share_source_identity_and_keep_exact_occurrences() {
    let workspace = Workspace::create();
    let Some(app) = workspace.open() else {
        return;
    };
    let call = |operation, payload| invoke(&app, operation, payload).unwrap();
    let portion = |start, end| {
        call(
            "beginWorkPortion",
            json!({
                "trackId": "ja-zh-CN", "workId": "miyazawa-the-cat-office", "revision": 1,
                "start": start, "end": end,
            }),
        )
    };
    let opening = portion(0, 2);
    let distance = portion(36, 37);
    let word = "\u{3042}\u{305d}\u{3053}";
    let sense = json!({"source": "tomoshi", "entry": "1000320:1"});
    let target = json!({"kind": "dictionary", "trackId": "ja-zh-CN", "sense": sense, "surface": word, "origin": opening});
    let catalog = call("getPersonalItem", target.clone());
    assert_eq!(catalog["snapshot"]["label"], word);
    assert_eq!(catalog["anchors"], json!([]));
    assert_eq!(catalog["snapshot"]["referenceLanguage"], "zh-CN");
    assert_eq!(catalog["snapshot"]["keys"][0], "asoko");
    assert_eq!(catalog["lexicalSeed"]["sense"], sense);
    let favorite = call(
        "editPersonalItem",
        json!({
            "target": target, "mutationId": "unattested-word", "expectedVersion": 0,
            "action": "setFavorite", "favorite": true,
        }),
    );
    assert_eq!(favorite["itemId"], catalog["id"]);
    let saved = json!({"kind": "saved", "id": favorite["itemId"]});
    let saved_catalog = call("getPersonalItem", saved.clone());
    assert_eq!(saved_catalog["anchors"], json!([]));
    assert_eq!(saved_catalog["lexicalSeed"]["sense"], sense);
    assert_eq!(
        call("listPersonalOccurrences", json!({"target": saved}))["items"],
        json!([])
    );
    let mut mismatched = target.clone();
    mismatched["surface"] = json!("\u{3053}\u{3053}");
    assert_eq!(
        invoke(&app, "getPersonalItem", mismatched)
            .unwrap_err()
            .code,
        "resource_unavailable"
    );

    let checkpoint = call("open", distance.clone());
    let key = checkpoint["lesson"]["sentences"][0]["units"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|unit| unit["keys"][0].as_str())
        .unwrap()
        .chars()
        .next()
        .unwrap();
    let input = call(
        "input",
        json!({"selection": distance, "sequence": 0, "key": key.to_string()}),
    );
    assert_eq!(input["rejected"], false);
    let occurrences = call("listPersonalOccurrences", json!({"target": target}));
    let saved_occurrences = call("listPersonalOccurrences", json!({"target": saved}));
    for field in ["items", "next", "coverage", "omittedSources", "reset"] {
        assert_eq!(saved_occurrences[field], occurrences[field]);
    }
    let actual = &occurrences["items"][0];
    assert_eq!(actual["target"]["selection"], distance);
    assert_eq!(actual["target"]["sense"], sense);
    let observed = call("getPersonalItem", actual["target"].clone());
    assert_eq!(
        observed["wordOccurrence"]["anchorId"],
        actual["anchor"]["id"]
    );
    assert_eq!(observed["wordOccurrence"]["form"], word);
    assert_eq!(
        observed["wordOccurrence"]["typingHint"]["keys"],
        json!(["asoko"])
    );
    assert_eq!(observed["wordOccurrence"]["planId"], checkpoint["planId"]);
    let mut anchored_target = target.clone();
    anchored_target["origin"] = distance;
    let anchored = call("getPersonalItem", anchored_target.clone());
    assert_eq!(anchored["id"], observed["id"]);
    assert_eq!(anchored["id"], catalog["id"]);
    assert_eq!(anchored["anchors"][0]["id"], actual["anchor"]["id"]);
    let source = call(
        "getPersonalSource",
        json!({"target": anchored_target, "anchorId": actual["anchor"]["id"]}),
    );
    assert_eq!(
        source["excerpt"],
        checkpoint["lesson"]["sentences"][0]["text"]
    );
    call(
        "editPersonalItem",
        json!({
            "target": anchored_target, "mutationId": "anchored-related-word", "expectedVersion": favorite["version"],
            "action": "saveNote", "anchorId": actual["anchor"]["id"], "text": "Review this use in context.",
        }),
    );
    assert_eq!(
        call("getPersonalItem", actual["target"].clone())["favorite"],
        true
    );
    let refreshed = call("getPersonalItem", saved);
    assert_eq!(refreshed["anchors"][0]["id"], actual["anchor"]["id"]);
    assert_eq!(refreshed["notes"][0]["anchorId"], actual["anchor"]["id"]);
    assert_eq!(
        call("open", anchored_target["origin"].clone())["checkpoint"],
        input["checkpoint"]
    );
}

#[test]
fn discover_previews_keep_exact_revisions_and_bound_original_text() {
    let workspace = Workspace::create();
    let Some(app) = workspace.open() else {
        return;
    };
    let preview = |kind: &str, track: &str, id: &str, revision: u32| {
        invoke(
            &app,
            "discoverPreview",
            json!({"kind": kind, "trackId": track, "articleId": id, "revision": revision}),
        )
    };
    let cat = "\u{543e}\u{8f29}\u{306f}\u{732b}\u{3067}\u{3042}\u{308b}\u{3002}";
    let name = "\u{540d}\u{524d}\u{306f}\u{307e}\u{3060}\u{7121}\u{3044}\u{3002}";
    let lesson = preview("lesson", "ja-en", "soseki-cat-opening", 1).unwrap();
    assert_eq!(lesson["opening"], json!([cat, name]));
    assert_eq!(lesson["sentenceCount"], 2);
    assert_eq!(lesson["characters"], 16);
    assert_eq!(lesson["words"], 8);
    let editorial = app
        .pack
        .lessons()
        .iter()
        .find(|lesson| lesson.id == "soseki-cat-opening")
        .unwrap();
    assert_eq!(lesson["summary"], json!(editorial.summary));

    let work = preview("work", "ja-en", "soseki-i-am-a-cat", 1).unwrap();
    assert_eq!(work["opening"], lesson["opening"]);
    assert_eq!(work["sentenceCount"], 9106);
    assert!(work["characters"].as_u64().unwrap() > 100_000);
    assert!(work["words"].as_u64().unwrap() > 100_000);
    assert!(work.get("summary").is_none());
    assert_eq!(
        preview("work", "ja-en", "soseki-i-am-a-cat", 99)
            .unwrap_err()
            .code,
        "revision_changed"
    );
    assert!(preview("lesson", "ja-en", "soseki-i-am-a-cat", 1).is_err());
    assert!(preview("work", "ja-en", "soseki-cat-opening", 1).is_err());
    assert!(preview("lesson", "en-zh-CN", "soseki-cat-opening", 1).is_err());

    for (request_id, text, expected_opening) in [
        (
            "discover-preview-local",
            "First sentence. Second sentence. Third sentence.".to_owned(),
            json!(["First sentence.", "Second sentence."]),
        ),
        (
            "discover-preview-oversized",
            format!("{}continues. Another sentence.", "Word ".repeat(210)),
            json!([]),
        ),
    ] {
        let saved = invoke(
            &app,
            "importArticle",
            json!({
                "requestId": request_id, "language": "en",
                "source": {"kind": "text", "text": text}
            }),
        )
        .unwrap();
        let id = saved["selection"]["lessonId"].as_str().unwrap();
        let revision = saved["selection"]["revision"].as_u64().unwrap() as u32;
        let before = app.storage().unwrap().total_changes();
        let lesson = preview("lesson", "en-zh-CN", id, revision).unwrap();
        let work = preview("work", "en-zh-CN", id, revision).unwrap();
        assert_eq!(app.storage().unwrap().total_changes(), before);
        assert_eq!(lesson, work);
        assert_eq!(lesson["opening"], expected_opening);
        assert!(lesson.get("summary").is_none());
        if !expected_opening.as_array().unwrap().is_empty() {
            assert_eq!(lesson["sentenceCount"], 3);
            assert_eq!(lesson["characters"], 43);
            assert_eq!(lesson["words"], 6);
        }
        assert!(preview("work", "ja-en", id, revision).is_err());
        assert!(preview("lesson", "en-zh-CN", id, revision + 1).is_err());
    }
}

#[test]
#[ignore = "requires a compiled revision-6 KRDict pack in TYPOLOGUE_KRDICT_TEST_PACK"]
fn krdict_resolves_offline_glosses_and_keeps_inflections_on_the_source_sense() {
    let workspace = Workspace::create();
    let pack = std::env::var_os("TYPOLOGUE_KRDICT_TEST_PACK").expect("set the compiled pack path");
    let app = Application::open(Path::new(&pack), &workspace.0).unwrap();
    let library = invoke(&app, "library", Value::Null).unwrap();
    let source = &library["sources"]["krdict"];
    assert_eq!(source["license"], "CC-BY-SA-2.0-KR");
    assert!(source["name"].as_str().unwrap().contains("2026-11-19"));
    let article = invoke(&app, "importArticle", json!({
        "requestId": "krdict-lookup", "language": "ko",
        "source": {"kind": "text", "text": "\u{ac00}\u{bc29}. \u{ac11}\u{b2c8}\u{b2e4}. \u{ac00}\u{b2e4}."}
    })).unwrap();
    let mut selection = article["selection"].clone();
    let mut stable_review_id = None;

    for (track, gloss) in [
        ("ko-en", "bag"),
        ("ko-zh-CN", "\u{5305}"),
        ("ko-ja", "\u{304b}\u{3070}\u{3093}"),
    ] {
        selection["trackId"] = json!(track);
        let bag = invoke(
            &app,
            "lookup",
            json!({"selection": selection, "sentence": 0, "unit": 0}),
        )
        .unwrap();
        let bag = bag
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["source"] == "krdict" && row["entry"] == "18259:1")
            .unwrap();
        assert!(bag["gloss"].as_str().unwrap().starts_with(gloss));
        assert_eq!(bag["classifications"]["edition"], "KRDict 2026-11-19");
        assert_eq!(bag["classifications"]["tags"][0]["value"], "noun");

        let alias = invoke(
            &app,
            "lookup",
            json!({"selection": selection, "sentence": 1, "unit": 0}),
        )
        .unwrap();
        let alias = alias
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["source"] == "krdict" && row["entry"] == "27500:1")
            .unwrap();
        assert_eq!(alias["headword"], "\u{ac00}\u{b2e4}");
        assert_eq!(alias["reading"], "\u{ac10}\u{b2c8}\u{b2e4}");

        let reviewed = invoke(&app, "reviewVocabulary", selection.clone()).unwrap();
        let verb = reviewed
            .as_array()
            .unwrap()
            .iter()
            .find(|word| word["sense"]["source"] == "krdict" && word["sense"]["entry"] == "27500:1")
            .unwrap();
        assert_eq!(verb["occurrences"], json!([[1, 0], [2, 0]]));
        assert_eq!(
            &verb["id"],
            stable_review_id.get_or_insert_with(|| verb["id"].clone())
        );
    }
}

#[test]
fn reviewed_grammar_catalog_keeps_korean_matches_in_the_pinned_scope() {
    let workspace = Workspace::create();
    let Some(app) = workspace.open() else {
        return;
    };
    // Original Typologue fixtures cover both spellings of the endings and lexical lookalikes.
    let text = "\u{d559}\u{c0dd}\u{c785}\u{b2c8}\u{b2e4}. \u{cc45}\u{c744} \u{c77d}\u{c2b5}\u{b2c8}\u{b2e4}. \u{ac11}\u{b2c8}\u{ae4c}? \u{c77d}\u{c2b5}\u{b2c8}\u{ae4c}? \u{cc45}\u{c744} \u{c8fc}\u{c138}\u{c694}. \u{bc14}\u{b2e4}\u{c785}\u{b2c8}\u{b2e4}\u{b9cc}, \u{ac11}\u{b2c8}\u{b2e4}. \u{bc14}\u{b2e4}\u{b2c8}\u{ae4c}. \u{bc14}\u{b2c8}\u{b2e4}.";
    let saved = invoke(
        &app,
        "importArticle",
        json!({
            "requestId": "grammar-ko", "language": "ko",
            "source": {"kind": "text", "text": text}
        }),
    )
    .unwrap();
    let mut selection = saved["selection"].clone();
    selection["trackId"] = json!("ko-ja");
    let opened = invoke(&app, "open", selection.clone()).unwrap();
    let lines = opened["lesson"]["sentences"].as_array().unwrap();
    let expect: &[&[&str]] = &[
        &["ko.formal-declarative", "ko.formal-copula"],
        &["ko.formal-declarative"],
        &["ko.formal-question"],
        &["ko.formal-question"],
        &["ko.polite-give"],
        &["ko.formal-declarative"],
        &[],
        &[],
    ];
    assert_eq!(lines.len(), expect.len());
    for (line, expected) in lines.iter().zip(expect) {
        let grammar = line["grammar"].as_array().unwrap();
        assert_eq!(grammar.len(), expected.len(), "{}", line["text"]);
        for (point, entry) in grammar.iter().zip(*expected) {
            assert_eq!(
                point["constructionId"],
                format!("typologue-grammar:{entry}")
            );
            assert_eq!(point["source"], "@typologue-grammar");
            assert_eq!(
                point["evidence"],
                json!({
                    "catalogId": "typologue-grammar", "revision": 1, "entryId": entry
                })
            );
            assert!(!point["explanation"]["ja"].as_str().unwrap().is_empty());
            let start = point["anchor"][0].as_u64().unwrap() as usize;
            let end = point["anchor"][1].as_u64().unwrap() as usize;
            assert_eq!(end, start + 1);
            let token = line["units"][start]["text"].as_str().unwrap();
            assert!(
                token
                    .chars()
                    .all(|character| ('\u{ac00}'..='\u{d7a3}').contains(&character))
            );
        }
    }
    let library = invoke(&app, "library", Value::Null).unwrap();
    assert_eq!(
        library["sources"]["@typologue-grammar"]["name"],
        "Typologue Grammar Catalog, edition 1"
    );

    let article_id = &saved["articleId"];
    let preview = invoke(
        &app,
        "workPreview",
        json!({
            "trackId": "ko-ja", "workId": article_id, "revision": 1, "start": 1, "end": 2
        }),
    )
    .unwrap();
    assert!(
        preview["sentences"]
            .as_array()
            .unwrap()
            .iter()
            .all(|line| line.get("grammar").is_none())
    );
    let portion = invoke(
        &app,
        "beginWorkPortion",
        json!({
            "trackId": "ko-ja", "workId": article_id, "revision": 1, "start": 1, "end": 2
        }),
    )
    .unwrap();
    let limited = invoke(&app, "open", portion.clone()).unwrap();
    assert_eq!(limited["lesson"]["sentences"], json!([lines[1]]));

    let whole_item = invoke(
        &app,
        "getPersonalItem",
        json!({
            "kind": "grammar", "selection": selection, "sentence": 0, "point": 0
        }),
    )
    .unwrap();
    let portion_item = invoke(
        &app,
        "getPersonalItem",
        json!({
            "kind": "grammar", "selection": portion, "sentence": 0, "point": 0
        }),
    )
    .unwrap();
    assert_eq!(whole_item["id"], portion_item["id"]);
    assert_eq!(whole_item["anchors"].as_array().unwrap().len(), 3);
    assert_eq!(portion_item["anchors"].as_array().unwrap().len(), 1);
    assert_eq!(
        whole_item["snapshot"]["evidence"]["name"],
        "Typologue Grammar Catalog, edition 1"
    );
    let choices = invoke(
        &app,
        "listArticleElements",
        json!({
            "selection": selection, "kind": "grammar"
        }),
    )
    .unwrap();
    assert_eq!(choices["choices"].as_array().unwrap().len(), 4);

    let canonical = invoke(&app, "loadArticle", json!({"articleId": article_id})).unwrap();
    assert_eq!(canonical["body"], text);
    assert!(
        canonical["lesson"]["sentences"]
            .as_array()
            .unwrap()
            .iter()
            .all(|line| line["grammar"] == json!([]))
    );
    drop(app);
    let Some(reopened_app) = workspace.open() else {
        return;
    };
    let reopened = invoke(&reopened_app, "open", selection).unwrap();
    assert_eq!(
        reopened["lesson"]["sentences"],
        opened["lesson"]["sentences"]
    );
}

#[test]
fn reviewed_grammar_catalog_uses_japanese_units_and_preserves_editorial_cards() {
    let workspace = Workspace::create();
    let Some(app) = workspace.open() else {
        return;
    };
    let short = invoke(
        &app,
        "open",
        json!({
            "trackId": "ja-en", "lessonId": "soseki-cat-opening", "revision": 1
        }),
    )
    .unwrap();
    let first = short["lesson"]["sentences"][0]["grammar"]
        .as_array()
        .unwrap();
    for form in ["\u{306f}", "\u{3067}\u{3042}\u{308b}"] {
        let points: Vec<_> = first.iter().filter(|point| point["form"] == form).collect();
        assert_eq!(points.len(), 1);
        assert_eq!(points[0]["source"], "irodori");
        assert!(points[0].get("constructionId").is_none());
    }

    let portion = invoke(
        &app,
        "beginWorkPortion",
        json!({
            "trackId": "ja-en", "workId": "soseki-i-am-a-cat", "revision": 1, "start": 0, "end": 1
        }),
    )
    .unwrap();
    let lesson = invoke(&app, "open", portion).unwrap();
    let first = &lesson["lesson"]["sentences"][0];
    assert_eq!(
        first["grammar"][0]["constructionId"],
        "typologue-grammar:ja.topic-wa"
    );
    assert_eq!(first["grammar"][0]["anchor"], json!([1, 2]));
    assert_eq!(
        first["grammar"][1]["constructionId"],
        "typologue-grammar:ja.copula-de-aru"
    );
    assert_eq!(first["grammar"][1]["anchor"], json!([3, 5]));

    // Original Typologue fixtures, including an unverified topic particle and non-final polite form.
    let saved = invoke(&app, "importArticle", json!({
        "requestId": "grammar-ja", "language": "ja",
        "source": {"kind": "text", "text": "\u{732b}\u{3067}\u{3042}\u{308b}\u{3002}\u{732b}\u{3067}\u{3059}\u{3002}\u{8a71}\u{3057}\u{307e}\u{3059}\u{3002}\u{540d}\u{524d}\u{306f}\u{307e}\u{3060}\u{306a}\u{3044}\u{3002}\u{732b}\u{3067}\u{3059}\u{304b}\u{3089}\u{306d}\u{3002}"}
    })).unwrap();
    let opened = invoke(&app, "open", saved["selection"].clone()).unwrap();
    let ids: Vec<_> = opened["lesson"]["sentences"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| {
            line["grammar"]
                .as_array()
                .unwrap()
                .iter()
                .map(|card| card["evidence"]["entryId"].as_str().unwrap())
                .collect::<Vec<_>>()
        })
        .collect();
    let topic = if app.pack.japanese_morphology().is_some() {
        vec!["ja.topic-wa"]
    } else {
        vec![]
    };
    assert_eq!(
        ids,
        [
            vec!["ja.copula-de-aru"],
            vec!["ja.polite-desu"],
            vec!["ja.polite-masu"],
            topic,
            vec![]
        ]
    );
}

#[test]
fn pasted_text_and_partial_typing_survive_restart() {
    let workspace = Workspace::create();
    let Some(app) = workspace.open() else {
        return;
    };
    let request = json!({
        "requestId": "paste-001", "language": "en", "title": " VOA ",
        "source": {"kind": "text", "text": "\u{feff}I am Pete. Nice to meet you.\r\n\r\nCafe\u{301}."}
    });
    let imported = invoke(&app, "importArticle", request.clone()).unwrap();
    let selected = imported["selection"].clone();
    let article_id = imported["articleId"].clone();
    assert_eq!(selected["lessonId"], article_id);
    let loaded = invoke(&app, "loadArticle", json!({"articleId": article_id})).unwrap();
    assert_eq!(loaded["body"], "I am Pete. Nice to meet you.\n\nCaf\u{e9}.");
    assert_eq!(loaded["lesson"]["title"], "VOA");
    assert_eq!(loaded["origin"]["kind"], "text");
    assert_eq!(
        loaded["blocks"][0]["sentenceSpans"],
        json!([[0, 10], [11, 28]])
    );
    assert_eq!(loaded["lesson"]["sentences"].as_array().unwrap().len(), 3);

    for (sequence, key) in ["I", " ", "a"].into_iter().enumerate() {
        let result = invoke(
            &app,
            "input",
            json!({"selection": selected, "sequence": sequence, "key": key}),
        )
        .unwrap();
        assert_eq!(result["rejected"], false);
    }
    drop(app);

    let Some(app) = workspace.open() else {
        return;
    };
    assert_eq!(
        invoke(&app, "importArticle", request.clone()).unwrap(),
        imported
    );
    let opened = invoke(&app, "open", selected).unwrap();
    assert_eq!(opened["checkpoint"]["typed"], "a");
    assert_eq!(opened["checkpoint"]["accepted"], 3);
    let library = invoke(&app, "library", Value::Null).unwrap();
    let imports: Vec<_> = library["lessons"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["source"] == "local-text")
        .collect();
    assert_eq!(imports.len(), 1);
    assert_eq!(imports[0]["checkpoint"], opened["checkpoint"]);
    let mut conflict = request;
    conflict["title"] = "Different".into();
    assert_eq!(
        invoke(&app, "importArticle", conflict).unwrap_err().code,
        "invalid_request"
    );
    assert_eq!(
        invoke(
            &app,
            "loadArticle",
            json!({"articleId": article_id, "revision": 99})
        )
        .unwrap_err()
        .code,
        "revision_changed"
    );
}

#[test]
fn markdown_uses_utf8_spans_and_local_japanese_readings() {
    let workspace = Workspace::create();
    let Some(app) = workspace.open() else {
        return;
    };
    let raw = concat!(
        "# \u{732b}\r\n\r\n",
        "> \u{543e}\u{8f29}\u{306f}\u{732b}\u{3067}\u{3042}\u{308b}\u{3002}\r\n",
        "- \u{3053}\u{3093}\u{306b}\u{3061}\u{306f}\u{3002}"
    );
    let received = invoke(
        &app,
        "importArticle",
        json!({
            "requestId": "markdown-001", "language": "ja",
            "source": {"kind": "file", "name": "Passage.MD", "base64": STANDARD.encode(raw)}
        }),
    )
    .unwrap();
    let loaded = invoke(
        &app,
        "loadArticle",
        json!({"articleId": received["articleId"], "revision": 1}),
    )
    .unwrap();
    assert_eq!(
        loaded["origin"],
        json!({"kind": "file", "filename": "Passage.MD"})
    );
    assert_eq!(loaded["lesson"]["title"], "Passage");
    let body = loaded["body"].as_str().unwrap();
    let blocks = loaded["blocks"].as_array().unwrap();
    let lines = loaded["lesson"]["sentences"].as_array().unwrap();
    for (index, kind) in ["heading", "quote", "listItem"].into_iter().enumerate() {
        assert_eq!(blocks[index]["kind"], kind);
        let span = &blocks[index]["sentenceSpans"][0];
        let start = span[0].as_u64().unwrap() as usize;
        let end = span[1].as_u64().unwrap() as usize;
        assert_eq!(&body[start..end], lines[index]["text"]);
    }
    assert_eq!(lines[1]["units"][0]["keys"], json!(["wagahai"]));
    assert_eq!(lines[1]["units"][1]["keys"], json!(["ha"]));
    if app.pack.japanese_morphology().is_some() {
        assert_eq!(
            lines[2]["units"][0]["text"],
            "\u{3053}\u{3093}\u{306b}\u{3061}\u{306f}"
        );
        let keys = lines[2]["units"][0]["keys"].as_array().unwrap();
        assert!(keys.iter().any(|k| k == "konnnichiha"));
        assert!(keys.iter().any(|k| k == "konnnitiha"));
    } else {
        assert_eq!(lines[2]["units"][1]["keys"], json!(["nn"]));
        assert_eq!(lines[2]["units"][3]["keys"], json!(["chi", "ti"]));
    }
}

#[test]
fn concurrent_retries_share_one_saved_article() {
    let workspace = Workspace::create();
    let Some(left) = workspace.open() else {
        return;
    };
    let Some(right) = workspace.open() else {
        return;
    };
    let request = json!({
        "requestId": "concurrent-001", "language": "en",
        "source": {"kind": "file", "name": "Passage.txt", "base64": STANDARD.encode("I am Pete.")}
    });
    let result = std::thread::scope(|scope| {
        let first = scope.spawn(|| invoke(&left, "importArticle", request.clone()).unwrap());
        let second = scope.spawn(|| invoke(&right, "importArticle", request.clone()).unwrap());
        let data = first.join().unwrap();
        assert_eq!(data, second.join().unwrap());
        data
    });
    let mut next = request;
    next["requestId"] = "different-request".into();
    assert_ne!(
        invoke(&right, "importArticle", next).unwrap()["articleId"],
        result["articleId"]
    );
}

#[test]
fn unchanged_local_edits_reuse_the_record_and_checkpoint() {
    let workspace = Workspace::create();
    let Some(app) = workspace.open() else {
        return;
    };
    let body = "Read another line.\n  A caf\u{e9} opened.";
    let normalized_edit = "Read another line.\r\n  A cafe\u{301} opened.";
    for (index, source) in [
        json!({"kind": "text", "text": body}),
        json!({"kind": "file", "name": "lesson.txt", "base64": STANDARD.encode(body)}),
        json!({"kind": "file", "name": "lesson.md", "base64": STANDARD.encode("# Read another line.\n  A caf\u{e9} opened.")}),
    ]
    .into_iter()
    .enumerate()
    {
        let original = invoke(
            &app,
            "importArticle",
            json!({
                "requestId": format!("unchanged-import-{index}"),
                "language": "en", "title": "Caf\u{e9}", "source": source
            }),
        )
        .unwrap();
        invoke(
            &app,
            "input",
            json!({"selection": original["selection"], "sequence": 0, "key": "r"}),
        )
        .unwrap();
        let address = json!({"articleId": original["articleId"]});
        let previous = invoke(&app, "loadArticle", address.clone()).unwrap();
        assert_eq!(previous["body"], body);
        let edit = json!({
            "requestId": format!("unchanged-edit-{index}"),
            "language": "en", "title": "  Cafe\u{301} ",
            "source": {"kind": "text", "text": normalized_edit},
            "edit": {"articleId": original["articleId"], "expectedRevision": 1}
        });
        assert_eq!(
            invoke(&app, "importArticle", edit.clone()).unwrap(),
            original
        );
        assert_eq!(invoke(&app, "importArticle", edit).unwrap(), original);
        assert_eq!(invoke(&app, "loadArticle", address).unwrap(), previous);
    }
}

#[test]
fn competing_edits_and_replays_keep_their_exact_revision() {
    let workspace = Workspace::create();
    let Some(left) = workspace.open() else {
        return;
    };
    let Some(right) = workspace.open() else {
        return;
    };
    let original = invoke(
        &left,
        "importArticle",
        json!({
            "requestId": "concurrent-base", "language": "en", "title": "Original",
            "source": {"kind": "text", "text": "Read this."}
        }),
    )
    .unwrap();
    let edit = |id: &str, title: &str, text: &str, revision: u32| {
        json!({
            "requestId": id, "language": "en", "title": title,
            "source": {"kind": "text", "text": text},
            "edit": {"articleId": original["articleId"], "expectedRevision": revision}
        })
    };
    let no_op = edit("concurrent-no-op", "Original", "Read this.", 1);
    assert_eq!(
        invoke(&left, "importArticle", no_op.clone()).unwrap(),
        original
    );
    let first = edit("concurrent-first-edit", "First", "Read this.", 1);
    let second = edit("concurrent-second-edit", "Second", "New text.", 1);
    let start = std::sync::Barrier::new(2);
    let (a, b) = std::thread::scope(|scope| {
        let a = scope.spawn(|| {
            start.wait();
            invoke(&left, "importArticle", first.clone())
        });
        let b = scope.spawn(|| {
            start.wait();
            invoke(&right, "importArticle", second.clone())
        });
        (a.join().unwrap(), b.join().unwrap())
    });
    let ((winner, request), conflict) = match (a, b) {
        (Ok(winner), Err(conflict)) => ((winner, first), conflict),
        (Err(conflict), Ok(winner)) => ((winner, second), conflict),
        _ => panic!("exactly one competing edit must commit"),
    };
    assert_eq!(conflict.code, "revision_changed");
    assert!(conflict.retryable);
    assert_eq!(winner["revision"], 2);
    assert_eq!(invoke(&right, "importArticle", no_op).unwrap(), original);
    assert_eq!(invoke(&right, "importArticle", request).unwrap(), winner);

    let next = edit("same-next-edit", "New title", "Final text.", 2);
    let start = std::sync::Barrier::new(2);
    let accepted = std::thread::scope(|scope| {
        let a = scope.spawn(|| {
            start.wait();
            invoke(&left, "importArticle", next.clone()).unwrap()
        });
        let b = scope.spawn(|| {
            start.wait();
            invoke(&right, "importArticle", next.clone()).unwrap()
        });
        let accepted = a.join().unwrap();
        assert_eq!(accepted, b.join().unwrap());
        accepted
    });
    assert_eq!(accepted["revision"], 3);
    let mut mismatched = next;
    mismatched["title"] = json!("Different request body");
    assert_eq!(
        invoke(&left, "importArticle", mismatched).unwrap_err().code,
        "invalid_request"
    );
    let count: u32 = left
        .storage()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM imported_article_revisions WHERE article = ?1",
            [original["articleId"].as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 3);
}

#[test]
fn a_whole_article_session_before_first_input_survives_an_edit() {
    let workspace = Workspace::create();
    let Some(app) = workspace.open() else {
        return;
    };
    let call = |operation, payload| invoke(&app, operation, payload).unwrap();
    let article = call(
        "importArticle",
        json!({
            "requestId": "empty-session-article", "language": "en",
            "source": {"kind": "text", "text": "Call me Ishmael. Some years ago I went to sea."}
        }),
    );
    let selection = &article["selection"];
    let started = call(
        "beginPractice",
        json!({"selection": selection, "sessionId": "whole-before-input", "inputProfile": {"lenient": false}}),
    );
    assert_eq!(started["checkpoint"]["sequence"], 0);
    assert_eq!(started["checkpoint"]["sessionId"], "whole-before-input");
    let revised = call(
        "importArticle",
        json!({
            "requestId": "empty-session-article-edit", "language": "en",
            "source": {"kind": "text", "text": "The text has changed."},
            "edit": {"articleId": article["articleId"], "expectedRevision": article["revision"]}
        }),
    );
    drop(app);

    let Some(app) = workspace.open() else {
        return;
    };
    let library = invoke(&app, "library", Value::Null).unwrap();
    let revisions = library["lessons"].as_array().unwrap();
    let find_revision = |revision: &Value| {
        revisions
            .iter()
            .find(|row| row["id"] == article["articleId"] && row["revision"] == *revision)
            .unwrap()
    };
    let saved = find_revision(&article["revision"]);
    assert_eq!(saved["historical"], true);
    assert_eq!(saved["checkpoint"], started["checkpoint"]);
    let latest = find_revision(&revised["revision"]);
    assert_eq!(latest["historical"], false);
    assert!(latest["checkpoint"].get("sessionId").is_none());

    let resumed = invoke(
        &app,
        "resumePractice",
        json!({"sessionId": "whole-before-input", "trackId": selection["trackId"]}),
    )
    .unwrap();
    assert_eq!(resumed["planId"], started["planId"]);
    assert_eq!(resumed["lesson"], started["lesson"]);
    assert_eq!(resumed["lesson"]["sentences"].as_array().unwrap().len(), 2);
}

#[test]
fn imported_portions_plan_resume_and_preserve_whole_article_checkpoint() {
    let workspace = Workspace::create();
    let Some(app) = workspace.open() else {
        return;
    };
    let imported = invoke(
        &app,
        "importArticle",
        json!({
            "requestId": "portion-001", "language": "en",
            "source": {"kind": "text", "text": "I am Pete. Nice to meet you."}
        }),
    )
    .unwrap();
    let id = &imported["articleId"];
    let whole = &imported["selection"];
    let request = json!({"trackId": whole["trackId"], "workId": id, "revision": whole["revision"],
        "targetQuantity": 3, "targetUnit": "words", "preferOver": false });
    let preview = invoke(&app, "workPreview", request.clone()).unwrap();
    assert_eq!(preview["exceedsTarget"], true);
    assert_eq!(preview["range"], json!({"start": 0, "end": 1}));
    let library = invoke(&app, "library", Value::Null).unwrap();
    let initially_saved = library["lessons"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| &row["id"] == id)
        .unwrap();
    assert_eq!(initially_saved["hasPortions"], false);
    let rebuild = invoke(&app, "listAnalysisRebuildTargets", json!({"articleId": id})).unwrap();
    assert_eq!(rebuild.as_array().unwrap().len(), 1);
    assert_eq!(&rebuild[0]["selection"], whole);

    let prior = invoke(
        &app,
        "input",
        json!({"selection": whole, "sequence": 0, "key": "I"}),
    )
    .unwrap();
    let portion = invoke(&app, "beginWorkPortion", json!({
        "trackId": whole["trackId"], "workId": id, "revision": whole["revision"], "start": 0, "end": 1
    })).unwrap();
    let opened = invoke(&app, "open", portion.clone()).unwrap();
    assert_eq!(&opened["lesson"]["workId"], id);
    assert_eq!(opened["lesson"]["sentences"].as_array().unwrap().len(), 1);
    for (sequence, key) in ["I", " ", "a"].into_iter().enumerate() {
        let result = invoke(
            &app,
            "input",
            json!({"selection": portion, "sequence": sequence, "key": key}),
        )
        .unwrap();
        assert_eq!(result["rejected"], false);
    }
    drop(app);

    let Some(app) = workspace.open() else {
        return;
    };
    let mut changed_target = request.clone();
    changed_target["targetQuantity"] = 100.into();
    let resumed = invoke(&app, "workPreview", changed_target).unwrap();
    assert_eq!(resumed["resume"], true);
    assert_eq!(resumed["exceedsTarget"], false);
    assert_eq!(resumed["range"], preview["range"]);
    assert_eq!(
        invoke(&app, "open", portion.clone()).unwrap()["checkpoint"]["typed"],
        "a"
    );
    let mut final_result = Value::Null;
    for (index, key) in ["m", " ", "P", "e", "t", "e"].into_iter().enumerate() {
        final_result = invoke(
            &app,
            "input",
            json!({"selection": portion, "sequence": index + 3, "key": key}),
        )
        .unwrap();
        assert_eq!(final_result["rejected"], false);
    }
    assert_eq!(final_result["checkpoint"]["complete"], true);
    let following = invoke(&app, "workPreview", request).unwrap();
    assert_eq!(following["coveredSentences"], 1);
    assert_eq!(following["range"], json!({"start": 1, "end": 2}));
    let library = invoke(&app, "library", Value::Null).unwrap();
    let saved = library["lessons"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| &row["id"] == id)
        .unwrap();
    assert_eq!(saved["hasPortions"], true);
    assert_eq!(saved["checkpoint"], prior["checkpoint"]);
    assert_eq!(&library["completedPortions"][0]["workId"], id);
    assert_eq!(
        library["completedPortions"][0]["lessonId"],
        portion["lessonId"]
    );
    let rebuild = invoke(&app, "listAnalysisRebuildTargets", json!({"articleId": id})).unwrap();
    assert_eq!(rebuild.as_array().unwrap().len(), 2);
    assert_eq!(rebuild[0]["selection"], portion);
    assert_eq!(&rebuild[1]["selection"], whole);

    app.storage().unwrap().execute(
        "INSERT INTO article_analysis(fingerprint, lesson, kind, language, value) VALUES (?1, ?2, 'summary', 'en', ?3)",
        params!["imported-test-summary", portion["lessonId"].as_str().unwrap(), "{}"],
    ).unwrap();
    let storage = invoke(&app, "getStorageOverview", Value::Null).unwrap();
    let entry_id = format!("article:{}", id.as_str().unwrap());
    let cache = storage["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == entry_id)
        .unwrap();
    assert_eq!(cache["title"], saved["title"]);
}

#[test]
fn epub_chapter_saves_readable_text_and_exact_origin() {
    let workspace = Workspace::create();
    let Some(app) = workspace.open() else {
        return;
    };
    let request = json!({
        "requestId": "epub-chapter",
        "language": "en",
        "source": {
            "kind": "epub", "name": "local.epub", "chapter": "Text/chapter-2.xhtml",
            "xhtml": "<html><head><title>Second chapter</title></head><body><main><p>Keep this paragraph.</p><script>Ignore this text.</script></main></body></html>"
        }
    });
    let imported = invoke(&app, "importArticle", request.clone()).unwrap();
    assert_eq!(
        invoke(&app, "importArticle", request.clone()).unwrap(),
        imported
    );
    let saved = invoke(
        &app,
        "loadArticle",
        json!({"articleId": imported["articleId"]}),
    )
    .unwrap();
    assert_eq!(saved["lesson"]["title"], "Second chapter");
    assert_eq!(saved["body"], "Keep this paragraph.");
    assert_eq!(
        saved["origin"],
        json!({"kind": "file", "filename": "local.epub", "chapter": "Text/chapter-2.xhtml"})
    );
    let mut rejected = request;
    rejected["requestId"] = json!("invalid-epub-chapter");
    rejected["source"]["chapter"] = json!("../chapter.xhtml");
    assert_eq!(
        invoke(&app, "importArticle", rejected).unwrap_err().code,
        "invalid_request"
    );
}

#[test]
fn epub_navigation_attribution_survives_offline_resume_and_restore() {
    let workspace = Workspace::create();
    let Some(app) = workspace.open() else {
        return;
    };
    let body = "\u{543e}\u{8f29}\u{306f}\u{732b}\u{3067}\u{3042}\u{308b}\u{3002}";
    let xhtml = concat!(
        "<html><head><title>I Am a Cat</title></head><body><p>",
        "<ruby>\u{543e}\u{8f29}<rt>\u{308f}\u{304c}\u{306f}\u{3044}</rt></ruby>",
        "\u{306f}\u{732b}\u{3067}\u{3042}\u{308b}\u{3002}</p></body></html>"
    );
    let request = json!({
        "requestId": "epub-navigation", "language": "ja",
        "source": {"kind": "epub", "name": "I Am a Cat.epub", "chapter": "Text/chapter1.xhtml",
            "xhtml": xhtml, "chapterTitle": "Chapter I", "publicationAuthor": "Natsume Soseki"}
    });
    let imported = invoke(&app, "importArticle", request.clone()).unwrap();
    assert_eq!(
        invoke(&app, "importArticle", request.clone()).unwrap(),
        imported
    );
    let address = json!({"articleId": imported["articleId"]});
    let saved = invoke(&app, "loadArticle", address.clone()).unwrap();
    assert_eq!(saved["lesson"]["title"], "Chapter I");
    assert_eq!(saved["lesson"]["author"], "Natsume Soseki");
    assert_eq!(saved["body"], body);
    assert_eq!(saved["origin"]["chapter"], "Text/chapter1.xhtml");
    assert_eq!(
        saved["sourceRuby"],
        json!([{"span": [0, 6], "reading": "\u{308f}\u{304c}\u{306f}\u{3044}"}])
    );

    let selection = imported["selection"].clone();
    let opened = invoke(&app, "open", selection.clone()).unwrap();
    let typed = invoke(
        &app,
        "input",
        json!({"selection": selection, "sequence": opened["checkpoint"]["sequence"], "key": "w"}),
    )
    .unwrap();
    assert_eq!(typed["rejected"], false);
    assert_eq!(typed["checkpoint"]["typed"], "w");

    let mut invalid = request.clone();
    invalid["requestId"] = json!("invalid-epub-metadata");
    invalid["source"]["chapterTitle"] = json!("a".repeat(MAX_TITLE_CHARS + 1));
    assert_eq!(
        invoke(&app, "importArticle", invalid).unwrap_err().code,
        "invalid_request"
    );
    let mut credited = request;
    credited["requestId"] = json!("explicit-epub-byline");
    credited["source"]["xhtml"] = json!(xhtml.replace(
        "</head>",
        "<meta name=\"author\" content=\"Soseki Natsume\"></head>"
    ));
    let credited = invoke(&app, "importArticle", credited).unwrap();
    let chapter = invoke(
        &app,
        "loadArticle",
        json!({"articleId": credited["articleId"]}),
    )
    .unwrap();
    assert_eq!(chapter["lesson"]["author"], "Soseki Natsume");

    drop(app);
    let Some(app) = workspace.open() else {
        return;
    };
    let resumed = invoke(&app, "open", selection.clone()).unwrap();
    assert_eq!(resumed["lesson"], opened["lesson"]);
    assert_eq!(resumed["planId"], opened["planId"]);
    assert_eq!(resumed["checkpoint"], typed["checkpoint"]);
    let backup = export_article_backup(&app);
    let destination = Workspace::create();
    let Some(restored) = destination.open() else {
        return;
    };
    let stage = stage_article_backup(&restored, &backup).unwrap();
    invoke(&restored, "restoreBackup", json!({"token": stage["token"]})).unwrap();
    let recovered = invoke(&restored, "loadArticle", address).unwrap();
    for field in ["body", "lesson", "sourceRuby", "origin", "contentDigest"] {
        assert_eq!(recovered[field], saved[field]);
    }
    assert_eq!(
        invoke(&restored, "open", selection).unwrap()["checkpoint"],
        typed["checkpoint"]
    );
}

#[test]
fn epub_edits_keep_pinned_readings_and_rebase_unambiguous_lines() {
    let workspace = Workspace::create();
    let Some(app) = workspace.open() else {
        return;
    };
    let first = "\u{4eca}\u{65e5}\u{307e}\u{3067}\u{7df4}\u{7fd2}\u{3059}\u{308b}\u{3002}";
    let repeated = "\u{96a3}\u{5bb6}\u{306b}\u{884c}\u{304f}\u{3002}";
    let changed = "\u{521d}\u{3081}\u{3066}\u{4eca}\u{65e5}\u{3092}\u{805e}\u{304f}\u{3002}";
    let later_repeated = "\u{4eca}\u{65e5}\u{3092}\u{601d}\u{3044}\u{51fa}\u{3059}\u{3002}";
    let moved_first = "\u{5148}\u{8f29}\u{306b}\u{805e}\u{304f}\u{3002}";
    let xhtml = concat!(
        "<html><body><p><ruby>\u{4eca}\u{65e5}<rt>\u{3053}\u{3093}\u{306b}\u{3061}</rt></ruby>\u{307e}\u{3067}\u{7df4}\u{7fd2}\u{3059}\u{308b}\u{3002}</p>",
        "<p><ruby>\u{96a3}\u{5bb6}<rt>\u{3068}\u{306a}\u{308a}</rt></ruby>\u{306b}\u{884c}\u{304f}\u{3002}</p>",
        "<p>\u{96a3}\u{5bb6}\u{306b}\u{884c}\u{304f}\u{3002}</p>",
        "<p>\u{521d}\u{3081}\u{3066}<ruby>\u{4eca}\u{65e5}<rt>\u{3053}\u{3093}\u{306b}\u{3061}</rt></ruby>\u{3092}\u{8aad}\u{3080}\u{3002}</p>",
        "<p><ruby>\u{4eca}\u{65e5}<rt>\u{3053}\u{3093}\u{306b}\u{3061}</rt></ruby>\u{3092}\u{601d}\u{3044}\u{51fa}\u{3059}\u{3002}</p>",
        "<p><ruby>\u{5148}\u{8f29}<rt>\u{305b}\u{3093}\u{3071}\u{3044}</rt></ruby>\u{306b}\u{805e}\u{304f}\u{3002}</p></body></html>",
    );
    let original = invoke(
        &app,
        "importArticle",
        json!({
            "requestId": "epub-edit-base", "language": "ja",
            "source": {"kind": "epub", "name": "Book.epub", "chapter": "Text/chapter1.xhtml",
                "xhtml": xhtml, "chapterTitle": "Chapter I", "publicationAuthor": "Source Author"}
        }),
    )
    .unwrap();
    let article_id = &original["articleId"];
    let selection = &original["selection"];
    let typed = invoke(
        &app,
        "input",
        json!({"selection": selection, "sequence": 0, "key": "k"}),
    )
    .unwrap();
    assert_eq!(typed["checkpoint"]["typed"], "k");
    let load_revision = |application: &Application, revision: u32| {
        invoke(
            application,
            "loadArticle",
            json!({"articleId": article_id, "revision": revision}),
        )
        .unwrap()
    };
    let pinned = load_revision(&app, 1);
    assert_eq!(pinned["sourceRuby"].as_array().unwrap().len(), 5);
    let edit = |id: &str, title: &str, text: &str, revision: u32| {
        json!({
            "requestId": id, "language": "ja", "title": title,
            "source": {"kind": "text", "text": text},
            "edit": {"articleId": article_id, "expectedRevision": revision}
        })
    };
    let original_body = pinned["body"].as_str().unwrap();
    let no_op = edit("epub-edit-no-op", "Chapter I", original_body, 1);
    assert_eq!(
        invoke(&app, "importArticle", no_op.clone()).unwrap(),
        original
    );
    assert_eq!(load_revision(&app, 1), pinned);

    let titled = invoke(
        &app,
        "importArticle",
        edit("epub-title-edit", "Chapter One", original_body, 1),
    )
    .unwrap();
    assert_eq!(titled["revision"], 2);
    let retitled = load_revision(&app, 2);
    assert_eq!(retitled["lesson"]["title"], "Chapter One");
    assert_eq!(
        retitled["lesson"]["sentences"],
        pinned["lesson"]["sentences"]
    );
    for key in [
        "body",
        "blocks",
        "sourceRuby",
        "origin",
        "inputProfile",
        "extractionProfile",
    ] {
        assert_eq!(retitled[key], pinned[key], "{key}");
    }
    assert_eq!(retitled["lesson"]["author"], "Source Author");
    assert_eq!(retitled["checkpoint"]["typed"], "");
    assert_eq!(retitled["checkpoint"]["sequence"], 0);

    let edited_body = [
        moved_first,
        first,
        repeated,
        changed,
        later_repeated,
        later_repeated,
    ]
    .join("\n\n");
    let modified = invoke(
        &app,
        "importArticle",
        edit("epub-body-edit", "Chapter One", &edited_body, 2),
    )
    .unwrap();
    assert_eq!(modified["revision"], 3);
    let revised = load_revision(&app, 3);
    assert_eq!(revised["body"], edited_body);
    assert_eq!(revised["origin"], pinned["origin"]);
    assert_eq!(revised["lesson"]["author"], "Source Author");
    assert_eq!(revised["lesson"]["source"], "local-file");
    let today_offset = edited_body.find(first).unwrap();
    assert_eq!(
        revised["sourceRuby"],
        json!([
            {"span":[0, 6], "reading":"\u{305b}\u{3093}\u{3071}\u{3044}"},
            {"span":[today_offset, today_offset + 6], "reading":"\u{3053}\u{3093}\u{306b}\u{3061}"}
        ])
    );
    assert_eq!(
        revised["lesson"]["sentences"][1]["units"][0]["keys"][0],
        "konnnichi"
    );
    assert_eq!(invoke(&app, "importArticle", no_op).unwrap(), original);
    assert_eq!(load_revision(&app, 1), pinned);

    let destination = Workspace::create();
    let Some(restored) = destination.open() else {
        return;
    };
    let stage = stage_article_backup(&restored, &export_article_backup(&app)).unwrap();
    invoke(&restored, "restoreBackup", json!({"token": stage["token"]})).unwrap();
    assert_eq!(load_revision(&restored, 1), pinned);
    assert_eq!(load_revision(&restored, 2), retitled);
    assert_eq!(load_revision(&restored, 3), revised);
}

#[test]
fn backups_restore_legacy_local_edits_and_require_matching_file_origins() {
    let workspace = Workspace::create();
    let Some(app) = workspace.open() else {
        return;
    };
    let original = invoke(
        &app,
        "importArticle",
        json!({
            "requestId": "legacy-edit-base", "language": "en",
            "source": {"kind": "epub", "name": "Book.epub", "chapter": "Text/chapter1.xhtml",
                "xhtml": "<p>Publisher text.</p>", "chapterTitle": "Chapter", "publicationAuthor": "Source Author"}
        }),
    )
    .unwrap();
    let article_id = original["articleId"].as_str().unwrap();
    let edit = |id: &str, title: &str, revision: u32| {
        json!({
            "requestId": id, "language": "en", "title": title,
            "source": {"kind": "text", "text": "Personal text."},
            "edit": {"articleId": article_id, "expectedRevision": revision}
        })
    };
    invoke(
        &app,
        "importArticle",
        edit("legacy-body-edit", "Chapter", 1),
    )
    .unwrap();
    let set_origin = |application: &Application,
                      revision: u32,
                      origin: Origin,
                      source: &str,
                      author: &str| {
        let db = application.storage().unwrap();
        let mut article = load(&db, article_id, Some(revision)).unwrap().unwrap();
        article.origin = origin;
        article.lesson.source = source.into();
        article.lesson.author = author.into();
        db.execute(
            "UPDATE imported_article_revisions SET source = ?1, record = ?2 WHERE article = ?3 AND revision = ?4",
            params![source, serde_json::to_string(&article).unwrap(), article_id, revision],
        )
        .unwrap();
    };
    // Match an edited file snapshot produced by the earlier local-text revision path.
    set_origin(&app, 2, Origin::Text, "local-text", "");
    let legacy = invoke(
        &app,
        "loadArticle",
        json!({"articleId": article_id, "revision": 2}),
    )
    .unwrap();
    let destination = Workspace::create();
    let Some(restored) = destination.open() else {
        return;
    };
    let stage = stage_article_backup(&restored, &export_article_backup(&app)).unwrap();
    invoke(&restored, "restoreBackup", json!({"token": stage["token"]})).unwrap();
    assert_eq!(
        invoke(
            &restored,
            "importArticle",
            edit("legacy-no-op", "Chapter", 2)
        )
        .unwrap()["revision"],
        2
    );
    assert_eq!(
        invoke(
            &restored,
            "loadArticle",
            json!({"articleId": article_id, "revision": 2})
        )
        .unwrap(),
        legacy
    );
    let newer = invoke(
        &restored,
        "importArticle",
        edit("legacy-new-title", "New title", 2),
    )
    .unwrap();
    assert_eq!(newer["revision"], 3);
    let revision_three = invoke(
        &restored,
        "loadArticle",
        json!({"articleId": article_id, "revision": 3}),
    )
    .unwrap();
    assert_eq!(revision_three["origin"]["chapter"], "Text/chapter1.xhtml");
    assert_eq!(revision_three["lesson"]["author"], "Source Author");

    let destination = Workspace::create();
    let Some(receiving) = destination.open() else {
        return;
    };
    let mixed = stage_article_backup(&receiving, &export_article_backup(&restored)).unwrap();
    invoke(&receiving, "cancelBackup", json!({"token": mixed["token"]})).unwrap();
    set_origin(
        &restored,
        3,
        Origin::File {
            filename: "Book.epub".into(),
            chapter: Some("Text/unrelated.xhtml".into()),
        },
        "local-file",
        "Source Author",
    );
    assert_eq!(
        stage_article_backup(&receiving, &export_article_backup(&restored))
            .unwrap_err()
            .code,
        "invalid_request"
    );
}

#[test]
fn rejected_content_leaves_the_library_untouched() {
    let workspace = Workspace::create();
    let Some(app) = workspace.open() else {
        return;
    };
    for (language, source) in [
        ("en", json!({"kind": "text", "text": " .    "})),
        ("es", json!({"kind": "text", "text": "Hello."})),
        (
            "en",
            json!({"kind": "text", "text": "a".repeat(MAX_CONTENT_BYTES + 1)}),
        ),
        (
            "en",
            json!({"kind": "file", "name": "invalid.txt", "base64": "??"}),
        ),
        (
            "en",
            json!({"kind": "file", "name": "invalid.txt", "base64": STANDARD.encode([0xff])}),
        ),
        (
            "en",
            json!({"kind": "file", "name": "../lesson.txt", "base64": STANDARD.encode("Hello.")}),
        ),
        (
            "en",
            json!({"kind": "file", "name": "lesson.bin", "base64": STANDARD.encode("Hello.")}),
        ),
    ] {
        let request = json!({"requestId": "invalid", "language": language, "source": source});
        assert_eq!(
            invoke(&app, "importArticle", request).unwrap_err().code,
            "invalid_request"
        );
    }
    let library = invoke(&app, "library", Value::Null).unwrap();
    assert!(
        library["lessons"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| !row["id"].as_str().unwrap().starts_with(ID_PREFIX))
    );
}

#[test]
#[ignore = "requires desktop curl and public Internet access"]
fn public_article_and_feed_smoke() {
    let workspace = Workspace::create();
    let Some(app) = workspace.open() else {
        return;
    };
    let imported = invoke(
        &app,
        "importArticle",
        json!({
            "requestId": "public-001", "language": "en", "source": {
                "kind": "url", "url": "https://example.com/"
            }
        }),
    )
    .unwrap();
    let article = invoke(
        &app,
        "loadArticle",
        json!({"articleId": imported["articleId"]}),
    )
    .unwrap();
    assert_eq!(article["origin"]["finalUrl"], "https://example.com/");
    assert!(
        article["body"]
            .as_str()
            .is_some_and(|body| !body.is_empty())
    );
    let added = invoke(&app, "saveFeed", json!({
        "name": "Example", "url": "https://example.com/feed.xml", "language": "en", "enabled": true
    })).unwrap();
    let item_id = "a".repeat(64);
    let metadata = json!({"sourceId": added["id"], "itemId": item_id,
        "externalId": "example-item", "language": "en", "title": "Example article", "url": "https://example.com/", "publishedAt": 1000
    });
    app.storage().unwrap().execute(
        "INSERT INTO feed_previews(source, item, language, position, value) VALUES (?1, ?2, 'en', 0, ?3)",
        params![added["id"].as_str().unwrap(), item_id, metadata.to_string()],
    ).unwrap();
    let origin = json!({"kind": "feed", "sourceId": added["id"], "itemId": item_id});
    let imported_item = invoke(
        &app,
        "importArticle",
        json!({"requestId": "feed-001", "language": "en", "source": origin}),
    )
    .unwrap();
    let article = invoke(
        &app,
        "loadArticle",
        json!({"articleId": imported_item["articleId"]}),
    )
    .unwrap();
    assert_eq!(article["origin"]["externalId"], "example-item");
    assert_eq!(article["origin"]["publishedAt"], 1000);
    assert_eq!(article["origin"]["sourceName"], "Example");
    let expected_source = json!({
        "sourceId": added["id"],
        "sourceName": "Example",
        "itemId": item_id,
        "publishedAt": 1000,
    });
    invoke(&app, "saveFeed", json!({
        "id": added["id"], "name": "Changed name", "url": "https://example.com/updated.xml", "language": "en", "enabled": false
    })).unwrap();
    let reopened = invoke(
        &app,
        "importArticle",
        json!({"requestId": "feed-002", "language": "en", "source": origin}),
    )
    .unwrap();
    assert_eq!(imported_item, reopened);
    let library = invoke(&app, "library", Value::Null).unwrap();
    let row = library["lessons"]
        .as_array()
        .unwrap()
        .iter()
        .find(|lesson| lesson["id"] == imported_item["articleId"])
        .unwrap();
    assert_eq!(row["feed"], expected_source);
    let study = invoke(&app, "open", reopened["selection"].clone()).unwrap();
    assert_eq!(study["lesson"]["feed"], expected_source);
    assert_eq!(study["lesson"]["sourceUrl"], article["origin"]["finalUrl"]);
    let portion = invoke(
        &app,
        "workPreview",
        json!({
            "trackId": reopened["selection"]["trackId"],
            "workId": reopened["articleId"],
            "revision": reopened["revision"],
        }),
    )
    .unwrap();
    assert_eq!(portion["work"]["feed"], expected_source);

    let sources = invoke(&app, "listFeeds", json!({})).unwrap();
    let ids: Vec<_> = sources
        .as_array()
        .unwrap()
        .iter()
        .filter(|source| source["enabled"] == true)
        .map(|source| &source["id"])
        .collect();
    let mut any_public_feed = false;
    for batch in ids.chunks(4) {
        let refreshed = invoke(&app, "refreshFeeds", json!({"sourceIds": batch})).unwrap();
        let saved = invoke(&app, "listFeedArticles", json!({})).unwrap();
        for source in refreshed["statuses"].as_array().unwrap() {
            let source_id = &source["sourceId"];
            let count = saved
                .as_array()
                .unwrap()
                .iter()
                .filter(|entry| &entry["sourceId"] == source_id)
                .count();
            println!(
                "{}: {} entries, error={}",
                source_id, count, source["error"]
            );
            any_public_feed |= count > 0;
        }
    }
    assert!(any_public_feed);
}

#[test]
fn known_public_urls_reopen_the_saved_revision_without_importing_again() {
    let workspace = Workspace::create();
    let Some(app) = workspace.open() else {
        return;
    };
    let call = |operation, payload| invoke(&app, operation, payload).unwrap();
    let imported = call(
        "importArticle",
        json!({
            "requestId": "first-copy", "language": "en", "title": "Moby-Dick",
            "source": {"kind": "text", "text": "Call me Ishmael."},
        }),
    );
    let id = imported["articleId"].as_str().unwrap();
    let requested = "https://example.org/short";
    let resolved = "https://example.org/books/Moby-Dick";
    {
        let db = app.storage().unwrap();
        let mut article = load(&db, id, Some(1)).unwrap().unwrap();
        article.lesson.source = "local-url".into();
        article.origin = Origin::Url {
            url: requested.into(),
            final_url: resolved.into(),
        };
        db.execute(
            "UPDATE imported_article_revisions SET source = 'local-url', record = ?1 WHERE article = ?2",
            params![serde_json::to_string(&article).unwrap(), id],
        ).unwrap();
    }
    let urls = json!({"requested": requested, "resolved": resolved});
    let library = call("library", Value::Null);
    let lesson = library["lessons"]
        .as_array()
        .unwrap()
        .iter()
        .find(|lesson| lesson["id"] == id)
        .unwrap();
    assert_eq!(lesson["sourceUrls"], urls);
    for (request, url) in [
        ("requested-alias", "https://EXAMPLE.org:443/short#top"),
        ("resolved-alias", resolved),
    ] {
        assert_eq!(
            call(
                "importArticle",
                json!({
                    "requestId": request, "language": "en", "source": {"kind": "url", "url": url},
                })
            ),
            imported
        );
    }
    let address = json!({"articleId": id, "revision": 1});
    assert_eq!(call("removeOfflineArticleCopy", address), true);
    assert_eq!(
        call("listRemovedArticleCopies", Value::Null)[0]["sourceUrls"],
        urls
    );
    let error = invoke(&app, "importArticle", json!({
        "requestId": "removed-alias", "language": "en", "source": {"kind": "url", "url": resolved},
    })).unwrap_err();
    assert_eq!(error.code, "article_offline_copy_removed");
}

#[test]
fn offline_article_removal_preserves_dependencies_and_recovers_by_digest() {
    let workspace = Workspace::create();
    let Some(app) = workspace.open() else {
        return;
    };
    let call = |operation, payload| invoke(&app, operation, payload).unwrap();
    let body = "Call me Ishmael.";
    let create = |request, network| {
        let imported = call(
            "importArticle",
            json!({"requestId": request, "language": "en",
            "title": "Moby-Dick", "source": {"kind": "text", "text": body}}),
        );
        let id = imported["articleId"].as_str().unwrap();
        if network {
            let db = app.storage().unwrap();
            let mut article = load(&db, id, Some(1)).unwrap().unwrap();
            article.origin = Origin::Url {
                url: "https://example.org/book".into(),
                final_url: "https://example.org/book".into(),
            };
            article.lesson.source = "local-url".into();
            db.execute("UPDATE imported_article_revisions SET source = 'local-url', record = ?1 WHERE article = ?2",
                params![serde_json::to_string(&article).unwrap(), id]).unwrap();
        }
        (
            json!({"articleId": id, "revision": 1}),
            imported["selection"].clone(),
        )
    };
    let (manual, _) = create("manual-only-copy", false);
    assert_eq!(
        call("offlineArticleCopyStatus", manual.clone())["removable"],
        false
    );
    assert_eq!(
        invoke(&app, "removeOfflineArticleCopy", manual)
            .unwrap_err()
            .code,
        "article_copy_retained"
    );

    let (read, selection) = create("pinned-public-copy", true);
    call("open", selection);
    assert_eq!(
        invoke(&app, "removeOfflineArticleCopy", read)
            .unwrap_err()
            .code,
        "article_copy_retained"
    );

    let (noted, selection) = create("noted-public-copy", true);
    call(
        "editPersonalItem",
        json!({"target": {"kind": "sentence", "selection": selection, "sentence": 0},
        "action": "saveNote", "text": "Keep this source", "expectedVersion": 0, "mutationId": "offline-copy-note"}),
    );
    assert_eq!(
        invoke(&app, "removeOfflineArticleCopy", noted)
            .unwrap_err()
            .code,
        "article_copy_retained"
    );

    let (copy, _) = create("replaceable-public-copy", true);
    let id = copy["articleId"].as_str().unwrap();
    let import_order = |library: Value| {
        library["lessons"]
            .as_array()
            .unwrap()
            .iter()
            .find(|article| article["id"] == id)
            .and_then(|article| article["importOrder"].as_i64())
            .expect("available import has an order")
    };
    let order = import_order(call("library", Value::Null));
    let original = call("loadArticle", copy.clone());
    assert_eq!(original["body"], body);
    let Some(second_host) = workspace.open() else {
        return;
    };
    assert_eq!(
        invoke(&second_host, "loadArticle", copy.clone()).unwrap()["body"],
        body
    );
    let db = app.storage().unwrap();
    let before = crate::analysis_cache::epoch(&db, id).unwrap().cleanup;
    db.execute(
        "INSERT INTO article_analysis VALUES ('removed-artifact', ?1, 'summary', 'en', '{}')",
        [id],
    )
    .unwrap();
    drop(db);
    assert_eq!(
        call("offlineArticleCopyStatus", copy.clone()),
        json!({"available": true, "removable": true})
    );
    assert_eq!(call("removeOfflineArticleCopy", copy.clone()), true);
    assert_eq!(call("removeOfflineArticleCopy", copy.clone()), false);
    let inventory = call("getStorageOverview", Value::Null);
    assert!(
        !inventory["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| { entry["id"] == format!("article:{id}") })
    );
    assert_eq!(
        invoke(&app, "loadArticle", copy.clone()).unwrap_err().code,
        "article_offline_copy_removed"
    );
    assert_eq!(
        invoke(&second_host, "loadArticle", copy.clone())
            .unwrap_err()
            .code,
        "article_offline_copy_removed"
    );
    let copies = call("listRemovedArticleCopies", Value::Null);
    assert_eq!(copies[0]["sourceUrl"], "https://example.org/book");
    assert_eq!(copies[0]["importOrder"], order);
    let library = call("library", Value::Null);
    assert_eq!(library["removedArticleCopies"], copies);
    assert!(
        !library["lessons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|article| article["id"] == id)
    );
    let db = app.storage().unwrap();
    assert!(crate::analysis_cache::epoch(&db, id).unwrap().cleanup > before);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM article_analysis WHERE lesson = ?1",
            [id],
            |row| row.get::<_, usize>(0)
        )
        .unwrap(),
        0
    );
    let record: String = db
        .query_row(
            "SELECT record FROM imported_article_revisions WHERE article = ?1",
            [id],
            |row| row.get(0),
        )
        .unwrap();
    let stub: Article = serde_json::from_str(&record).unwrap();
    stub.validate_transfer("replaceable-public-copy").unwrap();
    assert!(stub.body.is_empty() && stub.lesson.sentences.is_empty());
    assert_eq!(stub.content_digest, original["contentDigest"]);
    drop(db);
    let failed = offline::recover_with(&app, serde_json::from_value(copy.clone()).unwrap(), |_| {
        Err(Failure::missing("publisher unavailable"))
    });
    assert!(failed.is_err());
    assert_eq!(
        call("listRemovedArticleCopies", Value::Null)[0]["articleId"],
        id
    );

    let recover = |text: &str| {
        let request = serde_json::from_value(copy.clone()).unwrap();
        offline::recover_with(&app, request, |old| {
            Ok(SourceText {
                origin: old.origin.clone(),
                source: "local-url",
                title: Some("Downloaded title".into()),
                author: "Herman Melville".into(),
                body: text.into(),
                ruby: Vec::new(),
                extraction: Extraction::Plain,
            })
        })
        .unwrap()
    };
    assert_eq!(recover(body).revision, 1);
    assert_eq!(
        call("loadArticle", copy.clone())["contentDigest"],
        original["contentDigest"]
    );
    assert_eq!(import_order(call("library", Value::Null)), order);
    assert_eq!(call("removeOfflineArticleCopy", copy.clone()), true);
    assert_eq!(
        recover("There now is your insular city of the Manhattoes.").revision,
        2
    );
    assert_eq!(
        invoke(&app, "loadArticle", copy.clone()).unwrap_err().code,
        "article_offline_copy_removed"
    );
    assert_eq!(call("loadArticle", json!({"articleId": id}))["revision"], 2);
    assert_eq!(call("listRemovedArticleCopies", Value::Null), json!([]));
    assert_eq!(import_order(call("library", Value::Null)), order);

    let backup = call(
        "exportStudy",
        json!({"kind": "backup", "preferences": {"locale": "en", "study": {
            "target": "en", "order": ["zh-CN"], "profiles": {}, "dailyTargets": {}, "stats": true,
            "pace": "wpm", "kana": true, "romaji": true, "ipa": true, "summary": true, "hideSoftKeyboard": true,
            "shortcuts": {"retrySentence": "Tab", "speakSentence": "Alt+KeyS", "speakWord": "Alt+KeyW",
                "toggleTranslation": "Alt+KeyT", "skipWord": "Alt+KeyN"}
        }}}),
    );
    let destination = Workspace::create();
    let Some(restored) = destination.open() else {
        return;
    };
    let staged = invoke(
        &restored,
        "stageBackup",
        json!({
            "filename": backup["filename"], "base64": backup["base64"]
        }),
    )
    .unwrap();
    invoke(
        &restored,
        "restoreBackup",
        json!({"token": staged["token"]}),
    )
    .unwrap();
    assert_eq!(
        invoke(&restored, "loadArticle", copy.clone())
            .unwrap_err()
            .code,
        "article_offline_copy_removed"
    );
    assert_eq!(
        invoke(&restored, "loadArticle", json!({"articleId": id})).unwrap()["revision"],
        2
    );
}

#[test]
fn earlier_feed_origins_without_attribution_fields_still_round_trip() {
    let origin = json!({
        "kind": "feed", "sourceId": "bbc_world", "itemId": "b".repeat(64),
        "externalId": "opaque", "publishedAt": 1000,
        "url": "https://example.org/story", "finalUrl": "https://example.org/story",
    });
    assert_eq!(
        serde_json::to_value(serde_json::from_value::<Origin>(origin.clone()).unwrap()).unwrap(),
        origin
    );
}

#[test]
#[ignore = "requires desktop curl and public Internet access"]
fn wikipedia_featured_refreshes_imports_a_readable_excerpt_and_reopens() {
    let workspace = Workspace::create();
    let Some(app) = workspace.open() else {
        return;
    };
    let source = "wikipedia_featured";
    let featured = invoke(&app, "refreshFeeds", json!({"sourceIds": [source]})).unwrap();
    assert_eq!(
        featured["statuses"],
        json!([{"sourceId": source, "error": null}])
    );
    let item = featured["items"].as_array().unwrap().first().unwrap();
    let url = item["url"].as_str().unwrap();
    assert!(wikipedia_featured_page(&url::Url::parse(url).unwrap()));
    assert_eq!(item["externalId"], item["url"]);
    assert!(item["publishedAt"].as_i64().is_some());
    let cache_request = json!({"language": "en", "sourceId": source});
    assert_eq!(
        invoke(&app, "listFeedArticles", cache_request.clone()).unwrap(),
        featured["items"]
    );

    let origin = json!({"kind": "feed", "sourceId": source, "itemId": item["itemId"]});
    let imported = invoke(
        &app,
        "importArticle",
        json!({
            "requestId": "wikipedia-featured-001", "language": "en", "source": origin,
        }),
    )
    .unwrap();
    let address = json!({"articleId": imported["articleId"]});
    let mut article = invoke(&app, "loadArticle", address.clone()).unwrap();
    println!("Verified Wikipedia Featured excerpt at {url}");
    assert_eq!(article["origin"]["finalUrl"], url);
    assert_eq!(article["origin"]["externalId"], item["externalId"]);
    assert_eq!(article["origin"]["publishedAt"], item["publishedAt"]);
    assert_eq!(article["lesson"]["title"], item["title"]);
    assert_eq!(article["lesson"]["author"], "Wikipedia contributors");
    let body = article["body"].as_str().unwrap();
    assert!(body.chars().count() >= 150);
    assert!(!body.contains(item["title"].as_str().unwrap()));
    for chrome in [
        "Recently featured:",
        "Full article...",
        "More featured articles",
        "Retrieved from",
    ] {
        assert!(!body.contains(chrome), "Unexpected navigation: {chrome}");
    }
    let study = invoke(&app, "open", imported["selection"].clone()).unwrap();
    assert_eq!(study["lesson"]["sourceUrl"], url);
    let session_id = study["checkpoint"]["sessionId"]
        .as_str()
        .expect("opening practice creates a session ID");
    assert!(!session_id.is_empty());
    assert!(article["checkpoint"].get("sessionId").is_none());
    article["checkpoint"]["sessionId"] = Value::from(session_id);
    assert_eq!(article["checkpoint"], study["checkpoint"]);
    drop(app);

    let Some(reopened) = workspace.open() else {
        return;
    };
    assert_eq!(
        invoke(&reopened, "listFeedArticles", cache_request).unwrap(),
        featured["items"]
    );
    reopened
        .storage()
        .unwrap()
        .execute("DELETE FROM feed_previews WHERE source = ?1", [source])
        .unwrap();
    let replayed = invoke(
        &reopened,
        "importArticle",
        json!({
            "requestId": "wikipedia-featured-002", "language": "en", "source": origin,
        }),
    )
    .unwrap();
    assert_eq!(replayed, imported);
    assert_eq!(invoke(&reopened, "loadArticle", address).unwrap(), article);
    assert_eq!(
        invoke(&reopened, "open", replayed["selection"].clone()).unwrap(),
        study
    );
}

#[test]
#[ignore = "requires the generated revision-10 archive in TYPOLOGUE_IPADIC_TEST_ARCHIVE"]
fn installed_ipadic_keeps_old_and_new_article_plans_across_reopen() {
    let archive = std::env::var_os("TYPOLOGUE_IPADIC_TEST_ARCHIVE").unwrap();
    let workspace = Workspace::create();
    let Some(app) = workspace.open() else {
        return;
    };
    let source = concat!(
        "\u{543e}\u{8f29}\u{306f}\u{732b}\u{3067}\u{3042}\u{308b}\u{3002}",
        "\u{3069}\u{3053}\u{3067}\u{751f}\u{308c}\u{305f}\u{304b}\u{3068}\u{3093}",
        "\u{3068}\u{898b}\u{5f53}\u{304c}\u{3064}\u{304b}\u{306c}\u{3002}",
    );
    let import = |app: &Application, token: &str| {
        invoke(
            app,
            "importArticle",
            json!({
                "requestId": token, "language": "ja",
                "source": {"kind": "text", "text": source}
            }),
        )
        .unwrap()
    };
    let input = |app: &Application, selection: &Value, sequence, key: &str| {
        let response = invoke(
            app,
            "input",
            json!({"selection": selection, "sequence": sequence, "key": key}),
        )
        .unwrap();
        assert_eq!(response["rejected"], false);
    };

    let prior = import(&app, "prior-japanese");
    input(&app, &prior["selection"], 0, "w");
    let before = invoke(&app, "open", prior["selection"].clone()).unwrap();
    let preview = serde_json::to_value(
        app.preview_resource_file(Path::new(&archive), None, None, None)
            .unwrap(),
    )
    .unwrap();
    let installed = invoke(
        &app,
        "commitResourceImport",
        json!({"token": preview["token"], "deleteOriginal": false}),
    )
    .unwrap();
    assert_eq!(installed["revision"], 10);
    assert!(Path::new(&archive).is_file());
    drop(app);

    let root = crate::resource_install::active(&workspace.0)
        .unwrap()
        .unwrap();
    let app = Application::open(&root, &workspace.0).unwrap();
    let prior_after = invoke(&app, "open", prior["selection"].clone()).unwrap();
    assert_eq!(
        prior_after["lesson"]["sentences"],
        before["lesson"]["sentences"]
    );
    assert_eq!(prior_after["checkpoint"], before["checkpoint"]);
    assert_eq!(prior_after["planId"], before["planId"]);

    let original = import(&app, "morphology-japanese");
    let selection = &original["selection"];
    let article_id = original["articleId"].as_str().unwrap();
    let opened = invoke(&app, "open", selection.clone()).unwrap();
    let units = &opened["lesson"]["sentences"][0]["units"];
    assert_eq!(units[0]["text"], "\u{543e}\u{8f29}");
    assert_eq!(units[0]["reading"], "\u{308f}\u{304c}\u{306f}\u{3044}");
    assert_eq!(units[1]["keys"], json!(["ha"]));
    assert_eq!(units[1]["romaji"], "ha");
    assert_eq!(units[1]["pronunciation"], "wa");
    let sentence = &opened["lesson"]["sentences"][1];
    assert_eq!(sentence["units"][2]["text"], "\u{751f}\u{308c}");
    assert_eq!(sentence["units"][2]["keys"], json!(["umare"]));
    assert_eq!(sentence["units"][8]["keys"], json!(["tsuka", "tuka"]));
    assert_eq!(
        opened["lesson"]["sentences"][0]["grammar"][0]["constructionId"],
        "typologue-grammar:ja.topic-wa"
    );
    for (sequence, key) in "wagahaihan".chars().enumerate() {
        input(&app, selection, sequence, &key.to_string());
    }
    {
        let db = app.storage().unwrap();
        let saved = load(&db, article_id, Some(1)).unwrap().unwrap();
        assert_eq!(saved.practice_parse_provenance().2, IPADIC_INPUT_PROFILE);
        saved.validate_transfer("morphology-japanese").unwrap();
    }
    drop(app);

    let Some(app) = workspace.open() else {
        return;
    };
    let reopened = invoke(&app, "open", selection.clone()).unwrap();
    assert_eq!(
        reopened["lesson"]["sentences"],
        opened["lesson"]["sentences"]
    );
    assert_eq!(reopened["planId"], opened["planId"]);
    assert_eq!(reopened["checkpoint"]["sequence"], 10);
    assert_eq!(reopened["checkpoint"]["unit"], 2);
    assert_eq!(reopened["checkpoint"]["typed"], "n");
}

#[test]
#[ignore = "requires a compiled revision-31 starter in TYPOLOGUE_IPADIC_TEST_PACK"]
fn japanese_publisher_sense_order_preserves_earlier_exact_links() {
    let pack = PathBuf::from(std::env::var_os("TYPOLOGUE_IPADIC_TEST_PACK").unwrap());
    let workspace = Workspace::create();
    let app = Application::open(&pack, &workspace.0).unwrap();
    let call = |operation, payload| invoke(&app, operation, payload).unwrap();
    let article = call(
        "importArticle",
        json!({
            "requestId": "japanese-ordered-senses", "language": "ja",
            "source": {"kind": "text", "text": "\u{96fb}\u{8a71}\u{3092}\u{5207}\u{3063}\u{305f}\u{3002}"}
        }),
    );
    let mut selection = article["selection"].clone();
    selection["trackId"] = json!("ja-en");
    let units = call("open", selection.clone())["lesson"]["sentences"][0]["units"].clone();
    let unit = units
        .as_array()
        .unwrap()
        .iter()
        .position(|unit| unit["text"] == "\u{5207}\u{3063}")
        .unwrap();
    let lookup = call(
        "lookup",
        json!({"selection": selection, "sentence": 0, "unit": unit}),
    );
    let ids: Vec<_> = lookup
        .as_array()
        .unwrap()
        .iter()
        .map(|sense| sense["entry"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            "1384830:1",
            "1384830:2",
            "1384830:3",
            "1384830:4",
            "1384830:5",
            "1384830:6"
        ]
    );
    let old_link = call(
        "getPersonalItem",
        json!({
            "kind": "word", "selection": selection, "sentence": 0, "unit": unit,
            "sense": {"source": "jmdict", "entry": "1384830:10"}
        }),
    );
    assert_eq!(old_link["anchors"][0]["units"], json!([unit, unit + 1]));
    assert_eq!(old_link["wordOccurrence"]["form"], units[unit]["text"]);
    assert_eq!(
        old_link["wordOccurrence"]["typingHint"]["keys"],
        units[unit]["keys"]
    );
}

#[test]
#[ignore = "requires a compiled revision-34 pack in TYPOLOGUE_IPADIC_TEST_PACK"]
fn japanese_directions_prioritize_the_attested_sense() {
    let pack = PathBuf::from(std::env::var_os("TYPOLOGUE_IPADIC_TEST_PACK").unwrap());
    let workspace = Workspace::create();
    let app = Application::open(&pack, &workspace.0).unwrap();
    let call = |operation, payload| invoke(&app, operation, payload).unwrap();
    for (id, object, expected, alternative) in [
        ("directions", "\u{9053}", "1591110:3", "1591110:1"),
        ("sound", "\u{97f3}", "1591110:1", "1591110:3"),
    ] {
        let text = format!(
            "\u{99c5}\u{3067}{object}\u{3092}\u{805e}\u{304b}\u{306a}\u{304b}\u{3063}\u{305f}\u{3002}"
        );
        let article = call(
            "importArticle",
            json!({"requestId": id, "language": "ja", "source": {"kind": "text", "text": text}}),
        );
        let mut selection = article["selection"].clone();
        let opened = call("open", selection.clone());
        let sentence = &opened["lesson"]["sentences"][0];
        assert_eq!(sentence["text"], text);
        let unit = sentence["units"]
            .as_array()
            .unwrap()
            .iter()
            .position(|unit| unit["text"] == "\u{805e}\u{304b}")
            .unwrap();
        assert_eq!(sentence["units"][unit]["keys"], json!(["kika"]));
        for (track, publisher) in [("ja-en", "jmdict"), ("ja-zh-CN", "tomoshi")] {
            selection["trackId"] = json!(track);
            let lookup = call(
                "lookup",
                json!({"selection": selection, "sentence": 0, "unit": unit}),
            );
            assert_eq!(lookup[0]["source"], publisher);
            assert_eq!(lookup[0]["entry"], expected);
            assert!(
                lookup
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|sense| sense["source"] == publisher && sense["entry"] == alternative)
            );
        }
    }
}

#[test]
#[ignore = "requires the revision-10 starter directory in TYPOLOGUE_IPADIC_TEST_PACK"]
fn japanese_inflections_share_dictionary_senses_and_original_anchors() {
    let pack = PathBuf::from(std::env::var_os("TYPOLOGUE_IPADIC_TEST_PACK").unwrap());
    let workspace = Workspace::create();
    let app = Application::open(&pack, &workspace.0).unwrap();
    let source = "\u{3069}\u{3053}\u{3067}\u{751f}\u{308c}\u{305f}\u{304b}\u{3068}\u{3093}\u{3068}\u{898b}\u{5f53}\u{304c}\u{3064}\u{304b}\u{306c}\u{3002}\u{3060}\u{304b}\u{3089}\u{3069}\u{3093}\u{306a}\u{4eba}\u{9593}\u{3067}\u{3082}\u{751f}\u{308c}\u{308b}\u{3068}\u{304d}\u{306f}\u{5fc5}\u{305a}\u{8d64}\u{88f8}\u{3067}\u{3042}\u{308b}\u{3002}\u{3084}\u{306f}\u{308a}\u{8ab0}\u{3082}\u{6765}\u{3066}\u{304f}\u{308c}\u{306a}\u{3044}\u{3002}";
    let imported = invoke(
        &app,
        "importArticle",
        json!({
            "requestId": "japanese-lexical-source",
            "language": "ja",
            "source": {"kind": "text", "text": source}
        }),
    )
    .unwrap();
    let selection = &imported["selection"];
    let lookup = |app: &Application, track: &Value, sentence, unit| {
        invoke(
            app,
            "lookup",
            json!({"selection": track, "sentence": sentence, "unit": unit}),
        )
        .unwrap()
    };
    for (track, dictionary) in [("ja-zh-CN", "tomoshi"), ("ja-en", "jmdict")] {
        let mut address = selection.clone();
        address["trackId"] = json!(track);
        let born = lookup(&app, &address, 0, 2);
        let lemma = lookup(&app, &address, 1, 4);
        assert_eq!(born, lemma);
        assert_eq!(born[0]["headword"], "\u{751f}\u{308c}\u{308b}");
        assert_eq!(born[0]["reading"], "\u{3046}\u{307e}\u{308c}\u{308b}");
        assert_eq!(born[0]["source"], dictionary);
        assert_eq!(born[0]["entry"], "1378690:1");
    }
    let opened = invoke(&app, "beginPractice", json!({
        "selection": selection, "sessionId": "word-form-direct", "inputProfile": {"lenient": false}
    })).unwrap();
    let sentences = opened["lesson"]["sentences"].as_array().unwrap();
    let birth = &sentences[0]["units"][2];
    assert_eq!(birth["text"], "\u{751f}\u{308c}");
    assert_eq!(birth["keys"], json!(["umare"]));
    assert_eq!(
        birth["japaneseLexical"]["conjugationType"],
        "\u{4e00}\u{6bb5}"
    );
    assert_eq!(
        birth["japaneseLexical"]["conjugationForm"],
        "\u{9023}\u{7528}\u{5f62}"
    );
    assert_eq!(
        birth["japaneseLexical"]["lemmaReadings"],
        json!(["\u{3046}\u{307e}\u{308c}\u{308b}"])
    );
    let come = sentences[2]["units"]
        .as_array()
        .unwrap()
        .iter()
        .position(|unit| unit["text"] == "\u{6765}")
        .unwrap();
    let coming = lookup(&app, selection, 2, come);
    assert_eq!(coming[0]["headword"], "\u{6765}\u{308b}");
    assert!(
        coming
            .as_array()
            .unwrap()
            .iter()
            .all(|sense| sense["reading"] == "\u{304f}\u{308b}"),
        "{coming}"
    );

    let review = invoke(&app, "reviewVocabulary", selection.clone()).unwrap();
    let birth_word = review
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["sense"]["entry"] == "1378690:1")
        .unwrap();
    assert_eq!(birth_word["occurrences"], json!([[0, 2], [1, 4]]));

    let cards = invoke(
        &app,
        "contextualSentenceCards",
        json!({"selection": selection, "reference": "zh-CN", "sentence": 0}),
    )
    .unwrap();
    let card = cards[0]["words"]
        .as_array()
        .unwrap()
        .iter()
        .find(|card| card["unit"] == 2)
        .unwrap();
    assert_eq!(card["surface"], "\u{751f}\u{308c}");
    assert_eq!(card["span"], json!([2, 3]));
    assert_eq!(card["senses"][0]["entry"], "1378690:1");

    let target = |sentence, unit| {
        json!({
            "kind": "word", "selection": selection, "sentence": sentence, "unit": unit,
            "sense": {"source": "tomoshi", "entry": "1378690:1"}
        })
    };
    let item = invoke(&app, "getPersonalItem", target(0, 2)).unwrap();
    assert_eq!(item["snapshot"]["label"], "\u{751f}\u{308c}\u{308b}");
    assert_eq!(
        item["snapshot"]["reading"],
        "\u{3046}\u{307e}\u{308c}\u{308b}"
    );
    assert_eq!(item["snapshot"]["keys"], json!(["umareru"]));
    assert_eq!(item["anchors"].as_array().unwrap().len(), 2);
    let observed = &item["wordOccurrence"];
    assert_eq!(observed["form"], "\u{751f}\u{308c}");
    assert_eq!(observed["reading"], "\u{3046}\u{307e}\u{308c}");
    assert_eq!(observed["anchorId"], item["anchors"][0]["id"]);
    assert_eq!(observed["planId"], opened["planId"]);
    assert_eq!(observed["typingHint"]["keys"], json!(["umare"]));
    assert_eq!(observed["typingHint"]["profile"]["lenient"], false);
    assert_eq!(item["snapshot"]["classifications"]["source"], "tomoshi");
    assert!(
        item["snapshot"]["classifications"]["tags"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tag| tag["axis"] == "partOfSpeech" && tag["value"] == "verb")
    );
    invoke(&app, "editPersonalItem", json!({
        "target": target(0, 2), "expectedVersion": item["version"], "mutationId": "favorite-lemma",
        "action": "setFavorite", "favorite": true
    })).unwrap();
    let same = invoke(&app, "getPersonalItem", target(1, 4)).unwrap();
    assert_eq!(same["id"], item["id"]);
    assert_eq!(same["favorite"], true);
    assert_eq!(same["wordOccurrence"]["form"], "\u{751f}\u{308c}\u{308b}");
    assert_eq!(same["snapshot"]["wordForm"]["form"], "\u{751f}\u{308c}");

    let ime = invoke(&app, "beginPractice", json!({
        "selection": selection, "sessionId": "word-form-ime",
        "inputProfile": {"mode": "japaneseIme"},
        "replace": {"sessionId": "word-form-direct", "expectedVersion": opened["checkpoint"]["sequence"]}
    })).unwrap();
    let live = invoke(&app, "getPersonalItem", target(0, 2)).unwrap();
    assert_eq!(
        live["wordOccurrence"]["typingHint"]["keys"],
        json!(["\u{751f}\u{308c}"])
    );
    assert_eq!(
        live["wordOccurrence"]["typingHint"]["profile"]["mode"],
        "japaneseIme"
    );
    assert_eq!(live["wordOccurrence"]["planId"], ime["planId"]);
    let mut archived_target = target(0, 2);
    archived_target["sessionId"] = json!("word-form-direct");
    let archived = invoke(&app, "getPersonalItem", archived_target.clone()).unwrap();
    assert_eq!(archived["wordOccurrence"], *observed);
    assert_eq!(
        archived["snapshot"]["wordForm"],
        item["snapshot"]["wordForm"]
    );
    let other_selection =
        json!({"trackId":"ja-zh-CN", "lessonId":"soseki-cat-opening", "revision":1});
    let bad = json!({"kind":"word", "selection":other_selection, "sessionId":"word-form-direct", "sentence":0, "unit":0});
    assert_eq!(
        invoke(&app, "getPersonalItem", bad).unwrap_err().code,
        "version_conflict"
    );

    let legacy = invoke(
        &app,
        "importArticle",
        json!({
            "requestId": "previous-japanese-profile", "language": "ja",
            "source": {"kind": "text", "text": source}
        }),
    )
    .unwrap();
    let article_id = legacy["articleId"].as_str().unwrap();
    let selection = &legacy["selection"];
    {
        let db = app.storage().unwrap();
        let mut record = load(&db, article_id, Some(1)).unwrap().unwrap();
        record.input_profile = IPADIC_READING_PROFILE.into();
        for sentence in &mut record.lesson.sentences {
            for unit in &mut sentence.units {
                unit.japanese_lexical = None;
            }
        }
        db.execute(
            "UPDATE imported_article_revisions SET record = ?1 WHERE article = ?2 AND revision = 1",
            params![serde_json::to_string(&record).unwrap(), article_id],
        )
        .unwrap();
    }
    drop(app);
    let Some(app) = workspace.open() else {
        return;
    };
    invoke(
        &app,
        "input",
        json!({"selection": selection, "sequence": 0, "key": "d"}),
    )
    .unwrap();
    let before = invoke(&app, "open", selection.clone()).unwrap();

    drop(app);
    let app = Application::open(&pack, &workspace.0).unwrap();
    let after = invoke(&app, "open", selection.clone()).unwrap();
    assert_eq!(after["checkpoint"], before["checkpoint"]);
    assert_eq!(after["planId"], before["planId"]);
    assert_eq!(after["session"]["parseId"], before["session"]["parseId"]);
    assert_eq!(lookup(&app, selection, 0, 2)[0]["entry"], "1378690:1");
    let stored = load(&app.storage().unwrap(), article_id, Some(1))
        .unwrap()
        .unwrap();
    assert_eq!(stored.input_profile, IPADIC_READING_PROFILE);
    assert!(
        stored.lesson.sentences[0].units[2]
            .japanese_lexical
            .is_none()
    );
}

#[test]
#[ignore = "requires a compiled pack archive in TYPOLOGUE_GRAMMAR_TEST_ARCHIVE"]
fn published_grammar_preserves_source_and_practice_across_installation() {
    const CATALOG: &str = "typologue-japanese-constructions";
    let archive = PathBuf::from(std::env::var_os("TYPOLOGUE_GRAMMAR_TEST_ARCHIVE").unwrap());
    let workspace = Workspace::create();
    let Some(app) = workspace.open() else {
        return;
    };
    let source = "\u{3069}\u{3053}\u{3067}\u{751f}\u{308c}\u{305f}\u{304b}\u{3068}\u{3093}\u{3068}\u{898b}\u{5f53}\u{304c}\u{3064}\u{304b}\u{306c}\u{3002}\u{3084}\u{306f}\u{308a}\u{8ab0}\u{3082}\u{6765}\u{3066}\u{304f}\u{308c}\u{306a}\u{3044}\u{3002}";
    let import = |app: &Application, token| {
        invoke(
            app,
            "importArticle",
            json!({
                "requestId": token, "language": "ja", "source": {"kind": "text", "text": source}
            }),
        )
        .unwrap()
    };
    let earlier = import(&app, "earlier-japanese-grammar");
    invoke(
        &app,
        "input",
        json!({
            "selection": earlier["selection"], "sequence": 0, "key": "d"
        }),
    )
    .unwrap();
    let before = invoke(&app, "open", earlier["selection"].clone()).unwrap();
    let preview = serde_json::to_value(
        app.preview_resource_file(&archive, None, None, None)
            .unwrap(),
    )
    .unwrap();
    invoke(
        &app,
        "commitResourceImport",
        json!({
            "token": preview["token"], "deleteOriginal": false
        }),
    )
    .unwrap();
    drop(app);

    let root = crate::resource_install::active(&workspace.0)
        .unwrap()
        .unwrap();
    let app = Application::open(&root, &workspace.0).unwrap();
    let after = invoke(&app, "open", earlier["selection"].clone()).unwrap();
    for key in ["checkpoint", "planId"] {
        assert_eq!(after[key], before[key], "{key}");
    }
    assert_eq!(
        after["lesson"]["sentences"][0]["units"],
        before["lesson"]["sentences"][0]["units"]
    );

    let fresh = import(&app, "japanese-grammar-source");
    let selection = &fresh["selection"];
    let study = invoke(&app, "open", selection.clone()).unwrap();
    let at = |sentence: &Value, id: &str| {
        sentence["grammar"]
            .as_array()
            .unwrap()
            .iter()
            .position(|grammar| {
                grammar["source"] == CATALOG && grammar["evidence"]["entryId"] == id
            })
            .unwrap_or_else(|| panic!("missing {id} in {sentence}"))
    };
    let anchored = |sentence: &Value, point: usize| {
        let span = &sentence["grammar"][point]["anchor"];
        let start = span[0].as_u64().unwrap() as usize;
        let end = span[1].as_u64().unwrap() as usize;
        sentence["units"].as_array().unwrap()[start..end]
            .iter()
            .map(|unit| unit["text"].as_str().unwrap())
            .collect::<String>()
    };
    let first = &study["lesson"]["sentences"][0];
    let second = &study["lesson"]["sentences"][1];
    let past = at(first, "past-ta");
    assert_eq!(anchored(first, past), "\u{751f}\u{308c}\u{305f}");
    assert_eq!(
        anchored(first, at(first, "negative-nai")),
        "\u{3064}\u{304b}\u{306c}"
    );
    assert_eq!(
        anchored(second, at(second, "connective-te")),
        "\u{6765}\u{3066}"
    );
    assert_eq!(
        anchored(second, at(second, "benefactive-te-kureru")),
        "\u{6765}\u{3066}\u{304f}\u{308c}"
    );
    assert_eq!(
        anchored(second, at(second, "negative-nai")),
        "\u{304f}\u{308c}\u{306a}\u{3044}"
    );
    let cards = invoke(
        &app,
        "contextualSentenceCards",
        json!({
            "selection": selection, "reference": "en", "sentence": 0
        }),
    )
    .unwrap();
    assert_eq!(
        cards[0]["grammar"][past]["evidence"],
        first["grammar"][past]["evidence"]
    );
    assert!(
        cards[0]["grammar"][past]["explanation"]
            .as_str()
            .unwrap()
            .contains("past or completed")
    );
    let target = json!({"kind": "grammar", "selection": selection, "sentence": 0, "point": past});
    let item = invoke(&app, "getPersonalItem", target.clone()).unwrap();
    assert_eq!(item["snapshot"]["evidence"]["edition"], "Edition 1");
    assert_eq!(item["snapshot"]["evidence"]["locator"], "past-ta");
    invoke(&app, "editPersonalItem", json!({
        "target": target, "expectedVersion": item["version"], "mutationId": "save-japanese-grammar",
        "action": "setFavorite", "favorite": true,
    })).unwrap();
    let origin = invoke(
        &app,
        "getPersonalSource",
        json!({
            "target": target, "anchorId": item["anchors"][0]["id"]
        }),
    )
    .unwrap();
    assert_eq!(origin["excerpt"], first["text"]);
    assert_eq!(
        item["anchors"][0]["units"],
        first["grammar"][past]["anchor"]
    );

    let portion = invoke(&app, "beginWorkPortion", json!({
        "trackId": "ja-zh-CN", "workId": "soseki-i-am-a-cat", "revision": 1, "start": 2, "end": 3
    })).unwrap();
    let bundled = invoke(&app, "open", portion).unwrap();
    let excerpt = &bundled["lesson"]["sentences"][0];
    assert_eq!(
        anchored(excerpt, at(excerpt, "past-ta")),
        "\u{751f}\u{308c}\u{305f}"
    );
    assert!(excerpt["units"][2]["japaneseLexical"].is_null());
    drop(app);

    let app = Application::open(&root, &workspace.0).unwrap();
    let restored = invoke(&app, "getPersonalItem", target).unwrap();
    assert_eq!(restored["id"], item["id"]);
    assert_eq!(restored["favorite"], true);
    assert_eq!(restored["anchors"][0]["available"], true);
}

#[test]
#[ignore = "requires a compiled revision-16 starter in TYPOLOGUE_EXPRESSIONS_TEST_PACK"]
fn published_requests_preserve_favorite_identity_and_exact_occurrences() {
    const CATALOG: &str = "typologue-japanese-expressions";
    let pack = PathBuf::from(std::env::var_os("TYPOLOGUE_EXPRESSIONS_TEST_PACK").unwrap());
    let workspace = Workspace::create();
    let app = Application::open(&pack, &workspace.0).unwrap();
    let call = |operation, payload| invoke(&app, operation, payload).unwrap();
    let source = "\u{3053}\u{308c}\u{3092}\u{304f}\u{3060}\u{3055}\u{3044}\u{3002}\u{3061}\u{3087}\u{3063}\u{3068}\u{3001}\u{624b}\u{4f1d}\u{3063}\u{3066}\u{304f}\u{3060}\u{3055}\u{3044}\u{3002}\u{3042}\u{308a}\u{304c}\u{3068}\u{3046}\u{3054}\u{3056}\u{3044}\u{307e}\u{3059}\u{3002}";
    let article = call(
        "importArticle",
        json!({
            "requestId": "published-request-identities", "language": "ja", "source": {"kind": "text", "text": source}
        }),
    );
    let selection = &article["selection"];
    let study = call("open", selection.clone());
    let sentences = study["lesson"]["sentences"].as_array().unwrap();
    let point = sentences[0]["grammar"]
        .as_array()
        .unwrap()
        .iter()
        .position(|entry| entry["constructionId"] == format!("{CATALOG}:request-wo-kudasai"))
        .unwrap();
    let target = json!({"kind": "grammar", "selection": selection, "sentence": 0, "point": point});
    let item = call("getPersonalItem", target.clone());
    let favorite = call(
        "editPersonalItem",
        json!({
            "target": target, "action": "setFavorite", "favorite": true,
            "expectedVersion": item["version"], "mutationId": "favorite-published-request"
        }),
    );
    let relations = |target| {
        call(
            "listRelatedExpressions",
            json!({"kind": "personal", "target": target}),
        )
    };
    let observed = relations(target);
    assert_eq!(
        relations(json!({"kind": "saved", "id": favorite["itemId"]})),
        observed
    );
    assert_eq!(
        item["snapshot"]["evidence"]["url"],
        observed["construction"]["evidence"]["url"]
    );
    assert!(
        item["snapshot"]["evidence"]["url"]
            .as_str()
            .unwrap()
            .contains("a1.marugotoweb.jp")
    );

    let edge = &observed["links"][0];
    assert_eq!(edge["kind"], "requestContrast");
    assert_eq!(
        edge["construction"]["entryId"],
        format!("{CATALOG}:request-te-kudasai")
    );
    let next = call(
        "listRelatedExpressions",
        json!({
            "kind": "construction", "entryId": edge["construction"]["entryId"],
            "trackId": observed["trackId"], "origin": selection,
        }),
    );
    assert_eq!(next["links"][0]["construction"], observed["construction"]);
    assert_eq!(
        next["occurrence"]["anchor"]["excerpt"],
        sentences[1]["text"]
    );
    assert_eq!(next["occurrence"]["target"]["selection"], *selection);
    let fixed = call(
        "listArticleElements",
        json!({
            "selection": selection, "kind": "grammar", "expressionsOnly": true
        }),
    );
    let fixed = fixed["choices"].as_array().unwrap();
    assert_eq!(fixed.len(), 1);
    assert_eq!(
        fixed[0]["label"],
        "\u{3042}\u{308a}\u{304c}\u{3068}\u{3046}\u{3054}\u{3056}\u{3044}\u{307e}\u{3059}"
    );
}

#[test]
#[ignore = "requires a compiled revision-31 starter in TYPOLOGUE_KOREAN_EXPRESSIONS_TEST_PACK"]
fn korean_auxiliaries_keep_source_anchors_and_review_links() {
    let pack = PathBuf::from(std::env::var_os("TYPOLOGUE_KOREAN_EXPRESSIONS_TEST_PACK").unwrap());
    let workspace = Workspace::create();
    let app = Application::open(&pack, &workspace.0).unwrap();
    let call = |operation, payload| invoke(&app, operation, payload).unwrap();
    let article = call(
        "importArticle",
        json!({
            "requestId": "korean-auxiliary-constructions", "language": "ko",
            "source": {"kind": "text", "text": concat!(
                "\u{b458}\u{c740} \u{c11c}\u{b85c}\u{ac00} \u{b2e4}\u{b984}\u{c744} \u{c778}\u{c815}\u{d558}\u{ace0} \u{c2f6}\u{c9c0} \u{c54a}\u{c558}\u{b2e4}. ",
                "\u{c2b9}\u{addc}\u{b294} \u{c774}\u{ac00} \u{c544}\u{d30c} \u{bc25}\u{c744} \u{c81c}\u{b300}\u{b85c} \u{ba39}\u{c9c0} \u{babb}\u{d588}\u{b2e4}. ",
                "\u{b0a8}\u{c758} \u{c77c}\u{c5d0} \u{cc38}\u{acac}\u{d558}\u{c9c0} \u{b9c8}\u{c138}\u{c694}. ",
                "\u{ac08}\u{ae4c} \u{c2f6}\u{b2e4}."
            )}
        }),
    );
    let selection = &article["selection"];
    let study = call("open", selection.clone());
    let sentences = study["lesson"]["sentences"].as_array().unwrap();
    let identity = |entry: &str| format!("typologue-korean-expressions:{entry}");
    let points = |sentence: usize| sentences[sentence]["grammar"].as_array().unwrap();
    let point_for = |sentence, id| {
        points(sentence)
            .iter()
            .position(|point| point["constructionId"] == identity(id))
            .unwrap()
    };
    let desire = point_for(0, "desire-go-sipda");
    let negative = point_for(0, "negation-ji-anta");
    let inability = point_for(1, "inability-ji-motada");
    let prohibition = point_for(2, "prohibition-ji-malda");
    for (sentence, point, matched, source_id) in [
        (
            0,
            desire,
            "\u{c778}\u{c815}\u{d558}\u{ace0} \u{c2f6}\u{c9c0}",
            "75269",
        ),
        (
            0,
            negative,
            "\u{c2f6}\u{c9c0} \u{c54a}\u{c558}\u{b2e4}",
            "72587",
        ),
        (
            1,
            inability,
            "\u{ba39}\u{c9c0} \u{babb}\u{d588}\u{b2e4}",
            "72585",
        ),
        (
            2,
            prohibition,
            "\u{cc38}\u{acac}\u{d558}\u{c9c0} \u{b9c8}\u{c138}\u{c694}",
            "72584",
        ),
    ] {
        let card = &points(sentence)[point];
        let anchor = card["anchor"].as_array().unwrap();
        let start = anchor[0].as_u64().unwrap() as usize;
        let end = anchor[1].as_u64().unwrap() as usize;
        let actual: String = sentences[sentence]["units"].as_array().unwrap()[start..end]
            .iter()
            .map(|unit| unit["text"].as_str().unwrap())
            .collect();
        assert_eq!(actual, matched);
        assert_eq!(card["evidence"]["revision"], 3);
        assert!(
            card["evidence"]["url"]
                .as_str()
                .unwrap()
                .ends_with(source_id)
        );
        assert!(
            card["levelAssignments"]
                .as_array()
                .unwrap()
                .iter()
                .any(|level| level["levelId"] == "foundations" && level["scheme"] == "curriculum")
        );
    }
    assert!(points(3).is_empty());
    let fixed = call(
        "listArticleElements",
        json!({"selection": selection, "kind": "grammar", "expressionsOnly": true}),
    );
    assert_eq!(fixed["choices"], json!([]));

    let target =
        json!({"kind": "grammar", "selection": selection, "sentence": 0, "point": negative});
    let item = call("getPersonalItem", target.clone());
    let saved = call(
        "editPersonalItem",
        json!({"target": target, "expectedVersion": item["version"], "mutationId": "korean-auxiliary-favorite",
            "action": "setFavorite", "favorite": true}),
    );
    let neighborhood = call(
        "listRelatedExpressions",
        json!({"kind": "personal", "target": target}),
    );
    let links = neighborhood["links"].as_array().unwrap();
    assert_eq!(links.len(), 2);
    for (entry, sentence) in [("inability-ji-motada", 1), ("prohibition-ji-malda", 2)] {
        let entry = identity(entry);
        let link = links
            .iter()
            .find(|link| link["construction"]["entryId"] == entry)
            .unwrap();
        assert_eq!(link["kind"], "negationContrast");
        let related = call(
            "listRelatedExpressions",
            json!({"kind": "construction", "entryId": entry, "trackId": neighborhood["trackId"], "origin": selection}),
        );
        assert_eq!(
            related["occurrence"]["anchor"]["excerpt"],
            sentences[sentence]["text"]
        );
        assert_eq!(related["occurrence"]["target"]["selection"], *selection);
    }
    app.shutdown().unwrap();
    let restored = Application::open(&pack, &workspace.0).unwrap();
    assert_eq!(
        invoke(
            &restored,
            "listRelatedExpressions",
            json!({"kind": "personal", "target": {"kind": "saved", "id": saved["itemId"]}})
        )
        .unwrap(),
        neighborhood
    );
}

#[test]
#[ignore = "requires a compiled revision-31 starter in TYPOLOGUE_KOREAN_EXPRESSIONS_TEST_PACK"]
fn korean_desire_resolves_a_surface_collision_without_changing_the_source() {
    let pack = PathBuf::from(std::env::var_os("TYPOLOGUE_KOREAN_EXPRESSIONS_TEST_PACK").unwrap());
    let workspace = Workspace::create();
    let app = Application::open(&pack, &workspace.0).unwrap();
    let call = |operation, payload| invoke(&app, operation, payload).unwrap();
    let source = concat!(
        "\u{bbf8}\u{b098}\u{b294} \u{adf8} \u{cc45}\u{c744} \u{c0ac}\u{ace0} \u{c2f6}\u{c9c0} \u{c54a}\u{c558}\u{b2e4}. ",
        "\u{ad50}\u{d1b5} \u{c0ac}\u{ace0}\u{ac00} \u{b0ac}\u{b2e4}. \u{ad50}\u{d1b5} \u{c0ac}\u{ace0}. ",
        "\u{bc25}\u{c744} \u{ba39}\u{ace0} \u{c2f6}\u{c5b4}\u{c694}."
    );
    let article = call(
        "importArticle",
        json!({"requestId": "korean-desire-word", "language": "ko",
            "source": {"kind": "text", "text": source}}),
    );
    let mut selection = article["selection"].clone();
    selection["trackId"] = json!("ko-en");
    let loaded = || call("loadArticle", json!({"articleId": article["articleId"]}));
    let stored = loaded();
    let study = call("open", selection.clone());
    let lines = study["lesson"]["sentences"].as_array().unwrap();
    let buy = "\u{c0ac}\u{ace0}";
    let eat = "\u{ba39}\u{ace0}";
    let position = |line: usize, surface: &str| {
        lines[line]["units"]
            .as_array()
            .unwrap()
            .iter()
            .position(|unit| unit["text"] == surface)
            .unwrap()
    };
    let (purchase, accident, eating) = (position(0, buy), position(2, buy), position(3, eat));
    let lookup = |sentence, unit| {
        call(
            "lookup",
            json!({"selection": selection, "sentence": sentence, "unit": unit}),
        )
    };
    let purchased = lookup(0, purchase);
    assert_eq!(purchased[0]["entry"], "49419:1");
    assert_eq!(purchased[0]["headword"], "\u{c0ac}\u{b2e4}");
    assert!(
        purchased[0]["gloss"]
            .as_str()
            .unwrap()
            .starts_with("buy; purchase;")
    );
    assert!(
        purchased
            .as_array()
            .unwrap()
            .iter()
            .all(|sense| sense["headword"] == "\u{c0ac}\u{b2e4}")
    );
    assert_eq!(lookup(2, accident)[0]["entry"], "66370:1");
    assert_eq!(lookup(3, eating)[0]["entry"], "58272:1");
    assert_eq!(lines[0]["units"][purchase]["keys"], json!(["tkrh"]));
    assert_eq!(
        lines[0]["units"][purchase],
        stored["lesson"]["sentences"][0]["units"][purchase]
    );

    let cards = call(
        "contextualSentenceCards",
        json!({
            "selection": selection, "reference": "en", "sentence": 0
        }),
    );
    let card = cards[0]["words"]
        .as_array()
        .unwrap()
        .iter()
        .find(|word| word["unit"] == purchase)
        .unwrap();
    assert_eq!(card["surface"], buy);
    assert_eq!(card["span"], json!([purchase, purchase + 1]));
    assert_eq!(card["senses"], purchased);
    let construction = cards[0]["grammar"]
        .as_array()
        .unwrap()
        .iter()
        .find(|point| point["constructionId"] == "typologue-korean-expressions:desire-go-sipda")
        .unwrap();
    assert_eq!(construction["span"], json!([purchase, purchase + 3]));

    let vocabulary = call("reviewVocabulary", selection.clone());
    let occurrences = |entry| {
        vocabulary
            .as_array()
            .unwrap()
            .iter()
            .find(|word| word["sense"]["entry"] == entry)
            .unwrap()["occurrences"]
            .clone()
    };
    assert_eq!(occurrences("49419:1"), json!([[0, purchase]]));
    assert_eq!(occurrences("66370:1"), json!([[2, accident]]));
    let passage = call(
        "getPassageContext",
        json!({
            "selection": selection, "sentence": 0, "units": [purchase, purchase + 1]
        }),
    );
    assert_eq!(passage[0]["span"][1], buy);
    assert_eq!(passage[0]["text"], lines[0]["text"]);

    // Both the corrected sense and an existing link to the surface sense have valid anchors.
    for entry in ["49419:1", "66370:1"] {
        let target = json!({
            "kind": "word", "selection": selection, "sentence": 0, "unit": purchase,
            "sense": {"source": "krdict", "entry": entry}
        });
        let item = call("getPersonalItem", target.clone());
        assert_eq!(item["anchors"][0]["units"], json!([purchase, purchase + 1]));
        assert_eq!(item["anchors"][0]["selection"], selection);
        assert_eq!(item["anchors"][0]["excerpt"], lines[0]["text"]);
        assert_eq!(item["wordOccurrence"]["form"], buy);
        assert_eq!(
            item["wordOccurrence"]["typingHint"]["keys"],
            json!(["tkrh"])
        );
        let saved = call(
            "editPersonalItem",
            json!({
                "target": target, "expectedVersion": item["version"], "mutationId": format!("save-{}", entry.replace(':', "-")),
                "action": "setFavorite", "favorite": true
            }),
        );
        let restored = call(
            "getPersonalItem",
            json!({"kind": "saved", "id": saved["itemId"]}),
        );
        assert_eq!(restored["anchors"][0]["available"], true);
    }
    assert_eq!(loaded()["lesson"], stored["lesson"]);
    let edit = call(
        "importArticle",
        json!({
            "requestId": "korean-desire-title", "language": "ko", "title": "New title",
            "edit": {"articleId": article["articleId"], "expectedRevision": article["revision"]},
            "source": {"kind": "text", "text": source}
        }),
    );
    assert_eq!(edit["revision"], 2);
    assert_eq!(
        call("open", selection.clone())["lesson"]["sentences"],
        study["lesson"]["sentences"]
    );
    assert_eq!(lookup(0, purchase), purchased);

    // Simulate an existing occurrence index built before the anchored lookup was added.
    let other = call(
        "importArticle",
        json!({"requestId": "korean-desire-another", "language": "ko",
            "source": {"kind": "text", "text": "\u{cc45}\u{c744} \u{c0ac}\u{ace0} \u{c2f6}\u{c5b4}\u{c694}."}}),
    );
    let mut other_selection = other["selection"].clone();
    other_selection["trackId"] = json!("ko-en");
    call("open", other_selection.clone());
    let input = call(
        "input",
        json!({"selection": other_selection, "sequence": 0, "key": "c"}),
    );
    assert_eq!(input["rejected"], false);
    let (id, revision) = app.pack.identity();
    app.storage().unwrap().execute(
        "INSERT INTO occurrence_sources(pack, pack_revision, format, article, lesson, revision, track, kind, parse)
         VALUES (?1, ?2, 1, ?3, ?3, 1, 'ko-en', 'word', 'legacy')",
        params![id, revision, other["articleId"].as_str().unwrap()],
    ).unwrap();
    let exact = call(
        "listPersonalOccurrences",
        json!({"target": {
            "kind": "word", "selection": selection, "sentence": 0, "unit": purchase,
            "sense": {"source": "krdict", "entry": "49419:1"}
        }}),
    );
    assert_eq!(exact["items"][0]["target"]["selection"], other_selection);
    assert_eq!(exact["items"][0]["target"]["sense"]["entry"], "49419:1");
    assert_eq!(exact["items"][0]["anchor"]["units"], json!([2, 3]));
}

#[test]
#[ignore = "requires an r32 starter or expanded pack in TYPOLOGUE_KOREAN_EXPRESSIONS_TEST_PACK"]
fn korean_ji_predicates_keep_indexed_surface_readings_and_source_anchors() {
    let pack = PathBuf::from(std::env::var_os("TYPOLOGUE_KOREAN_EXPRESSIONS_TEST_PACK").unwrap());
    let workspace = Workspace::create();
    let app = Application::open(&pack, &workspace.0).unwrap();
    let call = |operation, payload| invoke(&app, operation, payload).unwrap();
    let source = concat!(
        "\u{c9c0}\u{c218}\u{b294} \u{c0ac}\u{acfc}\u{b97c} \u{ba39}\u{c9c0} \u{babb}\u{d588}\u{b2e4}. ",
        "\u{c9c0}\u{c218} \u{c528}, \u{ac00}\u{c9c0} \u{b9c8}\u{c138}\u{c694}. ",
        "\u{c624}\u{b298}\u{c740} \u{cda5}\u{c9c0} \u{c54a}\u{c558}\u{b2e4}. ",
        "\u{d615}\u{d3b8}\u{c774} \u{c88b}\u{c9c0} \u{babb}\u{d588}\u{b2e4}. ",
        "\u{c544}\u{d504}\u{c9c0} \u{b9d0}\u{ace0} \u{d56d}\u{c0c1} \u{ac74}\u{ac15}\u{d558}\u{ac8c} \u{c9c0}\u{b0b4}. ",
        "\u{c18c}\u{c124}\u{c744} \u{c77d}\u{c9c0} \u{c54a}\u{c558}\u{b2e4}. ",
        "\u{c220}\u{c740} \u{b9c8}\u{c2dc}\u{c9c0} \u{b9c8}\u{c138}\u{c694}. ",
        "\u{c9d1}\u{c5d0} \u{ac00}\u{c2dc}\u{c9c0} \u{c54a}\u{c558}\u{b2e4}. ",
        "\u{b450} \u{ac00}\u{c9c0} \u{bc29}\u{bc95}. \u{ac00}\u{c9c0}, \u{b9c8}\u{c138}\u{c694}. ",
        "\u{ba39}\u{c9c0} \u{d55c} \u{c7a5}."
    );
    let article = call(
        "importArticle",
        json!({"requestId": "korean-ji-words", "language": "ko",
            "source": {"kind": "text", "text": source}}),
    );
    let mut selection = article["selection"].clone();
    selection["trackId"] = json!("ko-en");
    let load = || call("loadArticle", json!({"articleId": article["articleId"]}));
    let stored = load();
    let study = call("open", selection.clone());
    let lines = study["lesson"]["sentences"].as_array().unwrap();
    let lookup = |sentence, unit| {
        call(
            "lookup",
            json!({"selection": selection, "sentence": sentence, "unit": unit}),
        )
    };
    let cases = [
        (
            4,
            "inability-ji-motada",
            "58272:1",
            "\u{ba39}\u{b2e4}",
            "ajrwl",
        ),
        (
            5,
            "prohibition-ji-malda",
            "27500:1",
            "\u{ac00}\u{b2e4}",
            "rkwl",
        ),
        (
            2,
            "negation-ji-anta",
            "72146:2",
            "\u{cda5}\u{b2e4}",
            "cnqwl",
        ),
        (
            2,
            "inability-ji-motada",
            "79033:1",
            "\u{c88b}\u{b2e4}",
            "whgwl",
        ),
        (
            0,
            "prohibition-ji-malda",
            "62239:1",
            "\u{c544}\u{d504}\u{b2e4}",
            "dkvmwl",
        ),
        (
            2,
            "negation-ji-anta",
            "68752:1",
            "\u{c77d}\u{b2e4}",
            "dlfrwl",
        ),
        (
            2,
            "prohibition-ji-malda",
            "64682:1",
            "\u{b9c8}\u{c2dc}\u{b2e4}",
            "aktlwl",
        ),
    ];
    let vocabulary = call("reviewVocabulary", selection.clone());
    for (line, (unit, construction, entry, lemma, keys)) in cases.into_iter().enumerate() {
        let senses = lookup(line, unit);
        assert_eq!(senses[0]["entry"], entry, "{}", lines[line]["text"]);
        assert_eq!(senses[0]["headword"], lemma);
        assert_eq!(senses[0]["source"], "krdict");
        assert!(
            senses
                .as_array()
                .unwrap()
                .iter()
                .all(|sense| sense["headword"] == lemma)
        );
        assert_eq!(lines[line]["units"][unit]["keys"], json!([keys]));
        assert_eq!(
            lines[line]["units"][unit],
            stored["lesson"]["sentences"][line]["units"][unit]
        );
        let cards = call(
            "contextualSentenceCards",
            json!({
                "selection": selection, "reference": "en", "sentence": line
            }),
        );
        let card = cards[0]["words"]
            .as_array()
            .unwrap()
            .iter()
            .find(|word| word["unit"] == unit)
            .unwrap();
        assert_eq!(card["surface"], lines[line]["units"][unit]["text"]);
        assert_eq!(card["span"], json!([unit, unit + 1]));
        assert_eq!(card["senses"], senses);
        let grammar = cards[0]["grammar"]
            .as_array()
            .unwrap()
            .iter()
            .find(|point| {
                point["constructionId"] == format!("typologue-korean-expressions:{construction}")
            })
            .unwrap();
        assert_eq!(grammar["span"], json!([unit, unit + 3]));
        let reviewed = vocabulary
            .as_array()
            .unwrap()
            .iter()
            .find(|word| word["sense"]["entry"] == entry)
            .unwrap();
        assert_eq!(reviewed["occurrences"], json!([[line, unit]]));
    }
    assert_eq!(lookup(5, 2)[0]["reading"], "\u{c775}\u{cc0c}");
    assert!(
        lookup(0, 2)
            .as_array()
            .unwrap()
            .iter()
            .any(|sense| sense["entry"] == "66371:1")
    );
    assert_eq!(
        lookup(7, 2),
        json!([]),
        "an honorific is not the unrelated lexical predicate"
    );
    for (line, unit) in [(8, 2), (9, 0)] {
        let senses = lookup(line, unit);
        assert!(
            senses
                .as_array()
                .unwrap()
                .iter()
                .any(|sense| sense["entry"] == "59921:1")
        );
        assert!(
            senses
                .as_array()
                .unwrap()
                .iter()
                .all(|sense| sense["headword"] == "\u{ac00}\u{c9c0}")
        );
    }
    let raw_paper = lookup(10, 0);
    assert!(
        raw_paper
            .as_array()
            .unwrap()
            .iter()
            .all(|sense| sense["entry"] == "54828:1")
    );
    if raw_paper
        .as_array()
        .is_some_and(|senses| !senses.is_empty())
    {
        assert!(
            lookup(0, 4)
                .as_array()
                .unwrap()
                .iter()
                .any(|sense| sense["entry"] == "15983:1"),
            "the advanced homograph remains an alternative in the expanded pack"
        );
    }
    assert_eq!(load()["lesson"], stored["lesson"]);

    let prior_target = json!({
        "kind": "word", "selection": selection, "sentence": 1, "unit": 5,
        "sense": {"source": "krdict", "entry": "59921:1"}
    });
    let prior = call("getPersonalItem", prior_target.clone());
    let saved = call(
        "editPersonalItem",
        json!({
            "target": prior_target, "expectedVersion": prior["version"], "mutationId": "save-old-korean-noun",
            "action": "setFavorite", "favorite": true
        }),
    );
    let saved = call(
        "getPersonalItem",
        json!({"kind": "saved", "id": saved["itemId"]}),
    );
    assert_eq!(saved["anchors"][0]["units"], json!([5, 6]));
    assert_eq!(saved["anchors"][0]["available"], true);
    assert_eq!(saved["anchors"][0]["selection"], selection);

    let other = call(
        "importArticle",
        json!({
            "requestId": "korean-ji-other-source", "language": "ko",
            "source": {"kind": "text", "text": "\u{bc25}\u{c744} \u{ba39}\u{c9c0} \u{babb}\u{d588}\u{b2e4}."}
        }),
    );
    let mut other_selection = other["selection"].clone();
    other_selection["trackId"] = json!("ko-en");
    call("open", other_selection.clone());
    let input = call(
        "input",
        json!({"selection": other_selection, "sequence": 0, "key": "q"}),
    );
    assert_eq!(input["rejected"], false);
    let (id, revision) = app.pack.identity();
    app.storage().unwrap().execute(
        "INSERT INTO occurrence_sources(pack, pack_revision, format, article, lesson, revision, track, kind, parse)
         VALUES (?1, ?2, 2, ?3, ?3, 1, 'ko-en', 'word', 'legacy')",
        params![id, revision, other["articleId"].as_str().unwrap()],
    ).unwrap();
    let occurrences = call(
        "listPersonalOccurrences",
        json!({"target": {
            "kind": "word", "selection": selection, "sentence": 0, "unit": 4,
            "sense": {"source": "krdict", "entry": "58272:1"}
        }}),
    );
    let found = &occurrences["items"][0];
    assert_eq!(found["target"]["selection"], other_selection);
    assert_eq!(found["target"]["sense"]["entry"], "58272:1");
    assert_eq!(found["anchor"]["units"], json!([2, 3]));
}

#[test]
#[ignore = "requires an r32 starter or expanded pack in TYPOLOGUE_KOREAN_EXPRESSIONS_TEST_PACK"]
fn korean_object_particles_keep_exact_senses_and_original_source_units() {
    struct EchoSpeech;
    impl crate::platform::Platform for EchoSpeech {
        fn name(&self) -> &'static str {
            "test-korean-speech"
        }

        fn voice(&self, clip: Vec<u8>) -> Result<Vec<u8>> {
            Ok(clip)
        }

        fn native_speech_available(&self, language: &str) -> bool {
            language == "ko"
        }

        fn synthesize_speech(&self, _language: &str, text: &str) -> Result<Vec<u8>> {
            Ok(text.as_bytes().to_vec())
        }
    }

    let pack = PathBuf::from(std::env::var_os("TYPOLOGUE_KOREAN_EXPRESSIONS_TEST_PACK").unwrap());
    let workspace = Workspace::create();
    let platform = std::sync::Arc::new(EchoSpeech);
    let app = Application::open_with_platform(&pack, &workspace.0, platform).unwrap();
    let call = |operation, payload| invoke(&app, operation, payload).unwrap();
    let text = concat!(
        "\u{c9c0}\u{c218}\u{b294} \u{c0ac}\u{acfc}\u{b97c} \u{ba39}\u{c9c0} \u{babb}\u{d588}\u{b2e4}. ",
        "\u{cc45}\u{c744} \u{c77d}\u{c5c8}\u{b2e4}. ",
        "\u{c0ac}\u{acfc}\u{c744} \u{c9d1}\u{b97c} \u{ba39}\u{b2e4}\u{b97c}. ",
        "\u{ac89}\u{c744} \u{b9cc}\u{c84c}\u{b2e4}. ",
        "\u{aca8}\u{b97c} \u{b0b4}\u{b2e4}. ",
        "\u{b098}\u{b97c} \u{bd10}. ",
        "\u{d558}\u{b098}\u{b97c} \u{bc1b}\u{c558}\u{b2e4}."
    );
    let article = call(
        "importArticle",
        json!({"requestId": "korean-object-particles", "language": "ko",
        "source": {"kind": "text", "text": text}}),
    );
    let mut selection = article["selection"].clone();
    selection["trackId"] = json!("ko-en");
    let load = || call("loadArticle", json!({"articleId": article["articleId"]}));
    let stored = load();
    let study = call("open", selection.clone());
    let lookup = |sentence, unit| {
        call(
            "lookup",
            json!({"selection": selection, "sentence": sentence, "unit": unit}),
        )
    };
    let apple = "\u{c0ac}\u{acfc}";
    let raw = "\u{c0ac}\u{acfc}\u{b97c}";
    let expanded = app.pack.identity().0 == "typologue-expanded";
    let seen = lookup(0, 2);
    let expected = if expanded {
        vec!["15830:1", "66371:1"]
    } else {
        vec!["66371:1"]
    };
    assert_eq!(
        seen.as_array()
            .unwrap()
            .iter()
            .map(|sense| sense["entry"].as_str().unwrap())
            .collect::<Vec<_>>(),
        expected
    );
    assert!(
        seen.as_array()
            .unwrap()
            .iter()
            .all(|sense| sense["headword"] == apple)
    );
    assert_eq!(lookup(1, 0)[0]["entry"], "71468:1");
    for unit in [0, 2, 4] {
        assert_eq!(lookup(2, unit), json!([]));
    }
    let exact = lookup(3, 0);
    assert_eq!(exact[0]["entry"], "31329:1");
    assert_eq!(exact[0]["reading"], "\u{ac70}\u{d2c0}");
    if expanded {
        assert_eq!(lookup(4, 0)[0]["entry"], "28466:1");
    }
    let pronoun = lookup(5, 0);
    assert_eq!(pronoun.as_array().unwrap().len(), 1);
    assert_eq!(pronoun[0]["entry"], "60931:1");
    assert_eq!(lookup(6, 0)[0]["entry"], "20279:1");

    let cards = call(
        "contextualSentenceCards",
        json!({"selection": selection, "reference": "en", "sentence": 0}),
    );
    let card = cards[0]["words"]
        .as_array()
        .unwrap()
        .iter()
        .find(|word| word["unit"] == 2)
        .unwrap();
    assert_eq!(card["surface"], raw);
    assert_eq!(card["span"], json!([2, 3]));
    assert_eq!(card["senses"], seen);
    let vocabulary = call("reviewVocabulary", selection.clone());
    for id in expected {
        let word = vocabulary
            .as_array()
            .unwrap()
            .iter()
            .find(|word| word["sense"]["entry"] == id)
            .unwrap();
        assert_eq!(word["occurrences"], json!([[0, 2]]));
    }
    let unit = &study["lesson"]["sentences"][0]["units"][2];
    assert_eq!(unit["text"], raw);
    assert_eq!(unit["keys"], json!(["tkrhkfmf"]));
    assert_eq!(*unit, stored["lesson"]["sentences"][0]["units"][2]);

    let target = json!({"kind": "word", "selection": selection, "sentence": 0, "unit": 2,
        "sense": {"source": "krdict", "entry": "66371:1"}});
    let item = call("getPersonalItem", target.clone());
    assert_eq!(item["snapshot"]["dictionary"]["surface"], apple);
    assert_eq!(item["wordOccurrence"]["form"], raw);
    assert_eq!(
        item["wordOccurrence"]["typingHint"]["keys"],
        json!(["tkrhkfmf"])
    );
    let saved = call(
        "editPersonalItem",
        json!({"target": target, "expectedVersion": item["version"],
        "mutationId": "save-korean-object", "action": "setFavorite", "favorite": true}),
    );
    let target = json!({"kind": "saved", "id": saved["itemId"]});
    let item = call("getPersonalItem", target.clone());
    let anchor = &item["anchors"][0];
    assert_eq!(anchor["selection"], selection);
    assert_eq!(anchor["units"], json!([2, 3]));
    let source = call(
        "getPersonalSource",
        json!({"target": target, "anchorId": anchor["id"]}),
    );
    assert_eq!(source["available"], true);
    assert_eq!(source["context"][0]["span"][1], raw);
    assert_eq!(
        source["context"][0]["text"],
        stored["lesson"]["sentences"][0]["text"]
    );
    let voice = format!("data:audio/wav;base64,{}", STANDARD.encode(raw));
    assert_eq!(
        call(
            "speak",
            json!({"selection": selection, "sentence": 0, "unit": 2})
        ),
        voice
    );
    assert_eq!(
        call(
            "speakPersonalSource",
            json!({"target": target, "anchorId": anchor["id"], "word": true})
        ),
        voice
    );
    let after = load();
    assert_eq!(after["lesson"], stored["lesson"]);
    assert_eq!(after["blocks"], stored["blocks"]);

    let other = call(
        "importArticle",
        json!({"requestId": "korean-object-other-source", "language": "ko",
        "source": {"kind": "text", "text": "\u{c0ac}\u{acfc}\u{b97c} \u{c0c0}\u{b2e4}."}}),
    );
    let mut other_selection = other["selection"].clone();
    other_selection["trackId"] = json!("ko-en");
    call("open", other_selection.clone());
    assert_eq!(
        call(
            "input",
            json!({"selection": other_selection, "sequence": 0, "key": "t"})
        )["rejected"],
        false
    );
    let (id, revision) = app.pack.identity();
    app.storage().unwrap().execute(
        "INSERT INTO occurrence_sources(pack, pack_revision, format, article, lesson, revision, track, kind, parse)
         VALUES (?1, ?2, 4, ?3, ?3, 1, 'ko-en', 'word', 'legacy')",
        params![id, revision, other["articleId"].as_str().unwrap()],
    ).unwrap();
    let found = call("listPersonalOccurrences", json!({"target": target}))["items"][0].clone();
    assert_eq!(found["target"]["selection"], other_selection);
    assert_eq!(found["target"]["sense"]["entry"], "66371:1");
    assert_eq!(found["anchor"]["units"], json!([0, 1]));
}

#[test]
#[ignore = "requires a compiled revision-12 starter in TYPOLOGUE_LEVEL_TEST_PACK"]
fn curriculum_levels_bind_to_exact_senses_and_constructions() {
    let pack = PathBuf::from(std::env::var_os("TYPOLOGUE_LEVEL_TEST_PACK").unwrap());
    let workspace = Workspace::create();
    let app = Application::open(&pack, &workspace.0).unwrap();
    let has_jlpt = app.pack.identity().1 >= 22;
    let source = "\u{543e}\u{8f29}\u{306f}\u{732b}\u{3067}\u{3042}\u{308b}\u{3002}\u{3069}\u{3053}\u{3067}\u{751f}\u{308c}\u{305f}\u{304b}\u{3068}\u{3093}\u{3068}\u{898b}\u{5f53}\u{304c}\u{3064}\u{304b}\u{306c}\u{3002}\u{3084}\u{306f}\u{308a}\u{8ab0}\u{3082}\u{6765}\u{3066}\u{304f}\u{308c}\u{306a}\u{3044}\u{3002}";
    let imported = invoke(
        &app,
        "importArticle",
        json!({
            "language": "ja", "requestId": "read-curriculum",
            "source": {"kind": "text", "text": source}
        }),
    )
    .unwrap();
    let selection = &imported["selection"];
    let lookup = |selection: &Value, sentence, unit| {
        invoke(
            &app,
            "lookup",
            json!({
                "selection": selection, "sentence": sentence, "unit": unit
            }),
        )
        .unwrap()
    };
    let chinese = lookup(selection, 0, 2);
    let mut english_selection = selection.clone();
    english_selection["trackId"] = json!("ja-en");
    let english = lookup(&english_selection, 0, 2);
    assert_eq!(chinese[0]["entry"], "1467640:1");
    assert_eq!(english[0]["entry"], "1467640:1");
    assert_eq!(
        chinese[0]["levelAssignments"],
        english[0]["levelAssignments"]
    );
    let assignments = chinese[0]["levelAssignments"].as_array().unwrap();
    assert!(
        assignments
            .iter()
            .any(|assignment| assignment["entryId"] == "domestic-cat"
                && assignment["levelId"] == "foundations"
                && assignment["scheme"] == "curriculum")
    );
    if has_jlpt {
        let exam = assignments
            .iter()
            .find(|assignment| assignment["source"] == "openjlpt")
            .unwrap();
        assert_eq!(exam["levelId"], "n5");
        assert_eq!(exam["status"], "estimated");
        assert_eq!(exam["locator"], "vocab-n5.csv#cbbfc8cad6");
    }
    assert_ne!(chinese[0]["classifications"]["tags"], Value::Null);
    for dictionary in [chinese, english] {
        let senses = dictionary.as_array().unwrap();
        assert!(senses.iter().any(|sense| sense["entry"] == "1467640:2"));
        assert!(
            senses
                .iter()
                .skip(1)
                .flat_map(|sense| sense["levelAssignments"].as_array())
                .flatten()
                .all(|assignment| assignment["scheme"] != "curriculum")
        );
    }
    let bundled = json!({"trackId": "ja-zh-CN", "lessonId": "soseki-cat-opening", "revision": 1});
    let editorial = lookup(&bundled, 0, 2);
    assert_eq!(editorial[0]["source"], "editorial");
    assert_eq!(editorial[0]["gloss"], "\u{732b}");
    assert_eq!(
        editorial[0]["levelAssignments"],
        editorial[1]["levelAssignments"]
    );
    let bundled_review = invoke(&app, "reviewVocabulary", bundled.clone()).unwrap();
    let bundled_cat = bundled_review
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["sense"]["headword"] == "\u{732b}")
        .unwrap();
    assert_eq!(
        bundled_cat["sense"]["levelAssignments"],
        editorial[0]["levelAssignments"]
    );
    let bundled_cat_grammar = invoke(&app, "open", bundled).unwrap();
    let authored = &bundled_cat_grammar["lesson"]["sentences"][0]["grammar"][1];
    assert_eq!(authored["source"], "irodori");
    assert_eq!(authored["levelAssignments"][0]["entryId"], "written-copula");

    let born = lookup(selection, 1, 2);
    let assignment = born[0]["levelAssignments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|assignment| assignment["scheme"] == "curriculum")
        .unwrap();
    assert_eq!(born[0]["headword"], "\u{751f}\u{308c}\u{308b}");
    assert_eq!(assignment["levelId"], "reading");
    assert_eq!(assignment["locator"], "action-and-narration/be-born");
    let review = invoke(&app, "reviewVocabulary", selection.clone()).unwrap();
    let word = review
        .as_array()
        .unwrap()
        .iter()
        .find(|word| word["sense"]["entry"] == "1378690:1")
        .unwrap();
    assert!(
        word["sense"]["levelAssignments"]
            .as_array()
            .unwrap()
            .contains(assignment)
    );
    assert_eq!(word["occurrences"], json!([[1, 2]]));
    let study = invoke(&app, "open", selection.clone()).unwrap();
    let sentence = &study["lesson"]["sentences"][2];
    let (index, grammar) = sentence["grammar"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .find(|(_, point)| {
            point["constructionId"] == "typologue-japanese-constructions:benefactive-te-kureru"
        })
        .unwrap();
    assert_eq!(grammar["anchor"], json!([3, 6]));
    assert_eq!(
        grammar["levelAssignments"][0]["locator"],
        "connecting-actions/receiving-a-favor"
    );
    let cards = invoke(
        &app,
        "contextualSentenceCards",
        json!({
            "selection": selection, "sentence": 2, "reference": "zh-CN",
        }),
    )
    .unwrap();
    assert_eq!(
        cards[0]["grammar"][index]["levelAssignments"],
        grammar["levelAssignments"]
    );

    let target = json!({
        "kind": "grammar", "selection": selection, "sentence": 2, "point": index
    });
    let item = invoke(&app, "getPersonalItem", target.clone()).unwrap();
    assert_eq!(
        item["snapshot"]["levelAssignments"],
        grammar["levelAssignments"]
    );
    assert_eq!(item["anchors"][0]["units"], grammar["anchor"]);
    invoke(
        &app,
        "editPersonalItem",
        json!({
            "target": target, "action": "setFavorite", "favorite": true,
            "mutationId": "save-classified-grammar", "expectedVersion": item["version"],
        }),
    )
    .unwrap();
    drop(app);

    let Some(older) = workspace.open() else {
        return;
    };
    let saved = invoke(
        &older,
        "getPersonalItem",
        json!({"kind":"saved", "id":item["id"]}),
    )
    .unwrap();
    assert_eq!(saved["favorite"], true);
    assert_eq!(
        saved["snapshot"]["levelAssignments"],
        grammar["levelAssignments"]
    );
}

#[test]
#[ignore = "requires a compiled revision-22 starter in TYPOLOGUE_LEVEL_TEST_PACK"]
fn jlpt_estimates_follow_exact_dictionary_forms() {
    let pack = PathBuf::from(std::env::var_os("TYPOLOGUE_LEVEL_TEST_PACK").unwrap());
    let workspace = Workspace::create();
    let app = Application::open(&pack, &workspace.0).unwrap();
    let dictionary_target = |entry| {
        json!({
            "kind": "dictionary", "trackId": "ja-zh-CN", "surface": "\u{79c1}",
            "sense": {"source": "tomoshi", "entry": entry},
        })
    };
    let atashi = dictionary_target("1311125:1");
    let watakushi = dictionary_target("2842390:1");
    let colloquial = invoke(&app, "getPersonalItem", atashi.clone()).unwrap();
    let formal = invoke(&app, "getPersonalItem", watakushi.clone()).unwrap();
    let ungraded = invoke(&app, "getPersonalItem", dictionary_target("2858384:1")).unwrap();
    assert_eq!(
        colloquial["snapshot"]["levelAssignments"][0]["levelId"],
        "n1"
    );
    assert_eq!(formal["snapshot"]["levelAssignments"][0]["levelId"], "n5");
    assert!(ungraded["snapshot"]["levelAssignments"].is_null());
    for (id, target) in [("n1", atashi), ("n5", watakushi)] {
        invoke(
            &app,
            "editPersonalItem",
            json!({
                "target": target, "action": "setFavorite", "favorite": true,
                "expectedVersion": 0, "mutationId": format!("save-jlpt-{id}"),
            }),
        )
        .unwrap();
    }
    drop(app);
    let reopened = Application::open(&pack, &workspace.0).unwrap();
    let page = invoke(&reopened, "listSavedItems", json!({
        "filter": "word", "level": {"source": "openjlpt", "revision": 1, "levelId": "n5", "status": "estimated"},
    })).unwrap();
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["id"], formal["id"]);
    assert_eq!(page["levelOptions"].as_array().unwrap().len(), 2);
}

#[test]
#[ignore = "requires a compiled revision-13 archive in TYPOLOGUE_ALIAS_TEST_ARCHIVE"]
fn indexed_expressions_keep_source_spans_and_pinned_input() {
    let archive = PathBuf::from(std::env::var_os("TYPOLOGUE_ALIAS_TEST_ARCHIVE").unwrap());
    let workspace = Workspace::create();
    let Some(old) = workspace.open() else {
        return;
    };
    let conditional = "\u{3082}\u{3057}\u{305d}\u{308c}\u{304c}\u{5e73}\u{5e38}\u{306e}\u{901a}\u{308a}\u{308f}\u{304b}\u{308b}\u{306a}\u{3089}\u{3061}\u{3087}\u{3063}\u{3068}\u{3048}\u{3089}\u{3044}\u{3068}\u{3053}\u{308d}\u{304c}\u{3042}\u{308b}\u{3002}";
    let certainty = "\u{306a}\u{308b}\u{307b}\u{3069}\u{3042}\u{306e}\u{7537}\u{306e}\u{4e8b}\u{3060}\u{304b}\u{3089}\u{6b63}\u{6708}\u{306f}\u{904a}\u{3073}\u{5efb}\u{308b}\u{306e}\u{306b}\u{5fd9}\u{304c}\u{3057}\u{3044}\u{306b}\u{9055}\u{3044}\u{306a}\u{3044}\u{3068}\u{3001}\u{4e3b}\u{4eba}\u{306f}\u{8179}\u{306e}\u{4e2d}\u{3067}\u{8ff7}\u{4ead}\u{541b}\u{306b}\u{540c}\u{610f}\u{3059}\u{308b}\u{3002}";
    let uncertainty = "\u{3082}\u{3057}\u{3084}\u{56db}\u{6642}\u{307e}\u{3067}\u{306b}\u{5168}\u{5feb}\u{3057}\u{3066}\u{7d04}\u{675f}\u{3092}\u{5c65}\u{884c}\u{3059}\u{308b}\u{4e8b}\u{304c}\u{51fa}\u{6765}\u{306a}\u{304b}\u{3063}\u{305f}\u{3089}\u{3001}\u{6c17}\u{306e}\u{72ed}\u{3044}\u{5973}\u{306e}\u{4e8b}\u{3060}\u{304b}\u{3089}\u{4f55}\u{3092}\u{3059}\u{308b}\u{304b}\u{3082}\u{77e5}\u{308c}\u{306a}\u{3044}\u{3002}";
    let japanese = [conditional, certainty, uncertainty].join("\n");
    let import = |app: &Application, language, request_id, text: &str| {
        invoke(
            app,
            "importArticle",
            json!({
                "requestId": request_id, "language": language,
                "source": {"kind":"text", "text": text}
            }),
        )
        .unwrap()["selection"]
            .clone()
    };
    let legacy = import(&old, "ja", "legacy-expression", &japanese);
    invoke(
        &old,
        "input",
        json!({
            "selection": legacy, "sequence": 0, "key": "m"
        }),
    )
    .unwrap();
    let before = invoke(&old, "open", legacy.clone()).unwrap();
    let preview = old
        .preview_resource_file(&archive, None, None, None)
        .unwrap();
    let preview = serde_json::to_value(preview).unwrap();
    let installed = invoke(
        &old,
        "commitResourceImport",
        json!({
            "token": preview["token"], "deleteOriginal": false,
        }),
    )
    .unwrap();
    assert_eq!(installed["revision"], 13);
    drop(old);

    let root = crate::resource_install::active(&workspace.0)
        .unwrap()
        .unwrap();
    let app = Application::open(&root, &workspace.0).unwrap();
    let after = invoke(&app, "open", legacy.clone()).unwrap();
    assert_eq!(after["planId"], before["planId"]);
    assert_eq!(after["checkpoint"], before["checkpoint"]);
    assert_eq!(
        after["lesson"]["sentences"][0]["units"],
        before["lesson"]["sentences"][0]["units"]
    );
    let matching = |line: &Value, catalog: &str| {
        line["grammar"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
            .filter(|(_, point)| point["source"] == catalog)
            .map(|(position, point)| {
                let span = &point["anchor"];
                let start = span[0].as_u64().unwrap() as usize;
                let end = span[1].as_u64().unwrap() as usize;
                let surface = line["units"].as_array().unwrap()[start..end]
                    .iter()
                    .map(|unit| unit["text"].as_str().unwrap())
                    .collect::<String>();
                (position, surface, point.clone())
            })
            .collect::<Vec<_>>()
    };
    const JA: &str = "typologue-japanese-expressions";
    const KO: &str = "typologue-korean-expressions";
    assert_eq!(
        matching(&after["lesson"]["sentences"][0], JA)[0].1,
        "\u{3082}\u{3057}"
    );

    let selection = import(&app, "ja", "japanese-expression", &japanese);
    let opened = invoke(&app, "open", selection.clone()).unwrap();
    let lines = &opened["lesson"]["sentences"];
    let first = matching(&lines[0], JA);
    let second = matching(&lines[1], JA);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].1, "\u{3082}\u{3057}");
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].1, "\u{306b}\u{9055}\u{3044}\u{306a}\u{3044}");
    assert!(
        matching(&lines[2], JA).is_empty(),
        "\u{3082}\u{3057}\u{3084} has a different meaning"
    );
    let (point, _, grammar) = &second[0];
    let context = invoke(
        &app,
        "contextualSentenceCards",
        json!({
            "selection": selection, "sentence": 1, "reference": "en"
        }),
    )
    .unwrap();
    assert_eq!(
        context[0]["grammar"][*point]["evidence"],
        grammar["evidence"]
    );
    assert_eq!(context[0]["grammar"][*point]["span"], grammar["anchor"]);
    assert_eq!(grammar["evidence"]["locator"], "certainty-ni-chigainai");

    let target = json!({"kind": "grammar", "selection": selection, "sentence": 1, "point": point});
    let item = invoke(&app, "getPersonalItem", target.clone()).unwrap();
    assert_eq!(
        item["snapshot"]["evidence"]["name"],
        "Typologue Japanese Expressions"
    );
    assert_eq!(
        item["snapshot"]["evidence"]["locator"],
        "certainty-ni-chigainai"
    );
    let origin = invoke(
        &app,
        "getPersonalSource",
        json!({
            "target": target, "anchorId": item["anchors"][0]["id"]
        }),
    )
    .unwrap();
    assert_eq!(origin["excerpt"], certainty);
    assert_eq!(item["anchors"][0]["units"], grammar["anchor"]);

    let portion = invoke(
        &app,
        "beginWorkPortion",
        json!({
            "trackId": "ja-zh-CN", "workId": "soseki-i-am-a-cat", "revision": 1,
            "start": 858, "end": 859,
        }),
    )
    .unwrap();
    let excerpt = invoke(&app, "open", portion).unwrap();
    assert_eq!(excerpt["lesson"]["sentences"][0]["text"], certainty);
    assert_eq!(
        matching(&excerpt["lesson"]["sentences"][0], JA)[0].1,
        "\u{306b}\u{9055}\u{3044}\u{306a}\u{3044}"
    );

    // These examples are attested in the Korean Basic Dictionary text export.
    let korean = [
        "\u{c774} \u{c9c0}\u{c5ed}\u{c5d0} \u{c8fc}\u{d0dd}\u{c744} \u{ac74}\u{c124}\u{d558}\u{ba74} \u{c8fc}\u{d0dd} \u{bd80}\u{c871} \u{bb38}\u{c81c}\u{b97c} \u{d574}\u{acb0}\u{d560} \u{c218} \u{c788}\u{c2b5}\u{b2c8}\u{b2e4}.",
        "\u{adf8}\u{b294} \u{b108}\u{bb34} \u{ac00}\u{bccd}\u{ac8c} \u{c785}\u{c744} \u{c5f4}\u{ae30} \u{b54c}\u{bb38}\u{c5d0} \u{adf8}\u{c5d0}\u{ac8c}\u{b294} \u{be44}\u{bc00}\u{c2a4}\u{b7ec}\u{c6b4} \u{c774}\u{c57c}\u{ae30}\u{b97c} \u{d560} \u{c218} \u{c5c6}\u{b2e4}.",
        "\u{c2e4}\u{c81c}\u{b85c}\u{b294} \u{adf8}\u{b807}\u{c9c0} \u{c54a}\u{c9c0}\u{b9cc} \u{c608}\u{b97c} \u{b4e4}\u{c5b4} \u{b9d0}\u{d574}\u{c11c}.",
    ]
    .join("\n");
    let selection = import(&app, "ko", "korean-expressions", &korean);
    let opened = invoke(&app, "open", selection).unwrap();
    let lines = opened["lesson"]["sentences"].as_array().unwrap();
    for (line, surface) in lines.iter().zip([
        "\u{d574}\u{acb0}\u{d560} \u{c218} \u{c788}\u{c2b5}\u{b2c8}\u{b2e4}",
        "\u{d560} \u{c218} \u{c5c6}\u{b2e4}",
        "\u{c608}\u{b97c} \u{b4e4}\u{c5b4}",
    ]) {
        let expressions = matching(line, KO);
        assert_eq!(expressions.len(), 1, "{line}");
        assert_eq!(expressions[0].1, surface);
    }
}
