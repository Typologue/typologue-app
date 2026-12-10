use std::{fs, path::PathBuf};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use typologue::{Application, Request};

struct Profile(PathBuf);

impl Profile {
    fn create(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "typologue-transfer-test-{}-{label}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn starter_pack() -> PathBuf {
        let root = std::env::var_os("TYPOLOGUE_TEST_PACK")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../resources"));
        let builds = root.join("language-packs/builds");
        if builds.is_dir() && !typologue::Pack::discover_all_in(&builds).is_empty() {
            return builds;
        }
        if !typologue::Pack::discover_all_in(&root).is_empty() {
            return root;
        }
        panic!("no language or corpus pack manifest.json found under TYPOLOGUE_TEST_PACK")
    }

    fn single_pack_by_id(pack_id: &str) -> PathBuf {
        let root = Self::starter_pack();
        if root.join("manifest.json").is_file() {
            return root;
        }
        typologue::Pack::discover_in(&root, Some(pack_id), None)
            .unwrap_or_else(|| panic!("{pack_id} manifest.json not found under {}", root.display()))
    }

    fn open(&self) -> Application {
        Application::open(&Self::starter_pack(), &self.0).unwrap()
    }

    fn staged_backups(&self) -> usize {
        fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap())
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("typologue-backup-")
            })
            .count()
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn dispatch(app: &Application, operation: &str, payload: Value) -> typologue::Result<Value> {
    let request: Request =
        serde_json::from_value(json!({"operation": operation, "payload": payload})).unwrap();
    app.dispatch(request)
}

fn call(app: &Application, operation: &str, payload: Value) -> Value {
    dispatch(app, operation, payload).unwrap()
}

fn preferences() -> Value {
    json!({
        "locale": "en",
        "study": {
            "target": "en", "order": ["zh-CN", "en", "ja"], "profiles": {"ja": ["en", ""]},
            "dailyTargets": {"en": {"quantity": 80, "unit": "words", "preferOverTarget": true}},
            "stats": false, "pace": "wpm", "kana": true, "romaji": false, "ipa": true,
            "summary": true, "hideSoftKeyboard": true, "appearance": "dark",
            "shortcuts": {
                "retrySentence": "Tab", "speakSentence": "Alt+KeyS", "speakWord": "Alt+KeyW",
                "toggleTranslation": "Alt+KeyT", "skipWord": "Alt+KeyN"
            }
        }
    })
}

fn import(app: &Application, id: &str, title: &str, text: &str) -> Value {
    call(
        app,
        "importArticle",
        json!({"requestId": id, "language": "en", "title": title, "source": {"kind": "text", "text": text}}),
    )
}

#[test]
fn personal_note_editor_retains_an_unfavorited_item_until_the_first_note_is_saved() {
    let profile = Profile::create("note-after-unfavoriting");
    let app = profile.open();
    let article = import(
        &app,
        "note-source",
        "Source",
        "Read each sentence in context.",
    );
    let target = json!({"kind": "sentence", "selection": article["selection"], "sentence": 0});
    let favorite = call(
        &app,
        "editPersonalItem",
        json!({
            "target": target, "mutationId": "favorite", "expectedVersion": 0,
            "action": "setFavorite", "favorite": true
        }),
    );
    let saved = json!({"kind": "saved", "id": favorite["itemId"]});
    let earlier = call(&app, "getPersonalItem", saved.clone());
    let remove = json!({
        "target": saved, "mutationId": "unfavorite", "expectedVersion": favorite["version"],
        "action": "setFavorite", "favorite": false, "keepForNote": true
    });
    let removed = call(&app, "editPersonalItem", remove.clone());
    assert_eq!(call(&app, "editPersonalItem", remove), removed);
    assert_eq!(removed["favorite"], false);
    let editor = json!({"kind": "saved", "id": saved["id"], "noteDraftId": removed["noteDraftId"]});
    let retained = call(&app, "getPersonalItem", editor.clone());
    assert_eq!(retained["snapshot"], earlier["snapshot"]);
    assert_eq!(retained["anchors"], earlier["anchors"]);
    let anchor = &earlier["anchors"][0]["id"];
    assert_eq!(
        call(
            &app,
            "getPersonalSource",
            json!({"target": editor, "anchorId": anchor})
        )["available"],
        true
    );
    assert!(call(&app, "getPersonalItem", saved.clone())["snapshot"].is_null());
    assert_eq!(call(&app, "listSavedItems", json!({}))["items"], json!([]));

    let text = "Look at the sentence in its original context.";
    let save = json!({
        "target": editor, "mutationId": "first-note", "expectedVersion": removed["version"],
        "action": "saveNote", "anchorId": anchor, "text": text
    });
    let written = call(&app, "editPersonalItem", save.clone());
    assert_eq!(call(&app, "editPersonalItem", save), written);
    assert_eq!(written["favorite"], false);
    assert!(written["noteDraftId"].is_null());
    assert_eq!(
        call(&app, "listSavedItems", json!({"filter": "sentence"}))["items"],
        json!([])
    );
    drop(app);

    let reopened = profile.open();
    let item = call(&reopened, "getPersonalItem", saved);
    assert_eq!(item["snapshot"], earlier["snapshot"]);
    assert_eq!(item["notes"][0]["text"], text);
    assert_eq!(item["notes"][0]["anchorId"], *anchor);
    assert_eq!(
        call(&reopened, "listSavedItems", json!({"filter": "notes"}))["items"][0]["id"],
        item["id"]
    );
}

#[test]
fn personal_note_editor_context_is_released_on_cancel_and_backup_restore() {
    let profile = Profile::create("discard-note-context");
    let app = profile.open();
    let article = import(
        &app,
        "discard-source",
        "Source",
        "Read each sentence in context.",
    );
    let target = json!({"kind": "sentence", "selection": article["selection"], "sentence": 0});
    let remove_for_note = |version| {
        let favorite = call(
            &app,
            "editPersonalItem",
            json!({
                "target": target, "mutationId": format!("favorite-{version}"), "expectedVersion": version,
                "action": "setFavorite", "favorite": true
            }),
        );
        call(
            &app,
            "editPersonalItem",
            json!({
                "target": {"kind": "saved", "id": favorite["itemId"]},
                "mutationId": format!("unfavorite-{version}"), "expectedVersion": favorite["version"],
                "action": "setFavorite", "favorite": false, "keepForNote": true
            }),
        )
    };
    let removed = remove_for_note(0);
    let lookup = |removed: &Value| {
        call(
            &app,
            "getPersonalItem",
            json!({
                "kind": "saved", "id": removed["itemId"], "noteDraftId": removed["noteDraftId"]
            }),
        )
    };
    assert!(lookup(&removed)["snapshot"].is_object());
    for _ in 0..2 {
        call(
            &app,
            "discardPersonalNoteDraft",
            json!({"noteDraftId": removed["noteDraftId"]}),
        );
    }
    let cleared = lookup(&removed);
    assert!(cleared["snapshot"].is_null());
    assert_eq!(cleared["favorite"], false);

    let removed = remove_for_note(cleared["version"].as_u64().unwrap());
    assert!(lookup(&removed)["snapshot"].is_object());
    let export = call(
        &app,
        "exportStudy",
        json!({"kind": "backup", "preferences": preferences()}),
    );
    let staged = call(
        &app,
        "stageBackup",
        json!({"filename": export["filename"], "base64": export["base64"]}),
    );
    call(&app, "restoreBackup", json!({"token": staged["token"]}));
    assert!(lookup(&removed)["snapshot"].is_null());
    assert_eq!(call(&app, "listSavedItems", json!({}))["items"], json!([]));
}

#[test]
fn concurrent_restores_allocate_distinct_generations() {
    let source = Profile::create("concurrent-restore-source");
    let app = source.open();
    let export = |locale| {
        let mut prefs = preferences();
        prefs["locale"] = json!(locale);
        call(
            &app,
            "exportStudy",
            json!({"kind": "backup", "preferences": prefs}),
        )
    };
    let first_backup = export("en");
    let second_backup = export("zh-CN");

    let target = Profile::create("concurrent-restore-target");
    let first_app = target.open();
    let second_app = target.open();
    let stage = |app, backup: Value| {
        call(
            app,
            "stageBackup",
            json!({"filename": backup["filename"], "base64": backup["base64"]}),
        )
    };
    let first_stage = stage(&first_app, first_backup);
    let second_stage = stage(&second_app, second_backup);
    let ready = std::sync::Barrier::new(2);
    let restore = |app: &Application, staged: &Value| {
        ready.wait();
        call(app, "restoreBackup", json!({"token": staged["token"]}))
    };
    let (first, second) = std::thread::scope(|scope| {
        let first = scope.spawn(|| restore(&first_app, &first_stage));
        let second = restore(&second_app, &second_stage);
        (first.join().unwrap(), second)
    });
    let mut results = [first, second];
    results.sort_by_key(|result| result["generation"].as_u64().unwrap());
    assert_eq!(results[0]["generation"], 1);
    assert_eq!(results[1]["generation"], 2);
    call(
        &first_app,
        "acknowledgeRestore",
        json!({"generation": results[0]["generation"]}),
    );
    assert_eq!(
        call(&second_app, "library", Value::Null)["restoredPreferences"],
        results[1]
    );
}

#[test]
fn backup_restores_engine_daily_targets_and_replaces_legacy_client_values() {
    let source = Profile::create("daily-target-source");
    let app = source.open();
    let target = call(
        &app,
        "setDailyStudyTarget",
        json!({
            "language": "ja", "quantity": 43, "unit": "words", "preferOverTarget": true,
        }),
    );
    let archive = call(
        &app,
        "exportStudy",
        json!({"kind": "backup", "preferences": preferences()}),
    );

    let destination = Profile::create("daily-target-destination");
    let restored = destination.open();
    call(
        &restored,
        "setDailyStudyTarget",
        json!({
            "language": "en", "quantity": 70, "unit": "words",
        }),
    );
    let staged = call(
        &restored,
        "stageBackup",
        json!({
            "filename": archive["filename"], "base64": archive["base64"],
        }),
    );
    let applied = call(
        &restored,
        "restoreBackup",
        json!({"token": staged["token"]}),
    );
    assert_eq!(
        applied["preferences"]["study"]["dailyTargets"],
        json!({"ja": target})
    );
    call(
        &restored,
        "acknowledgeRestore",
        json!({"generation": applied["generation"]}),
    );
    drop(restored);

    let reopened = destination.open();
    assert_eq!(
        call(
            &reopened,
            "migrateDailyStudyTargets",
            preferences()["study"]["dailyTargets"].clone()
        ),
        json!({
            "ja": target,
        })
    );
    assert_eq!(
        call(&reopened, "library", Value::Null)["dailyStudyTargets"],
        json!({"ja": target})
    );
    let planned = call(
        &reopened,
        "workPreview",
        json!({
            "trackId": "ja-zh-CN", "workId": "miyazawa-the-cat-office", "revision": 1,
        }),
    );
    assert_eq!(planned["targetQuantity"], 43);
    assert_eq!(planned["targetUnit"], "words");
    assert_eq!(planned["preferOver"], true);
}

