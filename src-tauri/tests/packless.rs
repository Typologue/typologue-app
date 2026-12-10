use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Command, Stdio},
};

use serde_json::{Value, json};
use typologue::Application;

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("typologue-packless-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn dispatch(app: &Application, operation: &str, payload: Option<Value>) -> Value {
    let mut request = json!({ "operation": operation });
    if let Some(body) = payload {
        request["payload"] = body;
    }
    app.dispatch(serde_json::from_value(request).unwrap())
        .unwrap_or_else(|error| panic!("{operation} failed: {error}"))
}

#[test]
fn packless_startup_serves_library_storage_import_and_practice_without_resources() {
    let dir = TempDir::new("engine");
    let app = Application::open_optional(None, &dir.0).unwrap();

    let library = dispatch(&app, "library", None);
    assert_eq!(library["packId"], "typologue-empty");
    assert_eq!(library["lessons"].as_array().unwrap().len(), 0);
    assert_eq!(library["works"].as_array().unwrap().len(), 0);
    assert!(!library["tracks"].as_array().unwrap().is_empty());

    let storage = dispatch(&app, "getStorageOverview", None);
    assert!(storage["entries"].is_array());

    let web_sources = dispatch(&app, "listLocalAgentWebSources", Some(json!({})));
    assert_eq!(web_sources.as_array().unwrap().len(), 6);

    let imported = dispatch(
        &app,
        "importArticle",
        Some(json!({
            "requestId": "packless-en-1",
            "language": "en",
            "title": "Packless Sample",
            "source": { "kind": "text", "text": "Hello world." }
        })),
    );
    let lesson_id = imported["lesson"]["id"]
        .as_str()
        .or_else(|| imported["articleId"].as_str())
        .expect("imported lesson id");
    let revision = imported["lesson"]["revision"]
        .as_u64()
        .or_else(|| imported["revision"].as_u64())
        .unwrap_or(1);

    let opened = dispatch(
        &app,
        "open",
        Some(json!({
            "trackId": "en-zh-CN",
            "lessonId": lesson_id,
            "revision": revision
        })),
    );
    assert_eq!(opened["lesson"]["sentences"].as_array().unwrap().len(), 1);

    let spelling = dispatch(
        &app,
        "resolveWordSpelling",
        Some(json!({ "language": "en", "surface": "hello" })),
    );
    assert_eq!(spelling["keys"], json!(["hello"]));
    assert_eq!(spelling["source"], "local");
}

#[test]
fn daemon_starts_without_pack_argument_and_serves_requests() {
    let dir = TempDir::new("daemon");
    let daemon = env!("CARGO_BIN_EXE_typologue-daemon");
    let mut child = Command::new(daemon)
        .arg("--data-dir")
        .arg(&dir.0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout);

    writeln!(
        stdin,
        "{}",
        json!({"version": 1, "id": "1", "request": {"operation": "library"}})
    )
    .unwrap();
    stdin.flush().unwrap();

    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["id"], "1");
    assert_eq!(reply["result"]["packId"], "typologue-empty");
    assert_eq!(reply["result"]["lessons"].as_array().unwrap().len(), 0);

    drop(stdin);
    let status = child.wait().unwrap();
    assert!(status.success());
}
