use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use typologue::{Application, Request};

struct Workspace(PathBuf);

impl Workspace {
    fn create() -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let name = format!(
            "typologue-core-test-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(name);
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn pack(name: &str) -> PathBuf {
    let expected_id = format!("typologue-{name}");
    if let Some(path) = std::env::var_os("TYPOLOGUE_TEST_PACK").map(PathBuf::from) {
        if name == "starter" {
            let builds = path.join("language-packs/builds");
            if builds.is_dir() && !typologue::Pack::discover_all_in(&builds).is_empty() {
                return builds;
            }
            if !typologue::Pack::discover_all_in(&path).is_empty() {
                return path;
            }
        }
        if let Some(found) = typologue::Pack::discover_in(&path, Some(&expected_id), Some(name)) {
            return found;
        }
        if let Some(parent) = path.parent()
            && let Some(found) =
                typologue::Pack::discover_in(parent, Some(&expected_id), Some(name))
        {
            return found;
        }
    }
    let fallback = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../resources");
    if name == "starter" {
        let builds = fallback.join("language-packs/builds");
        if builds.is_dir() && !typologue::Pack::discover_all_in(&builds).is_empty() {
            return builds;
        }
    }
    typologue::Pack::discover_in(&fallback, Some(&expected_id), Some(name))
        .unwrap_or_else(|| panic!("{expected_id} manifest.json not found"))
}

fn single_corpus_pack() -> PathBuf {
    let root = pack("starter");
    if root.join("lessons.json").is_file() {
        return root;
    }
    let packs = typologue::Pack::discover_all_in(&root);
    packs
        .iter()
        .find(|dir| dir.file_name().and_then(|n| n.to_str()) == Some("typologue-corpus-ja"))
        .or_else(|| packs.iter().find(|dir| dir.join("lessons.json").is_file()))
        .cloned()
        .expect("at least one corpus pack with lessons.json must exist")
}

fn call(engine: &Application, operation: &str, payload: Value) -> Value {
    engine.dispatch(request(operation, payload)).unwrap()
}

fn request(operation: &str, payload: Value) -> Request {
    serde_json::from_value(json!({"operation": operation, "payload": payload})).unwrap()
}

fn selection(track: &str, lesson: &str) -> Value {
    json!({"trackId": track, "lessonId": lesson, "revision": 1})
}

fn type_text(engine: &Application, selection: &Value, text: &str, mut sequence: u64) -> Value {
    let mut checkpoint = Value::Null;
    for key in text.chars() {
        let answer = call(
            engine,
            "input",
            json!({"selection": selection, "sequence": sequence, "key": key.to_string()}),
        );
        assert_eq!(answer["rejected"], false, "key {key}");
        checkpoint = answer["checkpoint"].clone();
        sequence = checkpoint["sequence"].as_u64().unwrap();
    }
    checkpoint
}

#[test]
#[ignore = "requires a compiled pack with both Japanese construction catalogs"]
fn irodori_action_request_relation_preserves_both_attested_occurrences() {
    let pack = PathBuf::from(std::env::var_os("TYPOLOGUE_RELATIONSHIP_TEST_PACK").unwrap());
    let workspace = Workspace::create();
    let app = Application::open(&pack, &workspace.0).unwrap();
    let answers = [
        (
            "typologue-japanese-expressions:request-te-kudasai",
            "\u{624b}\u{4f1d}\u{3063}\u{3066}\u{304f}\u{3060}\u{3055}\u{3044}\u{3002}",
            "\u{624b}\u{4f1d}\u{3063}\u{3066}\u{304f}\u{3060}\u{3055}\u{3044}",
        ),
        (
            "typologue-japanese-constructions:benefactive-te-kureru",
            "\u{7a93}\u{3092}\u{9589}\u{3081}\u{3066}\u{304f}\u{308c}\u{308b}\u{ff1f}",
            "\u{9589}\u{3081}\u{3066}\u{304f}\u{308c}\u{308b}",
        ),
    ];
    let article = call(
        &app,
        "importArticle",
        json!({
            "requestId": "irodori-request-register",
            "language": "ja",
            "title": "Requests in context",
            "source": {"kind": "text", "text": format!("{}{}", answers[0].1, answers[1].1)},
        }),
    );
    let mut selection = article["selection"].clone();
    selection["trackId"] = json!("ja-zh-CN");
    let opened = call(&app, "open", selection.clone());
    let sentences = opened["lesson"]["sentences"].as_array().unwrap();

    for (index, (entry, original, _)) in answers.iter().enumerate() {
        let other = 1 - index;
        let sentence = &sentences[index];
        assert_eq!(sentence["text"], *original);
        let point = sentence["grammar"]
            .as_array()
            .unwrap()
            .iter()
            .position(|grammar| grammar["constructionId"] == *entry)
            .unwrap();
        let target =
            json!({"kind": "grammar", "selection": selection, "sentence": index, "point": point});
        let current = call(
            &app,
            "listRelatedExpressions",
            json!({"kind": "personal", "target": target}),
        );
        assert_eq!(current["occurrence"]["target"], target);
        assert_eq!(current["occurrence"]["anchor"]["excerpt"], *original);
        let edge = current["links"]
            .as_array()
            .unwrap()
            .iter()
            .find(|link| link["construction"]["entryId"] == answers[other].0)
            .unwrap();
        assert_eq!(edge["kind"], "requestContrast");
        assert_eq!(
            edge["evidence"],
            json!({
                "source": "The Japan Foundation",
                "catalogId": "typologue-published-grammar-relationships",
                "revision": 3,
                "entryId": "ja.polite-and-casual-action-requests",
                "locator": "Irodori Starter, Lesson 10, grammar note 1 (p. 19)",
                "url": "https://www.irodori.jpf.go.jp/assets/data/starter/pdf/X_L10.pdf#page=19",
            })
        );
        assert!(
            edge["explanation"]
                .as_str()
                .unwrap()
                .contains("\u{4ee5}\u{5347}\u{8c03}\u{8bf4}\u{6210}\u{95ee}\u{53e5}")
        );

        let related = call(
            &app,
            "listRelatedExpressions",
            json!({
                "kind": "construction", "entryId": edge["construction"]["entryId"],
                "trackId": current["trackId"], "origin": current["origin"],
            }),
        );
        assert_eq!(related["occurrence"]["anchor"]["excerpt"], answers[other].1);
        assert_eq!(related["occurrence"]["target"]["sentence"], other);
        assert_eq!(related["occurrence"]["target"]["selection"], selection);
        let source = call(
            &app,
            "getPersonalSource",
            json!({
                "target": related["occurrence"]["target"],
                "anchorId": related["occurrence"]["anchor"]["id"],
            }),
        );
        assert_eq!(source["selection"], selection);
        assert_eq!(source["context"][other]["text"], answers[other].1);
        assert_eq!(source["context"][other]["highlighted"], true);
        assert_eq!(source["context"][other]["span"][1], answers[other].2);
        let related_point = related["occurrence"]["target"]["point"].as_u64().unwrap() as usize;
        let related_grammar = &sentences[other]["grammar"][related_point];
        assert_eq!(related_grammar["constructionId"], answers[other].0);
        assert_eq!(
            related["occurrence"]["anchor"]["units"],
            related_grammar["anchor"],
        );
        assert_eq!(current["construction"]["entryId"], *entry);
        assert_eq!(
            current["occurrence"]["anchor"]["units"],
            sentence["grammar"][point]["anchor"],
        );
    }
    assert_eq!(
        call(&app, "open", selection)["checkpoint"],
        opened["checkpoint"]
    );
}

#[test]
#[ignore = "requires a compiled revision 18 or newer starter or expanded pack"]
fn voa_dialogues_play_publisher_audio_and_keep_the_excerpts_checkpoint() {
    let upgraded = PathBuf::from(std::env::var_os("TYPOLOGUE_DIALOGUE_TEST_PACK").unwrap());
    let manifest: Value =
        serde_json::from_slice(&fs::read(upgraded.join("manifest.json")).unwrap()).unwrap();
    let previous = pack(match manifest["id"].as_str() {
        Some("typologue-starter") => "starter",
        Some("typologue-expanded") => "expanded",
        id => panic!("expected a Typologue starter or expanded pack, got {id:?}"),
    });
    let workspace = Workspace::create();
    let excerpt = selection("en-zh-CN", "voa-welcome");
    let checkpoint = {
        let app = Application::open(&previous, &workspace.0).unwrap();
        type_text(&app, &excerpt, "i a", 0)
    };
    let app = Application::open(&upgraded, &workspace.0).unwrap();
    let library = call(&app, "library", Value::Null);
    let revision = library["packRevision"].as_u64().unwrap();
    assert!(revision >= 18);
    let mut dialogues = vec![
        ("voa-level-1-lesson-1", 17, "Pete", "Anna"),
        ("voa-level-1-lesson-2", 23, "Jonathan", "Pete"),
    ];
    if revision >= 29 {
        dialogues.push(("voa-level-1-lesson-3", 49, "Anna", "Anna"));
    }
    if revision >= 30 {
        dialogues.push(("voa-level-1-lesson-4", 37, "Anna", "Pete"));
        let source = &library["sources"]["voa-lesson-4"];
        assert_eq!(source["discoverGroup"], "voa-lesson-1");
        assert_eq!(
            source["url"],
            "https://learningenglish.voanews.com/a/lets-learn-english-lesson-4/3168920.html"
        );
    }
    if revision >= 33 {
        dialogues.push(("voa-level-1-lesson-5", 20, "Anna", "Anna"));
        let source = &library["sources"]["voa-lesson-5"];
        assert_eq!(source["discoverGroup"], "voa-lesson-1");
        assert_eq!(
            source["terms"],
            "https://learningenglish.voanews.com/p/6861.html"
        );
    }
    if revision >= 35 {
        dialogues.push(("voa-level-1-lesson-6", 49, "Anna", "Anna"));
        let source = &library["sources"]["voa-lesson-6"];
        assert_eq!(source["discoverGroup"], "voa-lesson-1");
        assert_eq!(
            source["url"],
            "https://learningenglish.voanews.com/a/lets-learn-english-lesson-6-where-is-the-gym/3225958.html"
        );
    }
    if revision >= 19 {
        let lessons = library["lessons"].as_array().unwrap();
        let find = |id: &str| lessons.iter().find(|lesson| lesson["id"] == id).unwrap();
        for pair in dialogues.windows(2) {
            assert_eq!(find(pair[0].0)["nextLessonId"], pair[1].0);
        }
        assert!(
            find(dialogues.last().unwrap().0)
                .get("nextLessonId")
                .is_none()
        );
        assert!(find("voa-welcome").get("nextLessonId").is_none());
    }
    let available: Vec<&str> = library["lessons"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| item["id"].as_str())
        .filter(|id| id.starts_with("voa-level-1-"))
        .take(dialogues.len())
        .collect();
    assert_eq!(
        available,
        dialogues
            .iter()
            .map(|dialogue| dialogue.0)
            .collect::<Vec<_>>()
    );
    let sessions = call(&app, "listPracticeSessions", json!({}));
    for (id, count, speaker, third_speaker) in dialogues {
        let lesson = selection("en-zh-CN", id);
        let overview = call(&app, "previewArticleOverview", lesson.clone());
        let sentences = overview["lesson"]["sentences"].as_array().unwrap();
        assert_eq!(sentences.len(), count);
        assert_eq!(sentences[0]["speaker"], speaker);
        assert!(sentences.iter().all(|sentence| {
            sentence["speaker"].is_string() && sentence["translations"]["zh-CN"].is_string()
        }));
        let context = call(
            &app,
            "getPassageContext",
            json!({"selection": lesson, "sentence": 0, "units": [0, 1]}),
        );
        assert_eq!(context[0]["speaker"], speaker);
        assert_eq!(context[0]["text"], sentences[0]["text"]);
        assert_eq!(context[0]["span"][1], sentences[0]["units"][0]["text"]);
        assert_eq!(context[0]["highlighted"], true);
        assert_eq!(context[1]["speaker"], speaker);
        assert_eq!(context[2]["speaker"], third_speaker);
        let mistakes = call(
            &app,
            "getMistakeSource",
            json!({"selection": lesson, "sentence": 0, "unit": 0}),
        );
        assert_eq!(mistakes[0]["speaker"], speaker);
        assert_eq!(mistakes[0]["text"], sentences[0]["text"]);
        let target = json!({"kind": "sentence", "selection": lesson, "sentence": 0});
        let item = call(&app, "getPersonalItem", target.clone());
        let original = call(
            &app,
            "getPersonalSource",
            json!({"target": target, "anchorId": item["anchors"][0]["id"]}),
        );
        assert_eq!(original["context"][0]["speaker"], speaker);
        assert_eq!(original["context"][0]["text"], sentences[0]["text"]);
        assert_eq!(overview["overviewSpeech"]["passageClip"], true);
        let audio = call(
            &app,
            "speakOverview",
            json!({"selection": lesson, "part": "passage"}),
        );
        let encoded = audio
            .as_str()
            .unwrap()
            .strip_prefix("data:audio/mpeg;base64,")
            .unwrap();
        assert_eq!(
            STANDARD.decode(encoded).unwrap(),
            fs::read(upgraded.join(format!("voice/{id}/passage.mp3"))).unwrap()
        );
        let sentence_audio = call(&app, "speak", json!({"selection": lesson, "sentence": 0}));
        assert!(
            sentence_audio
                .as_str()
                .unwrap()
                .starts_with("data:audio/wav;base64,UklGR")
        );
    }
    assert_eq!(call(&app, "listPracticeSessions", json!({})), sessions);
    assert_eq!(
        call(&app, "previewArticleOverview", excerpt.clone())["checkpoint"],
        checkpoint
    );
    let second = selection("en-zh-CN", "voa-level-1-lesson-2");
    let overview = call(&app, "previewArticleOverview", second.clone());
    let identifier = overview["lesson"]["sentences"][9]["units"]
        .as_array()
        .unwrap()
        .iter()
        .find(|unit| unit["text"] == "B4")
        .unwrap();
    assert_eq!(identifier["keys"], json!(["b4"]));
    let result = type_text(&app, &second, "hey pete", 0);
    assert_eq!(result["sentence"], 1);
    drop(app);
    let app = Application::open(&upgraded, &workspace.0).unwrap();
    assert_eq!(
        call(&app, "previewArticleOverview", second.clone())["checkpoint"],
        result
    );
    if revision >= 29 {
        let keys = |units: &[Value]| {
            units
                .iter()
                .filter_map(|unit| unit["keys"][0].as_str())
                .collect::<String>()
        };
        let sentence_keys = |sentences: &[Value]| {
            sentences
                .iter()
                .map(|line| keys(line["units"].as_array().unwrap()))
                .collect::<String>()
        };
        let completed = type_text(
            &app,
            &second,
            &sentence_keys(&overview["lesson"]["sentences"].as_array().unwrap()[1..]),
            result["sequence"].as_u64().unwrap(),
        );
        assert_eq!(completed["complete"], true);
        let third = selection("en-zh-CN", "voa-level-1-lesson-3");
        let third_overview = call(&app, "previewArticleOverview", third.clone());
        let sentences = third_overview["lesson"]["sentences"].as_array().unwrap();
        let phone_sentence = 9;
        assert_eq!(sentences[phone_sentence]["speaker"], "Anna");
        assert_eq!(sentences[phone_sentence + 1]["speaker"], "Man");
        let units = sentences[phone_sentence]["units"].as_array().unwrap();
        let phone = units
            .windows(3)
            .position(|parts| {
                parts[0]["text"] == "555" && parts[1]["text"] == "-" && parts[2]["text"] == "8986"
            })
            .unwrap();
        assert_eq!(units[phone]["keys"], json!(["555"]));
        assert_eq!(units[phone + 1]["keys"], json!([]));
        assert_eq!(units[phone + 2]["keys"], json!(["8986"]));
        let mut prefix = sentence_keys(&sentences[..phone_sentence]);
        prefix.push_str(&keys(&units[..phone]));
        prefix.push_str("555898");
        let partial = type_text(&app, &third, &prefix, 0);
        assert_eq!(partial["sentence"], phone_sentence);
        assert_eq!(partial["unit"], phone + 2);
        assert_eq!(partial["typed"], "898");
        assert_ne!(partial["sessionId"], completed["sessionId"]);
        drop(app);

        let app = Application::open(&upgraded, &workspace.0).unwrap();
        assert_eq!(call(&app, "open", second.clone())["checkpoint"], completed);
        assert_eq!(call(&app, "open", third.clone())["checkpoint"], partial);
        let continued = type_text(&app, &third, "6", partial["sequence"].as_u64().unwrap());
        assert_eq!(continued["sentence"], phone_sentence + 1);
        assert_eq!(continued["typed"], "");
        if revision >= 30 {
            let third_completed = type_text(
                &app,
                &third,
                &sentence_keys(&sentences[phone_sentence + 1..]),
                continued["sequence"].as_u64().unwrap(),
            );
            assert_eq!(third_completed["complete"], true);
            let fourth = selection("en-zh-CN", "voa-level-1-lesson-4");
            let fourth_overview = call(&app, "previewArticleOverview", fourth.clone());
            assert_eq!(fourth_overview["lesson"]["source"], "voa-lesson-4");
            assert_eq!(
                fourth_overview["lesson"]["sentences"][0]["text"],
                "Pete, hi!"
            );
            assert!(fourth_overview["checkpoint"]["sessionId"].is_null());
            let fourth_partial = type_text(&app, &fourth, "pe", 0);
            assert_eq!(fourth_partial["typed"], "pe");
            assert_ne!(fourth_partial["sessionId"], third_completed["sessionId"]);
            let mut checkpoints = vec![
                (excerpt, checkpoint),
                (second, completed),
                (third, third_completed),
            ];
            if revision >= 33 {
                let fourth_keys =
                    sentence_keys(fourth_overview["lesson"]["sentences"].as_array().unwrap());
                let fourth_completed = type_text(
                    &app,
                    &fourth,
                    fourth_keys.strip_prefix("pe").unwrap(),
                    fourth_partial["sequence"].as_u64().unwrap(),
                );
                assert_eq!(fourth_completed["complete"], true);
                let fifth = selection("en-zh-CN", "voa-level-1-lesson-5");
                let preview = call(&app, "previewArticleOverview", fifth.clone());
                assert!(preview["checkpoint"]["sessionId"].is_null());
                let fifth_partial = type_text(&app, &fifth, "he", 0);
                assert_eq!(fifth_partial["typed"], "he");
                assert_ne!(fifth_partial["sessionId"], fourth_completed["sessionId"]);
                checkpoints.push((fourth, fourth_completed));
                if revision >= 35 {
                    let fifth_keys =
                        sentence_keys(preview["lesson"]["sentences"].as_array().unwrap());
                    let fifth_completed = type_text(
                        &app,
                        &fifth,
                        fifth_keys.strip_prefix("he").unwrap(),
                        fifth_partial["sequence"].as_u64().unwrap(),
                    );
                    assert_eq!(fifth_completed["complete"], true);
                    let sixth = selection("en-zh-CN", "voa-level-1-lesson-6");
                    let preview = call(&app, "previewArticleOverview", sixth.clone());
                    assert!(preview["checkpoint"]["sessionId"].is_null());
                    let sentences = preview["lesson"]["sentences"].as_array().unwrap();
                    assert_eq!(
                        sentences[1]["text"],
                        "I'm Anna and I live in Washington, D.C."
                    );
                    assert_eq!(
                        sentences[23]["text"],
                        "The gym is across from \u{2026} what?"
                    );
                    let sixth_partial = type_text(&app, &sixth, "hi th", 0);
                    assert_eq!(sixth_partial["typed"], "th");
                    assert_ne!(sixth_partial["sessionId"], fifth_completed["sessionId"]);
                    checkpoints.push((fifth, fifth_completed));
                    checkpoints.push((sixth, sixth_partial));
                } else {
                    checkpoints.push((fifth, fifth_partial));
                }
            } else {
                checkpoints.push((fourth, fourth_partial));
            }
            drop(app);
            let app = Application::open(&upgraded, &workspace.0).unwrap();
            for (selection, saved) in checkpoints {
                assert_eq!(call(&app, "open", selection)["checkpoint"], saved);
            }
        }
    }
}

#[test]
fn discover_reads_the_pinned_editorial_summary_without_starting_practice() {
    let workspace = Workspace::create();
    let engine = Application::open(&pack("starter"), &workspace.0).unwrap();
    let before = call(&engine, "listPracticeSessions", json!({}));
    let address = json!({
        "trackId": "ja-zh-CN", "articleId": "soseki-cat-opening", "revision": 1, "kind": "lesson"
    });
    let preview = call(&engine, "discoverPreview", address.clone());
    assert_eq!(preview["summaryAudio"], true);
    assert!(preview["summary"]["text"].is_string());
    let audio = call(&engine, "speakDiscoverSummary", address.clone());
    assert_eq!(
        audio,
        call(
            &engine,
            "speakOverview",
            json!({"selection": selection("ja-zh-CN", "soseki-cat-opening"), "part": "summary"})
        )
    );
    assert!(
        audio
            .as_str()
            .unwrap()
            .starts_with("data:audio/wav;base64,UklGR")
    );
    let mut stale = address;
    stale["revision"] = json!(99);
    assert!(
        engine
            .dispatch(request("speakDiscoverSummary", stale))
            .is_err()
    );
    let work = json!({
        "trackId": "ja-zh-CN", "articleId": "soseki-i-am-a-cat", "revision": 1, "kind": "work"
    });
    let preview = call(&engine, "discoverPreview", work.clone());
    assert_eq!(preview["summaryAudio"], false);
    assert!(preview.get("summary").is_none());
    assert!(
        engine
            .dispatch(request("speakDiscoverSummary", work))
            .is_err()
    );
    assert_eq!(call(&engine, "listPracticeSessions", json!({})), before);
}

#[test]
fn article_overview_reads_the_full_lesson_and_existing_checkpoint_without_writing() {
    let workspace = Workspace::create();
    let engine = Application::open(&pack("starter"), &workspace.0).unwrap();
    let selected = selection("ja-zh-CN", "soseki-cat-opening");
    let original_sessions = call(&engine, "listPracticeSessions", json!({}));
    let original_library = call(&engine, "library", Value::Null);
    let overview = call(&engine, "previewArticleOverview", selected.clone());
    assert_eq!(original_library["canPreviewArticleOverview"], true);
    assert_eq!(overview["lesson"]["id"], selected["lessonId"]);
    assert_eq!(overview["lesson"]["revision"], selected["revision"]);
    assert_eq!(overview["lesson"]["sentences"].as_array().unwrap().len(), 2);
    assert_eq!(overview["overviewSpeech"]["passageClip"], true);
    assert_eq!(overview["overviewSpeech"]["summary"], true);
    assert!(overview["checkpoint"]["sessionId"].is_null());
    assert_eq!(
        call(&engine, "listPracticeSessions", json!({})),
        original_sessions
    );
    assert_eq!(call(&engine, "library", Value::Null), original_library);

    let started = call(
        &engine,
        "beginPractice",
        json!({
            "selection": selected, "sessionId": "overview-start", "inputProfile": {}
        }),
    );
    let checkpoint = type_text(&engine, &selected, "wa", 0);
    let pause = call(
        &engine,
        "savePracticeProgress",
        json!({
            "selection": selected, "sessionId": "overview-start", "planId": started["planId"],
            "expectedVersion": checkpoint["sequence"], "mutationId": "overview-pause",
            "requestedStatus": "paused", "elapsedMs": 0,
            "checkpoint": {"sentence": checkpoint["sentence"], "unit": checkpoint["unit"],
                "typed": checkpoint["typed"], "complete": false},
            "completed": [], "tailMistakes": 0, "acceptedDelta": 0, "errorDelta": 0, "lastRejected": false
        }),
    );
    let saved_sessions = call(&engine, "listPracticeSessions", json!({}));
    assert_eq!(pause["status"], "paused");
    assert_eq!(
        call(&engine, "previewArticleOverview", selected.clone())["checkpoint"],
        pause["checkpoint"]
    );
    assert_eq!(
        call(&engine, "listPracticeSessions", json!({})),
        saved_sessions
    );

    let mut stale = selected;
    stale["revision"] = json!(2);
    let failure = engine
        .dispatch(request("previewArticleOverview", stale))
        .unwrap_err();
    assert_eq!(
        serde_json::to_value(failure).unwrap()["code"],
        "revision_changed"
    );
}

#[test]
fn tracks_use_resource_practice_and_resume_contracts() {
    let workspace = Workspace::create();
    let engine = Application::open(&pack("starter"), &workspace.0).unwrap();
    let library = call(&engine, "library", Value::Null);
    assert_eq!(library["tracks"].as_array().unwrap().len(), 6);
    let selections = [
        (
            selection("ja-zh-CN", "soseki-cat-opening"),
            "zh-CN",
            "wagahaihanekodearunamaehamadanai",
        ),
        (
            selection("ja-en", "irodori-greetings"),
            "en",
            "ohayougozaimasukonnitiwa",
        ),
        (
            selection("en-zh-CN", "voa-welcome"),
            "zh-CN",
            "I am PeteNice to meet you",
        ),
    ];
    for (selected, reference, input) in selections {
        let opened = call(&engine, "open", selected.clone());
        let first = &opened["lesson"]["sentences"][0];
        assert!(opened["lesson"]["summary"]["translations"][reference].is_string());
        if selected["lessonId"] == "soseki-cat-opening" {
            let particle = &first["units"][1];
            assert_eq!(particle["romaji"], "ha");
            assert_eq!(particle["pronunciation"], "wa");
            assert_eq!(particle["keys"], json!(["ha"]));
        }
        for part in ["passage", "summary"] {
            let audio = call(
                &engine,
                "speakOverview",
                json!({"selection": selected, "part": part}),
            );
            assert!(
                audio
                    .as_str()
                    .unwrap()
                    .starts_with("data:audio/wav;base64,UklGR")
            );
        }
        assert!(
            first["translations"][reference]
                .as_str()
                .is_some_and(|value| !value.is_empty())
        );
        assert!(
            first["grammar"][0]["explanation"][reference]
                .as_str()
                .is_some()
        );
        let address = json!({"selection": selected, "sentence": 0, "unit": 0});
        let senses = call(&engine, "lookup", address.clone());
        assert!(!senses.as_array().unwrap().is_empty());
        let clip = call(&engine, "speak", address);
        assert!(
            clip.as_str()
                .unwrap()
                .starts_with("data:audio/wav;base64,UklGR")
        );
        let checkpoints = type_text(&engine, &selected, input, 0);
        assert_eq!(checkpoints["complete"], true);
        assert_eq!(checkpoints["accepted"], input.len());
    }

    let selected = selection("ja-zh-CN", "irodori-greetings");
    let shared = selection("ja-en", "irodori-greetings");
    let completed = call(&engine, "open", selected.clone())["checkpoint"].clone();
    assert_eq!(
        completed,
        call(&engine, "open", shared.clone())["checkpoint"]
    );
    assert_eq!(completed["complete"], true);
    let reset = call(
        &engine,
        "restart",
        json!({"selection": selected, "sequence": completed["sequence"]}),
    );
    let start = reset["checkpoint"]["sequence"].as_u64().unwrap();
    let partial = type_text(&engine, &selected, "oha", start);
    assert_eq!(partial["typed"], "oha");
    assert_eq!(partial, call(&engine, "open", shared)["checkpoint"]);
    let bad = call(
        &engine,
        "input",
        json!({"selection": selected, "sequence": start + 3, "key": "x", "elapsedMs": 1234}),
    );
    assert_eq!(bad["rejected"], true);
    assert_eq!(bad["checkpoint"]["typed"], "oha");
    assert_eq!(bad["checkpoint"]["errors"], 1);
    assert_eq!(bad["checkpoint"]["elapsedMs"], 1234);
    let stale = engine.dispatch(request(
        "input",
        json!({"selection": selected, "sequence": start + 3, "key": "y"}),
    ));
    assert_eq!(
        serde_json::to_value(stale.unwrap_err()).unwrap()["code"],
        "version_conflict"
    );
    drop(engine);

    let engine = Application::open(&pack("starter"), &workspace.0).unwrap();
    assert_eq!(
        call(&engine, "open", selected.clone())["checkpoint"],
        bad["checkpoint"]
    );
    let restarted = call(
        &engine,
        "restart",
        json!({"selection": selected, "sequence": start + 4}),
    );
    assert_eq!(restarted["checkpoint"]["typed"], "");
    assert_eq!(restarted["checkpoint"]["errors"], 0);
}

#[test]
fn review_groups_occurrences_and_keeps_familiarity_and_mistakes() {
    let workspace = Workspace::create();
    let starter = pack("starter");
    let selected = selection("ja-zh-CN", "soseki-cat-opening");
    let engine = Application::open(&starter, &workspace.0).unwrap();
    let review = call(&engine, "reviewVocabulary", selected.clone());
    let particle = review
        .as_array()
        .unwrap()
        .iter()
        .find(|word| word["sense"]["headword"] == "\u{306f}")
        .unwrap();
    assert_eq!(particle["sense"]["source"], "editorial");
    assert_eq!(particle["occurrences"], json!([[0, 1], [1, 1]]));
    assert_eq!(particle["unfamiliar"], false);
    let mark = json!({"selection": selected, "id": particle["id"], "unfamiliar": true});
    call(&engine, "setReviewUnfamiliar", mark.clone());
    call(&engine, "setReviewUnfamiliar", mark.clone());
    let error = call(
        &engine,
        "input",
        json!({"selection": selected, "sequence": 0, "key": "x"}),
    );
    assert_eq!(error["checkpoint"]["mistyped"], json!([[0, 0]]));
    let completed = type_text(&engine, &selected, "wagahaihanekodearunamaehamadanai", 1);
    assert_eq!(completed["complete"], true);
    drop(engine);

    let engine = Application::open(&starter, &workspace.0).unwrap();
    let find_particle = || {
        let rows = call(&engine, "reviewVocabulary", selected.clone());
        rows.as_array()
            .unwrap()
            .iter()
            .find(|word| word["id"] == particle["id"])
            .unwrap()
            .clone()
    };
    assert_eq!(find_particle()["unfamiliar"], true);
    let english = call(
        &engine,
        "reviewVocabulary",
        selection("ja-en", "soseki-cat-opening"),
    );
    assert!(
        english
            .as_array()
            .unwrap()
            .iter()
            .any(|word| word["id"] == particle["id"] && word["unfamiliar"] == true)
    );
    assert_eq!(
        call(&engine, "open", selected.clone())["checkpoint"],
        completed
    );
    call(
        &engine,
        "setReviewUnfamiliar",
        json!({"selection": selected, "id": particle["id"], "unfamiliar": false}),
    );
    assert_eq!(find_particle()["unfamiliar"], false);
}

#[test]
fn retry_and_skip_preserve_lifetime_progress_and_resume() {
    let workspace = Workspace::create();
    let engine = Application::open(&pack("starter"), &workspace.0).unwrap();
    let selected = selection("ja-zh-CN", "soseki-cat-opening");
    let rejected = call(
        &engine,
        "input",
        json!({"selection": selected, "sequence": 0, "key": "x", "elapsedMs": 150}),
    );
    assert_eq!(rejected["rejected"], true);
    let checkpoint = type_text(&engine, &selected, "wagahai", 1);
    assert_eq!(checkpoint["unit"], 1);

    let edit = |operation: &str, checkpoint: &Value| {
        call(
            &engine,
            operation,
            json!({"selection": selected, "sequence": checkpoint["sequence"], "elapsedMs": 25}),
        )["checkpoint"]
            .clone()
    };
    let skipped = edit("skipWord", &checkpoint);
    assert_eq!(skipped["unit"], 2);
    assert_eq!(skipped["skipped"], json!([[0, 1]]));
    let partial = type_text(
        &engine,
        &selected,
        "n",
        skipped["sequence"].as_u64().unwrap(),
    );
    let retried = edit("retrySentence", &partial);
    assert_eq!(retried["sentence"], 0);
    assert_eq!(retried["unit"], 0);
    assert_eq!(retried["typed"], "");
    assert_eq!(retried["reachedUnit"], 2);
    assert_eq!(retried["accepted"], 8);
    assert_eq!(retried["errors"], 1);
    assert_eq!(retried["elapsedMs"], 200);
    assert_eq!(retried["mistyped"], json!([[0, 0]]));
    assert_eq!(retried["sentenceRetried"], true);

    let skip_previously_typed = edit("skipWord", &retried);
    assert_eq!(skip_previously_typed["unit"], 1);
    assert_eq!(skip_previously_typed["skipped"], json!([[0, 1]]));
    let typed = type_text(
        &engine,
        &selected,
        "ha",
        skip_previously_typed["sequence"].as_u64().unwrap(),
    );
    assert!(typed.get("skipped").is_none());
    assert_eq!(typed["accepted"], 10);
    assert_eq!(typed["elapsedMs"], 225);
    let conflict = engine.dispatch(request(
        "skipWord",
        json!({"selection": selected, "sequence": retried["sequence"]}),
    ));
    assert_eq!(
        serde_json::to_value(conflict.unwrap_err()).unwrap()["code"],
        "version_conflict"
    );
    assert_eq!(typed, call(&engine, "open", selected.clone())["checkpoint"]);
    drop(engine);

    let engine = Application::open(&pack("starter"), &workspace.0).unwrap();
    assert_eq!(typed, call(&engine, "open", selected)["checkpoint"]);
}

#[test]
fn topic_particle_resumes_with_written_form() {
    let workspace = Workspace::create();
    let engine = Application::open(&pack("starter"), &workspace.0).unwrap();
    let selected = selection("ja-zh-CN", "soseki-cat-opening");
    let at_particle = type_text(&engine, &selected, "wagahai", 0);
    assert_eq!(at_particle["unit"], 1);
    let db = rusqlite::Connection::open(workspace.0.join("study.sqlite3")).unwrap();
    let mut legacy = at_particle.clone();
    legacy["typed"] = json!("w");
    legacy["accepted"] = json!(8);
    assert_eq!(
        db.execute(
            "UPDATE checkpoints SET value = ?1 WHERE lesson = 'soseki-cat-opening'",
            [legacy.to_string()],
        )
        .unwrap(),
        1
    );

    assert_eq!(
        call(&engine, "open", selected.clone())["checkpoint"],
        at_particle
    );
    let rejected = call(
        &engine,
        "input",
        json!({"selection": selected, "sequence": at_particle["sequence"], "key": "w"}),
    );
    assert_eq!(rejected["rejected"], true);
    assert_eq!(rejected["checkpoint"]["unit"], 1);
    assert_eq!(rejected["checkpoint"]["typed"], "");
    let sequence = rejected["checkpoint"]["sequence"].as_u64().unwrap();
    let next = type_text(&engine, &selected, "ha", sequence);
    assert_eq!(next["unit"], 2);
    assert_eq!(next["accepted"], 9);
}

#[test]
fn japanese_input_profiles_pin_composition_and_punctuation_to_the_attempt() {
    let workspace = Workspace::create();
    let pack = pack("starter");
    let engine = Application::open(&pack, &workspace.0).unwrap();
    let selected = selection("ja-zh-CN", "soseki-cat-opening");
    let ime = json!({"mode": "japaneseIme", "lenient": true, "autoSkipPunctuation": false});
    let opened = call(
        &engine,
        "configurePractice",
        json!({"selection": selected, "inputProfile": ime}),
    );
    assert_eq!(opened["inputKeys"][0][0], json!(["\u{543e}\u{8f29}"]));
    assert_eq!(opened["inputKeys"][0][4], json!(["\u{3002}"]));

    let first = type_text(&engine, &selected, "\u{543e}", 0);
    assert_eq!(first["typed"], "\u{543e}");
    assert_eq!(first["unit"], 0);
    drop(engine);

    let engine = Application::open(&pack, &workspace.0).unwrap();
    let reference = selection("ja-en", "soseki-cat-opening");
    let reopened = call(
        &engine,
        "configurePractice",
        json!({
            "selection": reference,
            "inputProfile": {"mode": "direct", "lenient": false, "autoSkipPunctuation": true}
        }),
    );
    assert_eq!(reopened["checkpoint"]["inputProfile"], ime);
    assert_eq!(reopened["checkpoint"]["typed"], "\u{543e}");
    let before_stop = type_text(
        &engine,
        &reference,
        "\u{8f29}\u{306f}\u{732b}\u{3067}\u{3042}\u{308b}",
        1,
    );
    assert_eq!(before_stop["sentence"], 0);
    assert_eq!(before_stop["unit"], 4);
    let after_stop = type_text(
        &engine,
        &reference,
        "\u{3002}",
        before_stop["sequence"].as_u64().unwrap(),
    );
    assert_eq!(after_stop["sentence"], 1);

    let greetings = selection("ja-en", "irodori-greetings");
    let strict = call(
        &engine,
        "configurePractice",
        json!({
            "selection": greetings,
            "inputProfile": {"mode": "direct", "lenient": false, "autoSkipPunctuation": true}
        }),
    );
    assert_eq!(strict["inputKeys"][1][0], json!(["konnichiwa"]));
    let partial = type_text(&engine, &greetings, "ohayougozaimasukonni", 0);
    let rejected = call(
        &engine,
        "input",
        json!({
            "selection": greetings,
            "sequence": partial["sequence"],
            "key": "t"
        }),
    );
    assert_eq!(rejected["rejected"], true);
    assert_eq!(rejected["checkpoint"]["typed"], "konni");
}

#[test]
fn korean_import_keeps_shifted_dubeolsik_keys_and_resumes_across_references() {
    let workspace = Workspace::create();
    let pack = pack("starter");
    let engine = Application::open(&pack, &workspace.0).unwrap();
    let imported = call(
        &engine,
        "importArticle",
        json!({
            "requestId": "ko-typing-test",
            "language": "ko",
            "title": "Dubeolsik",
            "source": {"kind": "text", "text": "\u{ae4c}\u{ce58}."}
        }),
    );
    let chosen = &imported["selection"];
    let opened = call(&engine, "open", chosen.clone());
    assert_eq!(
        opened["lesson"]["sentences"][0]["units"][0]["keys"],
        json!(["Rkcl"])
    );
    let rejected = call(
        &engine,
        "input",
        json!({"selection": chosen, "sequence": 0, "key": "r"}),
    );
    assert_eq!(rejected["rejected"], true);
    assert_eq!(
        call(&engine, "library", Value::Null)["recentPractice"],
        json!([])
    );
    let first = type_text(&engine, chosen, "R", 1);
    assert_eq!(first["typed"], "R");

    drop(engine);
    let engine = Application::open(&pack, &workspace.0).unwrap();
    let mut japanese = chosen.clone();
    japanese["trackId"] = json!("ko-ja");
    assert_eq!(
        call(&engine, "open", japanese.clone())["checkpoint"]["typed"],
        "R"
    );
    let complete = type_text(&engine, &japanese, "kcl", 2);
    assert_eq!(complete["complete"], true);
    let history = call(&engine, "library", Value::Null);
    assert_eq!(history["recentPractice"][0]["language"], "ko");
    assert_eq!(history["recentPractice"][0]["passages"], 1);
    assert_eq!(history["recentPractice"][0]["completed"], 1);
    assert_eq!(
        history["completionDates"][0]["lessonId"],
        japanese["lessonId"]
    );
    assert_eq!(
        history["completionDates"][0]["day"],
        history["recentPractice"][0]["day"]
    );
}

#[test]
fn corruption_is_detected_at_open() {
    let workspace = Workspace::create();
    let copy = workspace.0.join("pack");
    fn copy_directory(from: &std::path::Path, to: &std::path::Path) {
        fs::create_dir(to).unwrap();
        for entry in fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let path = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_directory(&entry.path(), &path);
            } else {
                fs::copy(entry.path(), path).unwrap();
            }
        }
    }
    copy_directory(&single_corpus_pack(), &copy);
    let name = copy.join("lessons.json");
    let mut bytes = fs::read(&name).unwrap();
    bytes[0] = b'!';
    fs::write(&name, bytes).unwrap();
    let failure = Application::open(&copy, &workspace.0.join("study"))
        .err()
        .unwrap();
    assert!(failure.to_string().contains("integrity check failed"));
}

