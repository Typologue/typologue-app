#![cfg(all(feature = "daemon-cli", target_os = "linux"))]

use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::{Duration, Instant},
};

use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use serde_json::{Value, json};

struct Profile(PathBuf);

impl Profile {
    fn create() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "typologue daemon test {} {}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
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

    fn command(&self) -> Command {
        let pack = Self::starter_pack();
        self.command_with_pack(&pack)
    }

    fn command_with_pack(&self, pack: &Path) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_typologue-daemon"));
        command
            .arg("--pack")
            .arg(pack)
            .arg("--data-dir")
            .arg(&self.0)
            .env("TYPOLOGUE_LLAMA_COMPLETION", self.0.join("missing runner"))
            .env("TYPOLOGUE_MODEL", self.0.join("missing model"));
        command
    }

    fn mock_inference(&self, command: &mut Command) {
        let runner = self.0.join("mock runner");
        let model = self.0.join("mock model");
        fs::write(&runner, concat!(
            "#!/bin/sh\n",
            ": > \"$DAEMON_TEST_STARTED\"\n",
            "tries=0\n",
            "while [ ! -f \"$DAEMON_TEST_RELEASE\" ] && [ \"$tries\" -lt 300 ]; do\n",
            "  sleep 0.02; tries=$((tries + 1))\n",
            "done\n",
            "printf '%s' '{\"text\":\"\\u540d\\u524d\\u306e\\u306a\\u3044\\u732b\\u3067\\u3059\\u3002\",\"evidence\":[1]}'\n",
            ": > \"$DAEMON_TEST_FINISHED\"\n",
        )).unwrap();
        fs::set_permissions(&runner, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(&model, b"fixture model identity").unwrap();
        command
            .env("TYPOLOGUE_LLAMA_COMPLETION", &runner)
            .env("TYPOLOGUE_MODEL", &model)
            .env("DAEMON_TEST_STARTED", self.0.join("started"))
            .env("DAEMON_TEST_RELEASE", self.0.join("release"))
            .env("DAEMON_TEST_FINISHED", self.0.join("finished"));
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        if self.0.join("started").is_file() && !self.0.join("finished").is_file() {
            let _ = fs::write(self.0.join("release"), []);
            thread::sleep(Duration::from_millis(50));
        }
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Session {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
}

impl Session {
    fn start(mut command: Command) -> Self {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take();
        let output = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            input,
            output,
        }
    }

    fn raw(&mut self, bytes: &[u8]) {
        self.input.as_mut().unwrap().write_all(bytes).unwrap();
    }

    fn send(&mut self, id: &str, operation: &str, payload: Value) {
        let request = json!({"version": 1, "id": id, "request": {"operation": operation, "payload": payload}});
        writeln!(self.input.as_mut().unwrap(), "{request}").unwrap();
    }

    fn receive(&mut self) -> Value {
        let mut answer = String::new();
        assert_ne!(
            self.output.read_line(&mut answer).unwrap(),
            0,
            "response stream closed early"
        );
        let value: Value = serde_json::from_str(&answer).unwrap();
        assert_eq!(value["version"], 1);
        value
    }

    fn call(&mut self, id: &str, operation: &str, payload: Value) -> Value {
        self.send(id, operation, payload);
        let answer = self.receive();
        assert_eq!(answer["id"], id, "{answer}");
        answer
    }

    fn close_input(&mut self) {
        drop(self.input.take());
    }

    fn wait(&mut self) {
        self.close_input();
        assert!(self.child.wait().unwrap().success());
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if self.child.try_wait().is_ok_and(|status| status.is_none()) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn selection() -> Value {
    json!({"trackId": "ja-zh-CN", "lessonId": "soseki-cat-opening", "revision": 1})
}

#[test]
fn storage_pages_use_the_overview_generation_and_exact_scope() {
    let profile = Profile::create();
    let mut daemon = Session::start(profile.command());
    let imported = daemon.call(
        "import",
        "importArticle",
        json!({
            "requestId": "inventory-article", "title": "Saved passage", "language": "en",
            "source": {"kind": "text", "text": "The library is open."}
        }),
    );
    let article_id = format!(
        "article:{}",
        imported["result"]["articleId"].as_str().unwrap()
    );
    let overview = daemon.call("inventory", "getStorageOverview", Value::Null);
    let overview = &overview["result"];
    let generation = &overview["generation"];
    let entries = overview["entries"].as_array().unwrap();
    let other = entries.iter().find(|entry| entry["id"] == "other").unwrap();
    let article = entries
        .iter()
        .find(|entry| entry["id"] == article_id)
        .unwrap();

    let mut list = |payload| daemon.call("inventory-page", "listStorageEntries", payload);
    let first = list(json!({"generation": generation, "pageSize": 1}));
    let first = &first["result"];
    assert_eq!(first["generation"], *generation);
    assert_eq!(first["refresh"], false);
    assert_eq!(first["entries"], json!([&entries[0]]));
    let next =
        list(json!({"generation": generation, "pageSize": 1, "cursor": first["nextCursor"]}));
    assert_eq!(next["result"]["entries"], json!([&entries[1]]));
    let category = list(json!({"generation": generation, "category": "articleCache"}));
    assert_eq!(category["result"]["entries"], json!([article]));
    assert!(category["result"].get("nextCursor").is_none());

    let groups = list(json!({"generation": generation, "parentId": article_id}));
    assert_eq!(groups["result"]["entries"], article["children"]);
    let details = list(json!({"generation": generation, "parentId": "other", "pageSize": 2}));
    let children = other["children"].as_array().unwrap();
    assert_eq!(details["result"]["entries"], json!(&children[..2]));
    let remainder = list(json!({
        "generation": generation, "parentId": "other", "pageSize": 2,
        "cursor": details["result"]["nextCursor"]
    }));
    assert_eq!(remainder["result"]["entries"], json!(&children[2..]));
    assert!(remainder["result"].get("nextCursor").is_none());
    let missing_cursor =
        list(json!({"generation": generation, "parentId": "other", "cursor": "bundled"}));
    assert_eq!(missing_cursor["error"]["code"], "invalid_request");
    let page_size = list(json!({"generation": generation, "pageSize": 0}));
    assert_eq!(page_size["error"]["code"], "invalid_request");

    fs::write(profile.0.join("temporary-file"), b"storage changed").unwrap();
    let stale = list(json!({"generation": generation, "cursor": first["nextCursor"]}));
    let stale = &stale["result"];
    assert_eq!(stale["refresh"], true);
    assert_ne!(stale["generation"], *generation);
    assert_eq!(stale["entries"], json!([]));
    assert!(stale.get("nextCursor").is_none());
    let refreshed = list(json!({"generation": stale["generation"], "parentId": "other"}));
    assert_eq!(refreshed["result"]["refresh"], false);
    assert_eq!(refreshed["result"]["entries"].as_array().unwrap().len(), 3);
    daemon.wait();
}

#[test]
fn dedicated_translation_works_without_a_language_model_and_versions_its_cache() {
    let profile = Profile::create();
    let directory = profile.0.join("translation");
    let model = directory.join("ja-en");
    fs::create_dir_all(&model).unwrap();
    for file in [
        "config.json",
        "model.bin",
        "shared_vocabulary.json",
        "source.spm",
        "target.spm",
    ] {
        fs::write(model.join(file), b"fixture").unwrap();
    }
    let runner = directory.join("typologue-translate");
    fs::write(
        &runner,
        concat!(
            "#!/bin/sh\n",
            "if [ \"$1\" = --version ]; then printf 'CTranslate2 fixture\\n'; exit; fi\n",
            "cat > /dev/null\n",
            "printf 'job\\n' >> \"$TRANSLATION_TEST_LOG\"\n",
            "while [ ! -f \"$TRANSLATION_TEST_RELEASE\" ]; do sleep 0.02; done\n",
            "printf 'I borrowed the book.'\n",
        ),
    )
    .unwrap();
    fs::set_permissions(&runner, fs::Permissions::from_mode(0o700)).unwrap();
    let log = profile.0.join("translation-log");
    let release = profile.0.join("release-translation");
    let start = || {
        let mut command = profile.command();
        command
            .env("TYPOLOGUE_TRANSLATION_DIR", &directory)
            .env("TRANSLATION_TEST_RELEASE", &release)
            .env("TRANSLATION_TEST_LOG", &log);
        Session::start(command)
    };
    let mut daemon = start();
    assert_eq!(
        daemon.call("library", "library", Value::Null)["result"]["canAnalyze"],
        false
    );
    let inventory = daemon.call("storage", "getStorageOverview", Value::Null);
    let entry = inventory["result"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == "dedicated-translation")
        .unwrap();
    assert_eq!(
        entry["sizeBytes"],
        fs::metadata(&runner).unwrap().len() + 35
    );
    assert_eq!(
        entry["sizeBytes"],
        inventory["result"]["categories"]["translationModel"]
    );
    assert_eq!(entry["details"]["directions"], json!({"ja": ["en"]}));

    let imported = daemon.call(
        "article",
        "importArticle",
        json!({
            "requestId": "dedicated-translation", "language": "ja", "title": "Translation fixture",
            "source": {"kind": "text", "text": "\u{56f3}\u{66f8}\u{9928}\u{3067}\u{672c}\u{3092}\u{501f}\u{308a}\u{307e}\u{3057}\u{305f}\u{3002}"}
        }),
    );
    let selected = &imported["result"]["selection"];
    let request = json!({"source": {"kind": "study", "selection": selected}, "reference": "en", "indexes": [0]});
    let translate = |daemon: &mut Session| {
        daemon.call("translate", "sentenceTranslations", request.clone())["result"][0].clone()
    };
    let pending = translate(&mut daemon);
    assert_eq!(pending["state"], "pending");
    let cursor = pending["cursor"].clone();
    let mut other = cursor.clone();
    other["job"] = json!("0".repeat(64));
    daemon.send("other", "waitForAnalysis", other);
    daemon.send("translation", "waitForAnalysis", cursor.clone());
    daemon.send(
        "type",
        "input",
        json!({"selection": selection(), "sequence": 0, "key": "w"}),
    );
    let typed = daemon.receive();
    assert_eq!(typed["id"], "type");
    assert_eq!(typed["result"]["checkpoint"]["typed"], "w");
    fs::write(&release, []).unwrap();
    let delivered = daemon.receive();
    assert_eq!(delivered["id"], "translation");
    assert_eq!(delivered["result"]["changed"], true);
    let first = translate(&mut daemon);
    assert_eq!(first["state"], "ready");
    assert!(first.get("cursor").is_none());
    let unmatched = daemon.receive();
    assert_eq!(unmatched["id"], "other");
    assert_eq!(unmatched["result"]["changed"], false);
    assert_eq!(first["text"], "I borrowed the book.");
    assert_eq!(first["provenance"]["kind"], "dedicatedModel");
    let mut unsupported = request.clone();
    unsupported["reference"] = json!("zh-CN");
    assert_eq!(
        daemon.call("missing", "sentenceTranslations", unsupported)["result"][0]["state"],
        "unavailable"
    );
    assert_eq!(fs::read_to_string(&log).unwrap(), "job\n");
    daemon.wait();

    let mut restarted = start();
    assert_eq!(translate(&mut restarted), first);
    let reset = restarted.call("reset", "waitForAnalysis", cursor.clone());
    assert_eq!(reset["result"]["reset"], true);
    assert_eq!(fs::read_to_string(&log).unwrap(), "job\n");
    restarted.wait();

    fs::write(model.join("model.bin"), b"changed").unwrap();
    let mut updated = start();
    let next = translate(&mut updated);
    assert_eq!(next["state"], "pending");
    assert_ne!(next["cursor"]["job"], cursor["job"]);
    assert_eq!(
        updated.call("changed", "waitForAnalysis", next["cursor"].clone())["result"]["changed"],
        true
    );
    assert_eq!(translate(&mut updated), first);
    assert_eq!(fs::read_to_string(log).unwrap(), "job\njob\n");
    updated.wait();
}

#[test]
fn malformed_frames_recover_and_eof_preserves_committed_practice() {
    let profile = Profile::create();
    let mut daemon = Session::start(profile.command());
    daemon.raw(b"{\n{\"version\":2,\"id\":\"upgrade\",\"request\":{\"operation\":\"library\"}}\n");
    let invalid = daemon.receive();
    assert!(invalid["id"].is_null());
    assert_eq!(invalid["error"]["code"], "invalid_request");
    let unsupported = daemon.receive();
    assert_eq!(unsupported["id"], "upgrade");
    assert_eq!(unsupported["error"]["code"], "unsupported_version");
    assert_eq!(unsupported["error"]["retryable"], false);
    assert!(unsupported["error"]["detail"].is_string());

    daemon.send("library", "library", Value::Null);
    assert_eq!(daemon.receive()["result"]["protocolVersion"], 1);
    daemon.send(
        "input",
        "input",
        json!({"selection": selection(), "sequence": 0, "key": "w"}),
    );
    let accepted = daemon.receive();
    assert_eq!(accepted["id"], "input");
    assert_eq!(accepted["result"]["rejected"], false);
    let checkpoint = &accepted["result"]["checkpoint"];
    assert_eq!(checkpoint["typed"], "w");

    let partial = json!({"version": 1, "id": "incomplete", "request": {
        "operation": "input", "payload": {"selection": selection(), "sequence": 1, "key": "a"},
    }});
    daemon.raw(partial.to_string().as_bytes());
    daemon.close_input();
    let incomplete = daemon.receive();
    assert!(incomplete["id"].is_null());
    assert_eq!(incomplete["error"]["code"], "invalid_request");
    daemon.wait();

    let mut reopened = Session::start(profile.command());
    reopened.send("resume", "open", selection());
    assert_eq!(reopened.receive()["result"]["checkpoint"], *checkpoint);
    reopened.wait();
}

#[test]
fn named_practice_runs_replay_and_keep_an_independent_archived_cursor() {
    let profile = Profile::create();
    let mut writer = Session::start(profile.command());
    let mut peer = Session::start(profile.command());
    let initial = json!({
        "selection": selection(), "sessionId": "run-original", "inputProfile": {"mode": "direct"}
    });
    writer.send("start", "beginPractice", initial.clone());
    peer.send("duplicate", "beginPractice", initial.clone());
    let opened = writer.receive()["result"].clone();
    assert_eq!(peer.receive()["result"], opened);
    assert_eq!(opened["session"]["id"], "run-original");
    assert_eq!(opened["session"]["current"], true);
    assert_eq!(opened["session"]["status"], "inProgress");
    assert_eq!(opened["checkpoint"]["sequence"], 0);
    assert_eq!(opened["session"]["planId"], opened["planId"]);
    assert!(opened["session"]["parseId"].is_string());

    let mut reused = initial.clone();
    reused["inputProfile"]["mode"] = json!("japaneseIme");
    assert_eq!(
        peer.call("reused-id", "beginPractice", reused)["error"]["code"],
        "invalid_request"
    );
    let rival = json!({
        "selection": selection(), "sessionId": "run-fresh", "inputProfile": {"mode": "japaneseIme"}
    });
    assert_eq!(
        peer.call("competing-start", "beginPractice", rival.clone())["error"]["code"],
        "version_conflict"
    );

    let save = json!({
        "selection": selection(), "sessionId": "run-original", "expectedVersion": 0,
        "planId": opened["planId"], "mutationId": "original-prefix",
        "checkpoint": {"sentence": 0, "unit": 0, "typed": "wa", "complete": false},
        "completed": [], "tailMistakes": 1, "acceptedDelta": 2, "errorDelta": 1,
        "lastRejected": true, "elapsedMs": 750
    });
    let written = writer.call("write", "savePracticeProgress", save.clone());
    assert_eq!(written["result"]["checkpoint"]["typed"], "wa", "{written}");
    let saved = &written["result"]["checkpoint"];

    let mut replace = rival;
    replace["parseId"] = opened["session"]["parseId"].clone();
    replace["replace"] = json!({"sessionId": "run-original", "expectedVersion": 0});
    assert_eq!(
        peer.call("stale-replace", "beginPractice", replace.clone())["error"]["code"],
        "version_conflict"
    );
    replace["replace"]["expectedVersion"] = saved["sequence"].clone();
    let mut wrong_parse = replace.clone();
    wrong_parse["parseId"] = json!("0".repeat(64));
    assert!(peer.call("wrong-parse", "beginPractice", wrong_parse)["error"].is_object());
    let fresh = peer.call("replace", "beginPractice", replace.clone())["result"].clone();
    assert_eq!(fresh["session"]["id"], "run-fresh");
    assert_eq!(fresh["session"]["parseId"], opened["session"]["parseId"]);
    assert_ne!(fresh["planId"], opened["planId"]);
    assert_eq!(fresh["checkpoint"]["accepted"], 0);
    assert_eq!(fresh["checkpoint"]["typed"], "");
    assert!(fresh["checkpoint"]["sequence"].as_u64() > saved["sequence"].as_u64());
    assert_eq!(
        peer.call("replayed-replacement", "beginPractice", replace)["result"],
        fresh
    );

    let mut stale = save;
    stale["mutationId"] = json!("past-run-write");
    stale["expectedVersion"] = fresh["checkpoint"]["sequence"].clone();
    assert_eq!(
        writer.call("past-run-write", "savePracticeProgress", stale)["error"]["code"],
        "version_conflict"
    );
    let archived = writer.call("replayed-old-begin", "beginPractice", initial)["result"].clone();
    assert_eq!(archived["session"]["status"], "abandoned");
    assert_eq!(archived["session"]["current"], false);
    assert_eq!(archived["checkpoint"], *saved);

    let page = writer.call(
        "first-page",
        "listPracticeSessions",
        json!({"articleId": "soseki-cat-opening", "limit": 1}),
    )["result"]
        .clone();
    assert_eq!(page["sessions"].as_array().unwrap().len(), 1);
    assert!(page["nextCursor"].is_string());
    let changed_filter = writer.call(
        "changed-filter",
        "listPracticeSessions",
        json!({
            "articleId": "another-article", "limit": 1, "cursor": page["nextCursor"]
        }),
    );
    assert_eq!(changed_filter["error"]["code"], "invalid_request");
    let second_page = writer.call(
        "second-page",
        "listPracticeSessions",
        json!({
            "articleId": "soseki-cat-opening", "limit": 1, "cursor": page["nextCursor"]
        }),
    )["result"]
        .clone();
    assert_eq!(second_page["sessions"].as_array().unwrap().len(), 1);
    assert!(second_page["nextCursor"].is_null());
    let mut identities = [
        page["sessions"][0]["id"].as_str().unwrap(),
        second_page["sessions"][0]["id"].as_str().unwrap(),
    ];
    identities.sort_unstable();
    assert_eq!(identities, ["run-fresh", "run-original"]);
    let completed = writer.call(
        "completed",
        "listPracticeSessions",
        json!({"status": "completed"}),
    );
    assert_eq!(completed["result"]["sessions"], json!([]));
    writer.wait();
    peer.wait();

    let mut reopened = Session::start(profile.command());
    let original = reopened.call(
        "archived",
        "resumePractice",
        json!({"sessionId": "run-original", "trackId": "ja-en"}),
    );
    assert_eq!(
        original["result"]["session"]["selection"]["trackId"], "ja-en",
        "{original}"
    );
    assert_eq!(original["result"]["checkpoint"], *saved);
    assert_eq!(original["result"]["planId"], opened["planId"]);
    let resumed = reopened.call(
        "current",
        "resumePractice",
        json!({"sessionId": "run-fresh"}),
    );
    assert_eq!(resumed["result"]["checkpoint"], fresh["checkpoint"]);
    reopened.wait();
}

#[test]
#[ignore = "requires installed eSpeak NG with built-in English, Japanese and Korean voices"]
fn native_speech_uses_exact_source_and_leaves_practice_unchanged() {
    fn result(daemon: &mut Session, operation: &str, payload: Value) -> Value {
        let reply = daemon.call(operation, operation, payload);
        assert!(reply.get("result").is_some(), "{reply}");
        reply["result"].clone()
    }

    fn pcm(uri: &Value) -> Vec<u8> {
        let base64 = uri
            .as_str()
            .unwrap()
            .strip_prefix("data:audio/wav;base64,")
            .unwrap();
        let wave = STANDARD.decode(base64).unwrap();
        assert_eq!(&wave[..4], b"RIFF");
        assert_eq!(&wave[8..12], b"WAVE");
        assert_eq!(
            u32::from_le_bytes(wave[4..8].try_into().unwrap()) as usize,
            wave.len() - 8
        );
        wave
    }

    fn expected(voice: &str, text: &str) -> Vec<u8> {
        let mut child = Command::new("/usr/bin/espeak-ng")
            .args(["--stdout", "--stdin", "-b", "1", "-v", voice])
            .env("LC_ALL", "C")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        let mut wave = output.stdout;
        let riff = wave.len() as u32 - 8;
        let data = wave.len() as u32 - 44;
        wave[4..8].copy_from_slice(&riff.to_le_bytes());
        wave[40..44].copy_from_slice(&data.to_le_bytes());
        wave
    }

    let profile = Profile::create();
    let source = Profile::starter_pack();
    let pack = profile.0.join("speech-pack");
    let manifest: Value =
        serde_json::from_slice(&fs::read(source.join("manifest.json")).unwrap()).unwrap();
    for file in std::iter::once("manifest.json").chain(
        manifest["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|file| file["path"].as_str().unwrap()),
    ) {
        let target = pack.join(file);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        if fs::hard_link(source.join(file), &target).is_err() {
            fs::copy(source.join(file), target).unwrap();
        }
    }
    let mut command = profile.command_with_pack(&pack);
    profile.mock_inference(&mut command);
    fs::write(profile.0.join("release"), []).unwrap();
    let mut daemon = Session::start(command);

    let storage = result(&mut daemon, "getStorageOverview", Value::Null);
    let entries = storage["entries"].as_array().unwrap();
    let voice = entries
        .iter()
        .find(|entry| entry["id"] == "system-speech")
        .unwrap();
    assert_eq!(voice["category"], "voicePack");
    assert_eq!(voice["sizeBytes"], 0);
    assert_eq!(voice["sizeBasis"], "measured");
    assert!(voice.get("release").is_none());
    assert_eq!(
        voice["details"],
        json!({"kind": "systemSpeech", "provider": "eSpeak NG", "languages": ["en", "ja", "ko"]})
    );
    let recorded_bytes: u64 = entries
        .iter()
        .filter(|entry| entry["details"]["kind"] == "recordings")
        .map(|entry| entry["sizeBytes"].as_u64().unwrap())
        .sum();
    assert_eq!(storage["categories"]["voicePack"], recorded_bytes);
    for (language, voice, sample) in [
        ("en", "gmw/en", "Hello."),
        (
            "ja",
            "jpx/ja",
            "\u{3053}\u{3093}\u{306b}\u{3061}\u{306f}\u{3002}",
        ),
        ("ko", "ko", "\u{c548}\u{b155}\u{d558}\u{c138}\u{c694}."),
    ] {
        let clip = pcm(&result(
            &mut daemon,
            "previewSystemVoice",
            json!({"language": language}),
        ));
        assert!(
            clip == expected(voice, sample),
            "different {language} preview"
        );
    }
    let unsupported = daemon.call(
        "unsupported-voice",
        "previewSystemVoice",
        json!({"language": "es"}),
    );
    assert_eq!(unsupported["error"]["code"], "invalid_request");

    let bundled = result(&mut daemon, "open", selection());
    assert_eq!(bundled["hasAudio"], true);
    assert_eq!(bundled["overviewSpeech"]["passageClip"], true);
    assert_eq!(bundled["overviewSpeech"]["summary"], true);
    for part in ["passage", "summary"] {
        let clip = pcm(&result(
            &mut daemon,
            "speakOverview",
            json!({"selection": selection(), "part": part}),
        ));
        let recorded = pack.join(format!("voice/soseki-cat-opening/{part}.wav"));
        assert!(clip == fs::read(recorded).unwrap());
    }
    let bundled_address = json!({"selection": selection(), "sentence": 0, "unit": 1});
    let recorded = pack.join("voice/soseki-cat-opening/0-1.wav");
    let clip = pcm(&result(&mut daemon, "speak", bundled_address.clone()));
    assert!(
        clip == fs::read(&recorded).unwrap(),
        "bundled recording lost priority"
    );
    fs::remove_file(recorded).unwrap();
    let clip = pcm(&result(&mut daemon, "speak", bundled_address));
    assert!(
        clip == expected("jpx/ja", "\u{308f}"),
        "missing recording did not use its pinned particle reading"
    );

    let imported = result(
        &mut daemon,
        "importArticle",
        json!({
            "requestId": "speech-ja", "language": "ja", "title": "Speech reading",
            "source": {"kind": "text", "text": "\u{732b}\u{3067}\u{3059}\u{3002}\u{9f98}\u{3067}\u{3059}\u{3002}"}
        }),
    );
    let selected = &imported["selection"];
    let opened = result(&mut daemon, "open", selected.clone());
    assert_eq!(opened["hasAudio"], false);
    assert_eq!(opened["nativeSpeech"]["sentences"], json!([true, false]));
    assert_eq!(opened["nativeSpeech"]["words"][0][0], true);
    assert_eq!(opened["nativeSpeech"]["words"][1][0], false);
    assert_eq!(
        opened["overviewSpeech"],
        json!({"passageClip": false, "summary": false})
    );
    let updated = result(
        &mut daemon,
        "input",
        json!({"selection": selected, "sequence": 0, "key": "n"}),
    );
    assert_eq!(updated["checkpoint"]["typed"], "n");

    let sentence = result(
        &mut daemon,
        "speak",
        json!({"selection": selected, "sentence": 0}),
    );
    assert!(pcm(&sentence) == expected("jpx/ja", "\u{306d}\u{3053}\u{3067}\u{3059}\u{3002}"));
    let word = result(
        &mut daemon,
        "speak",
        json!({"selection": selected, "sentence": 0, "unit": 0}),
    );
    assert!(pcm(&word) == expected("jpx/ja", "\u{306d}\u{3053}"));
    let mut unsupported = json!({"selection": selected, "sentence": 1});
    assert_eq!(
        daemon.call("unresolved", "speak", unsupported.clone())["error"]["code"],
        "resource_unavailable"
    );
    unsupported["unit"] = json!(0);
    assert_eq!(
        daemon.call("unresolved-word", "speak", unsupported)["error"]["code"],
        "resource_unavailable"
    );
    let invalid = daemon.call(
        "bad-sentence",
        "speak",
        json!({"selection": selected, "sentence": 100}),
    );
    assert_eq!(invalid["error"]["code"], "invalid_request");

    let passage = result(
        &mut daemon,
        "importArticle",
        json!({
            "requestId": "speech-passage", "language": "ja", "title": "Offline overview",
            "source": {"kind": "text", "text": "\u{732b}\u{3067}\u{3059}\u{3002}\n\u{2026}\u{2026}\n\u{9ce5}\u{3067}\u{3059}\u{3002}"}
        }),
    );
    let passage = &passage["selection"];
    let study = result(&mut daemon, "open", passage.clone());
    assert_eq!(
        study["overviewSpeech"],
        json!({"passageClip": false, "sentenceClips": [0, 2], "summary": false})
    );
    let empty = daemon.call(
        "no-summary",
        "speakOverview",
        json!({"selection": passage, "part": "summary", "summaryDigest": "missing"}),
    );
    assert_eq!(empty["error"]["code"], "resource_unavailable");
    assert!(!profile.0.join("started").exists());
    let request = json!({"selection": passage, "references": []});
    let deadline = Instant::now() + Duration::from_secs(5);
    let overview = loop {
        let overview = result(&mut daemon, "overviewAnalysis", request.clone());
        if overview["state"] == "ready" {
            break overview;
        }
        assert!(
            overview["state"] == "pending" && Instant::now() < deadline,
            "{overview}"
        );
        thread::sleep(Duration::from_millis(10));
    };
    let digest = overview["summary"]["speechDigest"]
        .as_str()
        .expect("playable generated summary");
    let voice = pcm(&result(
        &mut daemon,
        "speakOverview",
        json!({"selection": passage, "part": "summary", "summaryDigest": digest}),
    ));
    assert!(
        voice
            == expected(
                "jpx/ja",
                "\u{306a}\u{307e}\u{3048}\u{306e}\u{306a}\u{3044}\u{306d}\u{3053}\u{3067}\u{3059}\u{3002}"
            )
    );
    let wrong_source = daemon.call(
        "wrong-summary",
        "speakOverview",
        json!({"selection": selected, "part": "summary", "summaryDigest": digest}),
    );
    assert_eq!(wrong_source["error"]["code"], "resource_unavailable");
    let invalid = daemon.call(
        "bad-unit",
        "speak",
        json!({"selection": selected, "sentence": 0, "unit": 100}),
    );
    assert_eq!(invalid["error"]["code"], "invalid_request");

    let target = json!({"kind": "word", "selection": selected, "sentence": 0, "unit": 0});
    let item = result(&mut daemon, "getPersonalItem", target.clone());
    assert_eq!(item["anchors"][0]["hasAudio"], true);
    let anchor = &item["anchors"][0]["id"];
    let anchor_id = anchor.as_str().unwrap();
    assert_eq!(item["playableWordForms"], json!({anchor_id: "\u{732b}"}));
    let context = result(
        &mut daemon,
        "getPersonalSource",
        json!({"target": target, "anchorId": anchor}),
    );
    assert_eq!(context["hasAudio"], true);
    assert_eq!(
        result(
            &mut daemon,
            "speakPersonalSource",
            json!({"target": target, "anchorId": anchor, "word": true})
        ),
        word
    );
    assert_eq!(
        result(
            &mut daemon,
            "speakPersonalSource",
            json!({"target": target, "anchorId": anchor, "word": false})
        ),
        sentence
    );
    let unplayable = result(
        &mut daemon,
        "getPersonalItem",
        json!({"kind": "word", "selection": selected, "sentence": 1, "unit": 0}),
    );
    assert_eq!(unplayable["anchors"][0]["hasAudio"], false);
    assert!(unplayable.get("playableWordForms").is_none());
    let after = result(&mut daemon, "open", selected.clone());
    assert_eq!(after["checkpoint"], updated["checkpoint"]);

    let spellings = result(
        &mut daemon,
        "importArticle",
        json!({"requestId": "saved-speaker-forms", "language": "ja", "title": "Speech spellings",
               "source": {"kind": "text", "text": "\u{6d77}\u{3067}\u{3059}\u{3002}\u{307f}\u{3067}\u{3059}\u{3002}"}}),
    );
    let selection = &spellings["selection"];
    let occurrence = |sentence| {
        json!({
            "kind": "word", "selection": selection, "sentence": sentence, "unit": 0,
            "sense": {"source": "tomoshi", "entry": "1201190:1"}
        })
    };
    let saved = result(
        &mut daemon,
        "editPersonalItem",
        json!({
            "target": occurrence(0), "expectedVersion": 0, "mutationId": "speaker-form-save",
            "action": "setFavorite", "favorite": true
        }),
    );
    result(
        &mut daemon,
        "editPersonalItem",
        json!({
            "target": occurrence(1), "expectedVersion": saved["version"], "mutationId": "speaker-form-note",
            "action": "saveNote", "text": "Compare the source forms."
        }),
    );
    let target = json!({"kind": "saved", "id": saved["itemId"]});
    let with_form = result(&mut daemon, "getPersonalItem", target.clone());
    assert_eq!(with_form["snapshot"]["label"], "\u{6d77}");
    assert_eq!(
        with_form["snapshot"]["wordForm"]["anchorId"],
        with_form["anchors"][1]["id"]
    );

    // Saved records from before the word-form snapshot still have exact source anchors.
    let db = rusqlite::Connection::open(profile.0.join("study.sqlite3")).unwrap();
    assert_eq!(
        db.execute(
            "UPDATE personal_items SET value = json_remove(value, '$.snapshot.wordForm')
         WHERE id = ?1 AND json_type(value, '$.playableWordForms') IS NULL",
            [saved["itemId"].as_str().unwrap()],
        )
        .unwrap(),
        1
    );
    let legacy = result(&mut daemon, "getPersonalItem", target.clone());
    assert!(legacy.get("wordOccurrence").is_none());
    assert!(legacy["snapshot"].get("wordForm").is_none());
    assert_eq!(legacy["anchors"], with_form["anchors"]);
    assert_eq!(legacy["anchors"][0]["hasAudio"], true);
    let alternate = legacy["anchors"][0]["id"].as_str().unwrap();
    let original = legacy["anchors"][1]["id"].as_str().unwrap();
    assert_eq!(
        legacy["playableWordForms"],
        json!({alternate: "\u{307f}", original: "\u{6d77}"})
    );
    let pinned = result(
        &mut daemon,
        "speakPersonalSource",
        json!({
            "target": target, "anchorId": alternate, "word": true
        }),
    );
    let direct = |daemon: &mut Session, sentence| {
        result(
            daemon,
            "speak",
            json!({"selection": selection, "sentence": sentence, "unit": 0}),
        )
    };
    assert_eq!(pinned, direct(&mut daemon, 1));
    assert_ne!(pinned, direct(&mut daemon, 0));

    for (language, voice, source) in [
        ("en", "gmw/en", "A short sentence."),
        ("ko", "ko", "\u{c548}\u{b155}\u{d558}\u{c138}\u{c694}."),
    ] {
        let article = result(
            &mut daemon,
            "importArticle",
            json!({
                "requestId": format!("speech-{language}"), "language": language, "title": "Speech reading",
                "source": {"kind": "text", "text": source}
            }),
        );
        let selected = &article["selection"];
        let study = result(&mut daemon, "open", selected.clone());
        assert_eq!(study["nativeSpeech"]["sentences"][0], true, "{language}");
        let audio = result(
            &mut daemon,
            "speak",
            json!({"selection": selected, "sentence": 0}),
        );
        assert!(pcm(&audio) == expected(voice, source), "{language}");
    }
    daemon.wait();
}

#[test]
fn archived_practice_filters_and_reviews_the_exact_pinned_source() {
    fn result(daemon: &mut Session, operation: &str, payload: Value) -> Value {
        let answer = daemon.call(operation, operation, payload);
        assert!(answer.get("result").is_some(), "{answer}");
        answer["result"].clone()
    }

    let profile = Profile::create();
    let mut daemon = Session::start(profile.command());
    let library = result(&mut daemon, "library", Value::Null);
    assert_eq!(library["canReviewArchivedPractice"], true);
    let work = library["works"]
        .as_array()
        .unwrap()
        .iter()
        .find(|work| work["id"] == "miyazawa-the-cat-office")
        .unwrap();
    let selected = result(
        &mut daemon,
        "beginWorkPortion",
        json!({"trackId": "ja-zh-CN", "workId": work["id"], "revision": work["revision"], "start": 1, "end": 3}),
    );
    let portion = result(
        &mut daemon,
        "beginPractice",
        json!({"selection": selected, "sessionId": "archive-portion", "inputProfile": {}}),
    );
    let replacement = result(
        &mut daemon,
        "beginPractice",
        json!({"selection": selected, "sessionId": "active-portion", "inputProfile": {},
               "replace": {"sessionId": "archive-portion", "expectedVersion": 0}}),
    );
    let imported = result(
        &mut daemon,
        "importArticle",
        json!({"requestId": "archive-import", "language": "en", "title": "Original title",
               "source": {"kind": "text", "text": "A."}}),
    );
    result(
        &mut daemon,
        "beginPractice",
        json!({"selection": imported["selection"], "sessionId": "archive-whole", "inputProfile": {}}),
    );
    let finished = result(
        &mut daemon,
        "input",
        json!({"selection": imported["selection"], "sequence": 0, "key": "a"}),
    );
    assert_eq!(finished["status"], "completed");
    let first_replacement = result(
        &mut daemon,
        "beginPractice",
        json!({"selection": imported["selection"], "sessionId": "active-whole", "inputProfile": {},
               "replace": {"sessionId": "archive-whole", "expectedVersion": finished["checkpoint"]["sequence"]}}),
    );
    result(
        &mut daemon,
        "beginPractice",
        json!({"selection": imported["selection"], "sessionId": "fresh-whole", "inputProfile": {},
               "replace": {"sessionId": "active-whole", "expectedVersion": first_replacement["checkpoint"]["sequence"]}}),
    );
    result(
        &mut daemon,
        "importArticle",
        json!({"requestId": "archive-edit", "language": "en", "title": "New title",
               "source": {"kind": "text", "text": "B."},
               "edit": {"articleId": imported["articleId"], "expectedRevision": imported["revision"]}}),
    );

    let db = rusqlite::Connection::open(profile.0.join("study.sqlite3")).unwrap();
    let archive_time = 4_000_000_000_u64;
    assert_eq!(
        db.execute(
            "UPDATE practice_attempts SET archived_at = ?1 WHERE json_extract(value, '$.sessionId') = 'archive-whole'",
            [archive_time],
        )
        .unwrap(),
        1,
    );
    let active_pack_id = result(&mut daemon, "library", Value::Null)["packId"]
        .as_str()
        .unwrap()
        .to_owned();
    for (id, lesson, time) in [
        ("archive-legacy-track", "soseki-cat-opening", 1),
        ("archive-missing-source", "removed-lesson", 4_000_000_000i64),
    ] {
        let value = json!({"sequence": 3, "sentence": 0, "unit": 0, "typed": "wa",
                           "accepted": 2, "errors": 0, "complete": false, "sessionId": id});
        db.execute(
            "INSERT INTO practice_attempts VALUES (?1, 'ja-en', ?2, 1, 3, ?3, ?4)",
            rusqlite::params![active_pack_id, lesson, time, value.to_string()],
        )
        .unwrap();
    }
    let snapshot = || {
        db.query_row(
        "SELECT json_group_array(value) FROM (
            SELECT value FROM checkpoints UNION ALL SELECT value FROM practice_attempts ORDER BY value
        )", [], |row| row.get::<_, String>(0),
    ).unwrap()
    };
    let before = snapshot();

    let archive_query = json!({"current": false, "language": "ja", "limit": 1});
    let mut query = archive_query.clone();
    let skipped = result(&mut daemon, "listPracticeSessions", query.clone());
    assert_eq!(skipped["sessions"], json!([]));
    assert!(skipped["nextCursor"].is_string());
    query["cursor"] = skipped["nextCursor"].clone();
    for (field, value) in [("current", json!(true)), ("language", json!("en"))] {
        let mut wrong = query.clone();
        wrong[field] = value;
        let error = daemon.call("wrong-scope", "listPracticeSessions", wrong);
        assert_eq!(error["error"]["code"], "invalid_request", "{error}");
    }
    let page = result(&mut daemon, "listPracticeSessions", query.clone());
    let row = &page["sessions"][0];
    assert_eq!(row["id"], "archive-portion");
    assert_eq!(row["title"], work["title"]);
    assert_eq!(row["range"], json!({"start": 1, "end": 3}));
    assert_eq!(row["current"], false);
    query["cursor"] = page["nextCursor"].clone();
    let last = result(&mut daemon, "listPracticeSessions", query);
    assert_eq!(last["sessions"][0]["id"], "archive-legacy-track");
    assert_eq!(last["sessions"][0]["selection"]["trackId"], "ja-en");
    assert_eq!(last["sessions"][0]["archivedAt"], json!(1000));
    assert!(last.get("nextCursor").is_none());

    let old_cursor = URL_SAFE_NO_PAD.encode(
        br#"{"updatedAt":4000000000000,"id":"archive-missing-source","articleId":null,"status":null}"#,
    );
    let old_page = result(
        &mut daemon,
        "listPracticeSessions",
        json!({"cursor": old_cursor, "limit": 1}),
    );
    assert_eq!(old_page["sessions"].as_array().unwrap().len(), 1);
    assert!(old_page["sessions"][0].get("title").is_none());

    let english = result(
        &mut daemon,
        "listPracticeSessions",
        json!({"current": false, "language": "en", "limit": 1}),
    );
    assert_eq!(english["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(english["sessions"][0]["id"], "archive-whole");
    assert_eq!(english["sessions"][0]["status"], "completed");
    assert_eq!(english["sessions"][0]["title"], "Original title");
    assert!(english["sessions"][0].get("range").is_none());
    assert_eq!(
        english["sessions"][0]["archivedAt"],
        json!(archive_time * 1000)
    );
    assert!(english["sessions"][0]["endedAt"].as_u64().unwrap() < archive_time * 1000);
    let older = result(
        &mut daemon,
        "listPracticeSessions",
        json!({"current": false, "language": "en", "limit": 1, "cursor": english["nextCursor"]}),
    );
    assert_eq!(older["sessions"][0]["id"], "active-whole");
    assert!(older.get("nextCursor").is_none());
    let completed_review = result(
        &mut daemon,
        "resumePractice",
        json!({"sessionId": "archive-whole"}),
    );
    assert_eq!(
        completed_review["session"]["archivedAt"],
        english["sessions"][0]["archivedAt"]
    );
    assert_eq!(
        completed_review["session"]["endedAt"],
        english["sessions"][0]["endedAt"]
    );
    let current = result(
        &mut daemon,
        "listPracticeSessions",
        json!({"current": true, "language": "ja"}),
    );
    assert_eq!(current["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(current["sessions"][0]["id"], "active-portion");
    assert!(current["sessions"][0].get("title").is_none());
    assert!(current["sessions"][0].get("archivedAt").is_none());

    let review = result(
        &mut daemon,
        "resumePractice",
        json!({"sessionId": "archive-portion", "trackId": "ja-en"}),
    );
    assert_eq!(review["checkpoint"], portion["checkpoint"]);
    assert_eq!(
        review["lesson"]["sentences"],
        portion["lesson"]["sentences"]
    );
    let wrong_edit = daemon.call(
        "archived-write",
        "input",
        json!({
            "selection": selected, "sequence": replacement["checkpoint"]["sequence"], "key": "a",
            "sessionId": "archive-portion", "mutationId": "rejected-archive-edit"
        }),
    );
    assert_eq!(wrong_edit["error"]["code"], "version_conflict");
    assert_eq!(snapshot(), before);
    daemon.wait();
}

#[test]
fn pause_persists_the_exact_cursor_and_active_time_across_relaunch() {
    let profile = Profile::create();
    let mut daemon = Session::start(profile.command());
    let named = json!({"selection": selection(), "sessionId": "pausable-run", "inputProfile": {}});
    let study = daemon.call("start", "beginPractice", named)["result"].clone();
    assert_eq!(study["session"]["status"], "inProgress");
    let plan_id = &study["planId"];

    let input = json!({
        "selection": selection(), "sessionId": "pausable-run", "expectedVersion": 0,
        "planId": plan_id, "mutationId": "first-character",
        "checkpoint": {"sentence": 0, "unit": 0, "typed": "w", "complete": false},
        "completed": [], "tailMistakes": 0, "acceptedDelta": 1, "errorDelta": 0,
        "lastRejected": false, "elapsedMs": 300
    });
    let typed = daemon.call("typed", "savePracticeProgress", input.clone())["result"].clone();
    assert_eq!(typed["checkpoint"]["typed"], "w");
    let mut pause = input.clone();
    pause["expectedVersion"] = typed["checkpoint"]["sequence"].clone();
    pause["mutationId"] = json!("pause-after-reading");
    pause["acceptedDelta"] = json!(0);
    pause["requestedStatus"] = json!("paused");
    pause["elapsedMs"] = json!(600);

    let mut invalid = pause.clone();
    invalid["checkpoint"]["typed"] = json!("");
    assert_eq!(
        daemon.call("wrong-cursor", "savePracticeProgress", invalid)["error"]["code"],
        "invalid_request"
    );
    let paused = daemon.call("pause", "savePracticeProgress", pause.clone())["result"].clone();
    assert_eq!(paused["status"], "paused");
    assert_eq!(paused["checkpoint"]["sequence"], 2);
    assert_eq!(paused["checkpoint"]["typed"], "w");
    assert_eq!(paused["checkpoint"]["accepted"], 1);
    assert_eq!(paused["checkpoint"]["elapsedMs"], 900);
    daemon.wait();

    let mut reopened = Session::start(profile.command());
    assert_eq!(
        reopened.call("lost-pause-replay", "savePracticeProgress", pause.clone())["result"],
        paused
    );
    let read = reopened.call(
        "inspect-paused",
        "resumePractice",
        json!({"sessionId": "pausable-run", "trackId": "ja-en"}),
    )["result"]
        .clone();
    assert_eq!(read["session"]["status"], "paused");
    assert_eq!(read["checkpoint"], paused["checkpoint"]);
    let page = reopened.call(
        "list-paused",
        "listPracticeSessions",
        json!({"status": "paused", "limit": 1}),
    );
    assert_eq!(page["result"]["sessions"][0]["id"], "pausable-run");

    let mut resume = pause;
    resume["expectedVersion"] = paused["checkpoint"]["sequence"].clone();
    resume["mutationId"] = json!("resume-after-break");
    resume["requestedStatus"] = json!("inProgress");
    assert_eq!(
        reopened.call(
            "unexpected-resume-time",
            "savePracticeProgress",
            resume.clone()
        )["error"]["code"],
        "invalid_request"
    );
    resume["elapsedMs"] = json!(0);
    let continued =
        reopened.call("continue", "savePracticeProgress", resume.clone())["result"].clone();
    assert_eq!(
        reopened.call("lost-resume-replay", "savePracticeProgress", resume)["result"],
        continued
    );
    assert_eq!(continued["status"], "inProgress");
    assert_eq!(continued["checkpoint"]["sequence"], 3);
    assert_eq!(continued["checkpoint"]["typed"], "w");
    assert_eq!(continued["checkpoint"]["elapsedMs"], 900);
    assert_eq!(
        reopened.call(
            "paused-filter-after-resume",
            "listPracticeSessions",
            json!({"status": "paused"})
        )["result"]["sessions"],
        json!([])
    );

    let imported = reopened.call(
        "short-passage",
        "importArticle",
        json!({
            "requestId": "terminal-pause-probe", "language": "en", "title": "One typed unit",
            "source": {"kind": "text", "text": "A."}
        }),
    );
    let short = &imported["result"]["selection"];
    let opened = reopened.call(
        "terminal-start",
        "beginPractice",
        json!({"selection": short, "sessionId": "completed-run", "inputProfile": {}}),
    );
    let finished = reopened.call(
        "complete",
        "input",
        json!({"selection": short, "sequence": 0, "key": "a"}),
    );
    assert_eq!(finished["result"]["status"], "completed", "{finished}");
    let terminal = &finished["result"]["checkpoint"];
    let result = reopened.call("try-terminal-pause", "savePracticeProgress", json!({
        "selection": short, "sessionId": "completed-run", "expectedVersion": terminal["sequence"],
        "planId": opened["result"]["planId"], "mutationId": "pause-completed", "requestedStatus": "paused",
        "checkpoint": {"sentence": terminal["sentence"], "unit": terminal["unit"], "typed": "", "complete": true},
        "completed": [], "tailMistakes": 0, "acceptedDelta": 0, "errorDelta": 0,
        "lastRejected": false, "elapsedMs": 0
    }));
    assert_eq!(result["error"]["code"], "invalid_request");
    reopened.wait();
}

#[test]
fn practice_metrics_count_distinct_completed_targets_and_replay_the_acknowledgment() {
    let profile = Profile::create();
    let mut daemon = Session::start(profile.command());
    let imported = daemon.call(
        "import-metric-fixture",
        "importArticle",
        json!({"requestId": "metric-fixture", "language": "en", "title": "Metrics fixture",
               "source": {"kind": "text", "text": "A-b can\u{2019}t."}}),
    );
    let selected = &imported["result"]["selection"];
    let opened = daemon.call(
        "metrics-start",
        "beginPractice",
        json!({"selection": selected, "sessionId": "metrics-original", "inputProfile": {"autoSkipPunctuation": false}}),
    );
    let totals = |typed_characters, typed_words| json!({"characters": 9, "words": 3, "typedCharacters": typed_characters, "typedWords": typed_words});
    assert_eq!(opened["result"]["metrics"], totals(0, 0));

    let steps = [
        ("input", "a", 0, 0),
        ("input", "-", 0, 0),
        ("input", "b", 3, 2),
        ("retrySentence", "", 3, 2),
        ("skipWord", "", 3, 2),
        ("input", " ", 3, 2),
        ("input", "c", 3, 2),
        ("input", "a", 3, 2),
        ("input", "n", 6, 2),
        ("skipWord", "", 6, 2),
        ("input", "t", 7, 2),
        ("retrySentence", "", 7, 2),
        ("skipWord", "", 7, 2),
        ("skipWord", "", 7, 2),
        ("skipWord", "", 7, 2),
        ("input", "'", 8, 3),
        ("skipWord", "", 8, 3),
    ];
    for (sequence, (operation, key, characters, words)) in steps.into_iter().enumerate() {
        let mut payload = json!({"selection": selected, "sequence": sequence});
        if operation == "input" {
            payload["key"] = json!(key);
        }
        let answer = daemon.call("check-metric-step", operation, payload);
        assert_eq!(
            answer["result"]["metrics"],
            totals(characters, words),
            "step {sequence} {answer}"
        );
    }

    let final_input = json!({"selection": selected, "sequence": steps.len(), "key": ".",
                            "sessionId": "metrics-original", "mutationId": "metric-completion"});
    let completed = daemon.call("complete-metrics", "input", final_input.clone())["result"].clone();
    assert_eq!(completed["status"], "completed");
    assert_eq!(completed["metrics"], totals(9, 3));
    daemon.wait();

    let mut reopened = Session::start(profile.command());
    assert_eq!(
        reopened.call("replay-metrics", "input", final_input)["result"],
        completed
    );
    let replacement = reopened.call("replace-metrics", "beginPractice", json!({
        "selection": selected, "sessionId": "metrics-replacement", "inputProfile": {},
        "replace": {"sessionId": "metrics-original", "expectedVersion": completed["checkpoint"]["sequence"]}
    }));
    assert_eq!(replacement["result"]["metrics"], totals(0, 0));
    let archived = reopened.call(
        "review-metrics",
        "resumePractice",
        json!({"sessionId": "metrics-original"}),
    );
    assert_eq!(archived["result"]["checkpoint"], completed["checkpoint"]);
    assert_eq!(archived["result"]["metrics"], completed["metrics"]);
    reopened.wait();
}

#[test]
fn semantic_batch_checks_plan_cursor_and_counts_then_replays_after_relaunch() {
    let profile = Profile::create();
    let mut daemon = Session::start(profile.command());
    daemon.send("open", "open", selection());
    let study = daemon.receive()["result"].clone();
    let session_id = study["checkpoint"]["sessionId"].as_str().unwrap();
    let plan_id = study["planId"].as_str().unwrap();
    let reference = json!({"trackId": "ja-en", "lessonId": "soseki-cat-opening", "revision": 1});
    daemon.send("alternate-reference", "open", reference);
    assert_eq!(daemon.receive()["result"]["planId"], plan_id);

    let batch = json!({
        "selection": selection(), "sessionId": session_id, "expectedVersion": 0,
        "planId": plan_id, "mutationId": "prefix-and-mistakes",
        "checkpoint": {"sentence": 0, "unit": 0, "typed": "wa", "complete": false},
        "completed": [], "tailMistakes": 3, "acceptedDelta": 2, "errorDelta": 3,
        "lastRejected": true, "elapsedMs": 350
    });
    let mut obsolete_plan = batch.clone();
    obsolete_plan["planId"] = json!("0".repeat(64));
    daemon.send("plan-conflict", "savePracticeProgress", obsolete_plan);
    assert_eq!(daemon.receive()["error"]["code"], "version_conflict");

    let mut wrong_claim = batch.clone();
    wrong_claim["acceptedDelta"] = json!(3);
    daemon.send("incorrect-count", "savePracticeProgress", wrong_claim);
    assert_eq!(daemon.receive()["error"]["code"], "invalid_request");
    let mut wrong_cursor = batch.clone();
    wrong_cursor["checkpoint"]["unit"] = json!(1);
    daemon.send("unearned-cursor", "savePracticeProgress", wrong_cursor);
    assert_eq!(daemon.receive()["error"]["code"], "invalid_request");

    daemon.send("save", "savePracticeProgress", batch.clone());
    let saved = daemon.receive()["result"].clone();
    assert_eq!(saved["rejected"], true);
    assert_eq!(saved["checkpoint"]["sequence"], 1);
    assert_eq!(saved["checkpoint"]["typed"], "wa");
    assert_eq!(saved["checkpoint"]["accepted"], 2);
    assert_eq!(saved["checkpoint"]["errors"], 3);
    assert_eq!(saved["checkpoint"]["elapsedMs"], 350);
    assert_eq!(saved["checkpoint"]["mistakeCounts"], json!([[0, 0, 3]]));
    daemon.wait();

    let mut reopened = Session::start(profile.command());
    reopened.send("retry", "savePracticeProgress", batch.clone());
    assert_eq!(reopened.receive()["result"], saved);
    let mut altered_reply = batch.clone();
    altered_reply["lastRejected"] = json!(false);
    reopened.send("changed", "savePracticeProgress", altered_reply);
    assert_eq!(reopened.receive()["error"]["code"], "invalid_request");

    let units = study["lesson"]["sentences"][0]["units"].as_array().unwrap();
    let remaining = units[0]["keys"][0].as_str().unwrap().len() - 2;
    let next_unit = units
        .iter()
        .position(|unit| {
            unit["text"] == "\u{306f}"
                && unit["keys"].as_array().is_some_and(|keys| !keys.is_empty())
        })
        .unwrap();
    reopened.send(
        "finish-unit",
        "savePracticeProgress",
        json!({
            "selection": selection(), "sessionId": session_id, "expectedVersion": 1,
            "planId": plan_id, "mutationId": "complete-known-variant",
            "checkpoint": {"sentence": 0, "unit": next_unit, "typed": "", "complete": false},
            "completed": [{"unit": 0, "variant": 0, "mistakes": 1}],
            "tailMistakes": 0, "acceptedDelta": remaining, "errorDelta": 1,
            "lastRejected": false, "elapsedMs": 600
        }),
    );
    let advanced = reopened.receive();
    assert_eq!(
        advanced["result"]["checkpoint"]["accepted"],
        remaining + 2,
        "{advanced}"
    );
    assert_eq!(advanced["result"]["checkpoint"]["sequence"], 2);
    assert_eq!(
        advanced["result"]["checkpoint"]["mistakeCounts"],
        json!([[0, 0, 4]])
    );
    reopened.send("expired-receipt", "savePracticeProgress", batch);
    assert_eq!(reopened.receive()["error"]["code"], "version_conflict");

    let composed = "x\u{0303}";
    reopened.send(
        "import-ime",
        "importArticle",
        json!({
            "requestId": "semantic-ime-fixture", "language": "ja", "title": "IME combining input",
            "source": {"kind": "text", "text": format!("{composed}\u{3067}\u{3059}\u{3002}")}
        }),
    );
    let ime_selection = reopened.receive()["result"]["selection"].clone();
    reopened.send(
        "configure-ime",
        "configurePractice",
        json!({
            "selection": ime_selection, "inputProfile": {"mode": "japaneseIme"}
        }),
    );
    let ime = reopened.receive()["result"].clone();
    let keys = ime["inputKeys"][0].as_array().unwrap();
    assert_eq!(keys[0], json!([composed]));
    let next = keys
        .iter()
        .enumerate()
        .skip(1)
        .find(|(_, unit)| unit.as_array().is_some_and(|keys| !keys.is_empty()))
        .unwrap()
        .0;
    let ime_progress = json!({
        "selection": ime_selection, "sessionId": ime["checkpoint"]["sessionId"], "expectedVersion": 0,
        "planId": ime["planId"], "mutationId": "split-ime-grapheme",
        "checkpoint": {"sentence": 0, "unit": next, "typed": "", "complete": false},
        "completed": [{"unit": 0, "variant": 0, "mistakes": 0, "imeOffsets": [1, 3]}],
        "tailMistakes": 0, "acceptedDelta": 2, "errorDelta": 0,
        "lastRejected": false, "elapsedMs": 200
    });
    let mut invalid_ime = ime_progress.clone();
    invalid_ime["completed"][0]["imeOffsets"] = json!([2, 3]);
    reopened.send("invalid-ime-boundary", "savePracticeProgress", invalid_ime);
    assert_eq!(reopened.receive()["error"]["code"], "invalid_request");
    reopened.send("valid-ime-boundaries", "savePracticeProgress", ime_progress);
    let composed_acknowledgment = reopened.receive();
    assert_eq!(
        composed_acknowledgment["result"]["checkpoint"]["accepted"], 2,
        "{composed_acknowledgment}"
    );
    assert_eq!(
        composed_acknowledgment["result"]["metrics"]["typedCharacters"],
        1
    );
    assert_eq!(
        composed_acknowledgment["result"]["metrics"]["typedWords"],
        1
    );
    reopened.wait();
}

#[test]
fn practice_mutation_recovers_the_same_acknowledgment_across_daemon_processes() {
    let profile = Profile::create();
    let mut first = Session::start(profile.command());
    let mut second = Session::start(profile.command());
    first.send("open", "open", selection());
    let opened = first.receive()["result"]["checkpoint"].clone();
    let session_id = opened["sessionId"].as_str().unwrap();
    assert!(!session_id.is_empty());

    let input = json!({
        "selection": selection(), "sequence": opened["sequence"],
        "sessionId": session_id, "mutationId": "lost-input-response", "key": "w", "elapsedMs": 54
    });
    first.send("first", "input", input.clone());
    second.send("duplicate", "input", input.clone());
    let committed = first.receive()["result"].clone();
    assert_eq!(second.receive()["result"], committed);
    assert_eq!(committed["checkpoint"]["accepted"], 1);
    assert_eq!(committed["checkpoint"]["typed"], "w");
    assert_eq!(committed["checkpoint"]["elapsedMs"], 54);
    first.wait();
    second.wait();

    let mut reopened = Session::start(profile.command());
    let alternate = json!({"trackId": "ja-en", "lessonId": "soseki-cat-opening", "revision": 1});
    reopened.send("open-again", "open", alternate.clone());
    assert_eq!(
        reopened.receive()["result"]["checkpoint"],
        committed["checkpoint"]
    );
    reopened.send("retry", "input", input.clone());
    assert_eq!(reopened.receive()["result"], committed);

    let mut altered = input.clone();
    altered["elapsedMs"] = json!(55);
    reopened.send("changed", "input", altered);
    assert_eq!(reopened.receive()["error"]["code"], "invalid_request");
    let mut rival = input.clone();
    rival["mutationId"] = json!("competing-writer");
    reopened.send("stale", "input", rival);
    assert_eq!(reopened.receive()["error"]["code"], "version_conflict");

    let rejected = json!({
        "selection": alternate, "sequence": committed["checkpoint"]["sequence"],
        "sessionId": session_id, "mutationId": "rejected-key", "key": "p", "elapsedMs": 10
    });
    reopened.send("mistake", "input", rejected.clone());
    let mistake = reopened.receive()["result"].clone();
    assert_eq!(mistake["rejected"], true);
    assert_eq!(mistake["checkpoint"]["errors"], 1);
    reopened.send("mistake-replay", "input", rejected);
    assert_eq!(reopened.receive()["result"], mistake);
    reopened.send("outdated-replay", "input", input.clone());
    assert_eq!(reopened.receive()["error"]["code"], "version_conflict");

    let restart = json!({
        "selection": alternate, "sequence": mistake["checkpoint"]["sequence"],
        "sessionId": session_id, "mutationId": "lost-restart-response"
    });
    reopened.send("restart", "restart", restart.clone());
    let fresh = reopened.receive()["result"].clone();
    assert_ne!(
        fresh["checkpoint"]["sessionId"].as_str().unwrap(),
        session_id
    );
    assert_eq!(fresh["checkpoint"]["typed"], "");
    assert_eq!(fresh["checkpoint"]["accepted"], 0);
    reopened.wait();

    let mut restarted = Session::start(profile.command());
    restarted.send("restart-replay", "restart", restart);
    assert_eq!(restarted.receive()["result"], fresh);
    let mut old_session = input;
    old_session["sequence"] = fresh["checkpoint"]["sequence"].clone();
    restarted.send("old-session", "input", old_session);
    assert_eq!(restarted.receive()["error"]["code"], "version_conflict");
    restarted.send(
        "history",
        "listPracticeAttempts",
        json!({"selection": selection()}),
    );
    let history = restarted.receive();
    let attempts = history["result"].as_array().expect("attempt history");
    assert_eq!(attempts.len(), 1);
    assert_eq!(attempts[0]["sessionId"], session_id);
    assert_eq!(attempts[0]["accepted"], 1);
    assert_eq!(attempts[0]["errors"], 1);
    assert_eq!(attempts[0]["elapsedMs"], 64);
    restarted.wait();
}

#[test]
fn foreground_passes_overview_wait_and_shutdown_joins_active_inference() {
    let profile = Profile::create();
    let mut command = profile.command();
    profile.mock_inference(&mut command);
    let mut daemon = Session::start(command);
    daemon.send("library", "library", Value::Null);
    assert_eq!(daemon.receive()["result"]["canAnalyze"], true);

    daemon.send(
        "wait",
        "waitForOverview",
        json!({"articleId": "soseki-cat-opening", "sequence": 0}),
    );
    daemon.send(
        "input",
        "input",
        json!({"selection": selection(), "sequence": 0, "key": "w"}),
    );
    let foreground = daemon.receive();
    assert_eq!(foreground["id"], "input");
    assert_eq!(foreground["result"]["rejected"], false);
    let waited = daemon.receive();
    assert_eq!(waited["id"], "wait");
    assert_eq!(waited["result"]["changed"], false);

    daemon.send(
        "overview",
        "overviewAnalysis",
        json!({"selection": selection(), "references": ["zh-CN"]}),
    );
    assert_eq!(daemon.receive()["result"]["state"], "pending");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !profile.0.join("started").is_file() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(profile.0.join("started").is_file());
    daemon.close_input();
    thread::sleep(Duration::from_millis(75));
    let remained_active = daemon.child.try_wait().unwrap().is_none();
    fs::write(profile.0.join("release"), []).unwrap();
    daemon.wait();
    assert!(remained_active);
    assert!(profile.0.join("finished").is_file());
    let db = rusqlite::Connection::open(profile.0.join("study.sqlite3")).unwrap();
    let summaries: usize = db
        .query_row(
            "SELECT count(*) FROM article_analysis WHERE kind = 'summary'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(summaries, 1);
}
