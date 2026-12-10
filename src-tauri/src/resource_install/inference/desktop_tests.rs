use std::time::Duration;

use serde_json::{Value, json};

use super::*;
use crate::{Application, Request};

fn model_entry(app: &Application, id: &Value) -> Value {
    let storage = app.dispatch(Request::GetStorageOverview).unwrap();
    storage["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == *id)
        .unwrap()
        .clone()
}

#[test]
#[ignore = "requires a native inference companion in TYPOLOGUE_INFERENCE_TEST_ARCHIVE"]
fn publisher_archive_import_is_detected_by_the_platform_and_listed() {
    let source =
        PathBuf::from(env::var_os("TYPOLOGUE_INFERENCE_TEST_ARCHIVE").expect("archive path"));
    let root = env::temp_dir().join(format!("typologue-native-model-{}", new_token().unwrap()));
    private_directory(&root).unwrap();
    let _cleanup = Staging(Some(root.clone()));
    let pack = env::var_os("TYPOLOGUE_INFERENCE_TEST_PACK")
        .map(PathBuf::from)
        .or_else(crate::optional_starter_pack)
        .expect("set TYPOLOGUE_INFERENCE_TEST_PACK or TYPOLOGUE_TEST_PACK");
    let request = |app: &Application, operation, payload| {
        app.dispatch(
            serde_json::from_value(json!({"operation": operation, "payload": payload})).unwrap(),
        )
        .unwrap()
    };

    let app = Application::open(&pack, &root).unwrap();
    let preview = serde_json::to_value(
        app.preview_resource_file(&source, None, Some(Kind::LanguageModel), None)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(preview["includesExecutable"], true);
    let installed = request(
        &app,
        "commitResourceImport",
        json!({"token": preview["token"]}),
    );
    assert_eq!(installed["kind"], "languageModel");
    assert_eq!(
        installed["installedBytes"],
        preview["estimatedInstalledBytes"]
    );
    let id = &installed["releaseId"];
    let item = model_entry(&app, id);
    assert_eq!(item["modelRelease"]["selected"], true);
    assert_eq!(item["modelRelease"]["running"], false);
    drop(app);

    let app = Application::open(&pack, &root).unwrap();
    assert_eq!(app.dispatch(Request::Library).unwrap()["canAnalyze"], true);
    let item = model_entry(&app, id);
    assert_eq!(item["modelRelease"]["running"], true);
    assert!(item["children"].as_array().unwrap().iter().any(|child| {
        child["labelKey"] == "resources.model_runner"
            && child["sizeBytes"].as_u64().is_some_and(|size| size > 0)
    }));
    let response = app
        .platform
        .analyze_with_grammar_timeout(
            "Complete the response using the grammar.",
            "root ::= \"ready\"",
            Duration::from_secs(45),
        )
        .unwrap();
    assert_eq!(response, "ready");

    let release = json!({"releaseId": id, "fingerprint": installed["fingerprint"]});
    let deselected = request(&app, "deactivateInferenceRelease", release.clone());
    assert_eq!(deselected["restartRequired"], true);
    let blocked = request(&app, "removeInferenceRelease", release.clone());
    assert_eq!(blocked["blocked"], "running");
    drop(app);

    let app = Application::open(&pack, &root).unwrap();
    let removed = request(&app, "removeInferenceRelease", release);
    assert_eq!(removed["removed"], true);
    assert_eq!(removed["storageReclaimed"], true);
    assert!(source.is_file());
}
