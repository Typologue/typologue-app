use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use super::{tests::append, *};
use crate::Application;

const PACK_ID: &str = "test-korean-exchange";
const FORM: &str = "\u{b3c4}\u{c11c}\u{ad00}";
const LOCATOR: &str = "krdict-entry:40295:1";
const GRAMMAR: &str = "grammar/korean-constructions.json";
const GRAMMAR_SOURCE: &str = "typologue-korean-constructions";

fn temporary() -> (PathBuf, Staging) {
    let root =
        std::env::temp_dir().join(format!("typologue-exchange-test-{}", new_token().unwrap()));
    fs::create_dir(&root).unwrap();
    (root.clone(), Staging(Some(root)))
}

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn row(reference: &str, gloss: &str) -> Value {
    json!({
        "target": "ko", "reference": reference,
        "form": FORM, "headword": FORM, "reading": FORM,
        "source": "krdict", "entry": "40295:1", "locator": LOCATOR,
        "gloss": gloss, "rank": 0
    })
}

fn rows() -> Vec<Value> {
    vec![
        row("en", "library"),
        row("zh-CN", "\u{56fe}\u{4e66}\u{9986}"),
    ]
}

fn archive(path: &Path, rows: &[Value], edit_manifest: impl FnOnce(&mut Value)) {
    archive_with_grammar(path, rows, None, edit_manifest);
}

fn archive_with_grammar(
    path: &Path,
    rows: &[Value],
    grammar: Option<&[u8]>,
    edit_manifest: impl FnOnce(&mut Value),
) {
    let grammar = grammar.map(|data| ExtraAsset {
        path: GRAMMAR,
        kind: "grammar",
        id: GRAMMAR_SOURCE,
        data,
    });
    archive_with_assets(path, rows, grammar.as_slice(), edit_manifest);
}

struct ExtraAsset<'a> {
    path: &'a str,
    kind: &'a str,
    id: &'a str,
    data: &'a [u8],
}

