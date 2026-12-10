use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde_json::{Value, json};

use crate::{Application, Failure, Result, platform::Platform};

#[test]
fn japanese_dialogue_uses_a_scoped_prompt_and_preserves_korean_identity() {
    use super::{PassageLine, short_dialogue_prompt};

    let mut lines = [
        PassageLine {
            line: 1,
            speaker: Some("Customer".into()),
            text:
                "\u{304a}\u{8336}\u{3092}\u{4e00}\u{3064}\u{304f}\u{3060}\u{3055}\u{3044}\u{3002}"
                    .into(),
        },
        PassageLine {
            line: 2,
            speaker: Some("Clerk".into()),
            text:
                "\u{5c11}\u{3005}\u{304a}\u{5f85}\u{3061}\u{304f}\u{3060}\u{3055}\u{3044}\u{3002}"
                    .into(),
        },
    ];
    let (instruction, version) = short_dialogue_prompt("ja", &lines).unwrap();
    assert!(instruction.contains("exact quantities"));
    assert!(instruction.contains("Keep plans and requests as plans and requests"));
    assert_eq!(version, b"/japanese-dialogue-overview/1");
    assert_eq!(
        short_dialogue_prompt("ko", &lines).unwrap().1,
        b"/korean-dialogue-overview/1"
    );
    assert!(short_dialogue_prompt("en", &lines).is_none());
    lines[1].speaker = None;
    assert!(short_dialogue_prompt("ja", &lines).is_none());
    assert!(short_dialogue_prompt("ko", &lines).is_none());
}

struct Provider {
    prompts: Sender<String>,
    responses: Mutex<Receiver<String>>,
}

impl Platform for Provider {
    fn name(&self) -> &'static str {
        "test"
    }
    fn voice(&self, clip: Vec<u8>) -> Result<Vec<u8>> {
        Ok(clip)
    }
    fn analysis_available(&self) -> bool {
        true
    }
    fn analysis_identity(&self) -> Option<String> {
        Some("test-model".into())
    }
    fn analyze(&self, prompt: &str) -> Result<String> {
        self.prompts
            .send(prompt.into())
            .map_err(Failure::inference)?;
        self.responses
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(3))
            .map_err(Failure::inference)
    }
}

struct Workspace(PathBuf);

impl Workspace {
    fn create() -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("typologue-analysis-{}-{stamp}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn overview(engine: &Application, references: &[&str], retry: bool) -> Value {
    engine.dispatch(serde_json::from_value(json!({
        "operation": "overviewAnalysis",
        "payload": {
            "selection": {"trackId":"ja-zh-CN", "lessonId":"soseki-cat-opening", "revision":1},
            "references": references, "retry": retry,
        }
    })).unwrap()).unwrap()
}

fn wait_state(engine: &Application, references: &[&str], state: &str) -> Value {
    let start = Instant::now();
    loop {
        let result = overview(engine, references, false);
        if result["state"] == state {
            return result;
        }
        assert!(start.elapsed() < Duration::from_secs(3), "{result}");
        thread::sleep(Duration::from_millis(10));
    }
}

struct PausingProvider {
    paused: AtomicBool,
    calls: Sender<String>,
    responses: Mutex<Receiver<Result<String>>>,
}

impl Platform for PausingProvider {
    fn name(&self) -> &'static str {
        "test"
    }
    fn voice(&self, clip: Vec<u8>) -> Result<Vec<u8>> {
        Ok(clip)
    }
    fn analysis_identity(&self) -> Option<String> {
        Some("pausing-model".into())
    }
    fn inference_paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }
    fn analyze(&self, prompt: &str) -> Result<String> {
        self.calls.send(prompt.into()).unwrap();
        self.responses
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
    }
}

#[test]
fn a_paused_provider_resumes_missing_work_and_still_serves_cached_overviews() {
    let workspace = Workspace::create();
    let Some(pack) = crate::optional_starter_pack() else {
        return;
    };
    let (calls, started) = channel();
    let (answers, responses) = channel();
    let provider = Arc::new(PausingProvider {
        paused: AtomicBool::new(false),
        calls,
        responses: Mutex::new(responses),
    });
    let app = Application::open_with_platform(&pack, &workspace.0, provider.clone()).unwrap();

    let pending = overview(&app, &[], false);
    assert_eq!(pending["state"], "pending");
    started.recv_timeout(Duration::from_secs(1)).unwrap();
    provider.paused.store(true, Ordering::Release);
    answers
        .send(Err(crate::platform::defer_inference()))
        .unwrap();
    assert!(started.recv_timeout(Duration::from_millis(100)).is_err());

    provider.paused.store(false, Ordering::Release);
    started.recv_timeout(Duration::from_secs(1)).unwrap();
    answers
        .send(Ok(
            r#"{"text":"\u540d\u524d\u306e\u306a\u3044\u732b\u3067\u3059\u3002","evidence":[1,2]}"#
                .into(),
        ))
        .unwrap();
    assert_eq!(
        invoke(&app, "waitForOverview", pending["cursor"].clone())["changed"],
        true
    );
    let ready = overview(&app, &[], false);
    assert_eq!(ready["state"], "ready");
    provider.paused.store(true, Ordering::Release);
    assert_eq!(overview(&app, &[], false), ready);
    assert!(started.try_recv().is_err());
    app.shutdown().unwrap();
}

fn invoke(engine: &Application, operation: &str, payload: Value) -> Value {
    engine
        .dispatch(
            serde_json::from_value(json!({"operation": operation, "payload": payload})).unwrap(),
        )
        .unwrap()
}

fn overview_input(prompt: &str) -> Value {
    let data = prompt.split_once("<|im_start|>user\n").unwrap().1;
    serde_json::from_str(data.split_once("<|im_end|>").unwrap().0).unwrap()
}

#[test]
fn a_paused_translation_only_platform_queues_study_and_serves_the_committed_result() {
    use crate::sentence_translation::Translator;

    struct TranslationOnly {
        paused: AtomicBool,
        fail_once: AtomicBool,
        calls: Sender<String>,
    }

    impl Translator for TranslationOnly {
        fn identity(&self, source: &str, target: &str) -> Option<&str> {
            (source == "ja" && target == "en").then_some("test-translator")
        }

        fn translate(&self, _: &str, _: &str, _: &str, text: &str) -> Result<String> {
            self.calls.send(text.to_owned()).unwrap();
            if self.fail_once.swap(false, Ordering::AcqRel) {
                return Err(Failure::inference("test translator stopped"));
            }
            Ok("I borrowed a new book at the library.".into())
        }

        fn unmanaged_directions(&self) -> Vec<(&str, &str)> {
            vec![("ja", "en")]
        }

        fn files(&self) -> Vec<&Path> {
            Vec::new()
        }
    }

    impl Platform for TranslationOnly {
        fn name(&self) -> &'static str {
            "test"
        }

        fn voice(&self, clip: Vec<u8>) -> Result<Vec<u8>> {
            Ok(clip)
        }

        fn sentence_translator(&self) -> Option<&dyn Translator> {
            Some(self)
        }

        fn inference_paused(&self) -> bool {
            self.paused.load(Ordering::Acquire)
        }
    }

    let workspace = Workspace::create();
    let Some(pack) = crate::optional_starter_pack() else {
        return;
    };
    let (calls, started) = channel();
    let provider = Arc::new(TranslationOnly {
        paused: AtomicBool::new(true),
        fail_once: AtomicBool::new(true),
        calls,
    });
    let app = Application::open_with_platform(&pack, &workspace.0, provider.clone()).unwrap();
    let text = "\u{56f3}\u{66f8}\u{9928}\u{3067}\u{65b0}\u{3057}\u{3044}\u{672c}\u{3092}\u{501f}\u{308a}\u{307e}\u{3057}\u{305f}\u{3002}";
    let imported = invoke(
        &app,
        "importArticle",
        json!({"requestId": "paused-translation", "language": "ja", "source": {"kind": "text", "text": text}}),
    );
    let request = json!({
        "source": {"kind": "study", "selection": imported["selection"]},
        "reference": "en",
        "indexes": [0],
    });
    let pending = invoke(&app, "sentenceTranslations", request.clone());
    assert_eq!(pending[0]["state"], "pending");
    assert!(started.recv_timeout(Duration::from_millis(100)).is_err());

    provider.paused.store(false, Ordering::Release);
    assert_eq!(
        invoke(&app, "waitForAnalysis", pending[0]["cursor"].clone())["changed"],
        true
    );
    assert_eq!(started.try_recv().unwrap(), text);
    provider.paused.store(true, Ordering::Release);
    let failed = invoke(&app, "sentenceTranslations", request.clone());
    assert_eq!(failed[0]["state"], "failed");
    assert_eq!(
        invoke(&app, "sentenceTranslations", request.clone()),
        failed
    );
    let mut retry = request.clone();
    retry["retry"] = true.into();
    let pending = invoke(&app, "sentenceTranslations", retry.clone());
    assert_eq!(pending[0]["state"], "pending");
    assert_eq!(invoke(&app, "sentenceTranslations", retry.clone()), pending);
    assert!(started.try_recv().is_err());

    provider.paused.store(false, Ordering::Release);
    assert_eq!(
        invoke(&app, "waitForAnalysis", pending[0]["cursor"].clone())["changed"],
        true
    );
    assert_eq!(started.try_recv().unwrap(), text);
    let ready = invoke(&app, "sentenceTranslations", request);
    assert_eq!(ready[0]["state"], "ready");
    assert_eq!(ready[0]["text"], "I borrowed a new book at the library.");
    assert_eq!(ready[0]["provenance"]["kind"], "dedicatedModel");
    assert_eq!(invoke(&app, "sentenceTranslations", retry), ready);
    assert!(started.try_recv().is_err());
    app.shutdown().unwrap();
}

#[test]
fn a_paused_provider_resumes_the_interrupted_portion_note_without_resubmission() {
    let workspace = Workspace::create();
    let Some(pack) = crate::optional_starter_pack() else {
        return;
    };
    let (calls, started) = channel();
    let (answers, responses) = channel();
    let provider = Arc::new(PausingProvider {
        paused: AtomicBool::new(true),
        calls,
        responses: Mutex::new(responses),
    });
    let app = Application::open_with_platform(&pack, &workspace.0, provider.clone()).unwrap();
    let text = (1..=50)
        .map(|index| format!("The library opened room {index}."))
        .collect::<Vec<_>>()
        .join(" ");
    let imported = invoke(
        &app,
        "importArticle",
        json!({
            "requestId": "paused-long-overview", "language": "en", "source": {"kind": "text", "text": text},
        }),
    );
    let accepted = invoke(
        &app,
        "beginWorkPortion",
        json!({"trackId": "en-zh-CN", "workId": imported["articleId"], "revision": 1, "start": 0, "end": 13}),
    );
    let request = json!({"selection": accepted, "references": []});
    let pending = invoke(&app, "overviewAnalysis", request.clone());
    assert_eq!(pending["state"], "pending");
    assert!(started.recv_timeout(Duration::from_millis(100)).is_err());

    let next_input = || overview_input(&started.recv_timeout(Duration::from_secs(1)).unwrap());
    let respond = |text, evidence| {
        answers
            .send(Ok(json!({"text": text, "evidence": evidence}).to_string()))
            .unwrap();
    };
    provider.paused.store(false, Ordering::Release);
    let first = next_input();
    assert_eq!(first[0]["line"], 1);
    respond("The library opened its first rooms.", vec![1, 12]);
    let second = next_input();
    assert_eq!(second[0]["line"], 13);
    provider.paused.store(true, Ordering::Release);
    answers
        .send(Err(crate::platform::defer_inference()))
        .unwrap();
    assert!(started.recv_timeout(Duration::from_millis(100)).is_err());

    provider.paused.store(false, Ordering::Release);
    assert_eq!(next_input(), second);
    respond("The library opened another room.", vec![13]);
    let notes = next_input();
    assert_eq!(
        notes,
        json!([
            {"text": "The library opened its first rooms.", "evidence": [1, 12]},
            {"text": "The library opened another room.", "evidence": [13]},
        ])
    );
    // Old cursor still observes committed stages without calling overviewAnalysis again.
    let mut cursor = pending["cursor"].clone();
    let notes_update = invoke(&app, "waitForOverview", cursor.clone());
    assert_eq!(notes_update["changed"], true);
    cursor["sequence"] = notes_update["sequence"].clone();
    respond("The library opened more rooms.", vec![1, 13]);
    assert_eq!(invoke(&app, "waitForOverview", cursor)["changed"], true);
    let ready = invoke(&app, "overviewAnalysis", request);
    assert_eq!(ready["state"], "ready");
    assert_eq!(ready["summary"]["text"], "The library opened more rooms.");
    assert_eq!(ready["summary"]["evidence"], json!([0, 12]));
    app.shutdown().unwrap();
}