#[test]
fn backup_skips_large_disposable_cache_before_copying_portable_rows() {
    let source = Profile::create("large-disposable-cache");
    let app = source.open();
    let imported = import(
        &app,
        "large-cache-article",
        "Imported article",
        "Read this sentence.",
    );
    let id = imported["articleId"].as_str().unwrap();
    let mutation = call(
        &app,
        "input",
        json!({"selection": imported["selection"], "sequence": 0, "key": "r"}),
    );
    assert_eq!(mutation["rejected"], false);
    let db = rusqlite::Connection::open(source.0.join("study.sqlite3")).unwrap();
    db.execute(
        r#"WITH RECURSIVE payload(n) AS (VALUES (1) UNION ALL SELECT n + 1 FROM payload WHERE n < 65)
         INSERT INTO article_analysis
           SELECT 'derived-' || n, ?1, 'sentence_translation', 'en',
              '{"text":"' || printf('%.*c', 1048576, 'a') || '"}' FROM payload"#,
        [id],
    ).unwrap();
    db.execute(
        r#"INSERT INTO article_analysis VALUES ('portable', ?1, 'summary', 'en', '{"text":"A saved summary."}')"#,
        [id],
    ).unwrap();
    let pages = db
        .pragma_query_value(None, "page_count", |row| row.get::<_, u64>(0))
        .unwrap();
    let page_size = db
        .pragma_query_value(None, "page_size", |row| row.get::<_, u64>(0))
        .unwrap();
    assert!(pages * page_size > 64 * 1024 * 1024);
    drop(db);

    let archive = call(
        &app,
        "exportStudy",
        json!({"kind": "backup", "preferences": preferences()}),
    );
    assert!(archive["base64"].as_str().unwrap().len() < 1024 * 1024);
    let receiver = Profile::create("large-disposable-cache-receiver");
    let restored = receiver.open();
    let staged = call(
        &restored,
        "stageBackup",
        json!({
            "filename": archive["filename"], "base64": archive["base64"]
        }),
    );
    call(
        &restored,
        "restoreBackup",
        json!({"token": staged["token"]}),
    );
    let opened = call(&restored, "open", imported["selection"].clone());
    assert_eq!(opened["checkpoint"], mutation["checkpoint"]);
    let db = rusqlite::Connection::open(receiver.0.join("study.sqlite3")).unwrap();
    let kept = db
        .query_row("SELECT fingerprint FROM article_analysis", [], |row| {
            row.get::<_, String>(0)
        })
        .unwrap();
    assert_eq!(kept, "portable");
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM article_analysis", [], |row| row
            .get::<_, u32>(0))
            .unwrap(),
        1
    );
}