#[test]
fn daily_estimates_use_committed_sentence_observations() {
    let workspace = Workspace::create();
    let timing = json!({"language": "en", "quantity": 100, "unit": "words"});
    let engine = Application::open(&pack("starter"), &workspace.0).unwrap();
    let baseline = call(&engine, "estimateStudyTime", timing.clone());
    assert_eq!(baseline["personalized"], false);
    for id in ["voa-welcome", "kirkham-grammar"] {
        let selected = selection("en-zh-CN", id);
        let opened = call(&engine, "open", selected.clone());
        let mut sequence = 0;
        for sentence in opened["lesson"]["sentences"].as_array().unwrap() {
            for unit in sentence["units"].as_array().unwrap() {
                if let Some(keys) = unit["keys"][0].as_str() {
                    for key in keys.chars() {
                        let result = call(
                            &engine,
                            "input",
                            json!({"selection": selected, "sequence": sequence, "key": key.to_string(), "elapsedMs": 1_500}),
                        );
                        assert_eq!(result["rejected"], false);
                        sequence = result["checkpoint"]["sequence"].as_u64().unwrap();
                    }
                }
            }
        }
        assert_eq!(
            call(&engine, "open", selected)["checkpoint"]["complete"],
            true
        );
    }
    let adapted = call(&engine, "estimateStudyTime", timing.clone());
    assert_eq!(adapted["personalized"], true);
    assert_ne!(adapted["minMinutes"], baseline["minMinutes"]);
    drop(engine);

    let engine = Application::open(&pack("starter"), &workspace.0).unwrap();
    assert_eq!(call(&engine, "estimateStudyTime", timing), adapted);
    let work = json!({
        "trackId": "ja-en", "workId": "soseki-i-am-a-cat", "revision": 1,
        "targetQuantity": 8, "targetUnit": "words", "preferOver": true
    });
    let preview = call(&engine, "workPreview", work);
    assert_eq!(preview["targetUnit"], "words");
    assert_eq!(preview["targetQuantity"], 8);
    assert!(preview["words"].as_u64().unwrap() >= 8);
    assert!(preview["characters"].as_u64().unwrap() > 8);
    assert!(preview["estimate"]["minMinutes"].as_u64().unwrap() >= 1);
}

