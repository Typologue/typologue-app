use super::*;
use crate::resource_install::{
    Commit, ResourceInstalled, ResourcePreview, Token, Transfers, tests::append,
};

fn temp_root() -> (PathBuf, Staging) {
    let root = env::temp_dir().join(format!(
        "typologue-translation-test-{}",
        new_token().unwrap()
    ));
    private_directory(&root).unwrap();
    (root.clone(), Staging(Some(root)))
}

fn request(release: &Installed) -> ReleaseRequest {
    ReleaseRequest {
        release_id: release.release_id.clone(),
        fingerprint: release.fingerprint.clone(),
    }
}

fn translation_archive(path: &Path, direction: &str, title: &str, extra: Option<&str>) {
    translation_archive_with_config(
        path,
        direction,
        title,
        extra,
        br#"{"add_source_bos":false}"#,
    );
}

fn translation_archive_with_config(
    path: &Path,
    direction: &str,
    title: &str,
    extra: Option<&str>,
    config: &[u8],
) {
    let mut output = File::create(path).unwrap();
    let notice = format!(
        "Typologue CTranslate2 sentence translation model v1\nTitle {title}\nDirection {direction}\n"
    );
    let files: [(&str, &[u8]); 7] = [
        (NOTICE, notice.as_bytes()),
        ("LICENSE.txt", b"fixture license"),
        ("config.json", config),
        ("model.bin", b"fixture weights"),
        ("source.spm", b"fixture source"),
        ("target.spm", b"fixture target"),
        ("shared_vocabulary.json", br#"["<unk>",">>cmn_Hans<<"]"#),
    ];
    let mut sums = String::new();
    for (name, bytes) in files {
        append(&mut output, &format!("translation/{name}"), bytes);
        sums.push_str(&format!("{:x}  {name}\n", Sha256::digest(bytes)));
    }
    if let Some(extra) = extra {
        append(&mut output, &format!("translation/{extra}"), b"unlisted");
    }
    append(&mut output, "translation/SHA256SUMS", sums.as_bytes());
    output.write_all(&[0; 1024]).unwrap();
}

#[test]
fn archived_source_tag_must_be_a_token_in_the_source_vocabulary() {
    let (root, _cleanup) = temp_root();
    let path = root.join("translation.tar");
    let transfers = Transfers::default();
    let preview = |config: &[u8]| {
        translation_archive_with_config(&path, "en-zh-CN", "English to Chinese", None, config);
        transfers.stage_resource(&root, &path, None, Some(Kind::TranslationModel), None)
    };
    let result = preview(br#"{"typologue_source_tag":">>cmn_Hans<< extra"}"#);
    assert!(matches!(result, Err(error) if error.code == "invalid_pack"));

    for (tag, expected) in [("cmn_Hant", false), ("cmn_Hans", true)] {
        let config = serde_json::json!({"typologue_source_tag": format!(">>{tag}<<")});
        let ResourcePreview::Model(preview) = preview(config.to_string().as_bytes()).unwrap()
        else {
            panic!("expected a model preview");
        };
        let installed = transfers.commit(
            &root,
            Running::default(),
            Commit {
                token: preview.token,
                delete_original: false,
            },
        );
        if expected {
            assert!(installed.is_ok());
        } else {
            assert!(matches!(installed, Err(error) if error.code == "invalid_pack"));
            assert!(load_translation(&root, "en-zh-CN").unwrap().is_none());
        }
    }
}

#[cfg(unix)]
#[test]
fn detached_translation_copy_is_checked_and_installed_without_a_source_path() {
    let (root, _cleanup) = temp_root();
    let transfers = Transfers::default();
    let original = root.join("japanese-english.tar");
    let copy = root.join("typologue-resource-import.archive");
    translation_archive(&original, "ja-en", "Japanese to English", None);
    fs::copy(&original, &copy).unwrap();

    let mismatch = transfers.stage_private_model(
        &root,
        &copy,
        "model.TAR",
        Some(Kind::TranslationModel),
        Some("ja-zh-CN"),
        None,
    );
    assert!(matches!(mismatch, Err(error) if error.code == "resource_wrong_model"));
    assert!(!copy.exists());
    assert_eq!(transfers.private_archive_bytes(), 0);

    translation_archive(&copy, "ja-en", "Japanese to English", Some("unknown.dat"));
    assert!(
        transfers
            .stage_private_model(&root, &copy, "model.TAR", None, None, None)
            .is_err()
    );
    assert!(!copy.exists());

    fs::copy(&original, &copy).unwrap();
    let ResourcePreview::Model(preview) = transfers
        .stage_private_model(
            &root,
            &copy,
            "model.TAR",
            Some(Kind::TranslationModel),
            Some("ja-en"),
            None,
        )
        .unwrap()
    else {
        panic!("expected a translation preview");
    };
    assert_eq!(preview.filename, "model.TAR");
    assert_eq!(preview.direction.as_deref(), Some("ja-en"));
    assert!(!preview.can_delete_original);
    assert!(!copy.exists());
    assert_eq!(transfers.private_archive_bytes(), preview.source_bytes);

    let ResourceInstalled::Model(installed) = transfers
        .commit(
            &root,
            Running::default(),
            Commit {
                token: preview.token.clone(),
                delete_original: true,
            },
        )
        .unwrap()
    else {
        panic!("expected a translation release");
    };
    assert_eq!(installed.source_outcome, SourceOutcome::Retained);
    assert_eq!(transfers.private_archive_bytes(), 0);
    assert!(original.is_file());
    assert!(matches!(
        Transfers::default().completed_result(&root, Token { token: preview.token }).unwrap(),
        Some(ResourceInstalled::Model(result)) if result.fingerprint == installed.fingerprint
    ));
}

#[test]
fn translation_releases_are_selected_per_direction_and_keep_running_weights_leased() {
    let (root, _cleanup) = temp_root();
    let transfers = Transfers::default();
    let archive = root.join("translation.tar");
    let import = |direction: &str, title: &str| {
        translation_archive(&archive, direction, title, None);
        let ResourcePreview::Model(preview) = transfers
            .stage_resource(
                &root,
                &archive,
                None,
                Some(Kind::TranslationModel),
                Some(direction),
            )
            .unwrap()
        else {
            panic!("expected a translation preview");
        };
        assert_eq!(preview.kind, Kind::TranslationModel);
        assert_eq!(preview.direction.as_deref(), Some(direction));
        let ResourceInstalled::Model(release) = transfers
            .commit(
                &root,
                Running::default(),
                Commit {
                    token: preview.token.clone(),
                    delete_original: false,
                },
            )
            .unwrap()
        else {
            panic!("expected a translation release");
        };
        assert_eq!(release.kind, Kind::TranslationModel);
        assert_eq!(release.direction.as_deref(), Some(direction));
        assert!(matches!(
            Transfers::default().completed_result(&root, Token { token: preview.token }).unwrap(),
            Some(ResourceInstalled::Model(result)) if result.release_id == release.release_id
        ));
        release
    };

    let first = import("ja-en", "Japanese to English");
    let chinese = import("ja-zh-CN", "Japanese to Chinese");
    let (current, lease) = load_translation(&root, "ja-en").unwrap().unwrap();
    let weights = current.join("model.bin");
    let new = import("ja-en", "Japanese to English revised");
    assert!(first.release_id.starts_with("translation:"));
    assert_eq!(
        load_translation(&root, "ja-en")
            .unwrap()
            .unwrap()
            .0
            .file_name()
            .unwrap(),
        new.fingerprint.as_str()
    );
    assert_eq!(
        load_translation(&root, "ja-zh-CN")
            .unwrap()
            .unwrap()
            .0
            .file_name()
            .unwrap(),
        chinese.fingerprint.as_str()
    );
    let running = translation_inventory(&root, &[&weights]).unwrap();
    assert_eq!(running.len(), 3);
    let first_state = running
        .iter()
        .find(|row| row.entry_id == first.release_id)
        .unwrap();
    assert!(
        first_state.release.running
            && !first_state.release.selected
            && !first_state.release.can_remove
    );
    assert_eq!(
        remove(&root, request(&first)).unwrap().blocked,
        Some("running")
    );
    assert_eq!(
        remove(&root, request(&new)).unwrap().blocked,
        Some("selected")
    );
    drop(lease);
    assert!(remove(&root, request(&first)).unwrap().storage_reclaimed);
    deactivate(&root, Running::default(), request(&new)).unwrap();
    assert!(load_translation(&root, "ja-en").unwrap().is_none());
    assert!(load_translation(&root, "ja-zh-CN").unwrap().is_some());
    assert!(remove(&root, request(&new)).unwrap().storage_reclaimed);
    assert!(load_active(&root).unwrap().is_none());
}

#[test]
fn translation_archive_rejects_wrong_directions_families_and_executables() {
    let (root, _cleanup) = temp_root();
    let archive = root.join("translation.tar");
    translation_archive(&archive, "zh-CN-ja", "Chinese to Japanese", None);
    assert_eq!(
        Staged::open(&root, &archive, Some(Kind::TranslationModel), Some("ja-en"))
            .err()
            .unwrap()
            .code,
        "resource_wrong_model"
    );
    assert_eq!(
        Staged::open(&root, &archive, Some(Kind::LanguageModel), None)
            .err()
            .unwrap()
            .code,
        "resource_wrong_model"
    );
    assert!(
        Staged::open(
            &root,
            &archive,
            Some(Kind::TranslationModel),
            Some("zh-CN-ja")
        )
        .is_ok()
    );
    translation_archive(
        &archive,
        "ja-en",
        "Japanese to English",
        Some("typologue-translate"),
    );
    assert!(Staged::open(&root, &archive, None, None).is_err());
}

#[test]
fn commit_rejects_a_replaced_translation_archive_after_preview() {
    let (root, _cleanup) = temp_root();
    let archive = root.join("translation.tar");
    let moved = root.join("selected.tar");
    translation_archive(&archive, "ja-en", "Japanese to English", None);
    let transfers = Transfers::default();
    let ResourcePreview::Model(preview) = transfers
        .stage_resource(
            &root,
            &archive,
            None,
            Some(Kind::TranslationModel),
            Some("ja-en"),
        )
        .unwrap()
    else {
        panic!("expected a translation preview");
    };

    fs::rename(&archive, &moved).unwrap();
    fs::copy(&moved, &archive).unwrap();
    let failure = transfers.commit(
        &root,
        Running::default(),
        Commit {
            token: preview.token,
            delete_original: false,
        },
    );
    assert!(matches!(failure, Err(error) if error.code == "resource_changed"));
    assert!(load_translation(&root, "ja-en").unwrap().is_none());
}