fn archive_with_assets(
    path: &Path,
    rows: &[Value],
    assets: &[ExtraAsset<'_>],
    edit_manifest: impl FnOnce(&mut Value),
) {
    let curriculum: Value =
        serde_json::from_str(include_str!("../../../shared/test-fixtures/starter.json")).unwrap();
    let sources: Value =
        serde_json::from_str(include_str!("../../../shared/test-fixtures/sources.json")).unwrap();
    let lesson = curriculum["lessons"]
        .as_array()
        .unwrap()
        .iter()
        .find(|lesson| lesson["id"] == "korean-library-dialogue")
        .unwrap();
    let lessons = serde_json::to_vec(&[lesson]).unwrap();
    let notice = b"Korean Basic Dictionary text, CC BY-SA 2.0 KR.";
    let mut dataset = Vec::new();
    for row in rows {
        serde_json::to_writer(&mut dataset, row).unwrap();
        dataset.push(b'\n');
    }
    let mut manifest = json!({
        "format": exchange::FORMAT, "exchangeVersion": 1,
        "id": PACK_ID, "revision": 1,
        "tracks": [
            {"id": "ko-en", "target": "ko", "reference": "en"},
            {"id": "ko-zh-CN", "target": "ko", "reference": "zh-CN"}
        ],
        "sources": {"krdict": sources["krdict"], "typologue-ko-dialogue": sources["typologue-ko-dialogue"]},
        "files": [
            {"path": "lessons.json", "kind": "curriculum", "bytes": lessons.len(), "sha256": hash(&lessons)},
            {"path": "notices/attribution.txt", "kind": "notice", "bytes": notice.len(), "sha256": hash(notice)}
        ],
        "datasets": [{
            "id": "dictionary-senses", "path": "dictionary.jsonl", "schemaVersion": 1,
            "entryCount": rows.len(), "bytes": dataset.len(), "sha256": hash(&dataset)
        }]
    });
    for asset in assets {
        manifest["sources"][asset.id] = sources.get(asset.id).cloned().unwrap_or_else(|| {
            json!({
                "name": asset.id, "url": "", "license": "Project-authored fixture",
                "terms": "Synthetic assignments for testing local resource installation."
            })
        });
        manifest["files"].as_array_mut().unwrap().push(json!({
            "path": asset.path, "kind": asset.kind, "bytes": asset.data.len(),
            "sha256": hash(asset.data), "source": asset.id
        }));
    }
    edit_manifest(&mut manifest);
    let mut output = File::create(path).unwrap();
    append(
        &mut output,
        "manifest.json",
        &serde_json::to_vec(&manifest).unwrap(),
    );
    append(&mut output, "lessons.json", &lessons);
    append(&mut output, "dictionary.jsonl", &dataset);
    append(&mut output, "notices/attribution.txt", notice);
    for asset in assets {
        append(&mut output, asset.path, asset.data);
    }
    output.write_all(&[0; 1024]).unwrap();
}

#[test]
fn exchange_levels_keep_source_scoped_classifications_for_one_sense() {
    let (root, _cleanup) = temporary();
    let valid = root.join("korean-levels.typopack");
    let catalog = |id, status, edition| {
        json!({
            "schemaVersion": 1, "id": id, "revision": 1, "language": "ko", "scheme": "exam",
            "edition": edition, "levels": {"level-a": {"en": "Level A", "zh-CN": "A\u{7ea7}"}},
            "entries": [{
                "id": "library", "level": "level-a", "status": status, "locator": "entry/40295",
                "targets": [{"kind": "sense", "source": "krdict", "entry": "40295:1"}]
            }]
        })
    };
    let from_alpha =
        serde_json::to_vec(&catalog("sample-exam-alpha", "estimated", "Edition A")).unwrap();
    let from_beta =
        serde_json::to_vec(&catalog("sample-exam-beta", "uncertain", "Edition B")).unwrap();
    let assets = [
        ExtraAsset {
            path: "classification/alpha.json",
            kind: "classification",
            id: "sample-exam-alpha",
            data: &from_alpha,
        },
        ExtraAsset {
            path: "classification/beta.json",
            kind: "classification",
            id: "sample-exam-beta",
            data: &from_beta,
        },
        ExtraAsset {
            path: "classification/korean-levels.json",
            kind: "classification",
            id: "typologue-korean-curriculum",
            data: include_bytes!("../../../shared/test-fixtures/korean-levels.json"),
        },
    ];
    archive_with_assets(&valid, &rows(), &assets, |_| {});
    let transfers = Transfers::default();
    let preview = transfers.stage(&valid).unwrap();
    commit(&transfers, &root, &preview.token).unwrap();
    let selected = active(&root).unwrap().unwrap();
    let app = Application::open(&selected, &root).unwrap();
    let address = json!({
        "selection": {"trackId": "ko-en", "lessonId": "korean-library-dialogue", "revision": 1},
        "sentence": 2, "unit": 0,
    });
    let invoke = |operation, payload| {
        app.dispatch(
            serde_json::from_value(json!({"operation": operation, "payload": payload})).unwrap(),
        )
        .unwrap()
    };
    let dictionary = invoke("lookup", address.clone());
    let levels = dictionary[0]["levelAssignments"].as_array().unwrap();
    assert_eq!(dictionary[0]["locator"], LOCATOR);
    assert_eq!(levels.len(), 3);
    assert_eq!(levels[0]["source"], "sample-exam-alpha");
    assert_eq!(levels[0]["status"], "estimated");
    assert_eq!(levels[1]["source"], "sample-exam-beta");
    assert_eq!(levels[1]["status"], "uncertain");
    assert_eq!(levels[0]["levelId"], levels[1]["levelId"]);
    assert_ne!(levels[0]["edition"], levels[1]["edition"]);
    assert_eq!(levels[2]["scheme"], "curriculum");
    let review = invoke("reviewVocabulary", address["selection"].clone());
    let word = review
        .as_array()
        .unwrap()
        .iter()
        .find(|word| word["sense"]["entry"] == "40295:1")
        .unwrap();
    assert_eq!(
        word["sense"]["levelAssignments"],
        dictionary[0]["levelAssignments"]
    );
    let mut target = address;
    target["kind"] = json!("word");
    target["sense"] = json!({"source": "krdict", "entry": "40295:1"});
    assert_eq!(
        invoke("getPersonalItem", target)["snapshot"]["levelAssignments"],
        dictionary[0]["levelAssignments"]
    );

    let invalid = root.join("duplicate-level-target.typopack");
    let mut duplicate: Value = serde_json::from_slice(&from_alpha).unwrap();
    let mut entry = duplicate["entries"][0].clone();
    entry["id"] = json!("duplicate");
    duplicate["entries"].as_array_mut().unwrap().push(entry);
    archive_with_assets(
        &invalid,
        &rows(),
        &[ExtraAsset {
            data: &serde_json::to_vec(&duplicate).unwrap(),
            ..assets[0]
        }],
        |manifest| manifest["revision"] = json!(2),
    );
    let preview = transfers.stage(&invalid).unwrap();
    let error = commit(&transfers, &root, &preview.token).err().unwrap();
    assert!(
        error
            .detail
            .contains("duplicate level classification target"),
        "{error}"
    );
    assert_eq!(active(&root).unwrap().unwrap(), selected);
    assert!(invalid.is_file());
}

#[test]
fn exchange_expression_catalog_activates_only_after_aliases_validate() {
    let (root, _cleanup) = temporary();
    let archive = root.join("expressions.typopack");
    let catalog = ExtraAsset {
        path: "grammar/korean-expressions.json",
        kind: "grammar",
        id: "typologue-korean-expressions",
        data: include_bytes!("../../../shared/test-fixtures/korean-expressions.json"),
    };
    archive_with_assets(&archive, &rows(), std::slice::from_ref(&catalog), |_| {});
    let transfers = Transfers::default();
    let preview = transfers.stage(&archive).unwrap();
    commit(&transfers, &root, &preview.token).unwrap();
    let selected = active(&root).unwrap().unwrap();
    let app = Application::open(&selected, &root).unwrap();
    let call = |operation, payload| {
        app.dispatch(
            serde_json::from_value(json!({
                "operation": operation, "payload": payload
            }))
            .unwrap(),
        )
        .unwrap()
    };
    let imported = call(
        "importArticle",
        json!({
            "requestId": "exchange-expression", "language": "ko", "source": {
                "kind": "text", "text": "\u{d559}\u{bb38}\u{bcf4}\u{b2e4} \u{b3c8}\u{acfc} \u{ba85}\u{c608}\u{b97c} \u{b354} \u{c911}\u{c2dc}\u{d55c}\u{b2e4}\u{ba74} \u{ac00}\u{d788} \u{c9c4}\u{c815}\u{d55c} \u{d559}\u{c790}\u{b77c} \u{d560} \u{c218} \u{c5c6}\u{b2e4}."
            }
        }),
    );
    let selection = &imported["selection"];
    let study = call("open", selection.clone());
    let line = &study["lesson"]["sentences"][0];
    let grammar = line["grammar"]
        .as_array()
        .unwrap()
        .iter()
        .find(|point| point["source"] == catalog.id)
        .unwrap();
    assert_eq!(grammar["evidence"]["entryId"], "inability-su-eopda");
    assert_eq!(
        grammar["evidence"]["locator"],
        "Korean Basic Dictionary, \u{c5c6}\u{b2e4}, sense 6"
    );
    assert_eq!(
        grammar["evidence"]["url"],
        "https://krdict.korean.go.kr/kor/dicSearch/SearchView?ParaWordNo=89917"
    );
    let start = grammar["anchor"][0].as_u64().unwrap() as usize;
    let end = grammar["anchor"][1].as_u64().unwrap() as usize;
    let excerpt: String = line["units"].as_array().unwrap()[start..end]
        .iter()
        .map(|unit| unit["text"].as_str().unwrap())
        .collect();
    assert_eq!(excerpt, "\u{d560} \u{c218} \u{c5c6}\u{b2e4}");

    let bad = root.join("duplicate-expression.typopack");
    let mut invalid: Value = serde_json::from_slice(catalog.data).unwrap();
    invalid["entries"][0]["rule"]["variants"] =
        json!(["\u{c218} \u{c788}\u{b2e4}", "\u{c218} \u{c788}\u{b2e4}"]);
    archive_with_assets(
        &bad,
        &rows(),
        &[ExtraAsset {
            data: &serde_json::to_vec(&invalid).unwrap(),
            ..catalog
        }],
        |manifest| manifest["revision"] = json!(2),
    );
    let preview = transfers.stage(&bad).unwrap();
    let error = commit(&transfers, &root, &preview.token).err().unwrap();
    assert!(error.detail.contains("duplicate grammar alias"), "{error}");
    assert_eq!(active(&root).unwrap().unwrap(), selected);
    assert!(bad.is_file());
}

#[test]
fn exchange_grammar_matches_exact_endings_and_validates_before_selecting() {
    let (root, _cleanup) = temporary();
    let valid = root.join("korean-grammar.typopack");
    let grammar = include_bytes!("../../../shared/test-fixtures/korean-constructions.json");
    archive_with_grammar(&valid, &rows(), Some(grammar), |_| {});
    let transfers = Transfers::default();
    let preview = transfers.stage(&valid).unwrap();
    commit(&transfers, &root, &preview.token).unwrap();
    let selected = active(&root).unwrap().unwrap();
    let app = Application::open(&selected, &root).unwrap();
    let call = |operation, payload| {
        app.dispatch(
            serde_json::from_value(json!({"operation": operation, "payload": payload})).unwrap(),
        )
        .unwrap()
    };
    // Attested examples from the Korean Basic Dictionary text export.
    let text = "\u{b2f9}\u{bd84}\u{ac04}\u{c740} \u{ac00}\u{ac74}\u{bb3c}\u{c5d0}\u{c11c} \u{c5c5}\u{bb34}\u{b97c} \u{bcf4}\u{ae30}\u{b85c} \u{d588}\u{c2b5}\u{b2c8}\u{b2e4}. 2\u{ce35}\u{c5d0} \u{c788}\u{b294}\u{b370} 2\u{ce35}\u{c73c}\u{b85c} \u{ac00}\u{b294} \u{acc4}\u{b2e8}\u{c740} \u{c800}\u{cabd}\u{c5d0} \u{c788}\u{c2b5}\u{b2c8}\u{b2e4}. \u{b124}, \u{c77c}\u{b2e8} \u{d574} \u{bcf4}\u{ace0} \u{b9d0}\u{c500}\u{b4dc}\u{b9ac}\u{aca0}\u{c2b5}\u{b2c8}\u{b2e4}.";
    let imported = call(
        "importArticle",
        json!({
            "requestId": "korean-grammar-article", "language": "ko",
            "source": {"kind": "text", "text": text}
        }),
    );
    let selection = &imported["selection"];
    let study = call("open", selection.clone());
    let lines = study["lesson"]["sentences"].as_array().unwrap();
    let from_catalog = |index: usize| {
        lines[index]["grammar"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
            .find(|(_, point)| point["source"] == GRAMMAR_SOURCE)
    };
    let (index, past) = from_catalog(0).unwrap();
    assert_eq!(past["evidence"]["locator"], "formal-past");
    assert_eq!(past["evidence"]["revision"], 1);
    assert_eq!(past["evidence"]["edition"], "Edition 1");
    let start = past["anchor"][0].as_u64().unwrap() as usize;
    assert_eq!(
        lines[0]["units"][start]["text"],
        "\u{d588}\u{c2b5}\u{b2c8}\u{b2e4}"
    );
    assert_eq!(past["anchor"], json!([start, start + 1]));
    assert!(
        from_catalog(1).is_none(),
        "\u{c788}\u{c2b5}\u{b2c8}\u{b2e4} is present"
    );
    assert_eq!(
        from_catalog(2).unwrap().1["evidence"]["locator"],
        "formal-gesseumnida"
    );
    let saved = call(
        "getPersonalItem",
        json!({
            "kind": "grammar", "selection": selection, "sentence": 0, "point": index,
        }),
    );
    assert_eq!(saved["snapshot"]["evidence"]["locator"], "formal-past");
    assert_eq!(saved["anchors"][0]["units"], past["anchor"]);
    assert!(valid.is_file());
    drop(app);

    let bad = root.join("invalid-grammar.typopack");
    let mut invalid: Value = serde_json::from_slice(grammar).unwrap();
    invalid["entries"][0]["locator"] = json!("");
    archive_with_grammar(
        &bad,
        &rows(),
        Some(&serde_json::to_vec(&invalid).unwrap()),
        |manifest| {
            manifest["revision"] = json!(2);
        },
    );
    let preview = transfers.stage(&bad).unwrap();
    let error = commit(&transfers, &root, &preview.token).err().unwrap();
    assert!(error.detail.contains("grammar entry"), "{error}");
    assert_eq!(active(&root).unwrap().unwrap(), selected);
    assert!(bad.is_file());
}

fn commit(transfers: &Transfers, data: &Path, token: &str) -> Result<Installed> {
    transfers.install(
        data,
        Commit {
            token: token.into(),
            delete_original: false,
        },
    )
}

#[cfg(unix)]
#[test]
fn mobile_pack_preview_and_commit_use_the_detached_copy() {
    let (root, _cleanup) = temporary();
    let original = root.join("reader.typopack");
    let cache = root.join("mobile-cache");
    fs::create_dir(&cache).unwrap();
    let copy = cache.join(MOBILE_COPY_ARCHIVE);
    let data = root.join("profile");
    fs::create_dir(&data).unwrap();
    archive(&original, &rows(), |_| {});
    let contents = fs::read(&original).unwrap();
    let transfers = Transfers::default();

    fs::copy(&original, &copy).unwrap();
    let cancelled = transfers
        .stage_private_copy(&copy, "reader.typopack", None, None)
        .unwrap();
    assert!(!copy.exists());
    assert_eq!(transfers.private_archive_bytes(), cancelled.source_bytes);
    assert!(
        transfers
            .cancel(Token {
                token: cancelled.token
            })
            .unwrap()
    );
    assert!(active(&data).unwrap().is_none());
    assert_eq!(transfers.private_archive_bytes(), 0);

    fs::copy(&original, &copy).unwrap();
    let wrong_pack =
        transfers.stage_private_copy(&copy, "reader.typopack", Some("other-pack"), None);
    assert_eq!(wrong_pack.err().unwrap().code, "resource_wrong_pack");
    assert!(!copy.exists());
    assert_eq!(transfers.private_archive_bytes(), 0);

    fs::copy(&original, &copy).unwrap();
    let preview = transfers
        .stage_private_copy(&copy, "reader.typopack", Some(PACK_ID), None)
        .unwrap();
    assert_eq!(preview.filename, "reader.typopack");
    assert!(!preview.can_delete_original);
    assert!(!copy.exists());
    let installed = commit(&transfers, &data, &preview.token).unwrap();
    assert_eq!(installed.pack_id, PACK_ID);
    assert_eq!(installed.source_outcome, SourceOutcome::NotRequested);
    assert_eq!(transfers.private_archive_bytes(), 0);
    assert_eq!(fs::read(&original).unwrap(), contents);
    let selected = active(&data).unwrap().unwrap();
    assert!(selected.join("dictionary.sqlite3").is_file());

    let mut app = Application::open(&selected, &data).unwrap();
    app.mobile_cache_root = Some(cache.clone());
    let transfers = &app.resource_transfers;
    let inventory = || app.dispatch(crate::Request::GetStorageOverview).unwrap();
    let before = inventory();
    let total = |snapshot: &Value| snapshot["totalBytes"].as_u64().unwrap();
    let other = |snapshot: &Value| snapshot["categories"]["otherLocalData"].as_u64().unwrap();

    fs::write(cache.join("webview-cache"), b"not a managed transfer").unwrap();
    let scratch = cache.join("typologue-backup-42-0");
    fs::create_dir(&scratch).unwrap();
    let backup = scratch.join("Typologue-backup.zip");
    let speech = cache.join("typologue-speech-123.wav");
    fs::write(&backup, b"zip").unwrap();
    fs::write(&speech, b"wave").unwrap();
    std::os::unix::fs::symlink(&original, cache.join("typologue-speech-999.wav")).unwrap();
    let with_temps = inventory();
    assert_eq!(total(&with_temps), total(&before) + 7);
    assert_eq!(other(&with_temps), other(&before) + 7);
    fs::remove_file(backup).unwrap();
    fs::remove_dir(scratch).unwrap();
    fs::remove_file(speech).unwrap();
    assert_eq!(inventory(), before);

    fs::write(&copy, &contents[..RECORD as usize]).unwrap();
    assert_eq!(total(&inventory()), total(&before) + RECORD);
    fs::copy(&original, &copy).unwrap();
    let copied = inventory();
    let preview = transfers
        .stage_private_copy(&copy, "reader.typopack", Some(PACK_ID), None)
        .unwrap();
    let during = inventory();
    assert_eq!(during, copied);
    assert_eq!(total(&during), total(&before) + preview.source_bytes);
    assert_eq!(other(&during), other(&before) + preview.source_bytes);
    let temporary_bytes = |snapshot: &Value| {
        let other = snapshot["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["id"] == "other")
            .unwrap();
        other["children"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["id"] == "database-and-files")
            .unwrap()["sizeBytes"]
            .as_u64()
            .unwrap()
    };
    assert_eq!(
        temporary_bytes(&during),
        temporary_bytes(&before) + preview.source_bytes
    );
    let result = transfers
        .install(
            &data,
            Commit {
                token: preview.token,
                delete_original: true,
            },
        )
        .unwrap();
    assert_eq!(result.source_outcome, SourceOutcome::Retained);
    assert_eq!(transfers.private_archive_bytes(), 0);
    assert_eq!(fs::read(original).unwrap(), contents);
}

#[test]
fn exchange_archive_compiles_indexed_senses_and_reopens_as_the_selected_pack() {
    let (root, _cleanup) = temporary();
    let source = root.join("korean.typopack");
    archive(&source, &rows(), |_| {});
    let transfers = Transfers::default();
    assert_eq!(
        transfers
            .stage_expected(&source, Some("other-pack"))
            .err()
            .unwrap()
            .code,
        "resource_wrong_pack"
    );
    let preview = transfers.stage_expected(&source, Some(PACK_ID)).unwrap();
    assert_eq!(preview.builds_database, Some(true));
    assert!(!root.join(DIRECTORY).exists());
    let installed = commit(&transfers, &root, &preview.token).unwrap();
    assert_eq!(installed.pack_id, PACK_ID);
    assert_eq!(installed.source_outcome, SourceOutcome::NotRequested);
    assert!(preview.estimated_installed_min_bytes.unwrap() <= installed.installed_bytes);
    assert!(installed.installed_bytes <= preview.estimated_installed_bytes);
    assert!(preview.estimated_installed_bytes < preview.estimated_peak_additional_bytes.unwrap());
    assert_eq!(
        commit(&transfers, &root, &preview.token)
            .unwrap()
            .installed_bytes,
        installed.installed_bytes
    );
    let release = active(&root).unwrap().unwrap();
    let measured: u64 = installed_paths(&root).unwrap()[0]
        .files
        .iter()
        .map(|(path, _)| path.metadata().unwrap().len())
        .sum();
    assert_eq!(installed.installed_bytes, measured);
    assert!(!release.join("dictionary.jsonl").exists());
    let manifest: Value =
        serde_json::from_slice(&fs::read(release.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["schemaVersion"], 1);
    assert_eq!(
        manifest["exchange"]["sourceSha256"],
        hash(&fs::read(&source).unwrap())
    );
    assert_eq!(
        manifest["exchange"]["sourceBytes"],
        source.metadata().unwrap().len()
    );
    assert_eq!(manifest["exchange"]["profile"], "dictionary-senses-v1");

    let startup = releases::Startup::discover(&root, &release, None).unwrap();
    assert_eq!(startup.pack, release);
    let pack = Pack::open(&startup.pack).unwrap();
    let db = pack.dictionary().unwrap();
    let normalized_forms: u64 = db
        .query_row("SELECT count(*) FROM sense_forms", [], |row| row.get(0))
        .unwrap();
    assert_eq!(normalized_forms, 1);
    let locator: String = db
        .query_row(
            "SELECT locator FROM sense_evidence WHERE source = 'krdict' AND entry = '40295:1'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(locator, LOCATOR);
    let mut lookup = crate::review::prepare_lookup(&db).unwrap();
    for (index, value) in ["ko", "en", FORM].into_iter().enumerate() {
        lookup.raw_bind_parameter(index + 1, value).unwrap();
    }
    let mut explain = db
        .prepare(&format!(
            "EXPLAIN QUERY PLAN {}",
            lookup.expanded_sql().unwrap()
        ))
        .unwrap();
    let plan: Vec<String> = explain
        .query_map([], |row| row.get(3))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(
        plan.iter()
            .any(|line| line.contains("USING INDEX senses_lookup")),
        "{plan:?}"
    );
    assert!(
        !plan
            .iter()
            .any(|line| line.contains("SCAN ") || line.contains("TEMP B-TREE")),
        "{plan:?}"
    );
    eprintln!("exchange lookup plan: {}", plan.join(" | "));

    let app = Application::open(&startup.pack, &root).unwrap();
    for (track, gloss) in [
        ("ko-en", "library"),
        ("ko-zh-CN", "\u{56fe}\u{4e66}\u{9986}"),
    ] {
        let result = app.dispatch(serde_json::from_value(json!({
            "operation": "lookup",
            "payload": {
                "selection": {"trackId": track, "lessonId": "korean-library-dialogue", "revision": 1},
                "sentence": 2, "unit": 0
            }
        })).unwrap()).unwrap();
        let sense = result
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["source"] == "krdict")
            .unwrap();
        assert_eq!(sense["entry"], "40295:1");
        assert_eq!(sense["gloss"], gloss);
        assert_eq!(sense["locator"], LOCATOR);
    }

    let reimport = transfers.stage(&source).unwrap();
    assert_eq!(
        commit(&transfers, &root, &reimport.token)
            .unwrap()
            .installed_bytes,
        measured
    );
    assert_eq!(installed_paths(&root).unwrap().len(), 1);
}

#[test]
fn exchange_gloss_keeps_publisher_whitespace_and_rejects_other_controls() {
    let (root, _cleanup) = temporary();
    let source = root.join("korean.typopack");
    let transfers = Transfers::default();
    let gloss = "similar; Similar\tbeing similar to each other.";
    archive(&source, &[row("en", gloss)], |_| {});
    let preview = transfers.stage(&source).unwrap();
    commit(&transfers, &root, &preview.token).unwrap();
    let pack = Pack::open(&active(&root).unwrap().unwrap()).unwrap();
    let db = pack.dictionary().unwrap();
    let saved: String = db
        .query_row(
            "SELECT gloss FROM senses WHERE reference = 'en'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(saved, gloss);
    archive(&source, &[row("en", "similar\0meaning")], |_| {});
    assert_eq!(transfers.stage(&source).err().unwrap().code, "invalid_pack");
}

#[test]
fn exchange_receipt_replays_exact_result_after_reopen_and_later_selection() {
    let (root, _cleanup) = temporary();
    let source = root.join("korean.typopack");
    archive(&source, &rows(), |_| {});
    let transfers = Transfers::default();
    let preview = transfers.stage(&source).unwrap();
    let installed =
        serde_json::to_value(commit(&transfers, &root, &preview.token).unwrap()).unwrap();
    let release = active(&root).unwrap().unwrap();
    drop(transfers);
    fs::rename(&source, root.join("moved.typopack")).unwrap();
    fs::remove_file(root.join(ACTIVE)).unwrap();

    let reopened = Application::open(&release, &root).unwrap();
    for operation in ["getResourceImportResult", "commitResourceImport"] {
        let request = serde_json::from_value(json!({
            "operation": operation, "payload": {"token": preview.token}
        }))
        .unwrap();
        assert_eq!(reopened.dispatch(request).unwrap(), installed);
        assert!(active(&root).unwrap().is_none());
    }
    let changed = serde_json::from_value(json!({
        "operation": "commitResourceImport",
        "payload": {"token": preview.token, "deleteOriginal": true}
    }))
    .unwrap();
    assert_eq!(
        reopened.dispatch(changed).err().unwrap().code,
        "invalid_request"
    );
    assert!(root.join("moved.typopack").is_file());
}

#[test]
fn exchange_intent_recovers_selection_and_interrupted_source_outcome() {
    let (root, _cleanup) = temporary();
    let source = root.join("korean.typopack");
    archive(&source, &rows(), |_| {});
    let transfers = Transfers::default();
    let preview = transfers.stage(&source).unwrap();
    let installed = commit(&transfers, &root, &preview.token).unwrap();
    let release = active(&root).unwrap().unwrap();
    let paths = pack_paths(&release).unwrap();
    let directory = root.join(DIRECTORY);
    fs::remove_file(root.join(ACTIVE)).unwrap();
    let pending = journal::Pending {
        selection: paths.key,
        fingerprint: paths.fingerprint,
        receipt: journal::Receipt {
            token: new_token().unwrap(),
            delete_original: true,
            result: Installed {
                source_outcome: SourceOutcome::Unconfirmed,
                ..installed
            },
        },
    };
    let gate = releases::registry_lock(&root).unwrap();
    journal::begin(&directory, &pending).unwrap();
    let reopened = Transfers::default();
    let error = reopened
        .completed_result(
            &root,
            Token {
                token: pending.receipt.token.clone(),
            },
        )
        .err()
        .unwrap();
    assert_eq!(error.code, "busy");
    assert!(
        reopened
            .completed_result(
                &root,
                Token {
                    token: preview.token,
                },
            )
            .unwrap()
            .is_some()
    );
    drop(gate);

    let startup = releases::Startup::discover(&root, &release, None).unwrap();
    assert_eq!(startup.pack, release);
    assert!(!journal::has_pending(&directory).unwrap());
    let result = reopened
        .completed_result(
            &root,
            Token {
                token: pending.receipt.token.clone(),
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::to_value(result).unwrap()["sourceOutcome"],
        "unconfirmed"
    );
    assert!(source.is_file());

    // A crash between storing the result and clearing the intent leaves both records.
    fs::remove_file(root.join(ACTIVE)).unwrap();
    {
        let _gate = releases::registry_lock(&root).unwrap();
        journal::begin(&directory, &pending).unwrap();
    }
    let _gate = releases::registry_lock(&root).unwrap();
    assert!(active(&root).unwrap().is_none());
    assert!(!journal::has_pending(&directory).unwrap());
}

#[test]
fn broken_exchange_data_and_replaced_source_leave_selected_release_intact() {
    let (root, _cleanup) = temporary();
    let source = root.join("korean.typopack");
    let transfers = Transfers::default();
    archive(&source, &rows(), |_| {});
    let preview = transfers.stage(&source).unwrap();
    commit(&transfers, &root, &preview.token).unwrap();
    let selected = active(&root).unwrap();

    let preview = transfers.stage(&source).unwrap();
    let moved = root.join("original.typopack");
    fs::rename(&source, &moved).unwrap();
    fs::copy(&moved, &source).unwrap();
    assert_eq!(
        commit(&transfers, &root, &preview.token)
            .err()
            .unwrap()
            .code,
        "resource_changed"
    );
    assert!(moved.exists() && source.exists());

    for edit in [
        (|manifest: &mut Value| manifest["datasets"][0]["entryCount"] = json!(1)) as fn(&mut Value),
        |manifest: &mut Value| manifest["datasets"][0]["sha256"] = json!("0".repeat(64)),
        |manifest: &mut Value| manifest["datasets"][0]["schemaVersion"] = json!(2),
        |manifest: &mut Value| manifest["schemaVersion"] = json!(1),
    ] {
        archive(&source, &rows(), edit);
        assert!(transfers.stage(&source).is_err());
    }

    for malformed in [vec![row("en", "library"), row("en", "duplicate")], {
        let mut invalid = row("zh-CN", "different locator");
        invalid["locator"] = json!("elsewhere");
        vec![row("en", "library"), invalid]
    }] {
        archive(&source, &malformed, |manifest| {
            manifest["revision"] = json!(2)
        });
        let preview = transfers.stage(&source).unwrap();
        assert!(commit(&transfers, &root, &preview.token).is_err());
    }
    assert_eq!(active(&root).unwrap(), selected);
    assert_eq!(installed_paths(&root).unwrap().len(), 1);
    assert!(fs::read_dir(root.join(DIRECTORY)).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".stage-")
    }));
    assert!(source.exists());
}

#[test]
fn exchange_cancel_returns_before_preparation_unblocks() {
    let (root, _cleanup) = temporary();
    let source = root.join("korean.typopack");
    archive(&source, &rows(), |_| {});
    let transfers = Arc::new(Transfers::default());
    let preview = transfers.stage(&source).unwrap();
    let gate = releases::registry_lock(&root).unwrap();
    let thread_token = preview.token.clone();
    let thread_root = root.clone();
    let worker = Arc::clone(&transfers);
    let worker = std::thread::spawn(move || commit(&worker, &thread_root, &thread_token));
    let start = Instant::now();
    loop {
        if matches!(
            *transfers.phase.lock().unwrap(),
            Some(Phase::Building { .. })
        ) {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(2));
        std::thread::yield_now();
    }
    let status = transfers
        .progress(Token {
            token: preview.token.clone(),
        })
        .unwrap()
        .unwrap();
    assert!(status.stage == Stage::Staging);
    assert_eq!(status.total_bytes, preview.source_bytes);
    assert_eq!(status.bytes_read, 0);
    assert!(status.can_cancel);
    assert!(
        transfers
            .progress(Token {
                token: "other-import".into()
            })
            .unwrap()
            .is_none()
    );
    assert!(
        transfers
            .cancel(Token {
                token: preview.token.clone()
            })
            .unwrap()
    );
    assert!(matches!(
        *transfers.phase.lock().unwrap(),
        Some(Phase::Building { .. })
    ));
    assert!(active(&root).unwrap().is_none());
    drop(gate);
    assert_eq!(
        worker.join().unwrap().err().unwrap().code,
        "resource_cancelled"
    );
    assert!(
        transfers
            .progress(Token {
                token: preview.token
            })
            .unwrap()
            .is_none()
    );
    assert!(transfers.phase.lock().unwrap().is_none());
    assert!(active(&root).unwrap().is_none());
    assert!(installed_paths(&root).unwrap().is_empty());
    assert!(source.exists());
    assert!(transfers.stage(&source).is_ok());
}