#[test]
fn storage_groups_portion_caches_under_the_work_and_reconciles_bytes() {
    let workspace = Workspace::create();
    let engine = Application::open(&pack("starter"), &workspace.0).unwrap();
    let path = workspace.0.join("study.sqlite3");
    let db = rusqlite::Connection::open(path).unwrap();
    for (fingerprint, lesson, value) in [
        ("first", "soseki-i-am-a-cat--0-1", "first"),
        ("second", "soseki-i-am-a-cat--1-2", "second"),
    ] {
        db.execute(
            "INSERT INTO article_analysis VALUES (?1, ?2, 'summary', 'ja', ?3)",
            rusqlite::params![fingerprint, lesson, value],
        )
        .unwrap();
    }
    let snapshot = call(&engine, "getStorageOverview", Value::Null);
    let categories = snapshot["categories"].as_object().unwrap();
    let entries = snapshot["entries"].as_array().unwrap();
    let size = |entry: &Value| entry["sizeBytes"].as_u64().unwrap();
    let total: u64 = categories
        .values()
        .map(|value| value.as_u64().unwrap())
        .sum();
    assert_eq!(entries.iter().map(size).sum::<u64>(), total);
    assert_eq!(snapshot["totalBytes"], total);
    assert!(categories["languagePack"].as_u64().unwrap() > 0);
    assert!(categories["voicePack"].as_u64().unwrap() > 0);
    let recordings: Vec<&Value> = entries
        .iter()
        .filter(|entry| entry["details"]["kind"] == "recordings")
        .collect();
    assert!(!recordings.is_empty());
    let details_for = |language: &str| {
        recordings
            .iter()
            .map(|entry| &entry["details"])
            .find(|details| {
                details["languages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|item| item["tag"] == language && item["canPreview"] == true)
            })
    };
    let sample = |language: &str| {
        let details = details_for(language).unwrap_or(&recordings[0]["details"]);
        json!({
            "releaseId": details["releaseEntry"], "fingerprint": details["fingerprint"],
            "language": language
        })
    };
    let mut clips = Vec::new();
    for language in ["ja", "en"] {
        let details = details_for(language)
            .unwrap_or_else(|| panic!("missing recordings entry for {language}"));
        assert!(
            details["releaseEntry"]
                .as_str()
                .unwrap()
                .starts_with("bundled")
        );
        let clip = call(&engine, "previewResourceRecording", sample(language));
        assert!(
            clip.as_str()
                .unwrap()
                .starts_with("data:audio/wav;base64,UklGR")
        );
        clips.push(clip);
    }
    assert_ne!(clips[0], clips[1]);
    let mut stale = sample("ja");
    stale["fingerprint"] = json!("stale");
    for invalid in [stale, sample("../ja"), sample("und")] {
        assert!(
            engine
                .dispatch(request("previewResourceRecording", invalid))
                .is_err()
        );
    }
    assert_eq!(categories["articleCache"], 11);
    let cached = entries
        .iter()
        .find(|entry| entry["category"] == "articleCache")
        .unwrap();
    assert_eq!(cached["id"], "article:soseki-i-am-a-cat");
    assert_eq!(cached["sizeBasis"], "estimated");
    assert_eq!(
        cached["children"]
            .as_array()
            .unwrap()
            .iter()
            .map(size)
            .sum::<u64>(),
        11
    );
    assert_eq!(
        call(&engine, "getStorageOverview", Value::Null)["generation"],
        snapshot["generation"]
    );
}

#[test]
fn storage_attributes_archived_practice_and_study_activity() {
    let workspace = Workspace::create();
    let database = workspace.0.join("study.sqlite3");
    let engine = Application::open(&pack("starter"), &workspace.0).unwrap();
    let selection = selection("ja-en", "irodori-greetings");
    let checkpoint = type_text(&engine, &selection, "oha", 0);
    call(
        &engine,
        "restart",
        json!({"selection": selection, "sequence": checkpoint["sequence"]}),
    );
    drop(engine);

    let engine = Application::open(&pack("starter"), &workspace.0).unwrap();
    let db = rusqlite::Connection::open(database).unwrap();
    let text = |sql| {
        db.query_row(sql, [], |row| row.get::<_, String>(0))
            .unwrap()
    };
    let current = text("SELECT value FROM checkpoints");
    let archived = text("SELECT value FROM practice_attempts");
    let (language, day, pack, lesson): (String, String, String, String) = db
        .query_row(
            "SELECT language, day, pack, lesson FROM study_activity",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();

    let snapshot = call(&engine, "getStorageOverview", Value::Null);
    let other = snapshot["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == "other")
        .unwrap();
    let children = other["children"].as_array().unwrap();
    let history = children
        .iter()
        .find(|entry| entry["id"] == "practice-records")
        .unwrap();
    assert_eq!(history["sizeBasis"], "estimated");
    assert_eq!(
        history["sizeBytes"],
        current.len() + archived.len() + language.len() + day.len() + pack.len() + lesson.len()
    );
    assert_eq!(
        other["sizeBytes"],
        children
            .iter()
            .map(|entry| entry["sizeBytes"].as_u64().unwrap())
            .sum::<u64>()
    );
    assert_eq!(snapshot["categories"]["otherLocalData"], other["sizeBytes"]);
}

#[test]
fn storage_accounts_for_each_imported_parse_and_protects_pinned_input() {
    let workspace = Workspace::create();
    let engine = Application::open(&pack("starter"), &workspace.0).unwrap();
    let original = call(
        &engine,
        "importArticle",
        json!({
            "requestId": "cache-original", "title": "First article", "language": "en",
            "source": {"kind": "text", "text": "The caf\u{00e9} is open."}
        }),
    );
    let id = original["articleId"].as_str().unwrap();
    let detail = || {
        let snapshot = call(&engine, "getStorageOverview", Value::Null);
        let entries = snapshot["entries"].as_array().unwrap();
        let size = |entry: &Value| entry["sizeBytes"].as_u64().unwrap();
        assert_eq!(
            snapshot["totalBytes"].as_u64().unwrap(),
            entries.iter().map(size).sum::<u64>()
        );
        let entry = entries
            .iter()
            .find(|entry| entry["id"] == format!("article:{id}"))
            .unwrap();
        let children = entry["children"].as_array().unwrap();
        assert_eq!(size(entry), children.iter().map(size).sum::<u64>());
        children.clone()
    };
    let original_sizes = detail();
    for child in [&original_sizes[0], &original_sizes[2]] {
        assert!(child["sizeBytes"].as_u64().unwrap() > 0);
        assert!(child["protectedBytes"].is_null());
    }
    let session = call(
        &engine,
        "beginPractice",
        json!({
            "selection": original["selection"], "sessionId": "cache-practice", "inputProfile": {}
        }),
    );
    call(
        &engine,
        "importArticle",
        json!({
            "requestId": "cache-next-revision", "title": "Updated article", "language": "en",
            "source": {"kind": "text", "text": "The library is closed."},
            "edit": {"articleId": id, "expectedRevision": 1}
        }),
    );
    let db = rusqlite::Connection::open(workspace.0.join("study.sqlite3")).unwrap();
    db.execute(
        "INSERT INTO article_analysis VALUES ('cache-summary', ?1, 'summary', 'en', '{}')",
        [id],
    )
    .unwrap();
    let before = detail();
    assert_eq!(before[1]["sizeBytes"], 2);
    for index in [0, 2] {
        let protected = before[index]["protectedBytes"].as_u64().unwrap();
        assert_eq!(Some(protected), original_sizes[index]["sizeBytes"].as_u64());
        assert!(before[index]["sizeBytes"].as_u64().unwrap() > protected);
    }
    let estimate = call(
        &engine,
        "estimateAnalysisCleanup",
        json!({"tier": "clear", "articleId": id}),
    );
    assert_eq!(estimate["bytes"], 2);
    call(
        &engine,
        "trimArticleAnalysis",
        json!({"tier": "clear", "articleId": id, "expectedGeneration": estimate["generation"],
            "mutationId": "cache-clear"}),
    );
    let after = detail();
    assert_eq!(after[0], before[0]);
    assert_eq!(after[1]["sizeBytes"], 0);
    assert_eq!(after[2], before[2]);
    assert_eq!(
        call(
            &engine,
            "resumePractice",
            json!({"sessionId": "cache-practice"})
        )["planId"],
        session["planId"]
    );
}

#[cfg(target_os = "linux")]
#[test]
fn storage_attributes_shared_translation_model_files_once() {
    use std::os::unix::fs::PermissionsExt;

    let workspace = Workspace::create();
    let inference = workspace.0.join("inference");
    fs::create_dir(&inference).unwrap();
    let runner = inference.join("llama-completion");
    let runner_data = b"#!/bin/sh\nexit 0\n";
    let weights = b"local model fixture";
    fs::write(&runner, runner_data).unwrap();
    fs::set_permissions(&runner, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(inference.join("model.gguf"), weights).unwrap();

    let engine = Application::open(&pack("starter"), &workspace.0).unwrap();
    let snapshot = call(&engine, "getStorageOverview", Value::Null);
    let entries = snapshot["entries"].as_array().unwrap();
    let model = entries
        .iter()
        .find(|entry| entry["id"] == "local-inference")
        .unwrap();
    let translation = entries
        .iter()
        .find(|entry| entry["id"] == "local-translation")
        .unwrap();
    let local_bytes = runner_data.len() + weights.len();
    assert_eq!(model["sizeBytes"], local_bytes);
    assert_eq!(model["details"]["runtime"], "llama.cpp");
    assert_eq!(model["details"]["source"], "profile");
    assert_eq!(translation["sizeBytes"], 0);
    assert_eq!(translation["details"]["sharedBytes"], local_bytes);
    assert_eq!(translation["details"]["modelEntry"], model["id"]);
    assert_eq!(
        translation["details"]["directions"]["ja"],
        json!(["en", "zh-CN"])
    );
    assert_eq!(snapshot["categories"]["languageModel"], local_bytes);
    assert_eq!(snapshot["categories"]["translationModel"], 0);
}

#[test]
#[ignore = "requires the separately generated expanded pack"]
fn expanded_pack_reads_corresponding_corpus_and_attribution() {
    let workspace = Workspace::create();
    let app = Application::open(&pack("expanded"), &workspace.0).unwrap();
    let selection = selection("en-zh-CN", "voa-welcome");
    let examples = call(
        &app,
        "examples",
        json!({"selection": selection, "sentence": 1}),
    );
    assert!(examples.as_array().unwrap().iter().any(|example| {
        example["originalId"] == 499617
            && example["referenceId"] == 493913
            && !example["referenceContributor"].as_str().unwrap().is_empty()
    }));
}

#[test]
fn old_reference_checkpoints_resume_under_the_learning_language() {
    let workspace = Workspace::create();
    let selected = selection("ja-en", "soseki-cat-opening");
    let seed = Application::open(&pack("starter"), &workspace.0).unwrap();
    let active_pack_id = call(&seed, "library", Value::Null)["packId"]
        .as_str()
        .unwrap()
        .to_owned();
    drop(seed);
    let db = rusqlite::Connection::open(workspace.0.join("study.sqlite3")).unwrap();
    let older = json!({
        "sequence": 4, "sentence": 0, "unit": 0, "typed": "wa",
        "accepted": 2, "errors": 2, "complete": false
    });
    let newer = json!({
        "sequence": 3, "sentence": 0, "unit": 0, "typed": "wag",
        "accepted": 3, "errors": 0, "complete": false
    });
    for (track, stored) in [("ja-en", older), ("ja-zh-CN", newer)] {
        db.execute(
            "INSERT INTO checkpoints VALUES (?1, ?2, 'soseki-cat-opening', 1, ?3)",
            rusqlite::params![active_pack_id, track, stored.to_string()],
        )
        .unwrap();
    }
    let invalidated_prefix = json!({
        "sessionId": "legacy-prefix", "sequence": 2, "sentence": 0, "unit": 0,
        "typed": "zz", "accepted": 2, "errors": 0, "complete": false
    });
    db.execute(
        "INSERT INTO checkpoints VALUES (?1, 'ja', 'irodori-greetings', 1, ?2)",
        rusqlite::params![active_pack_id, invalidated_prefix.to_string()],
    )
    .unwrap();
    drop(db);
    let engine = Application::open(&pack("starter"), &workspace.0).unwrap();
    let legacy = call(
        &engine,
        "resumePractice",
        json!({"sessionId": "legacy-prefix"}),
    );
    assert_eq!(legacy["checkpoint"]["typed"], "");
    assert_eq!(legacy["checkpoint"]["accepted"], 0);
    assert_eq!(legacy["session"]["accepted"], 0);
    let summaries = call(
        &engine,
        "listPracticeSessions",
        json!({"articleId": "irodori-greetings"}),
    );
    assert_eq!(
        summaries["sessions"][0]["accepted"],
        legacy["checkpoint"]["accepted"]
    );
    let state = call(&engine, "open", selected.clone())["checkpoint"].clone();
    assert_eq!(state["typed"], "wag");
    assert_eq!(state["elapsedMs"], 0);
    assert!(state["sessionId"].is_string());
    let other = selection("ja-zh-CN", "soseki-cat-opening");
    assert_eq!(call(&engine, "open", other.clone())["checkpoint"], state);
    let reset = call(
        &engine,
        "restart",
        json!({"selection": selected, "sequence": state["sequence"]}),
    );
    assert_ne!(reset["checkpoint"]["sessionId"], state["sessionId"]);
    assert_eq!(
        call(&engine, "open", other)["checkpoint"],
        reset["checkpoint"]
    );
}

#[test]
fn accepting_a_work_range_requires_its_current_preview_snapshot() {
    let workspace = Workspace::create();
    let starter = pack("starter");
    let editor = Application::open(&starter, &workspace.0).unwrap();
    let other = Application::open(&starter, &workspace.0).unwrap();
    let mut address = json!({
        "trackId": "ja-zh-CN", "workId": "miyazawa-the-cat-office", "revision": 1,
        "start": 0, "end": 2,
    });
    let initial = call(&editor, "workPreview", address.clone());
    let token = &initial["rangeToken"];
    assert!(token.is_string());
    let mut surrounding = address.clone();
    surrounding["windowStart"] = json!(1);
    surrounding["trackId"] = json!("ja-en");
    assert_eq!(
        call(&editor, "workPreview", surrounding)["rangeToken"],
        *token
    );
    let assert_conflict = |payload| {
        let failure = editor
            .dispatch(request("beginWorkPortion", payload))
            .unwrap_err();
        let envelope = serde_json::to_value(failure).unwrap();
        assert_eq!(envelope["code"], "version_conflict");
        assert_eq!(envelope["retryable"], true);
    };
    let mut other_range = address.clone();
    other_range["end"] = json!(1);
    other_range["rangeToken"] = token.clone();
    assert_conflict(other_range.clone());
    assert_eq!(call(&editor, "workPreview", address.clone()), initial);

    let first = call(&other, "workPreview", {
        let mut options = address.clone();
        options["end"] = json!(1);
        options
    });
    other_range["rangeToken"] = first["rangeToken"].clone();
    let first_selection = call(&other, "beginWorkPortion", other_range);
    let study = call(&other, "open", first_selection.clone());
    let mut checkpoint = study["checkpoint"].clone();
    for _ in study["lesson"]["sentences"][0]["units"].as_array().unwrap() {
        if checkpoint["complete"] == true {
            break;
        }
        checkpoint = call(
            &other,
            "skipWord",
            json!({"selection": first_selection, "sequence": checkpoint["sequence"]}),
        )["checkpoint"]
            .clone();
    }
    assert_eq!(checkpoint["complete"], true);

    let refreshed = call(&editor, "workPreview", address.clone());
    assert_ne!(refreshed["rangeToken"], *token);
    assert_eq!(refreshed["range"], initial["range"]);
    assert_eq!(refreshed["coveredSentences"], 1);
    let mut stale = address.clone();
    stale["rangeToken"] = token.clone();
    assert_conflict(stale);
    assert_eq!(call(&editor, "workPreview", address.clone()), refreshed);
    assert_eq!(
        call(&editor, "listPracticeSessions", json!({}))["sessions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    address["rangeToken"] = refreshed["rangeToken"].clone();
    let accepted = call(&editor, "beginWorkPortion", address);
    let study = call(&editor, "open", accepted);
    assert_eq!(study["lesson"]["sentences"].as_array().unwrap().len(), 2);
    assert_eq!(study["checkpoint"]["sequence"], 0);
}

#[test]
fn versioned_study_preferences_resolve_reference_overrides_and_fence_stale_writes() {
    let workspace = Workspace::create();
    let starter = pack("starter");
    let first = Application::open(&starter, &workspace.0).unwrap();
    let second = Application::open(&starter, &workspace.0).unwrap();
    let get = |app: &Application, language| {
        call(app, "getStudyPreferences", json!({"language": language}))
    };
    let initial = get(&first, "ja");
    assert_eq!(initial["version"], 0);
    assert_eq!(
        initial["effectiveReferenceLanguages"],
        json!(["zh-CN", "en"])
    );
    assert_eq!(initial["inheritsReferenceLanguages"], true);

    let migrated = call(
        &first,
        "migrateStudyPreferences",
        json!({
            "nativeLanguage": "en", "additionalNativeLanguages": ["zh", "ja"],
            "articleAnalysis": {"translateSummaryTo": ["en"]},
            "profiles": {"ja": ["", "zh-CN"], "ko": []},
            "kana": false, "languageProfiles": {"ja": {"typing": {"inputMode": "japaneseIme"}}},
        }),
    );
    assert_eq!(migrated["referenceLanguages"], json!(["en", "zh-CN", "ja"]));
    assert_eq!(
        get(&second, "ja")["effectiveReferenceLanguages"],
        json!(["zh-CN"])
    );
    let ko = get(&second, "ko");
    assert_eq!(ko["inheritsReferenceLanguages"], false);
    assert_eq!(ko["effectiveReferenceLanguages"], json!([]));
    assert_eq!(ko["supportedControls"], json!([]));
    assert_eq!(
        get(&second, "ja")["profile"]["display"]["showFurigana"],
        false
    );
    assert_eq!(
        get(&second, "ja")["profile"]["typing"]["inputMode"],
        "japaneseIme"
    );
    assert_eq!(
        call(&second, "migrateStudyPreferences", json!({"order": []})),
        migrated
    );

    let update = |scope, expected: &Value, changes: Value| json!({"scope": scope, "expectedVersion": expected, "changes": changes});
    let changed = call(
        &second,
        "updateStudyPreferences",
        update(
            "shared",
            &migrated["version"],
            json!({
                "referenceLanguages": ["en", "ja"],
                "profileReferences": {"ko": null},
                "hapticFeedback": false,
            }),
        ),
    );
    let japanese = get(&first, "ja");
    assert_eq!(japanese["profile"]["referenceLanguages"], json!([]));
    assert_eq!(get(&first, "ko")["inheritsReferenceLanguages"], true);
    assert_eq!(
        get(&first, "ko")["effectiveReferenceLanguages"],
        json!(["en", "ja"])
    );
    let stale = first
        .dispatch(request(
            "updateStudyPreferences",
            update(
                "ja",
                &migrated["version"],
                json!({
                    "display": {"showFurigana": true},
                }),
            ),
        ))
        .unwrap_err();
    assert_eq!(
        serde_json::to_value(stale).unwrap()["code"],
        "version_conflict"
    );
    assert_eq!(get(&first, "ja"), japanese);

    let invalid = first
        .dispatch(request(
            "updateStudyPreferences",
            update(
                "ja",
                &changed["version"],
                json!({
                    "referenceLanguages": ["ja"], "display": {"showFurigana": true},
                }),
            ),
        ))
        .unwrap_err();
    assert_eq!(
        serde_json::to_value(invalid).unwrap()["code"],
        "invalid_request"
    );
    assert_eq!(get(&first, "ja"), japanese);
    call(
        &first,
        "updateStudyPreferences",
        update(
            "ja",
            &changed["version"],
            json!({
                "referenceLanguages": null, "display": {"showRomajiOnKana": false},
            }),
        ),
    );
    let reopened = Application::open(&starter, &workspace.0).unwrap();
    let latest = get(&reopened, "ja");
    assert_eq!(latest["inheritsReferenceLanguages"], true);
    assert_eq!(latest["effectiveReferenceLanguages"], json!(["en"]));
    assert_eq!(
        latest["profile"]["display"],
        json!({"showFurigana": false, "showRomajiOnKana": false})
    );
    assert_eq!(latest["shared"]["hapticFeedback"], false);

    let work = json!({"trackId": "ja-zh-CN", "workId": "miyazawa-the-cat-office", "revision": 1});
    let plan = call(&reopened, "workPreview", work);
    let options = |reference| {
        json!({
            "viewId": "shared-references", "trackId": "ja-zh-CN", "workId": "miyazawa-the-cat-office",
            "revision": 1, "parseId": plan["parseId"], "reference": reference,
            "visible": [{"index": 0}],
        })
    };
    let denied = reopened
        .dispatch(request(
            "requestPortionPreviewTranslations",
            options("zh-CN"),
        ))
        .unwrap_err();
    assert_eq!(
        serde_json::to_value(denied).unwrap()["code"],
        "invalid_request"
    );
    assert_eq!(
        call(
            &reopened,
            "requestPortionPreviewTranslations",
            options("en")
        )["reference"],
        "en"
    );
}

#[test]
fn daily_targets_are_shared_by_learning_language_and_pin_existing_drafts() {
    let workspace = Workspace::create();
    let starter = pack("starter");
    let first = Application::open(&starter, &workspace.0).unwrap();
    let second = Application::open(&starter, &workspace.0).unwrap();
    let address =
        json!({"trackId": "ja-zh-CN", "workId": "miyazawa-the-cat-office", "revision": 1});
    let draft = call(&first, "previewStudyPortion", address.clone());
    assert_eq!(draft["preview"]["targetQuantity"], 240);
    assert_eq!(draft["preview"]["targetUnit"], "characters");
    assert_eq!(draft["preview"]["preferOver"], false);

    let target = json!({"quantity": 14, "unit": "words", "preferOverTarget": true});
    assert_eq!(
        call(
            &second,
            "setDailyStudyTarget",
            json!({
                "language": "ja", "quantity": 14, "unit": "words", "preferOverTarget": true,
            })
        ),
        target
    );
    let migrated = call(
        &first,
        "migrateDailyStudyTargets",
        json!({
            "ja": {"quantity": 27, "unit": "characters", "preferOverTarget": false},
            "en": {"quantity": 84, "unit": "words"},
        }),
    );
    assert_eq!(migrated["ja"], target);
    assert_eq!(
        migrated["en"],
        json!({"quantity": 84, "unit": "words", "preferOverTarget": false})
    );

    let saved = call(
        &first,
        "setDailyStudyTarget",
        json!({
            "language": "ja", "quantity": 16, "unit": "words",
        }),
    );
    assert_eq!(saved["preferOverTarget"], true);
    assert_eq!(
        call(
            &second,
            "setDailyStudyTarget",
            json!({
                "language": "ko", "quantity": 66, "unit": "characters",
            })
        )["preferOverTarget"],
        false
    );
    for payload in [
        json!({"language": "ja", "quantity": 0, "unit": "words"}),
        json!({"language": "ja", "quantity": 10001, "unit": "words"}),
        json!({"language": "zh-CN", "quantity": 10, "unit": "words"}),
    ] {
        let failure = first
            .dispatch(request("setDailyStudyTarget", payload))
            .unwrap_err();
        assert_eq!(
            serde_json::to_value(failure).unwrap()["code"],
            "invalid_request"
        );
    }

    let edited = call(&second, "previewStudyPortion", address.clone());
    assert_eq!(edited["preview"]["targetQuantity"], 16);
    assert_eq!(edited["preview"]["targetUnit"], "words");
    assert_eq!(edited["preview"]["preferOver"], true);
    let pinned = call(
        &first,
        "reviseStudyPortion",
        json!({
            "proposalId": draft["proposalId"], "start": 0, "end": 1,
        }),
    );
    assert_eq!(pinned["preview"]["targetQuantity"], 240);
    assert_eq!(pinned["preview"]["preferOver"], false);

    let reopened = Application::open(&starter, &workspace.0).unwrap();
    assert_eq!(
        call(&reopened, "library", Value::Null)["dailyStudyTargets"],
        json!({
            "ja": saved, "en": migrated["en"],
            "ko": {"quantity": 66, "unit": "characters", "preferOverTarget": false},
        })
    );
    let mut another_reference = address;
    another_reference["trackId"] = json!("ja-en");
    assert_eq!(
        call(&reopened, "workPreview", another_reference)["targetQuantity"],
        16
    );
}

#[test]
fn portion_proposals_pin_the_parse_target_and_progress_before_acceptance() {
    let workspace = Workspace::create();
    let starter = pack("starter");
    let editor = Application::open(&starter, &workspace.0).unwrap();
    let other = Application::open(&starter, &workspace.0).unwrap();
    let address = json!({
        "trackId": "ja-zh-CN", "articleId": "miyazawa-the-cat-office", "revision": 1,
    });
    let work = json!({
        "trackId": address["trackId"], "workId": address["articleId"], "revision": 1,
    });
    let progress = call(&editor, "getArticleProgress", address.clone());
    let mut planning = address.clone();
    planning["parseId"] = progress["parseId"].clone();
    planning["expectedProgressVersion"] = progress["progressVersion"].clone();
    planning["targetQuantity"] = json!(1);
    planning["targetUnit"] = json!("characters");
    planning["preferOverTarget"] = json!(true);
    let draft = call(&editor, "previewStudyPortion", planning.clone());
    let id = &draft["proposalId"];
    assert!(id.is_string());
    assert_eq!(draft["preview"]["range"], json!({"start": 0, "end": 1}));
    assert_eq!(draft["preview"]["parseId"], progress["parseId"]);
    assert_eq!(
        draft["preview"]["progressVersion"],
        progress["progressVersion"]
    );
    assert_eq!(draft["preview"]["preferOver"], true);
    let mut paging = planning.clone();
    paging["windowStart"] = json!(1);
    assert_eq!(
        call(&editor, "previewStudyPortion", paging)["proposalId"],
        *id
    );

    let revise = |id: &Value, start, end| json!({"proposalId": id, "start": start, "end": end});
    let assert_failure = |operation, payload, code| {
        let failure = editor.dispatch(request(operation, payload)).unwrap_err();
        let envelope = serde_json::to_value(failure).unwrap();
        assert_eq!(envelope["code"], code);
        if code == "version_conflict" {
            assert_eq!(envelope["retryable"], true);
        }
    };
    let mut wrong_parse = planning.clone();
    wrong_parse["parseId"] = json!("wrong-parse");
    assert_failure("previewStudyPortion", wrong_parse, "version_conflict");
    assert_failure("reviseStudyPortion", revise(id, 2, 2), "invalid_request");
    let edited = call(&editor, "reviseStudyPortion", revise(id, 1, 3));
    assert_ne!(edited["proposalId"], *id);
    assert_eq!(edited["preview"]["range"], json!({"start": 1, "end": 3}));
    assert_eq!(edited["preview"]["targetQuantity"], 1);
    assert!(edited["preview"]["estimate"].is_object());
    assert_eq!(
        call(&editor, "previewStudyPortion", planning.clone()),
        draft
    );
    assert_eq!(
        call(&editor, "listPracticeSessions", json!({}))["sessions"],
        json!([])
    );

    let mut accepted = work.clone();
    accepted["start"] = json!(1);
    accepted["end"] = json!(3);
    accepted["proposalId"] = id.clone();
    assert_failure("beginWorkPortion", accepted.clone(), "version_conflict");
    let mut another = work.clone();
    another["start"] = json!(0);
    another["end"] = json!(1);
    call(&other, "beginWorkPortion", another);
    assert_failure("previewStudyPortion", planning.clone(), "version_conflict");
    assert_failure("reviseStudyPortion", revise(id, 1, 3), "version_conflict");
    accepted["proposalId"] = edited["proposalId"].clone();
    assert_failure("beginWorkPortion", accepted.clone(), "version_conflict");
    assert_eq!(
        call(&editor, "listPracticeSessions", json!({}))["sessions"],
        json!([])
    );

    let progress = call(&editor, "getArticleProgress", address);
    planning["expectedProgressVersion"] = progress["progressVersion"].clone();
    let fresh = call(&editor, "previewStudyPortion", planning);
    let edited = call(
        &editor,
        "reviseStudyPortion",
        revise(&fresh["proposalId"], 1, 3),
    );
    accepted["proposalId"] = edited["proposalId"].clone();
    let selection = call(&editor, "beginWorkPortion", accepted);
    let reopened = Application::open(&starter, &workspace.0).unwrap();
    let study = call(&reopened, "open", selection);
    assert_eq!(study["lesson"]["sentences"].as_array().unwrap().len(), 2);
}

#[test]
fn article_progress_merges_whole_and_portion_attempts_on_the_same_revision() {
    let workspace = Workspace::create();
    let starter = pack("starter");
    let engine = Application::open(&starter, &workspace.0).unwrap();
    let bundled = call(
        &engine,
        "getArticleProgress",
        json!({
            "trackId": "ja-zh-CN", "articleId": "soseki-cat-opening", "revision": 1,
        }),
    );
    assert_eq!(bundled["coveredRanges"], json!([]));
    assert_eq!(bundled["nextUnvisitedSentence"], 0);
    assert!(
        call(&engine, "listPracticeSessions", json!({}))["sessions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let imported = call(
        &engine,
        "importArticle",
        json!({
            "requestId": "progress-import", "language": "en",
            "source": {"kind": "text", "text": "I am Pete. Nice to meet you. How are you?"}
        }),
    );
    let whole = &imported["selection"];
    let progress_request = json!({
        "trackId": whole["trackId"], "articleId": imported["articleId"], "revision": whole["revision"]
    });
    let initial = call(&engine, "getArticleProgress", progress_request.clone());
    assert_eq!(initial["coveredRanges"], json!([]));
    assert_eq!(initial["nextUnvisitedSentence"], 0);
    assert!(initial.get("unfinishedSession").is_none());
    let start = call(
        &engine,
        "beginPractice",
        json!({
            "selection": whole, "sessionId": "progress-whole", "inputProfile": {}, "parseId": initial["parseId"]
        }),
    );
    assert_eq!(initial["parseId"], start["session"]["parseId"]);
    let checkpoint = type_text(&engine, whole, "I am Pete", 0);
    assert_eq!(checkpoint["sentence"], 1);
    let address = json!({
        "trackId": whole["trackId"], "workId": imported["articleId"], "revision": whole["revision"],
        "targetQuantity": 4, "targetUnit": "words"
    });
    let suggested = call(&engine, "workPreview", address.clone());
    assert_eq!(suggested["range"], json!({"start": 1, "end": 2}));
    assert_eq!(suggested["sentences"][0]["coverage"], "typed");
    let mut later = address;
    later["start"] = 2.into();
    later["end"] = 3.into();
    let portion = call(&engine, "beginWorkPortion", later);
    let completed = type_text(&engine, &portion, "How are you", 0);
    assert_eq!(completed["complete"], true);

    let current = call(&engine, "getArticleProgress", progress_request.clone());
    assert_ne!(current["progressVersion"], initial["progressVersion"]);
    assert_eq!(
        current["coveredRanges"],
        json!([
            {"start": 0, "end": 1, "disposition": "typed"},
            {"start": 2, "end": 3, "disposition": "typed"},
        ])
    );
    assert_eq!(current["nextUnvisitedSentence"], 1);
    assert_eq!(
        current["unfinishedSession"],
        json!({
            "sessionId": "progress-whole", "sequence": checkpoint["sequence"], "selection": whole
        })
    );

    drop(engine);
    let engine = Application::open(&starter, &workspace.0).unwrap();
    assert_eq!(
        call(&engine, "getArticleProgress", progress_request.clone()),
        current
    );
    let mut mismatched = progress_request.clone();
    mismatched["parseId"] = json!("obsolete-parse");
    let error = engine
        .dispatch(request("getArticleProgress", mismatched))
        .unwrap_err();
    assert_eq!(
        serde_json::to_value(error).unwrap()["code"],
        "version_conflict"
    );
    assert_eq!(
        call(&engine, "open", whole.clone())["checkpoint"],
        checkpoint
    );
    assert_eq!(call(&engine, "open", portion)["checkpoint"], completed);
    type_text(
        &engine,
        whole,
        "Nice to meet you",
        checkpoint["sequence"].as_u64().unwrap(),
    );
    let finished = call(&engine, "getArticleProgress", progress_request);
    assert_eq!(
        finished["coveredRanges"],
        json!([{"start": 0, "end": 3, "disposition": "typed"}])
    );
    assert_eq!(finished["nextUnvisitedSentence"], Value::Null);
    assert_eq!(finished["unfinishedSession"]["sessionId"], "progress-whole");
}

#[test]
fn clean_redo_expires_a_portion_token_when_only_its_coverage_disposition_changes() {
    let workspace = Workspace::create();
    let starter = pack("starter");
    let writer = Application::open(&starter, &workspace.0).unwrap();
    let reader = Application::open(&starter, &workspace.0).unwrap();
    let imported = call(
        &writer,
        "importArticle",
        json!({
            "requestId": "redo-coverage", "language": "en",
            "source": {"kind": "text", "text": "I am Pete. Nice to meet you. How are you?"}
        }),
    );
    let mut draft = json!({
        "trackId": imported["selection"]["trackId"], "workId": imported["articleId"],
        "revision": imported["selection"]["revision"], "start": 0, "end": 2
    });
    let portion = call(&writer, "beginWorkPortion", draft.clone());
    let mut skipped = call(&writer, "open", portion.clone())["checkpoint"].clone();
    for _ in 0..12 {
        if skipped["complete"] == true {
            break;
        }
        skipped = call(
            &writer,
            "skipWord",
            json!({
                "selection": portion, "sequence": skipped["sequence"]
            }),
        )["checkpoint"]
            .clone();
    }
    assert_eq!(skipped["complete"], true);
    let restarted = call(
        &writer,
        "restart",
        json!({
            "selection": portion, "sequence": skipped["sequence"]
        }),
    );
    draft["start"] = 2.into();
    draft["end"] = 3.into();
    let before = call(&reader, "workPreview", draft.clone());
    assert_eq!(before["sentences"][0]["coverage"], "skipped");
    let redo = type_text(
        &writer,
        &portion,
        "I am Pete",
        restarted["checkpoint"]["sequence"].as_u64().unwrap(),
    );
    assert_eq!(redo["sentence"], 1);
    assert_eq!(redo["complete"], false);
    let refreshed = call(&reader, "workPreview", draft.clone());
    assert_eq!(refreshed["coveredSentences"], before["coveredSentences"]);
    assert_eq!(refreshed["range"], before["range"]);
    assert_eq!(refreshed["sentences"][0]["coverage"], "typed");
    assert_ne!(refreshed["rangeToken"], before["rangeToken"]);
    draft["rangeToken"] = before["rangeToken"].clone();
    let error = reader
        .dispatch(request("beginWorkPortion", draft.clone()))
        .unwrap_err();
    assert_eq!(
        serde_json::to_value(error).unwrap()["code"],
        "version_conflict"
    );
    draft["rangeToken"] = refreshed["rangeToken"].clone();
    let accepted = call(&reader, "beginWorkPortion", draft);
    assert_eq!(
        call(&reader, "open", accepted)["lesson"]["sentences"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let archive = call(
        &reader,
        "resumePractice",
        json!({"sessionId": skipped["sessionId"]}),
    );
    assert_eq!(archive["checkpoint"]["skipped"], skipped["skipped"]);
}

#[test]
#[ignore = "requires the compiled starter packs before and after the reading revision"]
fn bundled_reading_revision_keeps_prior_portion_checkpoints() {
    let prior = PathBuf::from(std::env::var_os("TYPOLOGUE_WORK_TEST_BASELINE").unwrap());
    let updated = PathBuf::from(std::env::var_os("TYPOLOGUE_WORK_TEST_PACK").unwrap());
    for (id, sentence, surface, reading, keys, missing) in [
        (
            "soseki-i-am-a-cat",
            25,
            "\u{4e0a}",
            "\u{3046}\u{3048}",
            "ue",
            "\u{4e0a}",
        ),
        (
            "miyazawa-the-cat-office",
            44,
            "\u{5fdc}\u{3005}",
            "\u{304a}\u{3046}\u{304a}\u{3046}",
            "ouou",
            "\u{3005}",
        ),
    ] {
        let workspace = Workspace::create();
        let accept = |app: &Application, revision| {
            call(
                app,
                "beginWorkPortion",
                json!({
                    "trackId": "ja-zh-CN", "workId": id, "revision": revision,
                    "start": sentence, "end": sentence + 1,
                }),
            )
        };
        let old = Application::open(&prior, &workspace.0).unwrap();
        let selected = accept(&old, 2);
        let started = call(
            &old,
            "beginPractice",
            json!({"selection": selected, "sessionId": "original-reading", "inputProfile": {}}),
        );
        let prior_line = &started["lesson"]["sentences"][0];
        let prior_units = prior_line["units"].as_array().unwrap();
        assert!(
            prior_units
                .iter()
                .any(|unit| unit["text"] == missing && unit["keys"] == json!([]))
        );
        let first = started["checkpoint"]["unit"].as_u64().unwrap() as usize;
        let first_key = prior_units[first]["keys"][0]
            .as_str()
            .unwrap()
            .chars()
            .next()
            .unwrap()
            .to_string();
        let saved = type_text(
            &old,
            &selected,
            &first_key,
            started["checkpoint"]["sequence"].as_u64().unwrap(),
        );
        drop(old);

        let app = Application::open(&updated, &workspace.0).unwrap();
        let library = call(&app, "library", Value::Null);
        assert!(
            library["works"]
                .as_array()
                .unwrap()
                .iter()
                .any(|work| work["id"] == id
                    && work["revision"] == 3
                    && work["historical"] != true)
        );
        let reopened = call(&app, "open", selected.clone());
        assert_eq!(reopened["lesson"]["sentences"][0], *prior_line);
        assert_eq!(reopened["planId"], started["planId"]);
        assert_eq!(reopened["checkpoint"], saved);

        let next = accept(&app, 3);
        let study = call(&app, "open", next.clone());
        assert_eq!(study["checkpoint"]["sequence"], 0);
        assert_ne!(study["planId"], started["planId"]);
        let line = &study["lesson"]["sentences"][0];
        assert_eq!(line["text"], prior_line["text"]);
        let units = line["units"].as_array().unwrap();
        let unit = units.iter().find(|unit| unit["text"] == surface).unwrap();
        assert_eq!(unit["reading"], reading);
        assert_eq!(unit["keys"], json!([keys]));
        let answer = units
            .iter()
            .filter_map(|unit| unit["keys"][0].as_str())
            .collect::<String>();
        let completed = type_text(&app, &next, &answer, 0);
        assert_eq!(completed["complete"], true);
        assert_eq!(completed["errors"], 0);
        assert_eq!(call(&app, "open", selected)["checkpoint"], saved);
    }
}

#[test]
fn long_works_keep_whole_sentence_portions_and_resume_across_reference_languages() {
    let starter = pack("starter");
    let fixtures = [
        (
            "soseki-i-am-a-cat",
            9_106,
            "\u{543e}\u{8f29}\u{306f}\u{732b}\u{3067}\u{3042}\u{308b}\u{3002}",
            "\u{3042}\u{308a}\u{304c}\u{305f}\u{3044}\u{3042}\u{308a}\u{304c}\u{305f}\u{3044}\u{3002}",
        ),
        (
            "miyazawa-the-cat-office",
            221,
            "\u{8efd}\u{4fbf}\u{9244}\u{9053}\u{306e}\u{505c}\u{8eca}\u{5834}\u{306e}\u{3061}\u{304b}\u{304f}\u{306b}\u{3001}\u{732b}\u{306e}\u{7b2c}\u{516d}\u{4e8b}\u{52d9}\u{6240}\u{304c}\u{3042}\u{308a}\u{307e}\u{3057}\u{305f}\u{3002}",
            "\u{307c}\u{304f}\u{306f}\u{534a}\u{5206}\u{7345}\u{5b50}\u{306b}\u{540c}\u{611f}\u{3067}\u{3059}\u{3002}",
        ),
    ];
    for (id, expected_sentences, first_sentence, last_sentence) in fixtures {
        let workspace = Workspace::create();
        let engine = Application::open(&starter, &workspace.0).unwrap();
        let library = call(&engine, "library", Value::Null);
        let works = library["works"].as_array().unwrap();
        let ja_current_works: Vec<_> = works
            .iter()
            .filter(|work| work["target"] == "ja" && work["historical"].is_null())
            .collect();
        assert_eq!(ja_current_works.len(), fixtures.len());
        let work = works.iter().find(|work| work["id"] == id).unwrap();
        let count = work["sentenceCount"].as_u64().unwrap();
        assert_eq!(count, expected_sentences);
        assert!(work.get("sentences").is_none());
        assert_eq!(work["target"], "ja");

        let mut preview_request = json!({
            "trackId": "ja-zh-CN", "workId": id, "revision": work["revision"],
            "targetCharacters": 1,
        });
        let first = call(&engine, "workPreview", preview_request.clone());
        assert_eq!(first["range"], json!({"start": 0, "end": 1}));
        assert_eq!(first["resume"], false);
        assert_eq!(first["coveredSentences"], 0);
        assert_eq!(first["sentences"][0]["text"], first_sentence);
        assert_eq!(first["characters"], first_sentence.chars().count());
        assert!(first["sentences"].as_array().unwrap().len() <= 36);

        if id == "soseki-i-am-a-cat" {
            let illustrated = call(
                &engine,
                "workPreview",
                json!({
                    "trackId": "ja-zh-CN", "workId": id, "revision": work["revision"],
                    "start": 27, "end": 29, "windowStart": 25,
                }),
            );
            assert_eq!(illustrated["range"], json!({"start": 27, "end": 29}));
            assert_eq!(illustrated["characters"], 58);
            let selected_rows = illustrated["sentences"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|sentence| matches!(sentence["index"].as_u64(), Some(27 | 28)))
                .collect::<Vec<_>>();
            assert_eq!(selected_rows.len(), 2);
            assert_eq!(selected_rows[0]["index"], 27);
            assert_eq!(
                selected_rows[0]["text"],
                "\u{306f}\u{3066}\u{306a}\u{4f55}\u{3067}\u{3082}\u{5bb9}\u{5b50}\u{304c}\u{304a}\u{304b}\u{3057}\u{3044}\u{3068}\u{3001}\u{306e}\u{305d}\u{306e}\u{305d}\u{9019}\u{3044}\u{51fa}\u{3057}\u{3066}\u{898b}\u{308b}\u{3068}\u{975e}\u{5e38}\u{306b}\u{75db}\u{3044}\u{3002}"
            );
            assert_eq!(selected_rows[0]["paragraphEnd"], false);
            assert_eq!(selected_rows[1]["index"], 28);
            assert_eq!(
                selected_rows[1]["text"],
                "\u{543e}\u{8f29}\u{306f}\u{85c1}\u{306e}\u{4e0a}\u{304b}\u{3089}\u{6025}\u{306b}\u{7b39}\u{539f}\u{306e}\u{4e2d}\u{3078}\u{68c4}\u{3066}\u{3089}\u{308c}\u{305f}\u{306e}\u{3067}\u{3042}\u{308b}\u{3002}"
            );
            assert_eq!(selected_rows[1]["paragraphEnd"], true);
        }

        let last = call(
            &engine,
            "workPreview",
            json!({
                "trackId": "ja-zh-CN", "workId": id, "revision": work["revision"],
                "start": count - 1, "end": count, "windowStart": count - 1,
            }),
        );
        assert_eq!(last["work"]["sentenceCount"], count);
        assert_eq!(last["range"], json!({"start": count - 1, "end": count}));
        let last_rows = last["sentences"].as_array().unwrap();
        assert!(last_rows.len() <= 36);
        let last_row = last_rows.last().unwrap();
        assert_eq!(last_row["index"], count - 1);
        assert_eq!(last_row["text"], last_sentence);
        assert_eq!(last_row["paragraphEnd"], true);

        let mut begin = json!({
            "trackId": "ja-zh-CN", "workId": id, "revision": work["revision"], "start": 0, "end": 1,
        });
        let selected = call(&engine, "beginWorkPortion", begin.clone());
        let library = call(&engine, "library", Value::Null);
        let accepted = &library["resumablePortions"][0];
        assert_eq!(accepted["lessonId"], selected["lessonId"]);
        assert!(accepted["checkpoint"]["sessionId"].is_null());
        assert_eq!(accepted["checkpoint"]["sequence"], 0);
        let opening_session = format!("{id}-opening");
        let opened = call(
            &engine,
            "beginPractice",
            json!({
                "selection": selected, "sessionId": opening_session, "inputProfile": {}
            }),
        );
        let sentences = opened["lesson"]["sentences"].as_array().unwrap();
        assert_eq!(opened["lesson"]["workId"], id);
        assert_eq!(opened["session"]["articleId"], id);
        assert_eq!(opened["session"]["portionId"], selected["lessonId"]);
        assert_eq!(sentences.len(), 1);
        assert_eq!(sentences[0]["text"], first_sentence);
        let units = sentences[0]["units"].as_array().unwrap();
        if id == "soseki-i-am-a-cat" {
            assert_eq!(units[0]["reading"], "\u{308f}\u{304c}\u{306f}\u{3044}");
            assert_eq!(units[1]["keys"], json!(["ha"]));
            assert_eq!(units[1]["pronunciation"], "wa");
        }
        let cat = units
            .iter()
            .position(|unit| unit["text"] == "\u{732b}")
            .unwrap() as u64;
        let glossary = call(
            &engine,
            "lookup",
            json!({"selection": selected, "sentence": 0, "unit": cat}),
        );
        assert!(
            !glossary.as_array().unwrap().is_empty(),
            "{id}: missing local cat sense"
        );
        let keys = units
            .iter()
            .filter_map(|unit| unit["keys"][0].as_str())
            .collect::<String>();
        assert!(keys.len() > 1);
        let partial = type_text(&engine, &selected, &keys[..1], 0);
        assert_eq!(partial["accepted"], 1);
        assert_eq!(partial["complete"], false);
        drop(engine);

        let reopened = Application::open(&starter, &workspace.0).unwrap();
        preview_request["trackId"] = json!("ja-en");
        let resume = call(&reopened, "workPreview", preview_request.clone());
        assert_eq!(resume["range"], first["range"]);
        assert_eq!(resume["resume"], true);
        assert_eq!(resume["coveredSentences"], 0);
        let history = call(&reopened, "library", Value::Null);
        let saved = &history["resumablePortions"][0];
        assert_eq!(history["resumablePortions"].as_array().unwrap().len(), 1);
        assert_eq!(saved["workId"], id);
        assert_eq!(saved["lessonId"], selected["lessonId"]);
        assert_eq!(saved["revision"], work["revision"]);
        assert_eq!(saved["range"], first["range"]);
        assert_eq!(saved["checkpoint"], partial);
        assert_eq!(resume["resumablePortion"], *saved);
        begin["trackId"] = json!("ja-en");
        let alternate = call(&reopened, "beginWorkPortion", begin.clone());
        assert_eq!(alternate["lessonId"], selected["lessonId"]);
        let resumed = call(
            &reopened,
            "resumePractice",
            json!({
                "sessionId": opening_session, "trackId": alternate["trackId"]
            }),
        );
        assert_eq!(resumed["checkpoint"], partial);
        assert_eq!(resumed["session"]["parseId"], opened["session"]["parseId"]);
        assert_eq!(resumed["planId"], opened["planId"]);
        let final_checkpoint = type_text(
            &reopened,
            &alternate,
            &keys[1..],
            partial["sequence"].as_u64().unwrap(),
        );
        assert_eq!(final_checkpoint["complete"], true);
        assert_eq!(final_checkpoint["accepted"], keys.len());
        let history = call(&reopened, "library", Value::Null);
        assert_eq!(history["resumablePortions"], json!([]));
        let saved = history["completedPortions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["lessonId"] == alternate["lessonId"])
            .unwrap();
        assert_eq!(saved["workId"], id);
        assert_eq!(saved["range"], json!({"start": 0, "end": 1}));
        assert_eq!(saved["characters"], first["characters"]);
        let vocabulary = call(&reopened, "reviewVocabulary", alternate.clone());
        assert!(vocabulary.as_array().unwrap().iter().any(|word| {
            word["sense"]["headword"] == "\u{732b}"
                && word["occurrences"]
                    .as_array()
                    .unwrap()
                    .contains(&json!([0, cat]))
        }));
        let next = call(&reopened, "workPreview", preview_request.clone());
        assert_eq!(next["range"]["start"], 1);
        assert_eq!(next["coveredSentences"], 1);
        assert_eq!(next["finished"], false);
        assert_eq!(next["resume"], false);
        assert!(next.get("resumablePortion").is_none());

        begin["start"] = json!(count - 1);
        begin["end"] = json!(count + 1);
        assert!(
            reopened
                .dispatch(request("beginWorkPortion", begin.clone()))
                .is_err()
        );
        begin["end"] = json!(count);
        let end_selection = call(&reopened, "beginWorkPortion", begin);
        let end_study = call(
            &reopened,
            "beginPractice",
            json!({
                "selection": end_selection, "sessionId": format!("{id}-ending"),
                "parseId": opened["session"]["parseId"], "inputProfile": {}
            }),
        );
        assert_eq!(
            end_study["session"]["parseId"],
            opened["session"]["parseId"]
        );
        assert_ne!(end_study["planId"], opened["planId"]);
        assert_ne!(
            end_study["session"]["portionId"],
            opened["session"]["portionId"]
        );
        let final_sentences = end_study["lesson"]["sentences"].as_array().unwrap();
        assert_eq!(final_sentences.len(), 1);
        assert_eq!(final_sentences[0]["text"], last_sentence);
        let last_keys = final_sentences[0]["units"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|unit| unit["keys"][0].as_str())
            .collect::<String>();
        let completed = type_text(&reopened, &end_selection, &last_keys, 0);
        assert_eq!(completed["complete"], true);
        let next_after_gap = call(&reopened, "workPreview", preview_request);
        assert_eq!(next_after_gap["coveredSentences"], 2);
        assert_eq!(next_after_gap["range"]["start"], 1);

        let covered = call(
            &reopened,
            "beginWorkPortion",
            json!({"trackId": "ja-en", "workId": id, "revision": work["revision"], "start": 2, "end": 3}),
        );
        let study = call(&reopened, "open", covered.clone());
        let keys = study["lesson"]["sentences"][0]["units"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|unit| unit["keys"][0].as_str())
            .collect::<String>();
        assert_eq!(
            type_text(
                &reopened,
                &covered,
                &keys,
                study["checkpoint"]["sequence"].as_u64().unwrap()
            )["complete"],
            true
        );
        let later = call(
            &reopened,
            "beginWorkPortion",
            json!({"trackId": "ja-en", "workId": id, "revision": work["revision"], "start": 4, "end": 5}),
        );
        let later_state = call(&reopened, "open", later.clone());
        let mut plan = json!({"trackId": "ja-en", "workId": id, "revision": work["revision"], "targetQuantity": 240});
        let ordinary = call(&reopened, "workPreview", plan.clone());
        assert_eq!(ordinary["resume"], true);
        assert_eq!(ordinary["range"], json!({"start": 4, "end": 5}));
        plan["nextUnread"] = json!(true);
        for prefer_over in [false, true] {
            plan["preferOver"] = json!(prefer_over);
            let draft = call(&reopened, "workPreview", plan.clone());
            assert_eq!(draft["range"], json!({"start": 1, "end": 2}));
            assert_eq!(draft["resume"], false);
            assert!(draft.get("proposalId").is_none());
        }
        plan["start"] = json!(1);
        plan["end"] = json!(3);
        let overlap = call(&reopened, "workPreview", plan);
        assert_eq!(overlap["range"], json!({"start": 1, "end": 3}));
        assert_eq!(overlap["coveredSentences"], 3);
        assert_eq!(
            call(&reopened, "open", later)["checkpoint"],
            later_state["checkpoint"]
        );

        call(
            &reopened,
            "restart",
            json!({
                "selection": alternate, "sequence": final_checkpoint["sequence"]
            }),
        );
        let finished = call(
            &reopened,
            "resumePractice",
            json!({"sessionId": opening_session}),
        );
        assert_eq!(finished["session"]["status"], "completed");
        assert_eq!(finished["session"]["current"], false);
        assert_eq!(finished["checkpoint"], final_checkpoint);
    }
}

#[test]
fn saved_portion_resumes_the_latest_range_of_a_historical_import() {
    let workspace = Workspace::create();
    let engine = Application::open(&pack("starter"), &workspace.0).unwrap();
    let article = call(
        &engine,
        "importArticle",
        json!({
            "requestId": "resume-original-import", "language": "en", "title": "Original title",
            "source": {"kind": "text", "text": "First sentence. Second sentence. Third sentence."}
        }),
    );
    let track = &article["selection"]["trackId"];
    let work = &article["articleId"];
    let start_portion = |start: u32, session_id: &str, prefix: &str| {
        let selected = call(
            &engine,
            "beginWorkPortion",
            json!({"trackId": track, "workId": work, "revision": 1, "start": start, "end": start + 1}),
        );
        let study = call(
            &engine,
            "beginPractice",
            json!({"selection": selected, "sessionId": session_id, "inputProfile": {}}),
        );
        let checkpoint = type_text(&engine, &selected, prefix, 0);
        assert_eq!(checkpoint["typed"], prefix);
        (selected, study, checkpoint)
    };
    let (older_portion, older_study, older_partial) = start_portion(0, "older-portion", "fi");
    let (latest_portion, latest_study, partial) = start_portion(1, "latest-portion", "sec");

    let updated = call(
        &engine,
        "importArticle",
        json!({
            "requestId": "resume-revised-import", "language": "en", "title": "Updated title",
            "source": {"kind": "text", "text": "A new sentence. Another new sentence."},
            "edit": {"articleId": work, "expectedRevision": 1}
        }),
    );
    assert_eq!(updated["articleId"], *work);
    assert_eq!(updated["revision"], 2);
    drop(engine);
    let engine = Application::open(&pack("starter"), &workspace.0).unwrap();
    let history = call(&engine, "library", Value::Null);
    let saved = &history["resumablePortions"][0];
    assert_eq!(history["resumablePortions"].as_array().unwrap().len(), 1);
    assert_eq!(saved["workId"], *work);
    assert_eq!(saved["revision"], 1);
    assert_eq!(saved["lessonId"], latest_portion["lessonId"]);
    assert_eq!(saved["range"], json!({"start": 1, "end": 2}));
    assert_eq!(saved["checkpoint"], partial);
    let mut preview_request =
        json!({"trackId": track, "workId": work, "revision": 1, "targetCharacters": 1});
    let preview = call(&engine, "workPreview", preview_request.clone());
    assert_eq!(preview["resumablePortion"], *saved);
    assert_eq!(preview["resume"], true);
    let exact_older = call(
        &engine,
        "workPreview",
        json!({
            "trackId": track, "workId": work, "revision": 1, "start": 0, "end": 1, "nextUnread": true,
        }),
    );
    assert_eq!(exact_older["resume"], true);
    assert_eq!(exact_older["resumablePortion"]["checkpoint"], older_partial);
    preview_request["revision"] = json!(2);
    let current = call(&engine, "workPreview", preview_request.clone());
    assert_eq!(current["resume"], false);
    assert!(current.get("resumablePortion").is_none());

    let resumed = call(
        &engine,
        "resumePractice",
        json!({"sessionId": saved["checkpoint"]["sessionId"], "trackId": track}),
    );
    assert_eq!(resumed["session"]["selection"], latest_portion);
    assert_eq!(resumed["checkpoint"], partial);
    assert_eq!(resumed["planId"], latest_study["planId"]);
    assert_eq!(
        resumed["lesson"]["sentences"][0]["text"],
        "Second sentence."
    );
    let keys = resumed["lesson"]["sentences"][0]["units"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|unit| unit["keys"][0].as_str())
        .collect::<String>();
    let completed = type_text(
        &engine,
        &latest_portion,
        keys.strip_prefix("sec").unwrap(),
        partial["sequence"].as_u64().unwrap(),
    );
    assert_eq!(completed["complete"], true);
    drop(engine);
    let engine = Application::open(&pack("starter"), &workspace.0).unwrap();
    let history = call(&engine, "library", Value::Null);
    let saved = history["resumablePortions"].as_array().unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0]["lessonId"], older_portion["lessonId"]);
    assert_eq!(saved[0]["range"], json!({"start": 0, "end": 1}));
    assert_eq!(saved[0]["checkpoint"], older_partial);
    assert_eq!(
        history["completedPortions"][0]["lessonId"],
        latest_portion["lessonId"]
    );
    preview_request["revision"] = json!(1);
    let after = call(&engine, "workPreview", preview_request.clone());
    assert_eq!(after["resume"], true);
    assert_eq!(after["resumablePortion"], saved[0]);
    preview_request["nextUnread"] = json!(true);
    let next = call(&engine, "workPreview", preview_request);
    assert_eq!(next["resume"], false);
    assert_eq!(next["range"]["start"], 0);
    assert!(next.get("resumablePortion").is_none());
    let older = call(
        &engine,
        "resumePractice",
        json!({"sessionId": "older-portion"}),
    );
    assert_eq!(older["session"]["selection"], older_portion);
    assert_eq!(older["planId"], older_study["planId"]);
    assert_eq!(older["checkpoint"], older_partial);
}

#[test]
fn embedded_japanese_romaji_pack_supports_complete_lenient_typing_and_upgrade() {
    use sha2::{Digest, Sha256};

    let starter = single_corpus_pack();
    let workspace = Workspace::create();
    let legacy_data = workspace.0.join("data");
    fs::create_dir_all(&legacy_data).unwrap();

    // Seed a partial Japanese checkpoint on the existing starter pack (before r37 romaji asset).
    let legacy_app = Application::open(&starter, &legacy_data).unwrap();
    let cat_selection =
        json!({"trackId": "ja-zh-CN", "lessonId": "soseki-cat-opening", "revision": 1});
    let opened_legacy = call(&legacy_app, "open", cat_selection.clone());
    let seq = opened_legacy["checkpoint"]["sequence"].as_u64().unwrap();
    let legacy_partial = type_text(&legacy_app, &cat_selection, "wag", seq);
    assert_eq!(legacy_partial["typed"], "wag");
    drop(legacy_app);

    // Copy the starter fixture into a pack carrying the embedded japanese-romaji.json asset.
    let r37_pack = workspace.0.join("starter-with-romaji");
    fn copy_tree(src: &std::path::Path, dst: &std::path::Path) {
        fs::create_dir_all(dst).unwrap();
        for entry in fs::read_dir(src).unwrap() {
            let entry = entry.unwrap();
            let target = dst.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_tree(&entry.path(), &target);
            } else if entry.file_name() != "manifest.json" {
                fs::hard_link(entry.path(), &target)
                    .or_else(|_| fs::copy(entry.path(), &target).map(|_| ()))
                    .unwrap();
            }
        }
    }
    copy_tree(&starter, &r37_pack);
    fs::create_dir_all(r37_pack.join("romaji")).unwrap();
    let romaji_src =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../shared/rules/japanese-romaji.json");
    let romaji_bytes = fs::read(&romaji_src).unwrap();
    fs::write(r37_pack.join("romaji/japanese-romaji.json"), &romaji_bytes).unwrap();
    let romaji_sha = format!("{:x}", Sha256::digest(&romaji_bytes));
    let mut manifest: Value =
        serde_json::from_slice(&fs::read(starter.join("manifest.json")).unwrap()).unwrap();
    manifest["sources"]["typologue-japanese-romaji"] = json!({
        "name": "Typologue Japanese Romaji Input Rules",
        "url": "",
        "license": "Project-authored material",
        "terms": "Embedded Japanese romaji rules."
    });
    manifest["files"].as_array_mut().unwrap().push(json!({
        "path": "romaji/japanese-romaji.json",
        "kind": "romaji",
        "bytes": romaji_bytes.len(),
        "sha256": romaji_sha,
        "source": "typologue-japanese-romaji"
    }));
    fs::write(
        r37_pack.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();

    // Reopening the upgraded pack preserves the exact partial checkpoint and exposes romajiRules.
    let app = Application::open(&r37_pack, &legacy_data).unwrap();
    let upgraded = call(&app, "open", cat_selection.clone());
    assert_eq!(upgraded["checkpoint"]["typed"], "wag");
    assert_eq!(upgraded["romajiRules"]["id"], "typologue-japanese-romaji");
    assert_ne!(upgraded["planId"], opened_legacy["planId"]);

    // Import a Japanese passage exercising chi/ti, sha/sya, cha/tya/cya, ja/zya, ji/zi, sokuon, moraic-n.
    let sentence = "\u{304a}\u{3061}\u{3083}\u{3068}\u{3057}\u{3083}\u{3057}\u{3093}\u{3068}\u{3061}\u{3063}\u{3061}\u{3083}\u{3044}\u{3058}\u{3083}\u{3042}\u{305b}\u{3093}\u{3071}\u{3044}\u{3002}";
    let imported = call(
        &app,
        "importArticle",
        json!({
            "requestId": "ja-romaji-lenient",
            "title": "Lenient test",
            "language": "ja",
            "source": {"kind": "text", "text": sentence}
        }),
    );
    let selection = imported["selection"].clone();
    let mut study = call(&app, "open", selection.clone());
    assert_eq!(study["romajiRules"]["id"], "typologue-japanese-romaji");
    let first_text = study["lesson"]["sentences"][0]["units"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(first_text.contains('\u{304a}'));

    // Type using mixed Kunrei/Nihon/compositional/sokuon/single-n forms via single-key input.
    let plan_id = study["planId"].as_str().unwrap().to_owned();
    let session_id = study["checkpoint"]["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    // Feed a lenient full spelling covering the whole sentence unit by unit via single-key input.
    // Note: without IPADIC, kana fallback splits standalone moraic N (U+3093) as its own unit (requiring nn/xn/n').
    let lenient_spellings = ["ocya", "to", "syasinn", "to", "tittyai", "zyaa", "sexnpai"];
    let all_keys: String = lenient_spellings.concat();
    let mut seq = study["checkpoint"]["sequence"].as_u64().unwrap();
    for ch in all_keys.chars() {
        let reply = call(
            &app,
            "input",
            json!({"selection": selection, "sequence": seq, "key": ch.to_string()}),
        );
        assert_eq!(reply["rejected"], false, "rejected {ch}: {reply}");
        study["checkpoint"] = reply["checkpoint"].clone();
        seq = study["checkpoint"]["sequence"].as_u64().unwrap();
    }
    assert_eq!(study["checkpoint"]["complete"], true);
    assert_eq!(study["checkpoint"]["errors"], 0);

    // Verify batched savePracticeProgress with lenient spelling and Mistake Words answer validation.
    let imported_batch = call(
        &app,
        "importArticle",
        json!({
            "requestId": "ja-romaji-batch",
            "title": "Batch lenient",
            "language": "ja",
            "source": {"kind": "text", "text": "\u{3057}\u{3083}\u{3057}\u{3093}\u{3002}"}
        }),
    );
    let batch_sel = imported_batch["selection"].clone();
    let batch_open = call(&app, "open", batch_sel.clone());
    let batch_plan = batch_open["planId"].as_str().unwrap().to_owned();
    let batch_session = batch_open["checkpoint"]["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let saved = call(
        &app,
        "savePracticeProgress",
        json!({
            "selection": batch_sel,
            "sessionId": batch_session,
            "planId": batch_plan,
            "expectedVersion": 0,
            "mutationId": "lenient-batch-1",
            "elapsedMs": 120,
            "checkpoint": {"sentence": 1, "unit": 0, "typed": "", "complete": true},
            "completed": [
                {"unit": 0, "variant": 0, "spelling": "sya", "mistakes": 0},
                {"unit": 1, "variant": 0, "spelling": "si", "mistakes": 0},
                {"unit": 2, "variant": 0, "spelling": "xn", "mistakes": 0}
            ],
            "tailMistakes": 0,
            "acceptedDelta": 7,
            "errorDelta": 0,
            "lastRejected": false
        }),
    );
    assert_eq!(saved["checkpoint"]["complete"], true);
    assert_eq!(saved["rejected"], false);

    // Answer mistake accepts lenient spellings in lenient mode and rejects in strict mode.
    let ok_answer = call(
        &app,
        "checkMistakeWord",
        json!({
            "selection": batch_sel,
            "sentence": 0,
            "unit": 0,
            "inputProfile": {"mode": "direct", "lenient": true, "autoSkipPunctuation": true},
            "input": "sya"
        }),
    );
    assert_eq!(ok_answer["correct"], true);
    let strict_answer = call(
        &app,
        "checkMistakeWord",
        json!({
            "selection": batch_sel,
            "sentence": 0,
            "unit": 0,
            "inputProfile": {"mode": "direct", "lenient": false, "autoSkipPunctuation": true},
            "input": "sya"
        }),
    );
    assert_eq!(strict_answer["correct"], false);

    // Strict practice session omits romajiRules and rejects 'sya'.
    let strict_import = call(
        &app,
        "importArticle",
        json!({
            "requestId": "ja-romaji-strict",
            "title": "Strict test",
            "language": "ja",
            "source": {"kind": "text", "text": "\u{3057}\u{3083}\u{3057}\u{3093}\u{3002}"}
        }),
    );
    let strict_sel = strict_import["selection"].clone();
    let strict_study = call(
        &app,
        "beginPractice",
        json!({
            "selection": strict_sel,
            "sessionId": "strict-romaji-session",
            "inputProfile": {"mode": "direct", "lenient": false, "autoSkipPunctuation": true}
        }),
    );
    assert!(strict_study.get("romajiRules").is_none());
    let s1 = call(
        &app,
        "input",
        json!({"selection": strict_sel, "sequence": 0, "key": "s"}),
    );
    assert_eq!(s1["rejected"], false);
    let s2 = call(
        &app,
        "input",
        json!({"selection": strict_sel, "sequence": 1, "key": "y"}),
    );
    assert_eq!(s2["rejected"], true);
    let _ = (plan_id, session_id);
}