#[test]
fn each_overview_stage_preserves_complete_initialisms() {
    use super::{
        Job, PassageLine, Task, TextOutput,
        long_overview::{Input, SourcePurpose},
        text_output,
    };

    let lines = vec![
        PassageLine {
            line: 1,
            speaker: Some("Pete".into()),
            text: "She is Anna. She is new to D.C.".into(),
        },
        PassageLine {
            line: 2,
            speaker: Some("Anna".into()),
            text: "I am from a small town.".into(),
        },
    ];
    let short = Job::new("scope", "lesson", "en", Task::Summary(lines.clone())).unwrap();
    let note = Job {
        remote: None,
        task: Task::LongOverview {
            input: Input::Lines(lines, SourcePurpose::Chunk),
            final_step: false,
            dialogue_source: None,
        },
        key: "note".into(),
        lesson: "lesson".into(),
        language: "en".into(),
    };
    let synthesis = Job {
        remote: None,
        task: Task::LongOverview {
            input: Input::Notes(vec![
                TextOutput {
                    text: "Anna is new to D.C.".into(),
                    evidence: vec![1],
                },
                TextOutput {
                    text: "Anna comes from a small town.".into(),
                    evidence: vec![2],
                },
            ]),
            final_step: true,
            dialogue_source: None,
        },
        key: "final".into(),
        lesson: "lesson".into(),
        language: "en".into(),
    };
    let (prompts, calls) = channel();
    let (answers, responses) = channel();
    let provider = Provider {
        prompts,
        responses: Mutex::new(responses),
    };
    for job in [short, note, synthesis] {
        answers
            .send(
                json!({"text": "Anna came from a small town to D.", "evidence": [1, 2]})
                    .to_string(),
            )
            .unwrap();
        assert!(job.generate(&provider).is_err());
        let full = "Anna came from a small town to D.C.";
        answers
            .send(json!({"text": full, "evidence": [1, 2]}).to_string())
            .unwrap();
        let output = text_output(job.generate(&provider).unwrap()).unwrap();
        assert_eq!(output.text, full);
    }
    assert_eq!(calls.try_iter().count(), 6);
}

#[test]
fn dialogue_overview_stages_reject_a_transferred_subject() {
    use super::{
        Job, PassageLine, Task, TextOutput,
        long_overview::{Input, SourcePurpose},
        text_output,
    };

    let lines: Arc<[PassageLine]> = [
        ("Pete", "She is Anna."),
        ("Pete", "She is new to D.C."),
        ("Jonathan", "Where are you from?"),
        ("Anna", "I am from a small town."),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, (speaker, text))| PassageLine {
        line: index + 1,
        speaker: Some(speaker.into()),
        text: text.into(),
    })
    .collect();
    let short = Task::Summary(lines.to_vec());
    let chunk = Task::LongOverview {
        input: Input::Lines(lines.to_vec(), SourcePurpose::Chunk),
        final_step: false,
        dialogue_source: Some(Arc::clone(&lines)),
    };
    let synthesis = Task::LongOverview {
        input: Input::Notes(vec![
            TextOutput {
                text: "Anna is new to D.C.".into(),
                evidence: vec![1, 2],
            },
            TextOutput {
                text: "Anna is from a small town.".into(),
                evidence: vec![4],
            },
        ]),
        final_step: true,
        dialogue_source: Some(Arc::clone(&lines)),
    };
    let (prompts, calls) = channel();
    let (answers, responses) = channel();
    let provider = Provider {
        prompts,
        responses: Mutex::new(responses),
    };
    for task in [short, chunk, synthesis] {
        let job = Job {
            remote: None,
            key: "dialogue-overview".into(),
            lesson: "voa-level-1-lesson-2".into(),
            language: "en".into(),
            task,
        };
        for (text, expected) in [
            ("Pete is new to D.C. and Anna is from a small town.", false),
            ("Anna is new to D.C. and Pete is from a small town.", false),
            ("Jonathan and Anna are both new to D.C.", false),
            ("Anna is new to D.C. and Anna is from a small town.", true),
        ] {
            answers
                .send(json!({"text": text, "evidence": [1, 2, 4]}).to_string())
                .unwrap();
            let result = job.generate(&provider).and_then(text_output);
            assert_eq!(result.is_ok(), expected, "{}: {text}", job.kind());
            calls.try_recv().unwrap();
        }
    }
}

#[test]
fn overview_numerals_must_match_cited_lines_before_commit_and_translation() {
    let workspace = Workspace::create();
    let Some(pack) = crate::optional_starter_pack() else {
        return;
    };
    let (prompts, calls) = channel();
    let (answers, responses) = channel();
    let provider = Arc::new(Provider {
        prompts,
        responses: Mutex::new(responses),
    });
    let app = Application::open_with_platform(&pack, &workspace.0, provider.clone()).unwrap();
    let distance_line = "The uphill route is 2.5 miles long.";
    let signs_line = "The trail crew installed 13 signs.";
    let phone_line = "The morning information line is 202-555-0101.";
    let second_phone_line = "The afternoon information line is 301-555-0102.";
    let selection = invoke(
        &app,
        "importArticle",
        json!({
            "requestId": "overview-numerals", "language": "en",
            "source": {"kind": "text",
                "text": format!("{distance_line} {signs_line} {phone_line} {second_phone_line}")}
        }),
    )["selection"]
        .clone();
    let snapshot = |app: &Application, retry: bool| {
        invoke(
            app,
            "overviewAnalysis",
            json!({"selection": selection, "references": ["zh-CN"], "retry": retry}),
        )
    };
    let finish = |pending: &Value, text: &str, evidence: &[usize]| {
        answers
            .send(json!({"text": text, "evidence": evidence}).to_string())
            .unwrap();
        assert_eq!(
            invoke(&app, "waitForOverview", pending["cursor"].clone())["changed"],
            true
        );
    };
    let supported = "The uphill route spans 2.5 miles, with afternoon information at 301-555-0102.";
    let mut pending = snapshot(&app, false);
    let prompt = calls.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(
        overview_input(&prompt),
        json!([
            {"line": 1, "text": distance_line}, {"line": 2, "text": signs_line},
            {"line": 3, "text": phone_line}, {"line": 4, "text": second_phone_line}
        ])
    );
    for (text, evidence) in [
        ("The uphill route spans 2.6 miles.", &[1][..]),
        ("The crew put up 14 trail signs.", &[2][..]),
        ("Call 202-555-0102 for information.", &[3, 4][..]),
        (supported, &[2, 3][..]),
    ] {
        assert_eq!(pending["state"], "pending");
        finish(&pending, text, evidence);
        let failed = snapshot(&app, false);
        assert_eq!(failed["state"], "failed", "{text}");
        assert!(failed["summary"].is_null(), "{text}");
        assert!(calls.try_recv().is_err());
        assert_eq!(
            app.storage()
                .unwrap()
                .query_row("SELECT COUNT(*) FROM article_analysis", [], |row| row
                    .get::<_, usize>(0))
                .unwrap(),
            0
        );
        pending = snapshot(&app, true);
        assert_eq!(calls.recv_timeout(Duration::from_secs(2)).unwrap(), prompt);
    }

    finish(&pending, supported, &[1, 4]);
    let mut translating = snapshot(&app, false);
    assert_eq!(translating["summary"]["text"], supported);
    assert_eq!(translating["translationStates"]["zh-CN"], "pending");
    let translation_prompt = calls.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(overview_input(&translation_prompt), supported);
    let translation = "\u{4e0a}\u{5761}\u{8def}\u{7ebf}\u{957f} 2.5 \u{82f1}\u{91cc}\u{ff0c}\u{4e0b}\u{5348}\u{54a8}\u{8be2}\u{7535}\u{8bdd}\u{662f} 301-555-0102\u{3002}";
    for invalid in [
        translation.replace("301-555-0102", "202-555-0102"),
        translation.replace("2.5 ", ""),
        translation.replace(" 2.5 ", " 2.5-4.5 "),
        translation.replace("301-555-0102", "301-555-0102 (13)"),
    ] {
        finish(&translating, &invalid, &[]);
        let failed = snapshot(&app, false);
        assert_eq!(failed["summary"]["text"], supported);
        assert_eq!(failed["translationStates"]["zh-CN"], "failed", "{invalid}");
        assert!(failed["summary"]["translations"]["zh-CN"].is_null());
        assert_eq!(
            app.storage()
                .unwrap()
                .query_row(
                    "SELECT COUNT(*) FROM article_analysis WHERE kind = 'summary_translation'",
                    [],
                    |row| row.get::<_, usize>(0)
                )
                .unwrap(),
            0
        );
        translating = invoke(
            &app,
            "overviewAnalysis",
            json!({"selection": selection, "references": ["zh-CN"], "retry": true,
                "retryTranslation": {"reference": "zh-CN", "digest": failed["summary"]["digest"]}}),
        );
        assert_eq!(translating["translationStates"]["zh-CN"], "pending");
        assert_eq!(
            calls.recv_timeout(Duration::from_secs(2)).unwrap(),
            translation_prompt
        );
    }
    finish(&translating, translation, &[]);
    let ready = snapshot(&app, false);
    assert_eq!(ready["state"], "ready");
    assert_eq!(ready["summary"]["translations"]["zh-CN"], translation);
    app.shutdown().unwrap();

    let reopened = Application::open_with_platform(&pack, &workspace.0, provider.clone()).unwrap();
    assert_eq!(snapshot(&reopened, false), ready);
    assert!(calls.try_recv().is_err());
    reopened
        .storage()
        .unwrap()
        .execute(
            "UPDATE article_analysis SET value = ?1 WHERE kind = 'summary_translation'",
            [json!({"text": translation.replace("0102", "0101")}).to_string()],
        )
        .unwrap();
    reopened.shutdown().unwrap();

    let reopened = Application::open_with_platform(&pack, &workspace.0, provider).unwrap();
    let replacing = snapshot(&reopened, false);
    assert_eq!(replacing["summary"]["text"], supported);
    assert!(replacing["summary"]["translations"]["zh-CN"].is_null());
    assert_eq!(replacing["translationStates"]["zh-CN"], "pending");
    assert_eq!(
        calls.recv_timeout(Duration::from_secs(2)).unwrap(),
        translation_prompt
    );
    answers
        .send(json!({"text": translation}).to_string())
        .unwrap();
    assert_eq!(
        invoke(&reopened, "waitForOverview", replacing["cursor"].clone())["changed"],
        true
    );
    assert_eq!(snapshot(&reopened, false), ready);
    reopened.shutdown().unwrap();
}

#[test]
fn long_overview_numerals_follow_cited_source_lines_and_accepted_notes() {
    use super::{
        Job, PassageLine, Task, TextOutput,
        long_overview::{Input, SourcePurpose},
        text_output,
    };

    let (prompts, calls) = channel();
    let (answers, responses) = channel();
    let provider = Provider {
        prompts,
        responses: Mutex::new(responses),
    };
    let run = |input, final_step, text: &str, evidence: &[usize]| {
        answers
            .send(json!({"text": text, "evidence": evidence}).to_string())
            .unwrap();
        let result = Job {
            remote: None,
            task: Task::LongOverview {
                input,
                final_step,
                dialogue_source: None,
            },
            key: "long-overview-numerals".into(),
            lesson: "long-overview-numerals".into(),
            language: "en".into(),
        }
        .generate(&provider)
        .and_then(text_output);
        calls.try_recv().unwrap();
        result
    };
    let chunk = || {
        let lines = vec![
            PassageLine {
                line: 13,
                speaker: None,
                text: "The uphill route is 2.5 miles long.".into(),
            },
            PassageLine {
                line: 14,
                speaker: None,
                text: "The downhill route is 4 miles long.".into(),
            },
        ];
        Input::Lines(lines, SourcePurpose::Chunk)
    };
    let distance = "The uphill route spans 2.5 miles.";
    assert!(run(chunk(), false, distance, &[14]).is_err());
    let distance_note = run(chunk(), false, distance, &[13]).unwrap();
    assert_eq!(distance_note.text, distance);
    assert_eq!(distance_note.evidence, [13]);

    let notes = || {
        Input::Notes(vec![
            distance_note.clone(),
            TextOutput {
                text: "The trail crew put up directions at 09:45 and opened at 08:00.".into(),
                evidence: vec![21],
            },
        ])
    };
    assert!(
        run(
            notes(),
            true,
            "The crew posted 13 signs along the 2.5 mile route.",
            &[13, 21],
        )
        .is_err()
    );
    let mixed_time = "The crew posted directions at 08:45.";
    assert!(run(notes(), true, mixed_time, &[21]).is_err());
    let uncited_time = "The crew posted directions at 09:45.";
    assert!(run(notes(), true, uncited_time, &[13]).is_err());
    assert!(run(notes(), true, uncited_time, &[21]).is_ok());
    let summary = "The crew posted directions along the 2.5 mile route.";
    assert_eq!(
        run(notes(), true, summary, &[13, 21]).unwrap().text,
        summary
    );
}