#[test]
fn bundled_work_update_keeps_pinned_portion_and_portable_history() {
    let source = Profile::create("work-before-revision");
    let pack_fixture = Profile::create("multi-revision-pack");
    let original_pack = Profile::single_pack_by_id("typologue-corpus-ja");
    let upgraded_pack = &pack_fixture.0;
    let work = "soseki-i-am-a-cat";
    let track = "ja-zh-CN";
    let address = |revision| json!({"trackId": track, "workId": work, "revision": revision});
    let accept = |app: &Application, revision| {
        let mut request = address(revision);
        request["start"] = json!(0);
        request["end"] = json!(2);
        call(app, "beginWorkPortion", request)
    };
    let app = Application::open(&original_pack, &source.0).unwrap();
    let earlier = accept(&app, 1);
    let first = call(&app, "open", earlier.clone());
    let partial = call(
        &app,
        "input",
        json!({
            "selection": earlier, "sequence": first["checkpoint"]["sequence"], "key": "w",
        }),
    );
    assert_eq!(partial["checkpoint"]["typed"], "w");
    drop(app);

    let mut manifest: Value =
        serde_json::from_slice(&fs::read(original_pack.join("manifest.json")).unwrap()).unwrap();
    manifest["revision"] = json!(manifest["revision"].as_u64().unwrap() + 1);
    let mut next_revision = 2u64;
    for payload in manifest["files"].as_array_mut().unwrap() {
        let path = payload["path"].as_str().unwrap();
        let output = upgraded_pack.join(path);
        fs::create_dir_all(output.parent().unwrap()).unwrap();
        if payload["kind"] != "works" {
            fs::copy(original_pack.join(path), output).unwrap();
            continue;
        }
        let mut works: Vec<Value> =
            serde_json::from_slice(&fs::read(original_pack.join(path)).unwrap()).unwrap();
        next_revision = works
            .iter()
            .filter(|entry| entry["id"] == work)
            .filter_map(|entry| entry["revision"].as_u64())
            .max()
            .unwrap()
            + 1;
        let mut revised = works
            .iter()
            .find(|entry| entry["id"] == work && entry["revision"] == 1)
            .unwrap()
            .clone();
        revised["revision"] = json!(next_revision);
        // The reading alignment for the two characters in the authored opening.
        revised["sentences"][0]["units"].as_array_mut().unwrap().splice(0..1, [
            json!({"text": "\u{543e}", "reading": "\u{308f}\u{304c}", "romaji": "waga", "keys": ["waga"]}),
            json!({"text": "\u{8f29}", "reading": "\u{306f}\u{3044}", "romaji": "hai", "keys": ["hai"]}),
        ]);
        works.insert(0, revised);
        let bytes = serde_json::to_vec(&works).unwrap();
        fs::write(output, &bytes).unwrap();
        payload["bytes"] = json!(bytes.len());
        payload["sha256"] = json!(format!("{:x}", Sha256::digest(&bytes)));
    }
    fs::write(
        upgraded_pack.join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();

    let app = Application::open(upgraded_pack, &source.0).unwrap();
    let library = call(&app, "library", Value::Null);
    let works = library["works"].as_array().unwrap();
    assert!(works.iter().any(|row| row["id"] == work
        && row["revision"] == next_revision
        && row["historical"].is_null()));
    assert!(
        works
            .iter()
            .any(|row| row["id"] == work && row["revision"] == 1 && row["historical"] == true)
    );
    assert!(
        library["resumablePortions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["workId"] == work
                && row["revision"] == 1
                && row["checkpoint"] == partial["checkpoint"])
    );
    let details = call(
        &app,
        "listDiscoverDetails",
        json!({"language": "ja", "unit": "characters"}),
    );
    assert_eq!(
        details
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["articleId"] == work)
            .map(|row| row["revision"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [next_revision]
    );
    let preview = call(&app, "workPreview", address(1));
    assert_eq!(preview["work"]["historical"], true);

    let later = accept(&app, next_revision);
    assert_eq!(earlier["lessonId"], later["lessonId"]);
    let later_run = call(&app, "open", later.clone());
    assert_ne!(later_run["planId"], first["planId"]);
    assert_eq!(later_run["checkpoint"]["typed"], "");
    let old_run = call(&app, "open", earlier.clone());
    assert_eq!(old_run["planId"], first["planId"]);
    assert_eq!(old_run["checkpoint"], partial["checkpoint"]);

    let anchor = json!({"selection": earlier, "sentence": 1, "units": [0, 1]});
    let context = call(&app, "getPassageContext", anchor.clone());
    assert_eq!(
        context[1]["text"],
        old_run["lesson"]["sentences"][1]["text"]
    );
    assert_eq!(
        context[1]["span"][1],
        old_run["lesson"]["sentences"][1]["units"][0]["text"]
    );
    assert_eq!(context[2]["text"], preview["sentences"][2]["text"]);
    assert_eq!(context[2]["highlighted"], false);
    let mut invalid = anchor.clone();
    invalid["units"] = json!([0, 10000]);
    let failure = dispatch(&app, "getPassageContext", invalid).unwrap_err();
    assert_eq!(
        serde_json::to_value(failure).unwrap()["code"],
        "invalid_request"
    );

    let target = json!({"kind": "word", "selection": earlier, "sentence": 1, "unit": 0});
    let item = call(&app, "getPersonalItem", target.clone());
    let favorite = call(
        &app,
        "editPersonalItem",
        json!({
            "target": target, "expectedVersion": item["version"], "mutationId": "pin-old-work-source",
            "action": "setFavorite", "favorite": true,
        }),
    );
    let saved_address = json!({
        "target": {"kind": "saved", "id": favorite["itemId"]},
        "anchorId": item["anchors"][0]["id"],
    });
    let saved_view = call(&app, "getPersonalSource", saved_address.clone());
    assert_eq!(saved_view["available"], true);
    assert_eq!(saved_view["selection"], earlier);
    assert_eq!(saved_view["context"][1], context[1]);
    assert_eq!(saved_view["context"][2], context[2]);

    let backup = call(
        &app,
        "exportStudy",
        json!({"kind": "backup", "preferences": preferences()}),
    );
    let target = Profile::create("multi-revision-pack-backup");
    let restored = Application::open(upgraded_pack, &target.0).unwrap();
    let preview = call(
        &restored,
        "stageBackup",
        json!({"filename": backup["filename"], "base64": backup["base64"]}),
    );
    call(
        &restored,
        "restoreBackup",
        json!({"token": preview["token"]}),
    );
    let old_again = call(&restored, "open", earlier);
    assert_eq!(old_again["planId"], first["planId"]);
    assert_eq!(old_again["checkpoint"], partial["checkpoint"]);
    assert_eq!(
        call(&restored, "open", later)["planId"],
        later_run["planId"]
    );
    assert_eq!(call(&restored, "getPassageContext", anchor), context);
    assert_eq!(
        call(&restored, "getPersonalSource", saved_address),
        saved_view
    );
}

#[test]
fn epub_source_ruby_survives_backup_with_the_pinned_input_plan() {
    let source = Profile::create("epub-source-ruby");
    let app = source.open();
    // Readings and text from the Aozora Bunko edition of I Am a Cat.
    let xhtml = concat!(
        "<html><body><main>",
        "<p><ruby>\u{543e}\u{8f29}<rp>\u{ff08}</rp><rt>\u{308f}\u{304c}\u{306f}\u{3044}</rt><rp>\u{ff09}</rp></ruby>\u{306f}\u{732b}\u{3067}\u{3042}\u{308b}\u{3002}</p>",
        "<p>\u{3053}\u{306e}\u{57a3}\u{6839}\u{306e}\u{7a74}\u{306f}<ruby>\u{4eca}\u{65e5}<rt>\u{3053}\u{3093}\u{306b}\u{3061}</rt></ruby>\u{306b}\u{81f3}\u{308b}\u{307e}\u{3067}\u{543e}\u{8f29}\u{304c}",
        "<ruby>\u{96a3}\u{5bb6}<rt>\u{3068}\u{306a}\u{308a}</rt></ruby>\u{306e}\u{4e09}\u{6bdb}\u{3092}\u{8a2a}\u{554f}\u{3059}\u{308b}\u{6642}\u{306e}\u{901a}\u{8def}\u{306b}\u{306a}\u{3063}\u{3066}\u{3044}\u{308b}\u{3002}</p>",
        "</main></body></html>",
    );
    let request = json!({
        "requestId": "epub-source-ruby", "title": "I Am a Cat", "language": "ja",
        "source": {"kind": "epub", "name": "Soseki.epub", "chapter": "opening.xhtml", "xhtml": xhtml}
    });
    let imported = call(&app, "importArticle", request.clone());
    assert_eq!(call(&app, "importArticle", request), imported);
    let selection = imported["selection"].clone();
    let address = json!({"articleId": imported["articleId"]});
    let saved = call(&app, "loadArticle", address.clone());
    let body = saved["body"].as_str().unwrap();
    let readings = [
        (
            "\u{543e}\u{8f29}",
            "\u{308f}\u{304c}\u{306f}\u{3044}",
            "wagahai",
        ),
        (
            "\u{4eca}\u{65e5}",
            "\u{3053}\u{3093}\u{306b}\u{3061}",
            "konnnichi",
        ),
        ("\u{96a3}\u{5bb6}", "\u{3068}\u{306a}\u{308a}", "tonari"),
    ];
    assert_eq!(saved["extractionProfile"], "semantic-html-ruby-v2");
    assert_eq!(
        saved["sourceRuby"].as_array().unwrap().len(),
        readings.len()
    );
    for (index, (base, reading, keys)) in readings.into_iter().enumerate() {
        let start = body.find(base).unwrap();
        assert_eq!(
            saved["sourceRuby"][index],
            json!({"span": [start, start + base.len()], "reading": reading})
        );
        let unit = saved["lesson"]["sentences"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|sentence| sentence["units"].as_array().unwrap())
            .find(|unit| unit["text"] == base)
            .unwrap();
        assert_eq!(unit["reading"], reading);
        assert_eq!(unit["keys"][0], keys);
        assert!(!body.contains(reading));
    }
    let before = call(&app, "open", selection.clone());
    let partial = call(
        &app,
        "input",
        json!({
            "selection": selection, "sequence": before["checkpoint"]["sequence"], "key": "w"
        }),
    );
    assert_eq!(partial["checkpoint"]["typed"], "w");
    let export = call(
        &app,
        "exportStudy",
        json!({"kind": "backup", "preferences": preferences()}),
    );
    let target = Profile::create("epub-ruby-restored");
    let restored = target.open();
    let stage = call(
        &restored,
        "stageBackup",
        json!({
            "filename": export["filename"], "base64": export["base64"]
        }),
    );
    call(&restored, "restoreBackup", json!({"token": stage["token"]}));
    let after = call(&restored, "open", selection);
    assert_eq!(after["planId"], before["planId"]);
    assert_eq!(after["checkpoint"], partial["checkpoint"]);
    let archived = call(&restored, "loadArticle", address);
    assert_eq!(archived["sourceRuby"], saved["sourceRuby"]);
    assert_eq!(archived["body"], saved["body"]);
}

#[test]
fn work_coverage_distinguishes_typing_skips_and_legacy_records_after_restore() {
    let source = Profile::create("coverage-source");
    let app = source.open();
    let imported = import(
        &app,
        "coverage-source",
        "Greetings",
        "I am Pete.\n...\nNice to meet you. How are you?",
    );
    let whole = &imported["selection"];
    let address = json!({
        "trackId": whole["trackId"], "workId": imported["articleId"], "revision": whole["revision"],
        "targetQuantity": 1, "targetUnit": "words",
    });
    let preview = |app: &Application| call(app, "workPreview", address.clone());
    let accept = |app: &Application, start: usize, end: usize| {
        let mut request = address.clone();
        request["start"] = json!(start);
        request["end"] = json!(end);
        call(app, "beginWorkPortion", request)
    };
    let type_line = |app: &Application, selected: &Value, keys: &str| {
        let mut state = call(app, "open", selected.clone())["checkpoint"].clone();
        for key in keys.chars() {
            let reply = call(
                app,
                "input",
                json!({"selection": selected, "sequence": state["sequence"], "key": key.to_string()}),
            );
            assert_eq!(reply["rejected"], false, "{key}");
            state = reply["checkpoint"].clone();
        }
        state
    };
    let initial = preview(&app);
    assert_eq!(initial["work"]["sentenceCount"], 4);
    assert_eq!(initial["typedSentences"], 0);
    assert!(initial["sentences"][0].get("coverage").is_none());
    let first = accept(&app, 0, 3);
    let mut state = type_line(&app, &first, "I am Pete");
    assert_eq!(state["sentence"], 2);
    for _ in 0..16 {
        if state["complete"] == true {
            break;
        }
        state = call(
            &app,
            "skipWord",
            json!({"selection": first, "sequence": state["sequence"]}),
        )["checkpoint"]
            .clone();
    }
    assert_eq!(state["complete"], true);
    let finished = preview(&app);
    assert_eq!(finished["range"], json!({"start": 3, "end": 4}));
    assert_eq!(finished["coveredSentences"], 3);
    assert_eq!(finished["typedSentences"], 1);
    assert_eq!(finished["unknownCoveredSentences"], 0);
    assert_eq!(finished["sentences"][0]["coverage"], "typed");
    assert_eq!(finished["sentences"][1]["coverage"], "automatic");
    assert_eq!(finished["sentences"][2]["coverage"], "skipped");
    assert!(finished["sentences"][3].get("coverage").is_none());
    let session = state["sessionId"].clone();
    call(
        &app,
        "restart",
        json!({"selection": first, "sequence": state["sequence"]}),
    );
    assert_eq!(preview(&app)["sentences"], finished["sentences"]);

    let backup = call(
        &app,
        "exportStudy",
        json!({"kind": "backup", "preferences": preferences()}),
    );
    let target = Profile::create("coverage-restored");
    let restored = target.open();
    let stage = call(
        &restored,
        "stageBackup",
        json!({"filename": backup["filename"], "base64": backup["base64"]}),
    );
    call(&restored, "restoreBackup", json!({"token": stage["token"]}));
    assert_eq!(preview(&restored)["sentences"], finished["sentences"]);
    let overlap = accept(&restored, 2, 4);
    assert_eq!(
        type_line(&restored, &overlap, "Nice to meet you")["sentence"],
        1
    );
    let revised = preview(&restored);
    assert_eq!(revised["coveredSentences"], 3);
    assert_eq!(revised["typedSentences"], 2);
    assert_eq!(revised["sentences"][2]["coverage"], "typed");
    let archived = call(&restored, "resumePractice", json!({"sessionId": session}));
    assert_eq!(archived["checkpoint"]["skipped"], state["skipped"]);

    // A format 1 store may retain covered ranges without old attempt checkpoints.
    drop(restored);
    rusqlite::Connection::open(target.0.join("study.sqlite3"))
        .unwrap()
        .execute("DELETE FROM practice_attempts", [])
        .unwrap();
    let legacy = preview(&target.open());
    assert_eq!(legacy["coveredSentences"], 3);
    assert_eq!(legacy["typedSentences"], 1);
    assert_eq!(legacy["unknownCoveredSentences"], 2);
    assert_eq!(legacy["sentences"][0]["coverage"], "unknown");
    assert_eq!(legacy["sentences"][1]["coverage"], "unknown");
    assert_eq!(legacy["sentences"][2]["coverage"], "typed");
}

#[test]
fn language_profiles_survive_backup_restore_reopen_and_reexport() {
    let profile = Profile::create("language-profile-source");
    let original = profile.open();
    let mut saved = preferences();
    let study = &mut saved["study"];
    study["kana"] = json!(false);
    study["nativeLanguage"] = json!("zh-CN");
    study["additionalNativeLanguages"] = json!(["en"]);
    study["articleAnalysis"] = json!({"translateSummaryTo": ["en"], "future": true});
    study["romaji"] = json!(true);
    study["ipa"] = json!(false);
    study["japaneseInputMode"] = json!("japaneseIme");
    study["lenientRomaji"] = json!(false);
    study["languageProfiles"] = json!({
        "ja": {
            "display": {"showFurigana": false, "showRomajiOnKana": true, "rubyPosition": "future"},
            "typing": {"inputMode": "japaneseIme", "lenientRomajiMatching": false, "matcherVersion": 4},
            "referenceLanguages": [],
            "futureOptions": ["example", null, {"enabled": true}]
        },
        "en": {"display": {"showIPA": false, "phoneticStyle": ["example"]}, "futureOptions": null},
        "ko": {"typing": {"futureLayout": "example"}},
        "pt-BR": {"display": {"futureOption": [1, false]}},
        "es-419": null
    });
    let export = |app: &Application, saved: &Value| {
        let file = call(
            app,
            "exportStudy",
            json!({"kind": "backup", "preferences": saved}),
        );
        json!({"filename": file["filename"], "base64": file["base64"]})
    };
    let restore = |app: &Application, file: Value| {
        let preview = call(app, "stageBackup", file);
        call(app, "restoreBackup", json!({"token": preview["token"]}))
    };

    let exported = export(&original, &saved);
    let destination = Profile::create("language-profile-target");
    let target = destination.open();
    let restored = restore(&target, exported);
    assert_eq!(restored["preferences"], saved);
    drop(target);

    let reopened = destination.open();
    let pending = call(&reopened, "library", Value::Null)["restoredPreferences"].clone();
    assert_eq!(pending, restored);
    let current = call(&reopened, "getStudyPreferences", json!({"language": "ja"}));
    assert_eq!(current["profile"]["referenceLanguages"], json!([]));
    assert_eq!(current["effectiveReferenceLanguages"], json!([]));
    let reexported = export(&reopened, &pending["preferences"]);
    let restored_again = restore(&reopened, reexported)["preferences"].clone();
    assert_eq!(
        restored_again["study"]["referenceLanguages"],
        saved["study"]["order"]
    );
    assert_eq!(
        restored_again["study"]["languageProfiles"],
        saved["study"]["languageProfiles"]
    );
    assert_eq!(restored_again["study"]["profiles"]["ja"], json!([]));
    assert_eq!(restored_again["study"]["kana"], false);
    assert!(restored_again["study"].get("nativeLanguage").is_none());
    assert!(
        restored_again["study"]
            .get("additionalNativeLanguages")
            .is_none()
    );
    assert_eq!(
        restored_again["study"]["articleAnalysis"],
        json!({"future": true})
    );
    assert_eq!(restored_again["study"]["japaneseInputMode"], "japaneseIme");
    let stale = dispatch(&reopened, "updateStudyPreferences", json!({
        "scope": "ja", "expectedVersion": current["version"], "changes": {"referenceLanguages": null},
    })).unwrap_err();
    assert_eq!(
        serde_json::to_value(stale).unwrap()["code"],
        "version_conflict"
    );
}

#[test]
fn backup_rejects_present_language_profile_keys_with_invalid_types() {
    let profile = Profile::create("invalid-language-profiles");
    let app = profile.open();
    for (profiles, key) in [
        (Value::Null, "/languageProfiles"),
        (json!([]), "/languageProfiles"),
        (json!({"ja": true}), "/languageProfiles/ja"),
        (json!({"en": []}), "/languageProfiles/en"),
        (
            json!({"ja": {"display": null}}),
            "/languageProfiles/ja/display",
        ),
        (
            json!({"ja": {"typing": false}}),
            "/languageProfiles/ja/typing",
        ),
        (
            json!({"en": {"display": "IPA"}}),
            "/languageProfiles/en/display",
        ),
        (
            json!({"ja": {"display": {"showFurigana": "true"}}}),
            "/languageProfiles/ja/display/showFurigana",
        ),
        (
            json!({"ja": {"display": {"showRomajiOnKana": 0}}}),
            "/languageProfiles/ja/display/showRomajiOnKana",
        ),
        (
            json!({"ja": {"typing": {"inputMode": "futureIme"}}}),
            "/languageProfiles/ja/typing/inputMode",
        ),
        (
            json!({"ja": {"typing": {"inputMode": null}}}),
            "/languageProfiles/ja/typing/inputMode",
        ),
        (
            json!({"ja": {"typing": {"inputMode": {"direct": null}}}}),
            "/languageProfiles/ja/typing/inputMode",
        ),
        (
            json!({"ja": {"typing": {"lenientRomajiMatching": []}}}),
            "/languageProfiles/ja/typing/lenientRomajiMatching",
        ),
        (
            json!({"en": {"display": {"showIPA": null}}}),
            "/languageProfiles/en/display/showIPA",
        ),
    ] {
        let mut saved = preferences();
        saved["study"]["languageProfiles"] = profiles;
        let failure = dispatch(
            &app,
            "exportStudy",
            json!({"kind": "backup", "preferences": saved}),
        )
        .unwrap_err();
        assert_eq!(
            failure.to_string(),
            format!("invalid_request: invalid backup preference {key}")
        );
    }
}

#[test]
fn archive_replaces_study_data_and_recovers_preferences_after_reopen() {
    let source = Profile::create("source");
    let target = Profile::create("target");
    let original = source.open();
    let imported = import(
        &original,
        "profile-source",
        "=Original",
        "First sentence. Next sentence.",
    );
    let selected = imported["selection"].clone();
    let note_target = json!({"kind": "sentence", "selection": selected, "sentence": 0});
    let sentence = call(&original, "getPersonalItem", note_target.clone());
    let note = call(
        &original,
        "editPersonalItem",
        json!({
            "target": note_target,
            "mutationId": "save-imported-note",
            "expectedVersion": sentence["version"],
            "action": "saveNote",
            "anchorId": sentence["anchors"][0]["id"],
            "text": "Review before starting the next sentence."
        }),
    );
    call(
        &original,
        "input",
        json!({"selection": selected, "sequence": 0, "key": "z", "elapsedMs": 62}),
    );
    let partial = call(
        &original,
        "input",
        json!({"selection": selected, "sequence": 1, "key": "f", "elapsedMs": 15}),
    );
    let recent_practice = call(&original, "library", Value::Null)["recentPractice"].clone();
    assert_eq!(recent_practice[0]["passages"], 1);
    assert_eq!(recent_practice[0]["completed"], 0);
    let feed = call(
        &original,
        "saveFeed",
        json!({"name": "Public feed", "url": "https://example.org/rss", "language": "en", "enabled": true}),
    );
    let pack_work = call(&original, "library", Value::Null)["works"][0].clone();
    let range = call(
        &original,
        "beginWorkPortion",
        json!({
            "trackId": "ja-zh-CN", "workId": pack_work["id"], "revision": pack_work["revision"], "start": 0, "end": 1
        }),
    );
    let export = call(
        &original,
        "exportStudy",
        json!({"kind": "backup", "preferences": preferences()}),
    );
    let encoded = export["base64"].as_str().unwrap();
    let zip = STANDARD.decode(encoded).unwrap();
    assert!(zip.starts_with(b"PK\x03\x04"));
    assert_eq!(export["extension"], "zip");
    assert_eq!(source.staged_backups(), 0);
    let csv = call(&original, "exportStudy", json!({"kind": "mistakes"}));
    let csv = String::from_utf8(STANDARD.decode(csv["base64"].as_str().unwrap()).unwrap()).unwrap();
    assert!(
        csv.starts_with("learning_language,article_id,revision,title,sentence,unit,word,reading")
    );
    assert!(
        csv.contains("\"'=Original\",\"1\",\"1\",\"First\""),
        "{csv}"
    );

    let restored_app = target.open();
    fs::create_dir(target.0.join("inference")).unwrap();
    fs::write(target.0.join("inference/marker"), b"keep").unwrap();
    let existing = import(
        &restored_app,
        "prior",
        "Prior work",
        "Keep this source until confirmation.",
    );
    let file = json!({"filename": export["filename"], "base64": encoded});
    let mut invalid = zip;
    invalid[97] ^= 1;
    assert!(
        dispatch(
            &restored_app,
            "stageBackup",
            json!({
                "filename": "damaged.zip", "base64": STANDARD.encode(invalid)
            })
        )
        .is_err()
    );
    assert_eq!(target.staged_backups(), 0);
    let preview = call(&restored_app, "stageBackup", file.clone());
    assert_eq!(target.staged_backups(), 1);
    call(
        &restored_app,
        "cancelBackup",
        json!({"token": preview["token"]}),
    );
    assert!(
        dispatch(
            &restored_app,
            "restoreBackup",
            json!({"token": preview["token"]})
        )
        .is_err()
    );
    assert!(dispatch(&restored_app, "open", existing["selection"].clone()).is_ok());
    assert_eq!(target.staged_backups(), 0);

    let validated = call(&restored_app, "stageBackup", file);
    let result = call(
        &restored_app,
        "restoreBackup",
        json!({"token": validated["token"]}),
    );
    assert_eq!(result["preferences"], preferences());
    assert_eq!(target.staged_backups(), 0);
    assert_eq!(
        call(&restored_app, "open", selected.clone())["checkpoint"],
        partial["checkpoint"]
    );
    assert!(dispatch(&restored_app, "open", existing["selection"].clone()).is_err());
    assert!(dispatch(&restored_app, "open", range).is_ok());
    assert!(
        call(&restored_app, "listFeeds", json!({"language": "en"}))
            .as_array()
            .unwrap()
            .contains(&feed)
    );
    assert_eq!(
        fs::read(target.0.join("inference/marker")).unwrap(),
        b"keep"
    );

    drop(restored_app);
    let reopened = target.open();
    assert_eq!(
        call(&reopened, "library", Value::Null)["recentPractice"],
        recent_practice
    );
    assert_eq!(
        call(&reopened, "library", Value::Null)["restoredPreferences"],
        result
    );
    call(
        &reopened,
        "acknowledgeRestore",
        json!({"generation": result["generation"]}),
    );
    assert!(call(&reopened, "library", Value::Null)["restoredPreferences"].is_null());
    assert_eq!(
        call(&reopened, "open", selected)["checkpoint"],
        partial["checkpoint"]
    );
    let saved = call(
        &reopened,
        "getPersonalItem",
        json!({"kind": "saved", "id": note["itemId"]}),
    );
    assert_eq!(saved["favorite"], false);
    assert_eq!(
        saved["notes"][0]["text"],
        "Review before starting the next sentence."
    );
    let context = call(
        &reopened,
        "getPersonalSource",
        json!({
            "target": {"kind": "saved", "id": note["itemId"]},
            "anchorId": saved["notes"][0]["anchorId"],
        }),
    );
    assert_eq!(context["available"], true);
    assert_eq!(context["context"][0]["text"], "First sentence.");
}

#[test]
fn editing_local_text_preserves_old_revision_and_replays_across_restore() {
    let original = Profile::create("revised-source");
    let source = original.open();
    let imported = import(
        &source,
        "rev-article",
        "Original article",
        "First sentence.",
    );
    let previous = &imported["selection"];
    let first_run =
        json!({"selection": previous, "sessionId": "backup-original-run", "inputProfile": {}});
    let opened = call(&source, "beginPractice", first_run.clone());
    let original_session = &opened["checkpoint"]["sessionId"];
    assert!(original_session.is_string());
    let progress = json!({
        "selection": previous, "sessionId": original_session, "expectedVersion": 0,
        "planId": opened["planId"], "mutationId": "first-practice-save",
        "checkpoint": {"sentence": 0, "unit": 0, "typed": "fi", "complete": false},
        "completed": [], "tailMistakes": 2, "acceptedDelta": 2, "errorDelta": 2,
        "lastRejected": false, "elapsedMs": 97
    });
    let partial = call(&source, "savePracticeProgress", progress.clone());
    assert_eq!(partial["checkpoint"]["typed"], "fi");
    assert_eq!(partial["checkpoint"]["mistakeCounts"], json!([[0, 0, 2]]));
    assert_eq!(partial["checkpoint"]["elapsedMs"], 97);
    let edit = json!({
        "requestId": "rev-edit-2", "language": "en", "title": "Updated article",
        "source": {"kind": "text", "text": "Another sentence."},
        "edit": {"articleId": imported["articleId"], "expectedRevision": 1}
    });
    let updated = call(&source, "importArticle", edit.clone());
    assert_eq!(updated["articleId"], imported["articleId"]);
    assert_eq!(updated["revision"], 2);
    let mut stale = edit.clone();
    stale["requestId"] = json!("stale-rev-edit");
    assert!(
        dispatch(&source, "importArticle", stale)
            .unwrap_err()
            .to_string()
            .contains("revision_changed")
    );
    assert_eq!(
        call(&source, "open", previous.clone())["checkpoint"],
        partial["checkpoint"]
    );
    let empty = call(
        &source,
        "beginPractice",
        json!({
            "selection": updated["selection"], "sessionId": "backup-empty-run", "inputProfile": {}
        }),
    );
    assert_eq!(empty["checkpoint"]["sequence"], 0);
    let fresh = call(
        &source,
        "beginPractice",
        json!({
            "selection": updated["selection"], "sessionId": "backup-replacement-run", "inputProfile": {},
            "replace": {"sessionId": "backup-empty-run", "expectedVersion": empty["checkpoint"]["sequence"]}
        }),
    );
    assert_eq!(fresh["checkpoint"]["accepted"], 0);
    assert!(fresh["checkpoint"]["sessionId"].is_string());
    assert_ne!(fresh["checkpoint"]["sessionId"], *original_session);
    assert_ne!(fresh["planId"], opened["planId"]);
    assert_ne!(fresh["session"]["parseId"], opened["session"]["parseId"]);
    let pause = json!({
        "selection": updated["selection"], "sessionId": fresh["session"]["id"],
        "expectedVersion": fresh["checkpoint"]["sequence"], "mutationId": "pause-edited-revision",
        "planId": fresh["planId"], "requestedStatus": "paused", "elapsedMs": 210,
        "checkpoint": {"sentence": 0, "unit": 0, "typed": "", "complete": false},
        "completed": [], "tailMistakes": 0, "acceptedDelta": 0, "errorDelta": 0, "lastRejected": false
    });
    let parked = call(&source, "savePracticeProgress", pause.clone());
    assert_eq!(parked["status"], "paused");
    let current = call(
        &source,
        "loadArticle",
        json!({"articleId": imported["articleId"]}),
    );
    assert_eq!(current["body"], "Another sentence.");
    let library = call(&source, "library", Value::Null);
    assert!(library["lessons"].as_array().unwrap().iter().any(|lesson| {
        lesson["id"] == imported["articleId"]
            && lesson["revision"] == 1
            && lesson["historical"] == true
    }));

    let export = call(
        &source,
        "exportStudy",
        json!({"kind": "backup", "preferences": preferences()}),
    );
    let receiver = Profile::create("revised-receiver");
    let target = receiver.open();
    let stage = call(
        &target,
        "stageBackup",
        json!({"filename": export["filename"], "base64": export["base64"]}),
    );
    call(&target, "restoreBackup", json!({"token": stage["token"]}));
    assert_eq!(call(&target, "importArticle", edit), updated);
    assert_eq!(call(&target, "savePracticeProgress", progress), partial);
    let restored_original = call(
        &target,
        "resumePractice",
        json!({"sessionId": original_session}),
    );
    assert_eq!(restored_original["checkpoint"], partial["checkpoint"]);
    assert_eq!(restored_original["planId"], opened["planId"]);
    assert_eq!(
        restored_original["session"]["parseId"],
        opened["session"]["parseId"]
    );
    assert_eq!(call(&target, "beginPractice", first_run), restored_original);
    let restored_empty = call(
        &target,
        "resumePractice",
        json!({"sessionId": "backup-empty-run"}),
    );
    assert_eq!(restored_empty["session"]["status"], "abandoned");
    assert_eq!(restored_empty["session"]["current"], false);
    assert_eq!(restored_empty["checkpoint"], empty["checkpoint"]);
    assert_eq!(
        call(
            &target,
            "listPracticeAttempts",
            json!({"selection": updated["selection"]})
        ),
        json!([])
    );
    assert_eq!(call(&target, "savePracticeProgress", pause), parked);
    let restored_edited = call(
        &target,
        "resumePractice",
        json!({"sessionId": fresh["session"]["id"]}),
    );
    assert_eq!(restored_edited["session"]["status"], "paused");
    assert_eq!(restored_edited["checkpoint"], parked["checkpoint"]);
    assert_eq!(restored_edited["checkpoint"]["elapsedMs"], 210);
    assert_eq!(
        call(
            &target,
            "loadArticle",
            json!({"articleId": imported["articleId"], "revision": 1})
        )["body"],
        "First sentence."
    );
}

#[test]
fn unencountered_dictionary_word_survives_portable_backup_and_cleanup() {
    let source = Profile::create("dictionary-word-source");
    let original = source.open();
    let target = json!({
        "kind": "dictionary", "trackId": "ja-zh-CN", "surface": "\u{305d}\u{3053}",
        "sense": {"source": "tomoshi", "entry": "1006670:1"}
    });
    let initial = call(&original, "getPersonalItem", target.clone());
    assert_eq!(initial["snapshot"]["kind"], "word");
    assert_eq!(initial["snapshot"]["label"], "\u{305d}\u{3053}");
    assert_eq!(initial["lexicalSeed"]["sense"], target["sense"]);
    assert_eq!(initial["version"], 0);
    assert_eq!(initial["anchors"], json!([]));

    let favorite = call(
        &original,
        "editPersonalItem",
        json!({
            "target": target, "expectedVersion": initial["version"], "mutationId": "catalog-star",
            "action": "setFavorite", "favorite": true
        }),
    );
    assert_eq!(favorite["itemId"], initial["id"]);
    assert_eq!(favorite["version"], 1);
    let invalid = dispatch(
        &original,
        "editPersonalItem",
        json!({
            "target": target, "expectedVersion": favorite["version"], "mutationId": "catalog-fake-anchor",
            "action": "saveNote", "anchorId": "a".repeat(64), "text": "Unknown occurrence."
        }),
    )
    .unwrap_err();
    assert!(invalid.to_string().starts_with("invalid_request:"));

    let note_text = "Compare words for places near the speaker and listener.";
    let note = call(
        &original,
        "editPersonalItem",
        json!({
            "target": target, "expectedVersion": favorite["version"], "mutationId": "catalog-note",
            "action": "saveNote", "text": note_text
        }),
    );
    assert_eq!(note["itemId"], initial["id"]);
    assert_eq!(note["version"], 2);
    let saved_target = json!({"kind": "saved", "id": note["itemId"]});
    let saved = call(&original, "getPersonalItem", saved_target.clone());
    assert_eq!(saved["notes"].as_array().unwrap().len(), 1);
    assert_eq!(saved["notes"][0]["text"], note_text);
    assert!(saved["notes"][0]["anchorId"].is_null());

    let export = call(
        &original,
        "exportStudy",
        json!({"kind": "backup", "preferences": preferences()}),
    );
    drop(original);
    let destination = Profile::create("dictionary-word-destination");
    let restored = destination.open();
    let staged = call(
        &restored,
        "stageBackup",
        json!({"filename": export["filename"], "base64": export["base64"]}),
    );
    call(
        &restored,
        "restoreBackup",
        json!({"token": staged["token"]}),
    );
    drop(restored);

    let reopened = destination.open();
    let item = call(&reopened, "getPersonalItem", saved_target.clone());
    assert_eq!(item["id"], initial["id"]);
    assert_eq!(item["version"], note["version"]);
    assert_eq!(item["snapshot"]["label"], initial["snapshot"]["label"]);
    assert_eq!(item["lexicalSeed"], initial["lexicalSeed"]);
    assert_eq!(item["favorite"], true);
    assert_eq!(item["anchors"], json!([]));
    assert_eq!(item["notes"], saved["notes"]);
    let live = call(&reopened, "getPersonalItem", target.clone());
    assert_eq!(live["id"], item["id"]);
    assert_eq!(live["version"], item["version"]);
    assert_eq!(live["notes"], item["notes"]);

    let estimate = call(
        &reopened,
        "estimateAnalysisCleanup",
        json!({"tier": "clear"}),
    );
    call(
        &reopened,
        "trimArticleAnalysis",
        json!({
            "tier": "clear", "expectedGeneration": estimate["generation"], "mutationId": "catalog-clear"
        }),
    );
    let retained = call(&reopened, "getPersonalItem", saved_target.clone());
    assert_eq!(retained["version"], item["version"]);
    assert_eq!(retained["notes"], item["notes"]);
    let unstarred = call(
        &reopened,
        "editPersonalItem",
        json!({
            "target": saved_target, "expectedVersion": retained["version"], "mutationId": "catalog-unstar",
            "action": "setFavorite", "favorite": false
        }),
    );
    assert_eq!(unstarred["itemId"], item["id"]);
    assert_eq!(unstarred["favorite"], false);
    assert_eq!(
        call(&reopened, "listSavedItems", json!({"filter": "word"}))["items"],
        json!([])
    );
    let notes = call(&reopened, "listSavedItems", json!({"filter": "notes"}));
    assert_eq!(notes["items"][0]["id"], item["id"]);
    assert_eq!(notes["items"][0]["notes"], item["notes"]);
    drop(reopened);

    let starter = Profile::single_pack_by_id("typologue-lang-ja");
    let reduced_pack = destination.0.join("reduced-dictionary");
    let mut manifest: Value =
        serde_json::from_slice(&fs::read(starter.join("manifest.json")).unwrap()).unwrap();
    for file in manifest["files"].as_array_mut().unwrap() {
        let path = file["path"].as_str().unwrap();
        let copied = reduced_pack.join(path);
        fs::create_dir_all(copied.parent().unwrap()).unwrap();
        fs::copy(starter.join(path), &copied).unwrap();
        if file["kind"] == "dictionary" {
            let dictionary = rusqlite::Connection::open(&copied).unwrap();
            assert!(dictionary.execute("DELETE FROM senses WHERE target = 'ja' AND reference = 'zh-CN' AND source = 'tomoshi' AND entry = '1006670:1'", []).unwrap() > 0);
            drop(dictionary);
            let bytes = fs::read(&copied).unwrap();
            file["sha256"] = json!(format!("{:x}", Sha256::digest(&bytes)));
            file["bytes"] = json!(bytes.len());
        }
    }
    fs::write(reduced_pack.join("manifest.json"), manifest.to_string()).unwrap();
    let offline = Application::open(&reduced_pack, &destination.0).unwrap();
    assert!(
        dispatch(&offline, "getPersonalItem", target)
            .unwrap_err()
            .to_string()
            .starts_with("resource_unavailable:")
    );
    let from_snapshot = call(&offline, "getPersonalItem", saved_target);
    assert_eq!(from_snapshot["snapshot"], item["snapshot"]);
    assert_eq!(from_snapshot["notes"], item["notes"]);
}

#[test]
fn verified_cross_article_favorites_and_anchored_notes_survive_cleanup() {
    let profile = Profile::create("favorites");
    let app = profile.open();
    let works = call(&app, "library", Value::Null)["works"]
        .as_array()
        .unwrap()
        .clone();
    let targets = ["soseki-i-am-a-cat", "miyazawa-the-cat-office"].map(|id| {
        let work = works.iter().find(|work| work["id"] == id).unwrap();
        let selection = call(&app, "beginWorkPortion", json!({
            "trackId": "ja-zh-CN", "workId": id, "revision": work["revision"], "start": 0, "end": 1
        }));
        let rows = call(&app, "reviewVocabulary", selection.clone());
        let word = rows.as_array().unwrap().iter()
            .find(|word| word["sense"]["headword"] == "\u{732b}").unwrap();
        let anchor = &word["occurrences"][0];
        json!({
            "kind": "word", "selection": selection, "sentence": anchor[0], "unit": anchor[1],
            "sense": {"source": word["sense"]["source"], "entry": word["sense"]["entry"]}
        })
    });
    let favorite = json!({"target": targets[0], "expectedVersion": 0, "mutationId": "cat-star",
        "action": "setFavorite", "favorite": true});
    let saved = call(&app, "editPersonalItem", favorite.clone());
    assert_eq!(call(&app, "editPersonalItem", favorite), saved);
    let second = call(&app, "getPersonalItem", targets[1].clone());
    assert_eq!(second["id"], saved["itemId"]);
    assert_eq!(second["anchors"].as_array().unwrap().len(), 2);
    let note = call(
        &app,
        "editPersonalItem",
        json!({
            "target": targets[1], "expectedVersion": saved["version"], "mutationId": "cat-note",
            "action": "saveNote", "anchorId": second["anchors"][0]["id"], "text": "Compare the two original sentences."
        }),
    );
    let stale = dispatch(
        &app,
        "editPersonalItem",
        json!({
            "target": targets[1], "expectedVersion": saved["version"], "mutationId": "cat-stale",
            "action": "setFavorite", "favorite": false
        }),
    );
    assert!(
        stale
            .unwrap_err()
            .to_string()
            .starts_with("version_conflict")
    );
    let before = call(&app, "estimateAnalysisCleanup", json!({"tier": "clear"}));
    call(
        &app,
        "trimArticleAnalysis",
        json!({
            "tier": "clear", "expectedGeneration": before["generation"], "mutationId": "favorite-clean-cache"
        }),
    );
    drop(app);

    let app = profile.open();
    let target = json!({"kind": "saved", "id": saved["itemId"]});
    let ready = call(&app, "getPersonalItem", target.clone());
    assert_eq!(ready["favorite"], true);
    let word_form = &ready["snapshot"]["wordForm"];
    assert_eq!(word_form["form"], "\u{732b}");
    assert_eq!(word_form["typingHint"]["keys"], json!(["neko"]));
    assert_ne!(word_form["anchorId"], ready["notes"][0]["anchorId"]);
    let backup = call(
        &app,
        "exportStudy",
        json!({"kind": "backup", "preferences": preferences()}),
    );
    let restored_profile = Profile::create("favorites-word-form-restored");
    let restored = restored_profile.open();
    let staged = call(
        &restored,
        "stageBackup",
        json!({"filename": backup["filename"], "base64": backup["base64"]}),
    );
    call(
        &restored,
        "restoreBackup",
        json!({"token": staged["token"]}),
    );
    let restored_word = call(&restored, "getPersonalItem", target.clone());
    assert_eq!(&restored_word["snapshot"]["wordForm"], word_form);
    assert_eq!(restored_word["notes"], ready["notes"]);
    let anchor = &ready["notes"][0]["anchorId"];
    let request = json!({"target": target, "anchorId": anchor});
    let context = call(&app, "getPersonalSource", request.clone());
    assert_eq!(call(&restored, "getPersonalSource", request), context);
    assert_eq!(context["available"], true);
    assert!(
        context["context"]
            .as_array()
            .unwrap()
            .iter()
            .any(|line| line["highlighted"] == true)
    );
    call(
        &app,
        "editPersonalItem",
        json!({
            "target": target, "expectedVersion": note["version"], "mutationId": "cat-unstar",
            "action": "setFavorite", "favorite": false
        }),
    );
    assert!(
        call(&app, "listSavedItems", json!({"filter": "word"}))["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let retained = call(&app, "listSavedItems", json!({"filter": "notes"}));
    let item = &retained["items"][0];
    assert_eq!(
        item["notes"][0]["text"],
        "Compare the two original sentences."
    );
    call(
        &app,
        "editPersonalItem",
        json!({
            "target": target, "expectedVersion": item["version"], "mutationId": "cat-delete-note",
            "action": "deleteNote", "noteId": item["notes"][0]["id"]
        }),
    );
    assert!(
        call(&app, "listSavedItems", json!({"filter": "notes"}))["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let work = works
        .iter()
        .find(|work| work["id"] == "soseki-i-am-a-cat")
        .unwrap();
    let overlapping = [0, 1].map(|start| {
        let selection = call(
            &app,
            "beginWorkPortion",
            json!({
                "trackId": "ja-zh-CN", "workId": work["id"], "revision": work["revision"],
                "start": start, "end": 2
            }),
        );
        json!({"kind": "sentence", "selection": selection, "sentence": 1 - start})
    });
    let first = call(&app, "getPersonalItem", overlapping[0].clone());
    call(
        &app,
        "editPersonalItem",
        json!({
            "target": overlapping[0], "expectedVersion": first["version"], "mutationId": "sentence-note",
            "action": "saveNote", "anchorId": first["anchors"][0]["id"], "text": "One exact sentence."
        }),
    );
    let same_sentence = call(&app, "getPersonalItem", overlapping[1].clone());
    assert_eq!(same_sentence["id"], first["id"]);
    assert_eq!(same_sentence["anchors"].as_array().unwrap().len(), 1);
    assert_eq!(same_sentence["anchors"][0]["id"], first["anchors"][0]["id"]);
    assert_eq!(same_sentence["notes"][0]["text"], "One exact sentence.");
}

#[test]
fn studied_elements_discover_paged_verified_occurrences_without_saving_them() {
    let profile = Profile::create("studied-elements");
    let app = profile.open();
    let track = "ja-zh-CN";
    let first = call(
        &app,
        "beginWorkPortion",
        json!({
            "trackId": track, "workId": "soseki-i-am-a-cat", "revision": 1, "start": 0, "end": 1,
        }),
    );
    let import_text = |id, title, text| {
        call(
            &app,
            "importArticle",
            json!({
                "requestId": id, "language": "ja", "title": title, "source": {"kind": "text", "text": text},
            }),
        )
    };
    let other = import_text(
        "studied-cat",
        "Studied cats",
        "\u{732b}\u{3067}\u{3042}\u{308b}\u{3002}".repeat(44),
    );
    let unused = import_text(
        "unstudied-cat",
        "Unstudied cat",
        "\u{732b}\u{3067}\u{3042}\u{308b}\u{3002}\u{72ac}\u{3067}\u{3059}\u{3002}".to_owned(),
    );
    let overlap = call(
        &app,
        "beginWorkPortion",
        json!({
            "trackId": track, "workId": other["articleId"], "revision": other["revision"], "start": 0, "end": 2,
        }),
    );
    let practice = |selection: &Value| {
        let lesson = call(&app, "open", selection.clone());
        let key = lesson["lesson"]["sentences"][0]["units"][0]["keys"][0]
            .as_str()
            .unwrap()
            .chars()
            .next()
            .unwrap()
            .to_string();
        let record = call(
            &app,
            "input",
            json!({"selection": selection, "sequence": 0, "key": key}),
        );
        assert_eq!(record["rejected"], false);
        lesson
    };
    let original = practice(&first);
    let words = call(&app, "reviewVocabulary", first.clone());
    let word = words
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["sense"]["headword"] == "\u{732b}")
        .unwrap();
    let target = json!({
        "kind": "word", "selection": first, "sentence": word["occurrences"][0][0],
        "unit": word["occurrences"][0][1], "sense": {"source": word["sense"]["source"], "entry": word["sense"]["entry"]},
    });
    let saved = call(
        &app,
        "editPersonalItem",
        json!({
            "target": target, "action": "setFavorite", "favorite": true, "expectedVersion": 0,
            "mutationId": "save-studied-cat",
        }),
    );
    let favorite = json!({"kind": "saved", "id": saved["itemId"]});
    let links = |target: &Value, offset| {
        call(
            &app,
            "listPersonalOccurrences",
            json!({"target": target, "offset": offset}),
        )
    };
    let empty = links(&favorite, 0);
    assert_eq!(empty["items"], json!([]));
    assert_eq!(empty["omittedSources"], 0);
    practice(&other["selection"]);
    practice(&overlap);

    let mut ids = std::collections::HashSet::new();
    let mut offset = 0;
    loop {
        let response = links(&favorite, offset);
        let items = response["items"].as_array().unwrap();
        assert!(items.len() <= 8);
        for row in items {
            let anchor = &row["anchor"];
            assert_eq!(anchor["title"], "Studied cats");
            assert_eq!(row["matchKind"], "candidate");
            assert!(ids.insert(anchor["id"].as_str().unwrap().to_owned()));
            let source = call(
                &app,
                "getPersonalSource",
                json!({"target": row["target"], "anchorId": anchor["id"]}),
            );
            assert_eq!(source["available"], true);
            assert!(
                source["context"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(
                        |line| line["text"] == "\u{732b}\u{3067}\u{3042}\u{308b}\u{3002}"
                            && line["highlighted"] == true
                    )
            );
        }
        let Some(next) = response["next"].as_u64() else {
            break;
        };
        assert!(next > offset);
        offset = next;
    }
    assert_eq!(ids.len(), 44);
    let still_saved = call(&app, "getPersonalItem", favorite.clone());
    assert_eq!(still_saved["version"], saved["version"]);
    assert_eq!(still_saved["anchors"].as_array().unwrap().len(), 1);

    let grammar = original["lesson"]["sentences"][0]["grammar"]
        .as_array()
        .unwrap();
    let point = grammar
        .iter()
        .position(|card| card["constructionId"] == "typologue-grammar:ja.copula-de-aru")
        .unwrap();
    let construction =
        json!({"kind": "grammar", "selection": first, "sentence": 0, "point": point});
    let grammar = links(&construction, 0);
    assert_eq!(grammar["items"].as_array().unwrap().len(), 8);
    assert!(
        grammar["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["anchor"]["title"] == "Studied cats" && row["matchKind"] == "confirmed")
    );

    let elements = |kind, offset| {
        call(
            &app,
            "listArticleElements",
            json!({
                "selection": first, "kind": kind, "scope": "studied", "offset": offset,
            }),
        )
    };
    let words = elements("word", 0);
    assert_eq!(
        words["choices"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|choice| {
                choice["target"]["sense"]["entry"] == word["sense"]["entry"]
                    && choice["target"]["sense"]["source"] == word["sense"]["source"]
            })
            .count(),
        1
    );
    assert!(
        words["choices"]
            .as_array()
            .unwrap()
            .iter()
            .all(|choice| choice["target"]["selection"]["lessonId"] != unused["articleId"])
    );
    let lines = elements("sentence", 0);
    assert_eq!(lines["choices"].as_array().unwrap().len(), 40);
    let rest = elements("sentence", lines["next"].as_u64().unwrap());
    assert_eq!(rest["choices"].as_array().unwrap().len(), 5);
    assert!(rest["next"].is_null());
    let mismatched = call(
        &app,
        "listArticleElements",
        json!({
            "selection": first, "kind": "word", "scope": "studied",
            "offset": lines["next"], "pageVersion": lines["pageVersion"],
        }),
    );
    assert_eq!(mismatched["reset"], true);
    assert_eq!(mismatched["choices"], json!([]));

    let article = call(
        &app,
        "listArticleElements",
        json!({"selection": other["selection"], "kind": "word"}),
    );

    let db = rusqlite::Connection::open(profile.0.join("study.sqlite3")).unwrap();
    let count = || -> usize {
        db.query_row("SELECT count(*) FROM occurrences", [], |row| row.get(0))
            .unwrap()
    };
    let indexed = count();
    assert!(indexed >= 44);
    let first_page = links(&favorite, 0);
    assert_eq!(first_page["coverage"], "full");
    assert_eq!(count(), indexed);
    let capabilities = |app: &Application| call(app, "library", Value::Null);
    let cross_article = |enabled| call(&app, "setCrossArticleReview", json!({"enabled": enabled}));
    assert_eq!(capabilities(&app)["canReviewAcrossArticles"], true);
    assert_eq!(cross_article(false), false);
    assert_eq!(capabilities(&app)["canReviewAcrossArticles"], false);
    assert_eq!(capabilities(&app)["canUsePersonalRecords"], true);
    assert_eq!(capabilities(&app)["canCleanAnalysis"], true);
    let disabled = call(
        &app,
        "listPersonalOccurrences",
        json!({
            "target": favorite, "offset": first_page["next"], "pageVersion": first_page["pageVersion"],
        }),
    );
    assert_eq!(disabled["reset"], true);
    assert_eq!(disabled["items"], json!([]));
    assert_eq!(disabled["omittedSources"], 0);
    assert_eq!(elements("word", 0)["choices"], json!([]));
    assert_eq!(call(&app, "getPersonalItem", favorite.clone()), still_saved);
    assert_eq!(count(), indexed);
    assert_eq!(cross_article(true), true);
    assert_eq!(links(&favorite, 0), first_page);
    let cleanup = |tier, mutation_id| {
        let request = json!({"tier": tier, "articleId": other["articleId"]});
        let size = call(&app, "estimateAnalysisCleanup", request);
        call(
            &app,
            "trimArticleAnalysis",
            json!({"tier": tier, "articleId": other["articleId"],
            "expectedGeneration": size["generation"], "mutationId": mutation_id}),
        );
        size["bytes"].as_u64().unwrap()
    };
    cleanup("slim", "slim-occurrences");
    assert_eq!(count(), indexed);
    let slim = links(&favorite, 0);
    assert_eq!(slim["items"], first_page["items"]);
    assert_eq!(slim["next"], first_page["next"]);
    assert_eq!(slim["coverage"], "slim");
    assert!(cleanup("clear", "clear-occurrences") > 0);
    assert_eq!(count(), 0);
    let absent = links(&favorite, 0);
    assert_eq!(absent["items"], json!([]));
    assert_eq!(absent["coverage"], "absent");
    assert_eq!(absent["omittedSources"], 2);
    let stale = call(
        &app,
        "listPersonalOccurrences",
        json!({"target": favorite, "offset": slim["next"], "pageVersion": slim["pageVersion"]}),
    );
    assert_eq!(stale["reset"], true);
    assert_eq!(stale["items"], json!([]));
    assert_eq!(stale["omittedSources"], 2);
    let article_page = |offset, restore| {
        call(
            &app,
            "listArticleElements",
            json!({
                "selection": other["selection"], "kind": "word", "offset": offset,
                "pageVersion": article["pageVersion"], "restore": restore,
            }),
        )
    };
    assert_eq!(article_page(1, false)["reset"], true);
    let passive = article_page(0, false);
    assert_eq!(passive["reset"], false);
    assert_eq!(passive["coverage"], "absent");
    assert_eq!(passive["omittedSources"], 1);
    assert_eq!(passive["choices"], json!([]));
    assert_eq!(links(&construction, 0)["items"], json!([]));
    assert!(
        elements("word", 0)["choices"]
            .as_array()
            .unwrap()
            .iter()
            .all(|choice| choice["target"]["selection"]["lessonId"] != other["articleId"])
    );
    assert_eq!(count(), 0);
    assert_eq!(call(&app, "getPersonalItem", favorite.clone()), still_saved);
    assert_eq!(cross_article(false), false);
    assert_eq!(article_page(0, true)["choices"], article["choices"]);
    assert_eq!(links(&favorite, 0)["items"], json!([]));
    assert_eq!(count(), 0);
    assert_eq!(cross_article(true), true);

    call(
        &app,
        "listArticleElements",
        json!({"selection": overlap, "kind": "word"}),
    );
    let restored = links(&favorite, 0);
    assert_eq!(restored["items"].as_array().unwrap().len(), 2);
    assert!(restored["next"].is_null());
    assert_eq!(restored["coverage"], "partial");
    assert_eq!(restored["omittedSources"], 1);
    assert_eq!(links(&construction, 0)["items"], json!([]));
    call(
        &app,
        "listArticleElements",
        json!({"selection": other["selection"], "kind": "word"}),
    );
    let rebuilt_page = links(&favorite, 0);
    for field in ["items", "next", "coverage", "omittedSources"] {
        assert_eq!(rebuilt_page[field], first_page[field]);
    }
    assert_ne!(rebuilt_page["pageVersion"], first_page["pageVersion"]);
    let storage = call(&app, "getStorageOverview", Value::Null);
    let entry = storage["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == format!("article:{}", other["articleId"].as_str().unwrap()))
        .unwrap();
    assert!(
        entry["children"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["id"] == "occurrences" && row["sizeBytes"].as_u64().unwrap() > 0)
    );
    assert_eq!(cross_article(false), false);
    let exported = call(
        &app,
        "exportStudy",
        json!({"kind": "backup", "preferences": preferences()}),
    );
    let receiving = Profile::create("derived-index-reset-on-restore");
    let restored = receiving.open();
    let staged = call(
        &restored,
        "stageBackup",
        json!({"filename": exported["filename"], "base64": exported["base64"]}),
    );
    call(
        &restored,
        "restoreBackup",
        json!({"token": staged["token"]}),
    );
    assert_eq!(capabilities(&restored)["canReviewAcrossArticles"], false);
    call(&restored, "setCrossArticleReview", json!({"enabled": true}));
    assert_eq!(
        call(
            &restored,
            "listPersonalOccurrences",
            json!({"target": favorite})
        )["coverage"],
        "absent"
    );
    assert_eq!(
        call(&restored, "getPersonalItem", favorite.clone()),
        still_saved
    );
    drop(app);
    let reopened = profile.open();
    assert_eq!(capabilities(&reopened)["canReviewAcrossArticles"], false);
    call(&reopened, "setCrossArticleReview", json!({"enabled": true}));
    assert_eq!(
        call(
            &reopened,
            "listPersonalOccurrences",
            json!({"target": favorite})
        ),
        rebuilt_page
    );
}

#[test]
fn curated_relations_follow_catalog_identity_and_locate_attested_sources() {
    let profile = Profile::create("curated-relations");
    let app = profile.open();
    let article = call(
        &app,
        "importArticle",
        json!({
            "requestId": "curated-grammar", "language": "ja", "title": "Catalog constructions",
            "source": {"kind": "text", "text": "\u{732b}\u{3067}\u{3042}\u{308b}\u{3002}\u{9ce5}\u{3067}\u{3059}\u{3002}\u{8d70}\u{308a}\u{307e}\u{3059}\u{3002}"},
        }),
    );
    let mut selection = article["selection"].clone();
    selection["trackId"] = json!("ja-zh-CN");
    let personal = |target| {
        call(
            &app,
            "listRelatedExpressions",
            json!({"kind": "personal", "target": target}),
        )
    };
    let target = json!({"kind": "grammar", "selection": selection, "sentence": 0, "point": 0});
    let original = personal(target.clone());
    assert_eq!(original["construction"]["entryId"], "ja.copula-de-aru");
    assert_eq!(original["links"].as_array().unwrap().len(), 1);
    let edge = &original["links"][0];
    assert_eq!(edge["kind"], "registerContrast");
    assert_eq!(
        edge["evidence"]["catalogId"],
        "typologue-grammar-relationships"
    );
    assert_eq!(edge["evidence"]["revision"], 1);
    assert_eq!(edge["evidence"]["entryId"], "ja.noun-copula-register");

    let next = call(
        &app,
        "listRelatedExpressions",
        json!({
            "kind": "construction", "entryId": edge["construction"]["entryId"],
            "trackId": original["trackId"], "origin": original["origin"],
        }),
    );
    assert_eq!(next["construction"]["form"], "\u{3067}\u{3059}");
    assert_eq!(next["links"].as_array().unwrap().len(), 2);
    assert_eq!(
        next["links"][1]["construction"]["entryId"],
        "ja.polite-masu"
    );
    assert_eq!(
        next["occurrence"]["anchor"]["excerpt"],
        "\u{9ce5}\u{3067}\u{3059}\u{3002}"
    );
    let source = call(
        &app,
        "getPersonalSource",
        json!({
            "target": next["occurrence"]["target"], "anchorId": next["occurrence"]["anchor"]["id"],
        }),
    );
    assert_eq!(
        source["context"][1],
        json!({"sentence": 1, "text": "\u{9ce5}\u{3067}\u{3059}\u{3002}", "highlighted": true, "span": ["\u{9ce5}", "\u{3067}\u{3059}", "\u{3002}"]})
    );
    assert_eq!(source["attribution"]["source"], "local-text");
    assert_eq!(source["selection"], selection);
    let overview = call(&app, "previewArticleOverview", source["selection"].clone());
    assert_eq!(overview["lesson"]["sentences"].as_array().unwrap().len(), 3);
    assert!(overview["checkpoint"]["sessionId"].is_null());

    let saved = call(
        &app,
        "editPersonalItem",
        json!({
            "target": target, "action": "setFavorite", "favorite": true, "expectedVersion": 0,
            "mutationId": "favorite-relationship-origin",
        }),
    );
    let favorite = json!({"kind": "saved", "id": saved["itemId"]});
    assert_eq!(personal(favorite.clone())["links"], original["links"]);
    assert_eq!(
        call(&app, "getPersonalItem", favorite)["version"],
        saved["version"]
    );

    let authored = json!({"trackId": "ja-zh-CN", "lessonId": "soseki-cat-opening", "revision": 1});
    let opened = call(&app, "open", authored.clone());
    let points = opened["lesson"]["sentences"][0]["grammar"]
        .as_array()
        .unwrap();
    let matching_spelling = points
        .iter()
        .position(|point| point["form"] == "\u{3067}\u{3042}\u{308b}")
        .unwrap();
    assert!(personal(json!({"kind": "grammar", "selection": authored, "sentence": 0, "point": matching_spelling})).is_null());
    let catalog_only = call(
        &app,
        "listRelatedExpressions",
        json!({
            "kind": "construction", "entryId": "ja.polite-desu", "trackId": "ja-zh-CN", "origin": authored,
        }),
    );
    assert_eq!(catalog_only["construction"]["form"], "\u{3067}\u{3059}");
    assert!(catalog_only["occurrence"].is_null());

    let korean = call(
        &app,
        "listRelatedExpressions",
        json!({
            "kind": "construction", "entryId": "ko.formal-declarative", "trackId": "ko-ja",
        }),
    );
    assert_eq!(korean["referenceLanguage"], "ja");
    assert_eq!(korean["links"][0]["kind"], "sentenceTypeContrast");
    assert_eq!(
        korean["links"][0]["construction"]["entryId"],
        "ko.formal-question"
    );
    assert!(
        korean["links"][0]["explanation"]
            .as_str()
            .unwrap()
            .contains("\u{6587}\u{672b}\u{8868}\u{73fe}")
    );
    assert!(
        dispatch(
            &app,
            "listRelatedExpressions",
            json!({
                "kind": "construction", "entryId": "ja.polite-desu", "trackId": "ko-ja",
            })
        )
        .is_err()
    );
}

#[test]
fn favorite_word_parts_of_speech_filter_before_pagination() {
    let profile = Profile::create("favorite-word-parts-of-speech");
    let app = profile.open();
    let db = rusqlite::Connection::open(profile.0.join("study.sqlite3")).unwrap();
    for index in 0..86 {
        // The most recent unfiltered page has only verbs and a legacy snapshot.
        let part = if index < 43 { "noun" } else { "verb" };
        let mut snapshot = json!({
            "kind": "word", "language": "ja", "label": format!("word-{index}"),
            "keys": [], "portableGloss": true,
        });
        if index != 85 {
            snapshot["classifications"] = json!({
                "source": "dictionary", "edition": "test", "tags": [
                    {"axis": "partOfSpeech", "value": part, "sourceTag": part},
                    {"axis": "lexical", "value": "noun", "sourceTag": "other"},
                ],
            });
        }
        db.execute(
            "INSERT INTO personal_items(id, kind, version, favorite, updated_at, value)
             VALUES (?1, 'word', 1, 1, ?2, ?3)",
            rusqlite::params![
                format!("word-{index:02}"),
                index,
                json!({"snapshot": snapshot, "anchors": [], "notes": []}).to_string(),
            ],
        )
        .unwrap();
    }
    let all = call(&app, "listSavedItems", json!({"filter": "word"}));
    assert_eq!(all["items"].as_array().unwrap().len(), 40);
    assert_eq!(all["items"][0]["id"], "word-85");
    assert_eq!(all["partsOfSpeech"], json!(["noun", "verb"]));

    let first = call(
        &app,
        "listSavedItems",
        json!({"filter": "word", "partOfSpeech": "noun"}),
    );
    let second = call(
        &app,
        "listSavedItems",
        json!({"filter": "word", "partOfSpeech": "noun", "after": first["next"]}),
    );
    assert_eq!(first["items"].as_array().unwrap().len(), 40);
    assert_eq!(second["items"].as_array().unwrap().len(), 3);
    assert_eq!(second["next"], Value::Null);
    let ids: Vec<_> = first["items"]
        .as_array()
        .unwrap()
        .iter()
        .chain(second["items"].as_array().unwrap())
        .map(|row| row["id"].as_str().unwrap())
        .collect();
    let expected: Vec<_> = (0..43)
        .rev()
        .map(|index| format!("word-{index:02}"))
        .collect();
    assert_eq!(ids, expected);
    assert_eq!(second["partsOfSpeech"], all["partsOfSpeech"]);
    assert!(
        dispatch(
            &app,
            "listSavedItems",
            json!({"filter": "notes", "partOfSpeech": "noun"})
        )
        .is_err()
    );
}

#[test]
fn saved_originals_preserve_their_credit_and_recover_it_for_legacy_snapshots() {
    let profile = Profile::create("saved-source-attribution");
    let app = profile.open();
    let target = json!({
        "kind": "sentence",
        "selection": {"trackId": "ja-zh-CN", "lessonId": "soseki-cat-opening", "revision": 1},
        "sentence": 0,
    });
    let favorite = call(
        &app,
        "editPersonalItem",
        json!({
            "target": target, "expectedVersion": 0, "mutationId": "credit-favorite",
            "action": "setFavorite", "favorite": true,
        }),
    );
    let saved = json!({"kind": "saved", "id": favorite["itemId"]});
    let item = call(&app, "getPersonalItem", saved.clone());
    let anchor = &item["anchors"][0];
    let request = json!({"target": saved, "anchorId": anchor["id"]});
    let original = call(&app, "getPersonalSource", request.clone());
    let credit = &original["attribution"];
    assert_eq!(credit, &anchor["attribution"]);
    assert_eq!(credit["author"], "\u{590f}\u{76ee}\u{6f31}\u{77f3}");
    assert!(credit["name"].as_str().unwrap().contains("Aozora Bunko"));
    assert!(
        credit["url"]
            .as_str()
            .unwrap()
            .starts_with("https://www.aozora.gr.jp/")
    );
    assert_eq!(
        original["context"][0]["span"],
        json!(["", original["excerpt"], ""])
    );
    drop(app);

    let db = rusqlite::Connection::open(profile.0.join("study.sqlite3")).unwrap();
    let id = favorite["itemId"].as_str().unwrap();
    db.execute(
        "UPDATE personal_items SET value = json_remove(value, '$.anchors[0].attribution') WHERE id = ?1",
        [id],
    ).unwrap();
    let app = profile.open();
    assert_eq!(call(&app, "getPersonalSource", request.clone()), original);
    drop(app);

    db.execute(
        "UPDATE personal_items SET value = json_set(value, '$.anchors[0].attribution', json(?1), '$.anchors[0].scope', ?2) WHERE id = ?3",
        (&credit.to_string(), "removed-release", id),
    ).unwrap();
    let app = profile.open();
    let unavailable = call(&app, "getPersonalSource", request);
    assert_eq!(unavailable["available"], false);
    assert!(unavailable.get("selection").is_none());
    assert_eq!(unavailable["attribution"], *credit);
    assert_eq!(unavailable["author"], original["author"]);
    assert_eq!(unavailable["excerpt"], original["excerpt"]);
}

#[test]
fn mistake_drill_projects_committed_input_without_changing_practice() {
    let profile = Profile::create("mistake-drill");
    let app = profile.open();
    let track = "ja-zh-CN";
    let original = json!({"trackId": track, "lessonId": "soseki-cat-opening", "revision": 1});
    let generate = |selection| {
        call(
            &app,
            "generateMistakeDrill",
            json!({"trackId": track, "selection": selection}),
        )
    };
    assert_eq!(generate(Value::Null), json!([]));
    let initial = call(&app, "open", original.clone());
    let word = &initial["lesson"]["sentences"][0]["units"][0];
    let wrong = call(
        &app,
        "input",
        json!({"selection": original, "sequence": 0, "key": "x"}),
    );
    assert_eq!(wrong["rejected"], true);
    let after = call(
        &app,
        "input",
        json!({"selection": original, "sequence": 1, "key": "x"}),
    );
    let scoped = generate(original.clone());
    assert_eq!(scoped.as_array().unwrap().len(), 1);
    let card = &scoped[0];
    assert_eq!(card["word"], word["text"]);
    let source = &card["sources"][0];
    assert_eq!(source["selection"], original);
    assert_eq!(source["sentence"], 0);
    assert_eq!(source["unit"], 0);
    assert_eq!(source["excerpt"], initial["lesson"]["sentences"][0]["text"]);
    let check = |input| {
        call(
            &app,
            "checkMistakeWord",
            json!({
                "selection": &source["selection"], "sentence": source["sentence"], "unit": source["unit"],
                "inputProfile": card["inputProfile"], "input": input,
            }),
        )
    };
    assert_eq!(check("x")["correct"], false);
    assert_eq!(check(word["keys"][0].as_str().unwrap())["correct"], true);
    assert_eq!(
        call(&app, "open", original.clone())["checkpoint"],
        after["checkpoint"]
    );
    let restarted = call(
        &app,
        "restart",
        json!({"selection": original, "sequence": after["checkpoint"]["sequence"]}),
    );
    assert_eq!(restarted["checkpoint"]["errors"], 0);
    assert_eq!(generate(original.clone()), scoped);
    let archived = call(&app, "listPracticeAttempts", json!({"selection": original}));
    assert_eq!(archived.as_array().unwrap().len(), 1);
    assert_eq!(archived[0]["errors"], 2);
    assert_eq!(archived[0]["sequence"], after["checkpoint"]["sequence"]);
    assert_eq!(
        call(
            &app,
            "listPracticeAttempts",
            json!({
                "selection": original, "before": archived[0]["sequence"]
            })
        ),
        json!([])
    );
    assert!(
        dispatch(
            &app,
            "restart",
            json!({
                "selection": original, "sequence": after["checkpoint"]["sequence"]
            })
        )
        .is_err()
    );

    let work = call(&app, "library", Value::Null)["works"]
        .as_array()
        .unwrap()
        .iter()
        .find(|work| work["id"] == "soseki-i-am-a-cat")
        .unwrap()
        .clone();
    let portion = call(
        &app,
        "beginWorkPortion",
        json!({
            "trackId": track, "workId": work["id"], "revision": work["revision"], "start": 2, "end": 3,
        }),
    );
    let state = call(
        &app,
        "configurePractice",
        json!({
            "selection": portion, "inputProfile": {"mode": "japaneseIme", "lenient": true, "autoSkipPunctuation": true},
        }),
    );
    assert_eq!(state["checkpoint"]["inputProfile"]["mode"], "japaneseIme");
    let invalid = call(
        &app,
        "input",
        json!({"selection": portion, "sequence": 0, "key": "x"}),
    );
    assert_eq!(invalid["rejected"], true);
    let ime = generate(portion.clone());
    let source = &ime[0]["sources"][0];
    assert_eq!(source["selection"], portion);
    let source_address = json!({
        "selection": source["selection"], "sentence": source["sentence"], "unit": source["unit"],
    });
    let context = call(&app, "getMistakeSource", source_address.clone());
    let preview = call(
        &app,
        "workPreview",
        json!({"trackId": track, "workId": work["id"], "revision": work["revision"], "start": 2, "end": 3, "windowStart": 0}),
    );
    let expected: Vec<_> = preview["sentences"]
        .as_array()
        .unwrap()
        .iter()
        .take(7)
        .map(|line| json!({"sentence": line["index"], "text": line["text"], "highlighted": line["index"] == 2}))
        .collect();
    assert_eq!(context, json!(expected));
    assert_eq!(context[2]["text"], source["excerpt"]);
    let mut unavailable = source_address.clone();
    unavailable["selection"]["revision"] = json!(9999);
    assert_eq!(call(&app, "getMistakeSource", unavailable), Value::Null);
    let correct = call(
        &app,
        "checkMistakeWord",
        json!({
            "selection": portion, "sentence": source["sentence"], "unit": source["unit"],
            "inputProfile": ime[0]["inputProfile"], "input": ime[0]["word"],
        }),
    );
    assert_eq!(correct["correct"], true);
    assert_eq!(
        call(&app, "open", portion)["checkpoint"],
        invalid["checkpoint"]
    );
    assert_eq!(generate(Value::Null).as_array().unwrap().len(), 2);

    let backup = call(
        &app,
        "exportStudy",
        json!({"kind": "backup", "preferences": preferences()}),
    );
    let receiver = Profile::create("mistake-drill-archive");
    let restored = receiver.open();
    let stage = call(
        &restored,
        "stageBackup",
        json!({"filename": backup["filename"], "base64": backup["base64"]}),
    );
    call(&restored, "restoreBackup", json!({"token": stage["token"]}));
    assert_eq!(
        call(
            &restored,
            "listPracticeAttempts",
            json!({"selection": original})
        ),
        archived
    );
    assert_eq!(
        call(
            &restored,
            "generateMistakeDrill",
            json!({"trackId": track, "selection": original})
        ),
        scoped
    );
    assert_eq!(call(&restored, "getMistakeSource", source_address), context);
}