#[test]
fn grammar_suggestions_require_an_explicit_request_and_resolve_original_evidence() {
    let workspace = Workspace::create();
    let Some(pack) = crate::optional_starter_pack() else {
        return;
    };
    let (prompts, calls) = channel();
    let (answers, responses) = channel();
    let provider = Arc::new(Provider {
        prompts,
        responses: Mutex::new(responses),
    });
    let app = Application::open_with_platform(
        &pack,
        &workspace.0,
        Arc::clone(&provider) as Arc<dyn Platform>,
    )
    .unwrap();
    let imported = invoke(
        &app,
        "importArticle",
        json!({
            "requestId": "grammar-suggestions", "language": "ja", "title": "Catalog constructions",
            "source": {"kind": "text", "text": "\u{732b}\u{3067}\u{3042}\u{308b}\u{3002}\u{9ce5}\u{3067}\u{3059}\u{3002}\u{8d70}\u{308a}\u{307e}\u{3059}\u{3002}"},
        }),
    );
    let mut selection = imported["selection"].clone();
    selection["trackId"] = json!("ja-zh-CN");
    let seed = json!({"kind": "construction", "entryId": "ja.copula-de-aru", "trackId": "ja-zh-CN", "origin": selection});
    let request = |app: &Application, prepare| {
        invoke(
            app,
            "getRelatedGrammarSuggestions",
            json!({"seed": seed, "prepare": prepare}),
        )
    };
    let published = invoke(&app, "listRelatedExpressions", seed.clone());
    assert_eq!(published["canSuggest"], true);
    assert_eq!(published["links"][0]["kind"], "registerContrast");
    assert_eq!(request(&app, false)["state"], "unavailable");
    assert!(calls.try_recv().is_err());

    let first = request(&app, true);
    assert_eq!(first["state"], "pending");
    let prompt = calls.recv_timeout(Duration::from_secs(3)).unwrap();
    let quoted = prompt
        .split_once("<|im_start|>user\n")
        .unwrap()
        .1
        .split_once("<|im_end|>")
        .unwrap()
        .0;
    let input: Value = serde_json::from_str(quoted).unwrap();
    assert_eq!(input["selected"]["identity"], "ja.copula-de-aru");
    assert_eq!(input["candidates"][0]["identity"], "ja.polite-masu");
    assert_eq!(input["candidates"].as_array().unwrap().len(), 1);
    answers
        .send(r#"{"choices":[{"candidate":8,"kind":"form"}]}"#.into())
        .unwrap();
    assert_eq!(
        invoke(&app, "waitForAnalysis", first["cursor"].clone())["changed"],
        true
    );
    assert_eq!(request(&app, false)["state"], "failed");

    let pending = request(&app, true);
    assert_eq!(pending["state"], "pending");
    assert_eq!(calls.recv_timeout(Duration::from_secs(3)).unwrap(), prompt);
    answers
        .send(r#"{"choices":[{"candidate":1,"kind":"usage"}]}"#.into())
        .unwrap();
    assert_eq!(
        invoke(&app, "waitForAnalysis", pending["cursor"].clone())["changed"],
        true
    );
    let ready = request(&app, false);
    assert_eq!(ready["state"], "ready");
    let suggestion = &ready["suggestions"][0];
    assert_eq!(suggestion["kind"], "usage");
    assert_eq!(suggestion["occurrence"]["target"]["selection"], selection);
    assert_eq!(suggestion["occurrence"]["target"]["sentence"], 2);
    let original = invoke(
        &app,
        "getPersonalSource",
        json!({
            "target": suggestion["occurrence"]["target"], "anchorId": suggestion["occurrence"]["anchor"]["id"],
        }),
    );
    assert_eq!(original["available"], true);
    assert_eq!(
        original["excerpt"],
        "\u{8d70}\u{308a}\u{307e}\u{3059}\u{3002}"
    );
    assert_eq!(
        invoke(&app, "listRelatedExpressions", seed.clone()),
        published
    );
    drop(app);
    let reopened = Application::open_with_platform(&pack, &workspace.0, provider).unwrap();
    assert_eq!(request(&reopened, false), ready);
    assert!(calls.try_recv().is_err());

    let estimate = invoke(
        &reopened,
        "estimateAnalysisCleanup",
        json!({"tier": "slim", "articleId": imported["articleId"]}),
    );
    assert!(estimate["bytes"].as_u64().unwrap() > 0);
    invoke(
        &reopened,
        "trimArticleAnalysis",
        json!({
            "tier": "slim", "articleId": imported["articleId"], "expectedGeneration": estimate["generation"],
            "mutationId": "slim-suggestions",
        }),
    );
    assert_eq!(request(&reopened, false)["state"], "unavailable");
    assert_eq!(
        invoke(&reopened, "listRelatedExpressions", seed.clone()),
        published
    );
}

#[test]
fn boundary_recommendation_validates_shortlist_and_current_progress() {
    let workspace = Workspace::create();
    let Some(pack) = crate::optional_starter_pack() else {
        return;
    };
    let (prompts, calls) = channel();
    let (answers, responses) = channel();
    let provider = Arc::new(Provider {
        prompts,
        responses: Mutex::new(responses),
    });
    let app = Application::open_with_platform(&pack, &workspace.0, provider).unwrap();
    let imported = invoke(
        &app,
        "importArticle",
        json!({
            "requestId": "boundary-fixture", "language": "en",
            "source": {"kind": "text", "text": "I am Pete. Nice to meet you. ".repeat(5)},
        }),
    );
    let preview_request = json!({"trackId": "en-zh-CN", "workId": imported["articleId"], "revision": imported["revision"],
        "targetQuantity": 21, "targetUnit": "words", "preferOver": false });
    let preview = invoke(&app, "workPreview", preview_request.clone());
    assert_eq!(preview["range"], json!({"start": 0, "end": 6}));
    assert!(
        calls.try_recv().is_err(),
        "deterministic preview scheduled inference"
    );
    let mut request = preview_request.clone();
    request["proposalId"] = preview["proposalId"].clone();
    let recommend = |request: Value| invoke(&app, "requestStudyBoundaryRecommendation", request);
    assert_eq!(recommend(request.clone())["state"], "pending");
    let prompt = calls.recv_timeout(Duration::from_secs(1)).unwrap();
    let payload = prompt
        .split_once("<|im_start|>user\n")
        .unwrap()
        .1
        .split_once("<|im_end|>")
        .unwrap()
        .0;
    let guide: Value = serde_json::from_str(payload).unwrap();
    let candidates = guide["candidates"].as_array().unwrap();
    assert_eq!(
        candidates
            .iter()
            .map(|candidate| candidate["end"].as_u64())
            .collect::<Vec<_>>(),
        [Some(5), Some(6)]
    );
    assert_eq!(guide["deterministic"], candidates[1]["id"]);
    assert!(
        candidates
            .iter()
            .all(|candidate| candidate["before"].as_str().unwrap().len() <= 300)
    );
    answers
        .send(format!("{{\"candidate\":{}}}", candidates[0]["id"]))
        .unwrap();
    let started = Instant::now();
    loop {
        let result = recommend(request.clone());
        if result["state"] == "ready" {
            assert_eq!(result["range"], json!({"start": 0, "end": 5}));
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(2), "{result}");
        thread::sleep(Duration::from_millis(10));
    }
    let mut suggested = preview_request.clone();
    suggested["suggestionId"] = preview["proposalId"].clone();
    suggested["start"] = 0.into();
    suggested["end"] = 5.into();
    let applied = invoke(&app, "workPreview", suggested.clone());
    assert_eq!(applied["range"], json!({"start": 0, "end": 5}));
    assert!(applied["estimate"].is_object());
    assert!(applied["rangeToken"].is_string());
    let formal = recommend(json!({"proposalId": preview["draftId"]}));
    assert_eq!(formal["inputProposalId"], preview["draftId"]);
    assert_eq!(formal["state"], "ready");
    assert_eq!(formal["proposalId"], applied["draftId"]);
    assert_eq!(formal["preview"], applied);
    let check_stale = |payload| {
        let request =
            serde_json::from_value(json!({"operation": "workPreview", "payload": payload}))
                .unwrap();
        let failure = app.dispatch(request).unwrap_err();
        assert_eq!(failure.code, "version_conflict");
        assert!(failure.retryable);
    };
    let mut outside_shortlist = suggested.clone();
    outside_shortlist["end"] = 4.into();
    check_stale(outside_shortlist);
    let mut changed_target = suggested.clone();
    changed_target["targetQuantity"] = 24.into();
    check_stale(changed_target);
    assert_eq!(
        invoke(&app, "workPreview", preview_request.clone())["range"],
        preview["range"]
    );
    assert_eq!(
        app.storage()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM article_analysis", [], |row| row
                .get::<_, usize>(0))
            .unwrap(),
        0
    );

    let mut replanned = preview_request.clone();
    replanned["targetQuantity"] = 24.into();
    let fresh = invoke(&app, "workPreview", replanned.clone());
    assert_ne!(fresh["proposalId"], preview["proposalId"]);
    replanned["proposalId"] = preview["proposalId"].clone();
    assert_eq!(recommend(replanned.clone())["state"], "retained");
    replanned["proposalId"] = fresh["proposalId"].clone();
    assert_eq!(recommend(replanned.clone())["state"], "pending");
    calls.recv_timeout(Duration::from_secs(1)).unwrap();
    answers.send(r#"{"candidate":8}"#.into()).unwrap();
    let started = Instant::now();
    loop {
        let answer = recommend(replanned.clone());
        if answer["state"] == "retained" {
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(2), "{answer}");
        thread::sleep(Duration::from_millis(10));
    }

    assert_eq!(recommend(request.clone())["state"], "pending");
    calls.recv_timeout(Duration::from_secs(1)).unwrap();
    invoke(
        &app,
        "beginWorkPortion",
        json!({"trackId": "en-zh-CN", "workId": imported["articleId"],
        "revision": imported["revision"], "start": 0, "end": 1}),
    );
    assert_eq!(recommend(request.clone())["state"], "retained");
    check_stale(suggested);
    answers.send(r#"{"candidate":1}"#.into()).unwrap();
    assert_eq!(recommend(request)["state"], "retained");
}

#[test]
fn sentence_translation_prefers_study_and_reuses_work_coordinates() {
    let workspace = Workspace::create();
    let Some(pack) = crate::optional_single_corpus_pack() else {
        return;
    };
    let (prompts, calls) = channel();
    let (answers, responses) = channel();
    let provider = Arc::new(Provider {
        prompts,
        responses: Mutex::new(responses),
    });
    let app = Application::open_with_platform(&pack, &workspace.0, provider.clone()).unwrap();
    let work = json!({"trackId": "ja-en", "workId": "soseki-i-am-a-cat", "revision": 1});
    let mut work_source = work.clone();
    work_source["kind"] = "work".into();
    let translate = |app: &Application, source: &Value, indexes: &[usize]| {
        invoke(
            app,
            "sentenceTranslations",
            json!({"source": source, "reference": "en", "indexes": indexes}),
        )
    };
    let body = invoke(&app, "workPreview", work.clone())["sentences"].clone();
    assert_eq!(
        translate(&app, &work_source, &[0, 1])[0]["state"],
        "pending"
    );
    assert!(
        calls
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .contains(body[0]["text"].as_str().unwrap())
    );

    assert_eq!(translate(&app, &work_source, &[1])[0]["state"], "pending");
    assert_eq!(translate(&app, &work_source, &[2])[0]["state"], "pending");
    let mut requested = work.clone();
    requested["start"] = 1.into();
    requested["end"] = 3.into();
    let selection = invoke(&app, "beginWorkPortion", requested);
    let study_source = json!({"kind": "study", "selection": selection});
    assert_eq!(translate(&app, &study_source, &[0])[0]["state"], "pending");

    answers.send(r#"{"text":"I am a cat."}"#.into()).unwrap();
    let priority = calls.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(priority.contains(body[1]["text"].as_str().unwrap()));
    answers.send("invalid translation".into()).unwrap();
    let preview = calls.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(preview.contains(body[2]["text"].as_str().unwrap()));
    answers
        .send(r#"{"text":"Where I was born is a mystery."}"#.into())
        .unwrap();

    let start = Instant::now();
    loop {
        let result = translate(&app, &study_source, &[0, 1]);
        if result[1]["state"] == "ready" {
            assert_eq!(result[0]["state"], "failed");
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(2), "{result}");
        thread::sleep(Duration::from_millis(10));
    }
    assert!(calls.try_recv().is_err());
    let retry = json!({"source": study_source, "reference": "en", "indexes": [0], "retry": true});
    let pending = invoke(&app, "sentenceTranslations", retry);
    assert_eq!(pending[0]["state"], "pending");
    assert_eq!(
        calls.recv_timeout(Duration::from_secs(2)).unwrap(),
        priority
    );
    answers
        .send(r#"{"text":"I have no name yet."}"#.into())
        .unwrap();
    assert_eq!(
        invoke(&app, "waitForAnalysis", pending[0]["cursor"].clone())["changed"],
        true
    );
    let result = translate(&app, &study_source, &[0, 1]);
    assert_eq!(result[0]["text"], "I have no name yet.");
    assert_eq!(result[1]["provenance"]["kind"], "localModel");
    let mut overlap = work;
    overlap["start"] = 2.into();
    overlap["end"] = 4.into();
    let overlapping = invoke(&app, "beginWorkPortion", overlap);
    let overlapping = json!({"kind": "study", "selection": overlapping});
    assert_eq!(
        translate(&app, &overlapping, &[0])[0]["text"],
        result[1]["text"]
    );
    drop(app);

    let restarted = Application::open_with_platform(&pack, &workspace.0, provider).unwrap();
    assert_eq!(
        translate(&restarted, &overlapping, &[0])[0]["state"],
        "ready"
    );
    for indexes in [
        json!([0, 0]),
        json!([0, 1, 2, 3, 4, 5, 6, 7, 8]),
        json!([100000]),
    ] {
        let invalid =
            serde_json::from_value(json!({"operation": "sentenceTranslations", "payload": {
                "source": work_source, "reference": "en", "indexes": indexes,
            }}))
            .unwrap();
        assert_eq!(
            restarted.dispatch(invalid).unwrap_err().code,
            "invalid_request"
        );
    }
    assert!(calls.recv_timeout(Duration::from_millis(75)).is_err());
}

#[test]
fn sentence_translation_retries_changed_numbers_or_units_and_revalidates_cached_output() {
    let workspace = Workspace::create();
    let Some(pack) = crate::optional_starter_pack() else {
        return;
    };
    let (prompts, calls) = channel();
    let (answers, responses) = channel();
    let provider = Arc::new(Provider {
        prompts,
        responses: Mutex::new(responses),
    });
    let open = || Application::open_with_platform(&pack, &workspace.0, provider.clone()).unwrap();
    let app = open();
    let source = "Call 301-555-0102 about the 2.5-mile trail.";
    let imported = invoke(
        &app,
        "importArticle",
        json!({"requestId": "sentence-translation-numerals", "language": "en",
            "source": {"kind": "text", "text": source}}),
    );
    let translate = |app: &Application, retry| {
        invoke(
            app,
            "sentenceTranslations",
            json!({"source": {"kind": "study", "selection": imported["selection"]},
                "reference": "zh-CN", "indexes": [0], "retry": retry}),
        )[0]
        .clone()
    };
    let correct = "\u{8bf7}\u{81f4}\u{7535}\u{ff13}\u{ff10}\u{ff11}\u{ff0d}\u{ff15}\u{ff15}\u{ff15}\u{ff0d}\u{ff10}\u{ff11}\u{ff10}\u{ff12}\u{ff0c}\u{4e86}\u{89e3}\u{8fd9}\u{6761}\u{ff12}\u{ff0e}\u{ff15}\u{82f1}\u{91cc}\u{957f}\u{7684}\u{5c0f}\u{5f84}\u{3002}";
    let changed_number = correct.replace(
        "\u{ff10}\u{ff11}\u{ff10}\u{ff12}",
        "\u{ff10}\u{ff11}\u{ff10}\u{ff13}",
    );
    let changed_unit = correct.replace("\u{82f1}\u{91cc}", "\u{516c}\u{91cc}");
    let finish = |app: &Application, pending: &Value, text: &str| {
        assert_eq!(pending["state"], "pending", "{pending}");
        let prompt = calls.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(overview_input(&prompt), source);
        assert!(prompt.contains("Copy every written numeral"));
        answers.send(json!({"text": text}).to_string()).unwrap();
        assert_eq!(
            invoke(app, "waitForAnalysis", pending["cursor"].clone())["changed"],
            true
        );
    };

    for (retry, changed) in [(false, &changed_number), (true, &changed_unit)] {
        finish(&app, &translate(&app, retry), changed);
        let failed = translate(&app, false);
        assert_eq!(failed["state"], "failed");
        assert!(failed["text"].is_null());
    }
    finish(&app, &translate(&app, true), correct);
    let ready = translate(&app, false);
    assert_eq!(ready["text"], correct);
    assert_eq!(ready["provenance"]["kind"], "localModel");
    app.shutdown().unwrap();

    let reopened = open();
    assert_eq!(translate(&reopened, false), ready);
    assert!(calls.try_recv().is_err());
    assert_eq!(
        reopened
            .storage()
            .unwrap()
            .execute(
                "UPDATE article_analysis SET value = ?1 WHERE kind = 'sentence_translation'",
                [json!({"text": changed_unit}).to_string()],
            )
            .unwrap(),
        1
    );
    reopened.shutdown().unwrap();

    let reopened = open();
    finish(&reopened, &translate(&reopened, false), correct);
    assert_eq!(translate(&reopened, false), ready);
}

#[test]
fn sentence_translation_reopens_a_cached_fallback_and_prefers_a_ready_dedicated_result() {
    use crate::sentence_translation::Translator;

    struct TranslationPlatform {
        dedicated_succeeds: bool,
        shared_available: bool,
        calls: Sender<&'static str>,
    }

    impl Platform for TranslationPlatform {
        fn name(&self) -> &'static str {
            "test"
        }

        fn voice(&self, clip: Vec<u8>) -> Result<Vec<u8>> {
            Ok(clip)
        }

        fn analysis_identity(&self) -> Option<String> {
            self.shared_available.then(|| "test-shared-model".into())
        }

        fn analyze(&self, _: &str) -> Result<String> {
            self.calls.send("localModel").unwrap();
            Ok(json!({"text":"\u{8bf7}\u{6253}\u{7535}\u{8bdd}\u{81f3} 202-555-0148\u{ff0c}\u{67e5}\u{8be2} 2.5 \u{82f1}\u{91cc}\u{7684}\u{8def}\u{7ebf}\u{3002}"}).to_string())
        }

        fn sentence_translator(&self) -> Option<&dyn Translator> {
            Some(self)
        }
    }

    impl Translator for TranslationPlatform {
        fn identity(&self, source: &str, reference: &str) -> Option<&str> {
            (source == "en" && reference == "zh-CN").then_some("test-dedicated-model")
        }

        fn translate(&self, _: &str, _: &str, _: &str, _: &str) -> Result<String> {
            self.calls.send("dedicatedModel").unwrap();
            if self.dedicated_succeeds {
                Ok("\u{8bf7}\u{62e8} 202-555-0148 \u{67e5}\u{8be2} 2.5 \u{82f1}\u{91cc}\u{7684}\u{8def}\u{7ebf}\u{3002}".into())
            } else {
                Ok("\u{8bf7}\u{62e8} 202-555-0148 \u{67e5}\u{8be2} 2.5 \u{516c}\u{91cc}\u{7684}\u{8def}\u{7ebf}\u{3002}".into())
            }
        }

        fn unmanaged_directions(&self) -> Vec<(&str, &str)> {
            vec![("en", "zh-CN")]
        }

        fn files(&self) -> Vec<&Path> {
            Vec::new()
        }
    }

    let workspace = Workspace::create();
    let Some(pack) = crate::optional_starter_pack() else {
        return;
    };
    let (calls, started) = channel();
    let open = |dedicated_succeeds, shared_available| {
        Application::open_with_platform(
            &pack,
            &workspace.0,
            Arc::new(TranslationPlatform {
                dedicated_succeeds,
                shared_available,
                calls: calls.clone(),
            }),
        )
        .unwrap()
    };

    let app = open(false, true);
    let imported = invoke(
        &app,
        "importArticle",
        json!({"requestId": "cached-translation-fallback", "language": "en",
            "source": {"kind": "text", "text": "Call 202-555-0148 about the 2.5-mile route."}}),
    );
    let payload = json!({
        "source": {"kind": "study", "selection": imported["selection"]},
        "reference": "zh-CN",
        "indexes": [0],
    });
    let translation =
        |app: &Application| invoke(app, "sentenceTranslations", payload.clone())[0].clone();
    let finish = |app: &Application, provider| {
        let pending = translation(app);
        assert_eq!(pending["state"], "pending", "{pending}");
        assert_eq!(
            started.recv_timeout(Duration::from_secs(2)).unwrap(),
            provider
        );
        assert_eq!(
            invoke(app, "waitForAnalysis", pending["cursor"].clone())["changed"],
            true
        );
    };

    finish(&app, "dedicatedModel");
    finish(&app, "localModel");
    let fallback = translation(&app);
    assert_eq!(fallback["state"], "ready");
    assert_eq!(
        fallback["text"],
        "\u{8bf7}\u{6253}\u{7535}\u{8bdd}\u{81f3} 202-555-0148\u{ff0c}\u{67e5}\u{8be2} 2.5 \u{82f1}\u{91cc}\u{7684}\u{8def}\u{7ebf}\u{3002}"
    );
    assert_eq!(fallback["provenance"]["kind"], "localModel");
    app.shutdown().unwrap();

    let reopened = open(false, true);
    assert_eq!(translation(&reopened), fallback);
    let preview = invoke(
        &reopened,
        "sentenceTranslations",
        json!({
            "source": {"kind": "work", "trackId": "en-zh-CN",
                "workId": imported["articleId"], "revision": 1},
            "reference": "zh-CN",
            "indexes": [0],
        }),
    );
    assert_eq!(preview[0], fallback);
    assert!(started.try_recv().is_err());
    assert_eq!(
        reopened
            .storage()
            .unwrap()
            .execute(
                "UPDATE article_analysis SET value = ?1 WHERE kind = 'sentence_translation'",
                [
                    json!({"text":"\u{8bf7}\u{6253}\u{7535}\u{8bdd}\u{81f3} 202-555-0184\u{3002}"})
                        .to_string()
                ],
            )
            .unwrap(),
        1
    );
    reopened.shutdown().unwrap();

    let preferred = open(true, true);
    finish(&preferred, "dedicatedModel");
    let dedicated = translation(&preferred);
    assert_eq!(dedicated["state"], "ready");
    assert_eq!(dedicated["provenance"]["kind"], "dedicatedModel");
    preferred.shutdown().unwrap();

    let dedicated_only = open(true, false);
    assert_eq!(translation(&dedicated_only), dedicated);
    assert!(started.try_recv().is_err());
    dedicated_only.shutdown().unwrap();
}

#[test]
fn portion_translation_windows_cancel_their_jobs_and_leave_other_views_waiting() {
    let workspace = Workspace::create();
    let Some(pack) = crate::optional_single_corpus_pack() else {
        return;
    };
    let (prompts, calls) = channel();
    let (answers, responses) = channel();
    let provider = Arc::new(Provider {
        prompts,
        responses: Mutex::new(responses),
    });
    let app = Application::open_with_platform(&pack, &workspace.0, provider).unwrap();
    let preview = invoke(
        &app,
        "workPreview",
        json!({
            "trackId": "ja-en", "workId": "soseki-i-am-a-cat", "revision": 1,
        }),
    );
    let payload = |view: &str, visible: Value| {
        json!({
            "viewId": view, "trackId": "ja-en", "articleId": "soseki-i-am-a-cat",
            "revision": 1, "parseId": preview["parseId"], "reference": "en",
            "referenceLanguages": ["en", "zh-CN"], "visible": visible,
        })
    };
    let translate = |view, visible| {
        invoke(
            &app,
            "requestPortionPreviewTranslations",
            payload(view, visible),
        )
    };
    let release = |view| {
        invoke(
            &app,
            "releasePortionPreviewTranslations",
            json!({"viewId": view}),
        )
    };
    let blocked = translate("foreground", json!([{"index": 0}]));
    assert!(blocked["taskId"].is_number());
    let text = |index: usize| preview["sentences"][index]["text"].as_str().unwrap();
    assert!(
        calls
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .contains(text(0))
    );

    let first = translate(
        "first",
        json!([{"index": 3}, {"index": 1, "selected": true}]),
    );
    let second = translate("second", json!([{"index": 1}]));
    assert_eq!(first["translations"][0]["index"], 1);
    assert_eq!(first["translations"][1]["index"], 3);
    assert_ne!(first["taskId"], second["taskId"]);
    assert_eq!(first["revision"], 1);
    assert_eq!(first["parseId"], preview["parseId"]);
    let first_cursor = &first["translations"][0]["cursor"];
    let second_cursor = &second["translations"][0]["cursor"];
    assert_eq!(first_cursor["job"], second_cursor["job"]);
    assert_eq!(first_cursor["portion"]["viewId"], "first");
    assert_eq!(second_cursor["portion"]["taskId"], second["taskId"]);

    let bad = |mut options: Value, name: &str, value: Value| {
        options[name] = value;
        let request = serde_json::from_value(json!({
            "operation": "requestPortionPreviewTranslations", "payload": options
        }))
        .unwrap();
        app.dispatch(request).unwrap_err().code
    };
    let window = payload("second", json!([{"index": 1}]));
    assert_eq!(
        bad(window.clone(), "parseId", json!("stale")),
        "version_conflict"
    );
    assert_eq!(
        bad(window.clone(), "referenceLanguages", json!(["zh-CN"])),
        "invalid_request"
    );
    assert_eq!(
        bad(window, "visible", json!([{"index": 1}, {"index": 1}])),
        "invalid_request"
    );

    let next = translate("first", json!([{"index": 2}]));
    let old = invoke(&app, "waitForAnalysis", first_cursor.clone());
    assert_eq!(old["reset"], true);
    assert_eq!(old["changed"], false);
    release("first");
    assert_eq!(
        invoke(
            &app,
            "waitForAnalysis",
            next["translations"][0]["cursor"].clone()
        )["reset"],
        true
    );
    release("foreground");
    assert_eq!(
        invoke(
            &app,
            "waitForAnalysis",
            blocked["translations"][0]["cursor"].clone()
        )["reset"],
        true
    );

    answers.send(r#"{"text":"I am a cat."}"#.into()).unwrap();
    assert!(
        calls
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .contains(text(1))
    );
    answers
        .send(r#"{"text":"I have no name yet."}"#.into())
        .unwrap();
    let shared = invoke(&app, "waitForAnalysis", second_cursor.clone());
    assert_eq!(shared["changed"], true);
    assert_eq!(shared["reset"], false);
    let ready = translate("second", json!([{"index": 1}]));
    assert!(ready.get("taskId").is_none());
    assert_eq!(ready["translations"][0]["text"], "I have no name yet.");
    assert!(calls.recv_timeout(Duration::from_millis(90)).is_err());
}

#[test]
fn scoped_cleanup_fences_pending_results_and_explicit_rebuild_cancels() {
    let workspace = Workspace::create();
    let Some(pack) = crate::optional_starter_pack() else {
        return;
    };
    let (prompts, calls) = channel();
    let (answers, responses) = channel();
    let provider = Arc::new(Provider {
        prompts,
        responses: Mutex::new(responses),
    });
    let app = Application::open_with_platform(&pack, &workspace.0, provider.clone()).unwrap();
    let article = "soseki-cat-opening";
    let selection = json!({"trackId": "ja-zh-CN", "lessonId": article, "revision": 1});
    let checkpoint = invoke(
        &app,
        "input",
        json!({"selection": selection, "key": "w", "sequence": 0}),
    )["checkpoint"]
        .clone();
    assert_eq!(overview(&app, &[], false)["state"], "pending");
    calls.recv_timeout(Duration::from_secs(1)).unwrap();
    answers
        .send(r#"{"text":"\u732b\u3067\u3059\u3002","evidence":[1,2]}"#.into())
        .unwrap();
    let summary = wait_state(&app, &[], "ready");

    assert_eq!(overview(&app, &["en"], false)["state"], "pending");
    let translation = calls.recv_timeout(Duration::from_secs(1)).unwrap();
    let estimate = invoke(
        &app,
        "estimateAnalysisCleanup",
        json!({"tier": "slim", "articleId": article}),
    );
    let trim_call = json!({"tier": "slim", "articleId": article, "expectedGeneration": estimate["generation"], "mutationId": "trim-test"});
    let trim = invoke(&app, "trimArticleAnalysis", trim_call.clone());
    assert_eq!(trim["bytes"], 0);
    assert_eq!(trim, invoke(&app, "trimArticleAnalysis", trim_call));
    let answer = r#"{"text":"It is a cat."}"#;
    answers.send(answer.into()).unwrap();
    let slimmed = overview(&app, &["en"], false);
    assert_eq!(slimmed["state"], "ready");
    assert_eq!(slimmed["summary"], summary["summary"]);
    assert_eq!(slimmed["translationStates"], json!({"en": "unavailable"}));

    let rebuild_args = json!({"selection": selection, "references": ["en"]});
    let first = invoke(&app, "requestAnalysisRebuild", rebuild_args.clone());
    assert_eq!(first["state"], "pending");
    assert_eq!(first["summary"], summary["summary"]);
    assert_eq!(
        calls.recv_timeout(Duration::from_secs(1)).unwrap(),
        translation
    );
    let token = json!({"taskId": first["taskId"]});
    assert_eq!(invoke(&app, "cancelAnalysisRebuild", token.clone()), true);
    answers.send(answer.into()).unwrap();
    assert_eq!(
        invoke(&app, "getAnalysisRebuild", token)["state"],
        "unavailable"
    );

    let rebuilt = invoke(&app, "requestAnalysisRebuild", rebuild_args);
    assert_eq!(rebuilt["state"], "pending");
    assert_eq!(
        calls.recv_timeout(Duration::from_secs(1)).unwrap(),
        translation
    );
    answers.send(answer.into()).unwrap();
    let start = Instant::now();
    let complete = loop {
        let status = invoke(
            &app,
            "getAnalysisRebuild",
            json!({"taskId": rebuilt["taskId"]}),
        );
        if status["state"] == "ready" {
            break status;
        }
        assert!(start.elapsed() < Duration::from_secs(3), "{status}");
        thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(complete["summary"]["translations"]["en"], "It is a cat.");
    let slim = invoke(
        &app,
        "estimateAnalysisCleanup",
        json!({"tier": "slim", "articleId": article}),
    );
    assert_eq!(slim["bytes"], answer.len());

    app.storage().unwrap().execute(
        "INSERT INTO article_analysis VALUES ('other', 'irodori-greetings', 'summary', 'ja', '{}')", [],
    ).unwrap();
    let estimate = invoke(
        &app,
        "estimateAnalysisCleanup",
        json!({"tier": "clear", "articleId": article}),
    );
    let clear = invoke(
        &app,
        "trimArticleAnalysis",
        json!({"tier": "clear", "articleId": article,
        "expectedGeneration": estimate["generation"], "mutationId": "clear-test"}),
    );
    assert_eq!(clear["bytes"], estimate["bytes"]);
    assert_eq!(
        invoke(&app, "estimateAnalysisCleanup", json!({"tier": "clear"}))["bytes"],
        2
    );
    assert_eq!(
        invoke(&app, "open", selection.clone())["checkpoint"],
        checkpoint
    );
    assert_eq!(overview(&app, &["en"], true)["state"], "unavailable");
    let available = invoke(
        &app,
        "listAnalysisRebuildTargets",
        json!({"articleId": article}),
    );
    assert_eq!(available[0]["selection"]["lessonId"], article);
    drop(app);

    let reopened = Application::open_with_platform(&pack, &workspace.0, provider).unwrap();
    assert_eq!(
        invoke(&reopened, "open", selection)["checkpoint"],
        checkpoint
    );
    assert_eq!(overview(&reopened, &["en"], false)["state"], "unavailable");
    assert!(calls.try_recv().is_err());
}

#[test]
fn explicit_rebuild_prepares_only_the_selected_sentences_and_keeps_committed_results() {
    let workspace = Workspace::create();
    let Some(pack) = crate::optional_starter_pack() else {
        return;
    };
    let (prompts, calls) = channel();
    let (answers, responses) = channel();
    let app = Application::open_with_platform(
        &pack,
        &workspace.0,
        Arc::new(Provider {
            prompts,
            responses: Mutex::new(responses),
        }),
    )
    .unwrap();
    let track = "ja-en";
    let article = "soseki-i-am-a-cat";
    let source = json!({"trackId": track, "workId": article, "revision": 1});
    let preview = invoke(&app, "workPreview", source.clone());
    let mut range = source;
    range["start"] = json!(3);
    range["end"] = json!(5);
    let selection = invoke(&app, "beginWorkPortion", range);
    let request = json!({"selection": selection, "references": ["en"], "includeSentences": true});
    let start = || invoke(&app, "requestAnalysisRebuild", request.clone());
    let poll = |task: &Value| invoke(&app, "getAnalysisRebuild", json!({"taskId": task}));
    let next_prompt = |task: &Value| {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let status = poll(task);
            if let Ok(prompt) = calls.try_recv() {
                return (status, prompt);
            }
            assert_eq!(status["state"], "pending", "{status}");
            assert!(Instant::now() < deadline, "{status}");
            thread::sleep(Duration::from_millis(10));
        }
    };
    let finish = |task: &Value| {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let status = poll(task);
            if status["state"] != "pending" {
                return status;
            }
            assert!(Instant::now() < deadline, "{status}");
            thread::sleep(Duration::from_millis(10));
        }
    };
    let answer = |value: Value| answers.send(value.to_string()).unwrap();
    let sentence = |index: usize| preview["sentences"][index]["text"].as_str().unwrap();

    let first = start();
    let task = &first["taskId"];
    assert_eq!(
        first["sentenceProgress"],
        json!({"prepared": 0, "processed": 0, "total": 2})
    );
    let (_, prompt) = next_prompt(task);
    assert!(prompt.contains(super::SUMMARY_JAPANESE));
    assert!(!prompt.contains(sentence(0)));
    answer(
        json!({"text": "\u{543e}\u{8f29}\u{306f}\u{59cb}\u{3081}\u{3066}\u{4eba}\u{9593}\u{3092}\u{898b}\u{305f}\u{3002}", "evidence": [1, 2]}),
    );
    assert!(next_prompt(task).1.contains(super::TRANSLATION_ENGLISH));
    answer(json!({"text": "I saw a human being for the first time."}));
    assert!(next_prompt(task).1.contains(sentence(3)));
    answer(json!({"text": "I only remember crying in a dim, damp place."}));
    let (_, prompt) = next_prompt(task);
    assert!(prompt.contains("\"candidates\"") && prompt.contains(sentence(3)));
    answer(json!({"cards": []}));
    let (status, prompt) = next_prompt(task);
    assert!(prompt.contains(sentence(4)));
    assert_eq!(
        status["sentenceProgress"],
        json!({"prepared": 1, "processed": 1, "total": 2})
    );
    assert_eq!(
        invoke(&app, "cancelAnalysisRebuild", json!({"taskId": task})),
        true
    );
    answer(json!({"text": "This canceled translation must not be saved."}));
    assert_eq!(poll(task)["state"], "unavailable");

    let second = start();
    let task = &second["taskId"];
    assert_eq!(next_prompt(task).1, prompt);
    answer(json!({"text": "Here I saw a human being for the first time."}));
    assert!(next_prompt(task).1.contains("\"candidates\""));
    answer(json!({"cards": [{"id": 999, "span": [0, 1]}]}));
    let complete = finish(task);
    assert_eq!(complete["state"], "partial");
    assert_eq!(complete["overviewState"], "ready");
    assert_eq!(
        complete["sentenceProgress"],
        json!({"prepared": 1, "processed": 2, "total": 2})
    );

    let third = start();
    let task = &third["taskId"];
    assert!(next_prompt(task).1.contains("\"candidates\""));
    answer(json!({"cards": []}));
    let complete = finish(task);
    assert_eq!(complete["state"], "ready");
    assert_eq!(
        complete["sentenceProgress"],
        json!({"prepared": 2, "processed": 2, "total": 2})
    );
    let sentences = invoke(
        &app,
        "sentenceTranslations",
        json!({
            "source": {"kind": "study", "selection": selection}, "reference": "en", "indexes": [0, 1]
        }),
    );
    assert_eq!(
        sentences[0]["text"],
        "I only remember crying in a dim, damp place."
    );
    assert_eq!(
        sentences[1]["text"],
        "Here I saw a human being for the first time."
    );
    let cards = invoke(
        &app,
        "contextualSentenceCards",
        json!({
            "selection": selection, "reference": "en", "sentence": 0, "schedule": false
        }),
    );
    assert_eq!(cards[0]["state"], "ready");
    assert!(calls.try_recv().is_err());
}

#[test]
fn overview_publishes_partial_results_retries_and_reuses_the_cache() {
    let workspace = Workspace::create();
    let Some(pack) = crate::optional_starter_pack() else {
        return;
    };
    let (prompts, calls) = channel();
    let (answers, responses) = channel();
    let provider = Arc::new(Provider {
        prompts,
        responses: Mutex::new(responses),
    });
    let app = Application::open_with_platform(&pack, &workspace.0, provider.clone()).unwrap();
    let languages = ["en", "zh-CN"];

    let first = overview(&app, &languages, false);
    assert_eq!(first["state"], "pending");
    let summary_prompt = calls.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(summary_prompt.contains(super::SUMMARY_JAPANESE));
    assert!(!summary_prompt.contains("A nameless cat introduces itself."));
    assert_eq!(overview(&app, &languages, false)["state"], "pending");
    assert_eq!(
        app.dispatch(crate::Request::Library).unwrap()["canAnalyze"],
        true
    );
    answers
        .send(r#"{"text":"\u732b\u3067\u3059\u3002","evidence":[9]}"#.into())
        .unwrap();
    let failed = invoke(&app, "waitForOverview", first["cursor"].clone());
    assert_eq!(
        failed,
        json!({"sequence": 1, "changed": true, "reset": false})
    );
    assert!(wait_state(&app, &languages, "failed")["summary"].is_null());

    let pending = overview(&app, &languages, true);
    assert_eq!(pending["state"], "pending");
    assert_eq!(
        calls.recv_timeout(Duration::from_secs(1)).unwrap(),
        summary_prompt
    );
    answers
        .send(r#"{"text":"\u732b\u3067\u3059\u3002","evidence":[1,2]}"#.into())
        .unwrap();
    let committed = app
        .dispatch(crate::Request::WaitForOverview(
            serde_json::from_value(pending["cursor"].clone()).unwrap(),
        ))
        .unwrap();
    assert_eq!(
        committed,
        json!({"sequence": 2, "changed": true, "reset": false})
    );
    let summary = wait_state(&app, &[], "ready");
    assert_eq!(
        summary["summary"]["text"],
        "\u{732b}\u{3067}\u{3059}\u{3002}"
    );
    assert_eq!(summary["summary"]["evidence"], json!([0, 1]));
    let partial = overview(&app, &languages, false);
    assert_eq!(partial["state"], "pending");
    assert_eq!(
        partial["summary"]["evidence"],
        summary["summary"]["evidence"]
    );
    assert_eq!(partial["summary"]["translations"], json!({}));
    let english = calls.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(
        english.contains(super::TRANSLATION_ENGLISH)
            && english.contains("\u{732b}\u{3067}\u{3059}")
    );
    answers.send(r#"{"text":"It is a cat."}"#.into()).unwrap();
    assert!(
        calls
            .recv_timeout(Duration::from_secs(1))
            .unwrap()
            .contains(super::TRANSLATION_CHINESE)
    );
    let after_english = overview(&app, &languages, false);
    assert_eq!(
        after_english["summary"]["translations"]["en"],
        "It is a cat."
    );
    answers.send(r#"{"text":"It is a cat."}"#.into()).unwrap();
    let failed = invoke(&app, "waitForOverview", after_english["cursor"].clone());
    assert_eq!(failed["changed"], true);
    let retained = wait_state(&app, &languages, "failed");
    assert_eq!(retained["summary"], after_english["summary"]);
    assert_eq!(
        retained["translationStates"],
        json!({"en": "ready", "zh-CN": "failed"})
    );
    let digest = retained["summary"]["digest"].as_str().unwrap();
    let targeted = |app: &Application, reference: &str, digest: &str, retry: bool| {
        app.dispatch(
            serde_json::from_value(json!({
                "operation": "overviewAnalysis",
                "payload": {
                    "selection": {"trackId":"ja-zh-CN", "lessonId":"soseki-cat-opening", "revision":1},
                    "references": languages,
                    "retry": retry,
                    "retryTranslation": {"reference": reference, "digest": digest},
                },
            }))
            .unwrap(),
        )
    };
    assert_eq!(
        targeted(&app, "zh-CN", &"0".repeat(64), true)
            .unwrap_err()
            .code,
        "revision_changed"
    );
    assert!(calls.try_recv().is_err());
    let requested = targeted(&app, "zh-CN", digest, true).unwrap();
    assert_eq!(requested["state"], "pending");
    assert_eq!(requested["summary"], retained["summary"]);
    assert_eq!(
        requested["translationStates"],
        json!({"en": "ready", "zh-CN": "pending"})
    );
    assert!(
        calls
            .recv_timeout(Duration::from_secs(1))
            .unwrap()
            .contains(super::TRANSLATION_CHINESE)
    );
    answers
        .send(r#"{"text":"\u662f\u732b\u3002"}"#.into())
        .unwrap();
    let ready = wait_state(&app, &languages, "ready");
    assert_eq!(ready["summary"]["translations"]["en"], "It is a cat.");
    assert_eq!(
        ready["summary"]["translations"]["zh-CN"],
        "\u{662f}\u{732b}\u{3002}"
    );
    assert_eq!(targeted(&app, "zh-CN", digest, false).unwrap(), ready);
    app.shutdown().unwrap();

    let reopened = Application::open_with_platform(&pack, &workspace.0, provider).unwrap();
    assert_eq!(overview(&reopened, &["zh-CN", "en"], false), ready);
    assert!(calls.try_recv().is_err());

    let trim = |tier| {
        let scope = json!({"articleId": "soseki-cat-opening", "tier": tier});
        let estimate = invoke(&reopened, "estimateAnalysisCleanup", scope);
        invoke(
            &reopened,
            "trimArticleAnalysis",
            json!({
                "articleId": "soseki-cat-opening", "tier": tier, "expectedGeneration": estimate["generation"],
                "mutationId": format!("translation-retry-{tier}"),
            }),
        );
    };
    trim("slim");
    let remaining = overview(&reopened, &languages, false);
    assert_eq!(remaining["summary"]["digest"], digest);
    assert_eq!(
        remaining["translationStates"],
        json!({"en": "unavailable", "zh-CN": "unavailable"})
    );
    let prepared = targeted(&reopened, "en", digest, true).unwrap();
    assert_eq!(
        prepared["translationStates"],
        json!({"en": "pending", "zh-CN": "unavailable"})
    );
    assert_eq!(calls.recv_timeout(Duration::from_secs(1)).unwrap(), english);
    answers.send(r#"{"text":"It is a cat."}"#.into()).unwrap();
    invoke(&reopened, "waitForOverview", prepared["cursor"].clone());
    let prepared = targeted(&reopened, "en", digest, false).unwrap();
    assert_eq!(
        prepared["summary"]["translations"],
        json!({"en": "It is a cat."})
    );
    assert_eq!(prepared["translationStates"]["zh-CN"], "unavailable");
    assert!(calls.try_recv().is_err());
    trim("clear");
    assert_eq!(
        targeted(&reopened, "en", digest, true).unwrap_err().code,
        "revision_changed"
    );
    reopened.shutdown().unwrap();
    assert!(calls.try_recv().is_err());
}

#[test]
fn serialized_passage_detection_distinguishes_record_prefixes_from_prose() {
    for fragment in [
        "[{'line': 1, 'text': '\u{543e}\u{8f29}\u{306f}\u{732b}\u{3067}\u{3042}\u{308b}\u{3002}",
        r#" [ { "line" : 12, "speaker": "Pete" } ] "#,
        r#"{"line":1,"text":"I am Pete."}"#,
    ] {
        assert!(super::echoes_serialized_passage(fragment), "{fragment}");
    }
    for prose in [
        "[\u{732b}\u{306e}\u{81ea}\u{5df1}\u{7d39}\u{4ecb}] \u{540d}\u{524d}\u{306f}\u{307e}\u{3060}\u{306a}\u{3044}\u{3002}",
        "\u{300c}\u{540d}\u{524d}\u{306f}\u{307e}\u{3060}\u{306a}\u{3044}\u{300d}\u{3068}\u{732b}\u{306f}\u{8a9e}\u{308b}\u{3002}",
        "[Line 1] The speaker identifies himself as Pete.",
        r#"["line": 1] The narrator introduces himself."#,
        r#"[{'line': one, 'text': ['footnote']}] The author introduces a cat."#,
    ] {
        assert!(!super::echoes_serialized_passage(prose), "{prose}");
    }
}

#[test]
fn overview_rejects_new_and_cached_serialized_passage_fragments() {
    const FRAGMENT: &str =
        "[{'line': 1, 'text': '\u{543e}\u{8f29}\u{306f}\u{732b}\u{3067}\u{3042}\u{308b}\u{3002}";
    const BRACKETED: &str = "[\u{732b}\u{306e}\u{81ea}\u{5df1}\u{7d39}\u{4ecb}] \u{540d}\u{524d}\u{306f}\u{307e}\u{3060}\u{306a}\u{3044}\u{3002}";
    const QUOTED: &str = "\u{300c}\u{540d}\u{524d}\u{306f}\u{307e}\u{3060}\u{306a}\u{3044}\u{300d}\u{3068}\u{732b}\u{306f}\u{8a9e}\u{308b}\u{3002}";

    let workspace = Workspace::create();
    let Some(pack) = crate::optional_starter_pack() else {
        return;
    };
    let (prompts, calls) = channel();
    let (answers, responses) = channel();
    let provider = Arc::new(Provider {
        prompts,
        responses: Mutex::new(responses),
    });
    let serialized = |text| json!({"text": text, "evidence": [1, 2]}).to_string();
    let app = Application::open_with_platform(&pack, &workspace.0, provider.clone()).unwrap();

    assert_eq!(overview(&app, &["en"], false)["state"], "pending");
    let prompt = calls.recv_timeout(Duration::from_secs(1)).unwrap();
    answers.send(serialized(FRAGMENT)).unwrap();
    assert!(wait_state(&app, &["en"], "failed")["summary"].is_null());
    assert!(calls.try_recv().is_err());
    let count = app
        .storage()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM article_analysis", [], |row| {
            row.get::<_, usize>(0)
        })
        .unwrap();
    assert_eq!(count, 0);

    assert_eq!(overview(&app, &[], true)["state"], "pending");
    assert_eq!(calls.recv_timeout(Duration::from_secs(1)).unwrap(), prompt);
    answers.send(serialized(BRACKETED)).unwrap();
    assert_eq!(wait_state(&app, &[], "ready")["summary"]["text"], BRACKETED);

    // Install the old result under the same exact fingerprint used by the scheduler.
    let updated = app
        .storage()
        .unwrap()
        .execute(
            "UPDATE article_analysis SET value = ?1 WHERE kind = 'summary'",
            [serialized(FRAGMENT)],
        )
        .unwrap();
    assert_eq!(updated, 1);
    drop(app);

    let reopened = Application::open_with_platform(&pack, &workspace.0, provider.clone()).unwrap();
    let pending = overview(&reopened, &["en"], false);
    assert_eq!(pending["state"], "pending");
    assert!(pending["summary"].is_null());
    assert_eq!(calls.recv_timeout(Duration::from_secs(1)).unwrap(), prompt);
    answers.send(serialized(QUOTED)).unwrap();
    assert_eq!(
        wait_state(&reopened, &[], "ready")["summary"]["text"],
        QUOTED
    );
    assert_eq!(overview(&reopened, &["en"], false)["state"], "pending");
    let translation = calls.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(translation.contains(QUOTED));
    assert!(!translation.contains(FRAGMENT));
    answers
        .send(r#"{"text":"The cat says it has no name yet."}"#.into())
        .unwrap();
    let ready = wait_state(&reopened, &["en"], "ready");
    drop(reopened);

    let cached = Application::open_with_platform(&pack, &workspace.0, provider).unwrap();
    assert_eq!(overview(&cached, &["en"], false), ready);
    assert!(calls.try_recv().is_err());
}

#[test]
fn whole_article_overview_covers_all_chunks_and_is_cached_with_its_translation() {
    let workspace = Workspace::create();
    let Some(pack) = crate::optional_starter_pack() else {
        return;
    };
    let (prompts, calls) = channel();
    let (answers, responses) = channel();
    let provider = Arc::new(Provider {
        prompts,
        responses: Mutex::new(responses),
    });
    let app = Application::open_with_platform(&pack, &workspace.0, provider.clone()).unwrap();
    let text = (1..=17)
        .map(|index| format!("The library opened room {index}."))
        .collect::<Vec<_>>()
        .join(" ");
    let imported = invoke(
        &app,
        "importArticle",
        json!({
            "requestId": "whole-overview-fixture", "language": "en", "source": {"kind": "text", "text": text},
        }),
    );
    let selection = imported["selection"].clone();
    let preview = |app: &Application| invoke(app, "previewArticleOverview", selection.clone());
    let snapshot = |app: &Application, references: &[&str]| {
        invoke(
            app,
            "overviewAnalysis",
            json!({"selection": selection, "references": references}),
        )
    };
    let next_input = || overview_input(&calls.recv_timeout(Duration::from_secs(2)).unwrap());
    let respond = |text, evidence| {
        answers
            .send(json!({"text":text, "evidence": evidence}).to_string())
            .unwrap();
    };

    let before = preview(&app);
    assert_eq!(before["lesson"]["sentences"].as_array().unwrap().len(), 17);
    assert!(calls.try_recv().is_err());
    assert_eq!(snapshot(&app, &[])["state"], "pending");
    let first = next_input();
    assert_eq!(first[0]["text"], "The library opened room 1.");
    assert_eq!(first.as_array().unwrap().last().unwrap()["line"], 12);
    let updated = invoke(
        &app,
        "input",
        json!({"selection": selection, "sequence": before["checkpoint"]["sequence"], "key": "t"}),
    );
    assert_eq!(updated["rejected"], false);
    assert_eq!(updated["checkpoint"]["typed"], "t");
    assert_eq!(snapshot(&app, &[])["state"], "pending");
    respond("The first library rooms opened.", [1, 12]);

    let second = next_input();
    assert_eq!(second[0]["line"], 13);
    assert_eq!(second.as_array().unwrap().last().unwrap()["line"], 17);
    respond("The remaining library rooms opened.", [13, 17]);
    let notes = next_input();
    assert_eq!(notes[0]["evidence"], json!([1, 12]));
    assert_eq!(notes[1]["evidence"], json!([13, 17]));
    let pending = snapshot(&app, &[]);
    let summary = "The library opened seventeen rooms.";
    respond(summary, [1, 17]);
    assert_eq!(
        invoke(&app, "waitForOverview", pending["cursor"].clone())["changed"],
        true
    );

    let translated = snapshot(&app, &["zh-CN"]);
    assert_eq!(translated["summary"]["text"], summary);
    assert_eq!(translated["summary"]["evidence"], json!([0, 16]));
    assert_eq!(translated["translationStates"]["zh-CN"], "pending");
    assert_eq!(next_input(), summary);
    answers
        .send(json!({"text": "\u{56fe}\u{4e66}\u{9986}\u{5f00}\u{653e}\u{4e86}\u{5341}\u{4e03}\u{95f4}\u{9605}\u{89c8}\u{5ba4}\u{3002}"}).to_string())
        .unwrap();
    assert_eq!(
        invoke(&app, "waitForOverview", translated["cursor"].clone())["changed"],
        true
    );
    let ready = snapshot(&app, &["zh-CN"]);
    assert_eq!(ready["state"], "ready");
    assert_eq!(ready["translationStates"]["zh-CN"], "ready");
    app.shutdown().unwrap();
    let reopened = Application::open_with_platform(&pack, &workspace.0, provider).unwrap();
    assert_eq!(snapshot(&reopened, &["zh-CN"]), ready);
    assert_eq!(preview(&reopened)["checkpoint"], updated["checkpoint"]);
    assert!(calls.try_recv().is_err());
}

#[test]
fn accepted_long_overview_interleaves_resumes_and_uses_only_validated_evidence() {
    let workspace = Workspace::create();
    let Some(pack) = crate::optional_starter_pack() else {
        return;
    };
    let (prompts, calls) = channel();
    let (answers, responses) = channel();
    let provider = Arc::new(Provider {
        prompts,
        responses: Mutex::new(responses),
    });
    let app = Application::open_with_platform(&pack, &workspace.0, provider.clone()).unwrap();
    let text = format!(
        "Excluded beginning. {} Excluded ending.",
        (1..=49)
            .map(|index| format!("The library opened room {index}."))
            .collect::<Vec<_>>()
            .join(" ")
    );
    let imported = invoke(
        &app,
        "importArticle",
        json!({
            "requestId": "long-overview-fixture", "language": "en", "source": {"kind": "text", "text": text},
        }),
    );
    let article = imported["articleId"].clone();
    let source = json!({"trackId": "en-zh-CN", "workId": article, "revision": 1});
    let snapshot = |app: &Application, selection: &Value, retry: bool| {
        invoke(
            app,
            "overviewAnalysis",
            json!({"selection": selection, "references": [], "retry": retry}),
        )
    };
    let wait = |app: &Application, selection: &Value, wanted: &str| {
        let start = Instant::now();
        loop {
            let result = snapshot(app, selection, false);
            if result["state"] == wanted {
                break result;
            }
            assert!(start.elapsed() < Duration::from_secs(3), "{result}");
            thread::sleep(Duration::from_millis(10));
        }
    };
    let next_prompt = || calls.recv_timeout(Duration::from_secs(2)).unwrap();
    let payload = overview_input;
    let respond = |text, evidence| {
        answers
            .send(json!({"text":text, "evidence": evidence}).to_string())
            .unwrap()
    };

    assert_eq!(
        snapshot(&app, &imported["selection"], false)["state"],
        "unavailable"
    );
    assert!(invoke(&app, "workPreview", source.clone())["sentences"].is_array());
    assert!(calls.try_recv().is_err());
    let mut range = source.clone();
    range["start"] = 1.into();
    range["end"] = 17.into();
    let accepted = invoke(&app, "beginWorkPortion", range);
    assert!(calls.try_recv().is_err());

    let pending = snapshot(&app, &accepted, false);
    assert_eq!(pending["state"], "pending");
    assert!(pending["summary"].is_null());
    let first = payload(&next_prompt());
    assert_eq!(first.as_array().unwrap().len(), 12);
    assert_eq!(
        first[0],
        json!({"line": 1, "text": "The library opened room 1."})
    );
    assert_eq!(first[11]["line"], 12);
    assert_eq!(snapshot(&app, &accepted, false)["state"], "pending");
    assert_eq!(overview(&app, &[], false)["state"], "pending");
    respond("The library reopened its first rooms.", vec![1, 12]);
    assert!(next_prompt().contains(super::SUMMARY_JAPANESE));
    respond(
        "\u{540d}\u{524d}\u{306e}\u{306a}\u{3044}\u{732b}\u{304c}\u{767b}\u{5834}\u{3057}\u{307e}\u{3059}\u{3002}",
        vec![1, 2],
    );
    let second = payload(&next_prompt());
    assert_eq!(second.as_array().unwrap().len(), 4);
    assert_eq!(second[0]["line"], 13);
    assert_eq!(
        second[3],
        json!({"line": 16, "text": "The library opened room 16."})
    );
    let changed = invoke(&app, "waitForOverview", pending["cursor"].clone());
    assert_eq!(changed["changed"], true);
    let before_failure = snapshot(&app, &accepted, false);
    respond("The library opened its remaining rooms.", vec![1]);
    let failed = invoke(&app, "waitForOverview", before_failure["cursor"].clone());
    assert_eq!(failed["changed"], true);
    assert!(wait(&app, &accepted, "failed")["summary"].is_null());
    app.shutdown().unwrap();

    let reopened = Application::open_with_platform(&pack, &workspace.0, provider.clone()).unwrap();
    assert_eq!(snapshot(&reopened, &accepted, false)["state"], "pending");
    assert_eq!(payload(&next_prompt()), second);
    respond("The library opened its remaining rooms.", vec![13, 16]);
    let notes = payload(&next_prompt());
    assert_eq!(
        notes,
        json!([
            {"text": "The library reopened its first rooms.", "evidence": [1,12]},
            {"text": "The library opened its remaining rooms.", "evidence": [13,16]},
        ])
    );
    respond("The library opened all of the rooms.", vec![14]);
    assert!(wait(&reopened, &accepted, "failed")["summary"].is_null());
    assert_eq!(snapshot(&reopened, &accepted, true)["state"], "pending");
    assert_eq!(payload(&next_prompt()), notes);
    respond("The library opened all of the rooms.", vec![1, 16]);
    let ready = wait(&reopened, &accepted, "ready");
    assert_eq!(
        ready["summary"]["text"],
        "The library opened all of the rooms."
    );
    assert_eq!(ready["summary"]["evidence"], json!([0, 15]));
    let preview = invoke(&reopened, "previewArticleOverview", accepted.clone());
    for (index, text) in [
        (0, "The library opened room 1."),
        (15, "The library opened room 16."),
    ] {
        let context = invoke(
            &reopened,
            "getPassageContext",
            json!({"selection": accepted, "sentence": index, "units": [0, 1]}),
        );
        let cited = context
            .as_array()
            .unwrap()
            .iter()
            .find(|line| line["highlighted"] == true)
            .expect("cited sentence");
        assert_eq!(cited["sentence"].as_u64(), Some(index + 1));
        assert_eq!(cited["text"], text);
        assert_eq!(preview["lesson"]["sentences"][index as usize]["text"], text);
    }
    let translation = json!({"selection": accepted, "references": ["zh-CN"]});
    let requested = invoke(&reopened, "overviewAnalysis", translation.clone());
    assert_eq!(requested["state"], "pending");
    assert_eq!(requested["summary"], ready["summary"]);
    assert_eq!(payload(&next_prompt()), ready["summary"]["text"]);
    answers
        .send(json!({"text": "\u{56fe}\u{4e66}\u{9986}\u{5f00}\u{653e}\u{4e86}\u{6240}\u{6709}\u{623f}\u{95f4}\u{3002}"}).to_string())
        .unwrap();
    let _ = invoke(&reopened, "waitForOverview", requested["cursor"].clone());
    let localized = invoke(&reopened, "overviewAnalysis", translation.clone());
    assert_eq!(localized["state"], "ready");
    assert_eq!(
        localized["summary"]["translations"]["zh-CN"],
        "\u{56fe}\u{4e66}\u{9986}\u{5f00}\u{653e}\u{4e86}\u{6240}\u{6709}\u{623f}\u{95f4}\u{3002}"
    );
    reopened.shutdown().unwrap();
    let reopened = Application::open_with_platform(&pack, &workspace.0, provider).unwrap();
    assert_eq!(
        invoke(&reopened, "overviewAnalysis", translation),
        localized
    );
    assert!(calls.try_recv().is_err());

    let cleanup = |tier, id| {
        let estimate = invoke(
            &reopened,
            "estimateAnalysisCleanup",
            json!({"tier": tier, "articleId": article}),
        );
        invoke(
            &reopened,
            "trimArticleAnalysis",
            json!({
                "tier": tier, "articleId": article, "expectedGeneration": estimate["generation"], "mutationId": id,
            }),
        )
    };
    assert!(cleanup("slim", "long-slim")["bytes"].as_u64().unwrap() > 0);
    assert_eq!(snapshot(&reopened, &accepted, false), ready);
    assert!(calls.try_recv().is_err());
    cleanup("clear", "long-clear-before-rebuild");
    assert_eq!(
        snapshot(&reopened, &accepted, false)["state"],
        "unavailable"
    );
    let rebuilding = invoke(
        &reopened,
        "requestAnalysisRebuild",
        json!({"selection": accepted, "references": []}),
    );
    assert_eq!(rebuilding["state"], "pending");
    assert_eq!(payload(&next_prompt()), first);
    cleanup("clear", "long-clear-during-rebuild");
    respond("The library reopened its first rooms.", vec![1, 12]);
    reopened.shutdown().unwrap();
    assert!(calls.try_recv().is_err());
    let db = rusqlite::Connection::open(workspace.0.join("study.sqlite3")).unwrap();
    let count: u64 = db
        .query_row(
            "SELECT COUNT(*) FROM article_analysis WHERE lesson = ?1",
            [accepted["lessonId"].as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn contextual_cards_validate_exact_evidence_reuse_overlap_and_fence_cleanup() {
    let workspace = Workspace::create();
    let Some(pack) = crate::optional_starter_pack() else {
        return;
    };
    let (prompts, calls) = channel();
    let (answers, responses) = channel();
    let provider = Arc::new(Provider {
        prompts,
        responses: Mutex::new(responses),
    });
    let app = Application::open_with_platform(&pack, &workspace.0, provider.clone()).unwrap();
    let imported = invoke(
        &app,
        "importArticle",
        json!({
            "requestId": "contextual-fixture", "language": "ja",
            "source": {"kind": "text", "text": "\u{9ce5}\u{3067}\u{3059}\u{3002}\u{732b}\u{3067}\u{3059}\u{3002}\u{9759}\u{304b}\u{3067}\u{3059}\u{3002}"},
        }),
    );
    let selection = &imported["selection"];
    let article = &imported["articleId"];
    let request = |app: &Application, selection: &Value, sentence, schedule, retry, lookahead| {
        invoke(
            app,
            "contextualSentenceCards",
            json!({
                "selection": selection,"reference": "zh-CN", "sentence": sentence,
                "schedule": schedule, "retry": retry, "lookahead": lookahead,
            }),
        )
    };
    let notes =
        |app: &Application, selection: &Value, reference: &str, sentences: &[usize]| {
            app.dispatch(serde_json::from_value(json!({
            "operation": "reviewGrammarNotes",
            "payload": {"selection": selection, "reference": reference, "sentences": sentences},
        })).unwrap())
        };
    let wait = |app: &Application, selection: &Value, sentence, state| {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let reply = request(app, selection, sentence, false, false, 0);
            if reply[0]["state"] == state {
                return reply[0].clone();
            }
            assert!(Instant::now() < deadline, "{reply}");
            thread::sleep(Duration::from_millis(10));
        }
    };
    let input = || {
        let prompt = calls.recv_timeout(Duration::from_secs(2)).unwrap();
        let data = prompt
            .split_once("<|im_start|>user\n")
            .unwrap()
            .1
            .split_once("<|im_end|>")
            .unwrap()
            .0;
        serde_json::from_str::<Value>(data).unwrap()
    };

    let base = request(&app, selection, 1, false, false, 0);
    assert_eq!(
        notes(&app, selection, "zh-CN", &[0, 1, 2]).unwrap(),
        json!([])
    );
    for invalid in [&[][..], &[2, 1][..], &[1, 1][..], &[3][..], &[0; 25][..]] {
        assert!(notes(&app, selection, "zh-CN", invalid).is_err());
    }
    assert_eq!(base[0]["state"], "unavailable");
    assert_eq!(base[0]["canGenerate"], true);
    assert_eq!(
        base[0]["grammar"][0]["constructionId"],
        "typologue-grammar:ja.polite-desu"
    );
    assert!(base[0]["words"][0]["senses"].as_array().unwrap().len() > 1);
    assert!(calls.try_recv().is_err());
    let pending = request(&app, selection, 1, true, false, 0);
    assert_eq!(pending[0]["state"], "pending");
    let prompt = input();
    assert_eq!(prompt["sentence"], "\u{732b}\u{3067}\u{3059}\u{3002}");
    let candidates = prompt["candidates"].as_array().unwrap();
    let rule = candidates
        .iter()
        .find(|candidate| candidate["kind"] == "grammar")
        .unwrap();
    let sense = &base[0]["words"][0]["senses"][0];
    let word = candidates
        .iter()
        .find(|candidate| {
            candidate["kind"] == "word"
                && candidate["identity"]["source"] == sense["source"]
                && candidate["identity"]["entry"] == sense["entry"]
        })
        .unwrap();
    request(&app, selection, 1, true, false, 0);
    assert!(calls.try_recv().is_err());
    answers
        .send(
            json!({"cards": [{"id": rule["id"], "span": [0, 0], "note": "\u{7528}\u{5728}\u{8c13}\u{8bed}\u{540e}\u{3002}"}]})
                .to_string(),
        )
        .unwrap();
    let update = invoke(&app, "waitForAnalysis", pending[0]["cursor"].clone());
    assert_eq!(update["changed"], true);
    let failed = wait(&app, selection, 1, "failed");
    assert_eq!(failed["grammar"], base[0]["grammar"]);
    assert_eq!(failed["words"], base[0]["words"]);

    let retry = request(&app, selection, 1, true, true, 1);
    assert_eq!(retry[0]["state"], "pending");
    assert_eq!(retry[1]["state"], "pending");
    assert_eq!(retry[0]["cursor"]["job"], pending[0]["cursor"]["job"]);
    assert_ne!(retry[0]["cursor"]["job"], retry[1]["cursor"]["job"]);
    assert_eq!(input(), prompt);
    answers
        .send(
            json!({"cards": [
                {"id": rule["id"], "span": rule["span"], "note": "\u{8bf4}\u{660e}\u{52a8}\u{7269}\u{7684}\u{7c7b}\u{522b}\u{3002}"},
                {"id": word["id"], "span": word["span"], "note": " \u{8fd9}\u{91cc}\u{8868}\u{793a}\u{5bb6}\u{732b}\u{3002} "},
            ]})
            .to_string(),
        )
        .unwrap();
    assert_eq!(
        input()["sentence"],
        "\u{9759}\u{304b}\u{3067}\u{3059}\u{3002}"
    );
    answers.send(json!({"cards": []}).to_string()).unwrap();
    for row in retry.as_array().unwrap() {
        assert_eq!(
            invoke(&app, "waitForAnalysis", row["cursor"].clone())["changed"],
            true
        );
    }
    let ready = wait(&app, selection, 1, "ready");
    assert_eq!(
        ready["grammar"][0]["note"],
        "\u{8bf4}\u{660e}\u{52a8}\u{7269}\u{7684}\u{7c7b}\u{522b}\u{3002}"
    );
    assert_eq!(ready["words"][0]["selected"]["entry"], sense["entry"]);
    assert_eq!(
        ready["words"][0]["note"],
        "\u{8fd9}\u{91cc}\u{8868}\u{793a}\u{5bb6}\u{732b}\u{3002}"
    );
    assert!(ready.get("cursor").is_none());
    assert_eq!(ready["words"][0]["senses"], base[0]["words"][0]["senses"]);
    let empty = wait(&app, selection, 2, "ready");
    assert!(empty["grammar"][0].get("note").is_none());
    assert_eq!(
        notes(&app, selection, "zh-CN", &[0, 1, 2]).unwrap(),
        json!([{"index": 1, "notes": [{"point": 0, "note": "\u{8bf4}\u{660e}\u{52a8}\u{7269}\u{7684}\u{7c7b}\u{522b}\u{3002}"}]}])
    );
    assert_eq!(notes(&app, selection, "en", &[1]).unwrap(), json!([]));

    let portion = invoke(
        &app,
        "beginWorkPortion",
        json!({
            "trackId": "ja-zh-CN", "workId": article, "revision": imported["revision"], "start": 1, "end": 2,
        }),
    );
    let overlap = request(&app, &portion, 0, false, false, 1);
    assert_eq!(overlap.as_array().unwrap().len(), 1);
    assert_eq!(overlap[0]["index"], 0);
    assert_eq!(overlap[0]["grammar"], ready["grammar"]);
    assert_eq!(overlap[0]["words"], ready["words"]);
    assert_eq!(
        notes(&app, &portion, "zh-CN", &[0]).unwrap(),
        json!([{"index": 0, "notes": [{"point": 0, "note": "\u{8bf4}\u{660e}\u{52a8}\u{7269}\u{7684}\u{7c7b}\u{522b}\u{3002}"}]}])
    );
    app.shutdown().unwrap();
    let app = Application::open_with_platform(&pack, &workspace.0, provider).unwrap();
    assert_eq!(request(&app, selection, 1, false, false, 0)[0], ready);
    assert_eq!(request(&app, selection, 2, false, false, 0)[0], empty);
    assert!(calls.try_recv().is_err());

    assert_eq!(
        request(&app, selection, 0, true, false, 0)[0]["state"],
        "pending"
    );
    assert_eq!(input()["sentence"], "\u{9ce5}\u{3067}\u{3059}\u{3002}");
    let estimate = invoke(
        &app,
        "estimateAnalysisCleanup",
        json!({"tier": "slim", "articleId": article}),
    );
    assert!(estimate["bytes"].as_u64().unwrap() > 0);
    invoke(
        &app,
        "trimArticleAnalysis",
        json!({
            "tier": "slim", "articleId": article, "expectedGeneration": estimate["generation"], "mutationId": "trim-contextual-cards",
        }),
    );
    let cleared = request(&app, selection, 1, true, false, 0);
    assert_eq!(notes(&app, selection, "zh-CN", &[1]).unwrap(), json!([]));
    assert_eq!(cleared[0]["state"], "unavailable");
    assert_eq!(cleared[0]["canGenerate"], true);
    assert_eq!(cleared[0]["words"], base[0]["words"]);
    assert_eq!(
        request(&app, selection, 1, true, true, 0)[0]["state"],
        "pending"
    );
    assert_eq!(
        request(&app, selection, 1, false, false, 0)[0]["state"],
        "pending"
    );
    answers.send(json!({"cards": []}).to_string()).unwrap();
    assert_eq!(input(), prompt);
    let before_fresh: u32 = app
        .storage()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM article_analysis WHERE kind = 'contextual_cards'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(before_fresh, 0);
    answers.send(json!({"cards": []}).to_string()).unwrap();
    assert_eq!(
        wait(&app, selection, 1, "ready")["grammar"],
        base[0]["grammar"]
    );
    assert_eq!(
        request(&app, selection, 0, true, false, 0)[0]["state"],
        "unavailable"
    );
    let prepare = json!({
        "selection": selection, "reference": "zh-CN", "sentence": 0, "prepare": true
    });
    let mut with_lookahead = prepare.clone();
    with_lookahead["lookahead"] = json!(1);
    let invalid = app
        .dispatch(
            serde_json::from_value(json!({
                "operation": "contextualSentenceCards", "payload": with_lookahead
            }))
            .unwrap(),
        )
        .unwrap_err();
    assert_eq!(invalid.code, "invalid_request");
    assert!(calls.try_recv().is_err());

    let pending = invoke(&app, "contextualSentenceCards", prepare.clone());
    assert_eq!(pending[0]["state"], "pending");
    assert_eq!(input()["sentence"], "\u{9ce5}\u{3067}\u{3059}\u{3002}");
    let duplicate = invoke(&app, "contextualSentenceCards", prepare.clone());
    assert_eq!(duplicate, pending);
    answers.send(json!({"cards": []}).to_string()).unwrap();
    let prepared = wait(&app, selection, 0, "ready");
    assert_eq!(
        invoke(&app, "contextualSentenceCards", prepare)[0],
        prepared
    );
    assert_eq!(
        request(&app, selection, 2, true, false, 0)[0]["state"],
        "unavailable"
    );
    assert!(calls.try_recv().is_err());
}

#[test]
fn contextual_cards_redact_personal_pronoun_notes_from_cached_and_new_results() {
    use sha2::{Digest, Sha256};

    let workspace = Workspace::create();
    let Some(pack) = crate::optional_starter_pack() else {
        return;
    };
    let (prompts, calls) = channel();
    let (answers, responses) = channel();
    let provider = Arc::new(Provider {
        prompts,
        responses: Mutex::new(responses),
    });
    let app = Application::open_with_platform(&pack, &workspace.0, provider.clone()).unwrap();
    let lesson_id = "voa-welcome";
    let selection = json!({"trackId": "en-zh-CN", "lessonId": lesson_id, "revision": 1});
    let sentence = 1;
    let reference = "zh-CN";
    let cards = |app: &Application, schedule| {
        invoke(
            app,
            "contextualSentenceCards",
            json!({"selection": selection, "reference": reference, "sentence": sentence, "schedule": schedule}),
        )[0]
            .clone()
    };
    let pending = cards(&app, true);
    assert_eq!(pending["state"], "pending");
    let prompt = calls.recv_timeout(Duration::from_secs(2)).unwrap();
    let prompt_data = prompt
        .split_once("<|im_start|>user\n")
        .unwrap()
        .1
        .split_once("<|im_end|>")
        .unwrap()
        .0
        .trim_end();
    let input: Value = serde_json::from_str(prompt_data).unwrap();
    assert_eq!(input["sentence"], "Nice to meet you.");
    let candidate = |entry: &str| {
        input["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|candidate| candidate["identity"] == json!({"source": "ecdict", "entry": entry}))
            .unwrap()
    };
    let pronoun = candidate("you:1");
    let verb = candidate("meet:3");
    let bad_note = "\u{6307}\u{8bf4}\u{8bdd}\u{7684}\u{4eba}\u{3002}";
    let old_note = "\u{7528}\u{4e8e}\u{521d}\u{6b21}\u{89c1}\u{9762}\u{3002}";
    let new_note =
        "\u{5728}\u{521d}\u{6b21}\u{89c1}\u{9762}\u{65f6}\u{6253}\u{62db}\u{547c}\u{3002}";
    let overlay = |note| {
        json!({"cards": [
            {"id": pronoun["id"], "span": pronoun["span"], "note": bad_note},
            {"id": verb["id"], "span": verb["span"], "note": note},
        ]})
    };
    let assert_visible = |row: &Value, verb_note| {
        for (candidate, note) in [(pronoun, None), (verb, Some(verb_note))] {
            let word = row["words"]
                .as_array()
                .unwrap()
                .iter()
                .find(|word| word["span"] == candidate["span"])
                .unwrap();
            assert_eq!(word["selected"], candidate["identity"]);
            assert_eq!(word.get("note").and_then(Value::as_str), note);
        }
    };

    let (_, found) = app
        .find_with_grammar(&serde_json::from_value(selection.clone()).unwrap())
        .unwrap();
    let lesson = found.view();
    let pack_identity = app.pack.identity();
    let dependency = serde_json::to_vec(&(
        5_u32,
        provider.analysis_identity().unwrap(),
        pack_identity,
        found.checkpoint_scope(pack_identity.0),
        lesson_id,
        lesson.revision,
        lesson.target,
        &lesson.sentences[sentence].units,
    ))
    .unwrap();
    let scope = format!("{:x}", Sha256::digest(dependency));
    let kind = crate::contextual_cards::KIND;
    let prefix =
        serde_json::to_string(&(scope, reference, kind, lesson.revision, sentence)).unwrap();
    // Preserve candidate field ordering as it appeared in the v5 cache key.
    let payload = format!("{},{prompt_data}]", prefix.strip_suffix(']').unwrap());
    let previous_key = format!("{:x}", Sha256::digest(payload));
    let current_key = pending["cursor"]["job"].as_str().unwrap();
    assert_ne!(previous_key, current_key);
    app.storage()
        .unwrap()
        .execute(
            "INSERT INTO article_analysis (fingerprint, lesson, kind, language, value)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                previous_key,
                lesson_id,
                kind,
                reference,
                overlay(old_note).to_string()
            ],
        )
        .unwrap();

    let previous = cards(&app, false);
    assert_eq!(previous["state"], "pending");
    assert_visible(&previous, old_note);
    answers.send(overlay(new_note).to_string()).unwrap();
    assert_eq!(
        invoke(&app, "waitForAnalysis", pending["cursor"].clone())["changed"],
        true
    );
    let ready = cards(&app, false);
    assert_eq!(ready["state"], "ready");
    assert_visible(&ready, new_note);
    let stored: String = app
        .storage()
        .unwrap()
        .query_row(
            "SELECT value FROM article_analysis WHERE fingerprint = ?1",
            [current_key],
            |row| row.get(0),
        )
        .unwrap();
    let stored: Value = serde_json::from_str(&stored).unwrap();
    assert_eq!(stored["cards"][0]["id"], pronoun["id"]);
    assert!(stored["cards"][0].get("note").is_none());
    assert_eq!(stored["cards"][1]["note"], new_note);

    app.shutdown().unwrap();
    let reopened = Application::open_with_platform(&pack, &workspace.0, provider).unwrap();
    assert_eq!(cards(&reopened, false), ready);
    assert!(calls.try_recv().is_err());
}

#[test]
fn passage_analysis_reuses_foreground_work_and_stops_at_the_accepted_boundary() {
    let workspace = Workspace::create();
    let Some(pack) = crate::optional_starter_pack() else {
        return;
    };
    let (prompts, calls) = channel();
    let (answers, responses) = channel();
    let provider = Arc::new(Provider {
        prompts,
        responses: Mutex::new(responses),
    });
    let app = Application::open_with_platform(&pack, &workspace.0, provider.clone()).unwrap();
    let article = invoke(
        &app,
        "importArticle",
        json!({
            "requestId": "background-passage-fixture", "language": "ja",
            "source": {"kind": "text", "text": "\u{9ce5}\u{3067}\u{3059}\u{3002}\u{732b}\u{3067}\u{3059}\u{3002}\u{9759}\u{304b}\u{3067}\u{3059}\u{3002}\u{5c71}\u{3067}\u{3059}\u{3002}"}
        }),
    );
    let portion = invoke(
        &app,
        "beginWorkPortion",
        json!({
            "trackId": "ja-zh-CN", "workId": article["articleId"], "revision": article["revision"],
            "start": 1, "end": 3
        }),
    );
    let prepare = |app: &Application, position| {
        invoke(
            app,
            "preparePassageAnalysis",
            json!({"selection": portion, "references": ["zh-CN"], "position": position}),
        )
    };
    let contextual = |selection: &Value| {
        invoke(
            &app,
            "contextualSentenceCards",
            json!({"selection": selection, "reference": "zh-CN", "sentence": 0, "schedule": true}),
        )
    };
    let prompt = || {
        let raw = calls.recv_timeout(Duration::from_secs(2)).unwrap();
        let body = raw
            .split_once("<|im_start|>user\n")
            .unwrap()
            .1
            .split_once("<|im_end|>")
            .unwrap()
            .0;
        serde_json::from_str::<Value>(body).unwrap()
    };
    let respond = |result: Value| answers.send(result.to_string()).unwrap();
    let wait = |pending: &Value| {
        assert_eq!(
            invoke(&app, "waitForAnalysis", pending["cursor"].clone())["changed"],
            true
        );
    };

    contextual(&article["selection"]);
    assert_eq!(prompt()["sentence"], "\u{9ce5}\u{3067}\u{3059}\u{3002}");
    let first = prepare(&app, 0);
    assert_eq!(first["next"], 0);
    assert_eq!(prepare(&app, 0)["cursor"]["job"], first["cursor"]["job"]);
    let foreground = contextual(&portion);
    respond(json!({"cards": []}));
    assert_eq!(prompt()["sentence"], "\u{732b}\u{3067}\u{3059}\u{3002}");
    respond(json!({"cards": []}));
    wait(&foreground[0]);
    assert_eq!(prompt(), "\u{732b}\u{3067}\u{3059}\u{3002}");
    respond(json!({"text": "\u{662f}\u{732b}\u{3002}"}));
    wait(&first);

    let second = prepare(&app, 0);
    assert_eq!(second["next"], 2);
    assert_eq!(prompt(), "\u{9759}\u{304b}\u{3067}\u{3059}\u{3002}");
    respond(json!({"text": "\u{5f88}\u{5b89}\u{9759}\u{3002}"}));
    wait(&second);
    let remaining = prepare(&app, 2);
    assert_eq!(remaining["next"], 3);
    assert_eq!(
        prompt()["sentence"],
        "\u{9759}\u{304b}\u{3067}\u{3059}\u{3002}"
    );
    respond(json!({"cards": []}));
    wait(&remaining);
    assert_eq!(prepare(&app, 3), json!({"next": null}));
    assert!(calls.try_recv().is_err());

    app.shutdown().unwrap();
    let app = Application::open_with_platform(&pack, &workspace.0, provider).unwrap();
    assert_eq!(prepare(&app, 0), json!({"next": null}));
    assert!(calls.try_recv().is_err());

    let scope = json!({"articleId": article["articleId"], "tier": "clear"});
    let estimate = invoke(&app, "estimateAnalysisCleanup", scope.clone());
    invoke(
        &app,
        "trimArticleAnalysis",
        json!({
            "articleId": scope["articleId"], "tier": scope["tier"],
            "expectedGeneration": estimate["generation"], "mutationId": "clear-background-passage"
        }),
    );
    assert_eq!(prepare(&app, 0), json!({"next": null}));
    app.shutdown().unwrap();
    assert!(calls.try_recv().is_err());
}

mod remote;
