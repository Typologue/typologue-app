use std::{
    io::Write,
    os::unix::fs::{PermissionsExt, symlink},
    process::Command,
    sync::{Arc, Barrier, mpsc::channel},
    time::Duration,
};

use super::*;
use crate::resource_install::{Commit, Kind, ResourceInstalled, ResourcePreview, Token, Transfers};

fn temp_root() -> (PathBuf, Staging) {
    let root = env::temp_dir().join(format!("typologue-model-test-{}", new_token().unwrap()));
    private_directory(&root).unwrap();
    (root.clone(), Staging(Some(root)))
}

fn records(output: &mut File, name: &str, kind: u8, data: &[u8], gnu: bool) {
    let mut header = [0; RECORD as usize];
    header[..name.len()].copy_from_slice(name.as_bytes());
    header[124..136].copy_from_slice(format!("{:011o}\0", data.len()).as_bytes());
    header[148..156].fill(b' ');
    header[156] = kind;
    header[257..265].copy_from_slice(if gnu { b"ustar  \0" } else { b"ustar\x0000" });
    let checksum = header.iter().map(|byte| u64::from(*byte)).sum::<u64>();
    header[148..156].copy_from_slice(format!("{checksum:06o}\0 ").as_bytes());
    output.write_all(&header).unwrap();
    output.write_all(data).unwrap();
    output
        .write_all(&[0; RECORD as usize][..(512 - data.len() % 512) % 512])
        .unwrap();
}

fn model_weights() -> Vec<u8> {
    let mut bytes = Vec::from(b"GGUF\x03\0\0\0");
    bytes.extend((1_u64).to_le_bytes());
    bytes.extend((1_u64).to_le_bytes());
    bytes.extend((20_u64).to_le_bytes());
    bytes.extend(b"general.architecture");
    bytes.extend((8_u32).to_le_bytes());
    bytes.extend((5_u64).to_le_bytes());
    bytes.extend(b"qwen2");
    bytes.extend([0; 64]);
    bytes
}

fn sample(tag: &str) -> BTreeMap<&'static str, Vec<u8>> {
    let runner = fs::read("/bin/true").unwrap();
    BTreeMap::from([
        (
            NOTICE,
            format!(
                concat!(
                    "Typologue offline inference companion for Linux x86_64, glibc 2.35 or later\n",
                    "Weights file {}.gguf\n",
                ),
                tag
            )
            .into_bytes(),
        ),
        (MODEL, model_weights()),
        (RUNNER, runner.clone()),
        (LINUX_AVX2_RUNNER, runner),
        ("licenses/Qwen.txt", b"Qwen license".to_vec()),
        ("licenses/cpp-httplib.txt", b"cpp-httplib license".to_vec()),
        ("licenses/llama.cpp.txt", b"llama.cpp license".to_vec()),
        (
            "licenses/nlohmann-json.txt",
            b"nlohmann-json license".to_vec(),
        ),
    ])
}

fn mobile_sample() -> BTreeMap<&'static str, Vec<u8>> {
    BTreeMap::from([
        (
            NOTICE,
            b"Typologue GGUF language model v1\nWeights file qwen2.5-0.5b-instruct-q4_k_m.gguf\n"
                .to_vec(),
        ),
        (MODEL, model_weights()),
        (QWEN_LICENSE, b"Qwen license".to_vec()),
    ])
}

fn archive(
    path: &Path,
    items: &BTreeMap<&str, Vec<u8>>,
    gnu: bool,
    extra: Option<(&str, u8, &[u8])>,
    corrupt_digest: bool,
) {
    let mut output = File::create(path).unwrap();
    records(&mut output, "inference/", b'5', b"", gnu);
    records(&mut output, "inference/licenses/", b'5', b"", gnu);
    let mut sums = String::new();
    for (name, data) in items {
        records(&mut output, &format!("inference/{name}"), b'0', data, gnu);
        let hash = if corrupt_digest && *name == MODEL {
            [0; 32].into()
        } else {
            Sha256::digest(data)
        };
        sums.push_str(&format!("{hash:x}  {name}\n"));
    }
    if let Some((name, kind, bytes)) = extra {
        records(&mut output, name, kind, bytes, gnu);
    }
    records(
        &mut output,
        "inference/SHA256SUMS",
        b'0',
        sums.as_bytes(),
        gnu,
    );
    output.write_all(&[0; 1024]).unwrap();
}

#[test]
fn mobile_model_archive_uses_the_managed_registry_and_lease() {
    let (root, _cleanup) = temp_root();
    let source = root.join("mobile-model.tar");
    archive(&source, &mobile_sample(), false, None, false);
    let family = Family::MobileInference;
    let mut file = File::open(source).unwrap();
    let length = file.metadata().unwrap().len();
    let reviewed = scan(family, &mut file, length, None, None).unwrap();
    assert_eq!(reviewed.title, "Qwen2.5-0.5B");
    assert!(reviewed.direction.is_none());

    let registry = Registry::open(&root, family).unwrap();
    let destination = registry.directory.join(&reviewed.fingerprint);
    fs::create_dir_all(destination.join("licenses")).unwrap();
    let copied = scan(family, &mut file, length, Some(&destination), None).unwrap();
    assert_eq!(reviewed.archive_signature, copied.archive_signature);
    let release = registry.release(&reviewed.fingerprint).unwrap();
    verify_installed(family, &release, true).unwrap();
    assert_eq!(release.bytes, reviewed.bytes);
    assert_eq!(release.files.len(), 4);
    assert_eq!(
        fs::metadata(destination.join(MODEL))
            .unwrap()
            .permissions()
            .mode()
            & 0o111,
        0
    );

    registry.select(&reviewed.fingerprint, None).unwrap();
    let (selected, running) = load_selection(&registry, None).unwrap().unwrap();
    assert_eq!(selected, destination.canonicalize().unwrap());
    let removal_lease = registry.lease(&reviewed.fingerprint).unwrap();
    assert!(!unused(&removal_lease).unwrap());
    drop(running);
    assert!(unused(&removal_lease).unwrap());
}

#[test]
fn mobile_model_archive_rejects_a_runner_and_invalid_model_metadata() {
    let (root, _cleanup) = temp_root();
    let source = root.join("mobile-model.tar");
    let valid = mobile_sample();
    let mut no_license = valid.clone();
    no_license.remove(QWEN_LICENSE);
    let mut blank_license = valid.clone();
    blank_license.insert(QWEN_LICENSE, b"\n ".to_vec());
    let mut wrong_weights = valid.clone();
    wrong_weights.insert(MODEL, b"not a GGUF model".to_vec());
    let mut desktop_notice = valid.clone();
    desktop_notice.insert(
        NOTICE,
        b"Typologue offline inference companion for Linux x86_64, glibc 2.35 or later\nWeights file qwen2.5-0.5b-instruct-q4_k_m.gguf\n".to_vec(),
    );
    let mut has_runner = valid.clone();
    has_runner.insert(RUNNER, b"unsupported runner".to_vec());
    for items in [
        no_license,
        blank_license,
        wrong_weights,
        desktop_notice,
        has_runner,
    ] {
        archive(&source, &items, false, None, false);
        let mut file = File::open(&source).unwrap();
        let size = file.metadata().unwrap().len();
        let failure = scan(Family::MobileInference, &mut file, size, None, None)
            .err()
            .unwrap();
        assert_eq!(failure.code, "invalid_pack");
    }
    archive(&source, &valid, false, None, true);
    let mut file = File::open(source).unwrap();
    let size = file.metadata().unwrap().len();
    assert!(scan(Family::MobileInference, &mut file, size, None, None).is_err());
}

fn preview(transfers: &Transfers, root: &Path, path: &Path) -> Preview {
    let resource = transfers
        .stage_resource(root, path, None, None, None)
        .unwrap();
    match resource {
        ResourcePreview::Model(model) => model,
        _ => panic!("expected model preview"),
    }
}

fn install(transfers: &Transfers, root: &Path, token: &str) -> Result<Installed> {
    let release = transfers.commit(
        root,
        Running::default(),
        Commit {
            token: token.to_owned(),
            delete_original: false,
        },
    )?;
    let ResourceInstalled::Model(release) = release else {
        panic!("expected model release")
    };
    Ok(release)
}

fn request(release: &Installed) -> ReleaseRequest {
    ReleaseRequest {
        release_id: release.release_id.clone(),
        fingerprint: release.fingerprint.clone(),
    }
}

#[test]
fn a_pending_model_install_can_be_cancelled_before_publication() {
    let (root, _cleanup) = temp_root();
    let source = root.join("model.tar");
    archive(
        &source,
        &sample("qwen2.5-1.5b-instruct-q4_k_m"),
        true,
        None,
        false,
    );
    let transfers = Arc::new(Transfers::default());
    let review = preview(&transfers, &root, &source);
    let token = || Token {
        token: review.token.clone(),
    };
    let gate = Registry::open(&root, Family::Inference).unwrap();
    let worker = Arc::clone(&transfers);
    let worker_root = root.clone();
    let worker_token = review.token.clone();
    let thread = std::thread::spawn(move || install(&worker, &worker_root, &worker_token));

    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    let status = loop {
        if let Some(status) = transfers.progress(token()).unwrap() {
            break status;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    };
    assert_eq!(status.total_bytes, source.metadata().unwrap().len());
    assert!(status.can_cancel);
    assert!(transfers.cancel(token()).unwrap());
    drop(gate);
    assert_eq!(
        thread.join().unwrap().err().unwrap().code,
        "resource_cancelled"
    );
    assert!(transfers.progress(token()).unwrap().is_none());
    assert!(
        transfers
            .completed_result(&root, token())
            .unwrap()
            .is_none()
    );
    assert!(inventory(&root, None).unwrap().is_empty());
    assert!(source.is_file());
}

#[test]
fn imports_gnu_companions_and_keeps_the_release_leased_across_restart() {
    let (root, _cleanup) = temp_root();
    let transfers = Transfers::default();
    let source = root.join("model.tar");
    archive(
        &source,
        &sample("qwen2.5-1.5b-instruct-q4_k_m"),
        true,
        None,
        false,
    );

    assert!(
        transfers
            .stage_resource(&root, &source, Some("starter"), None, None)
            .is_err()
    );
    assert!(
        transfers
            .stage_resource(&root, &source, None, Some(Kind::LanguagePack), None)
            .is_err()
    );
    let review = preview(&transfers, &root, &source);
    let wire = serde_json::to_value(&review).unwrap();
    assert_eq!(wire["kind"], "languageModel");
    assert_eq!(wire["includesExecutable"], true);
    assert!(!review.existing_release);
    assert!(
        transfers
            .cancel(Token {
                token: review.token
            })
            .unwrap()
    );
    assert!(inventory(&root, None).unwrap().is_empty());
    let review = preview(&transfers, &root, &source);
    let release = install(&transfers, &root, &review.token).unwrap();
    assert_eq!(release.title, "Qwen2.5-1.5B");
    assert!(release.restart_required);
    assert!(!release.already_installed);
    assert_eq!(release.installed_bytes, review.estimated_installed_bytes);
    assert_eq!(
        serde_json::to_value(&release).unwrap()["sourceOutcome"],
        "notRequested"
    );
    let replay = install(&transfers, &root, &review.token).unwrap();
    assert_eq!(
        serde_json::to_value(release.clone()).unwrap(),
        serde_json::to_value(replay).unwrap()
    );
    let after_restart = install(&Transfers::default(), &root, &review.token).unwrap();
    assert_eq!(
        serde_json::to_value(&release).unwrap(),
        serde_json::to_value(after_restart).unwrap()
    );

    let next = preview(&transfers, &root, &source);
    assert!(next.existing_release);
    assert!(
        install(&transfers, &root, &next.token)
            .unwrap()
            .already_installed
    );
    assert_eq!(
        remove(&root, request(&release)).unwrap().blocked,
        Some("selected")
    );
    let (path, lease) = load_active(&root).unwrap().unwrap();
    let model = path.join(MODEL);
    assert_eq!(
        fs::metadata(path.join(RUNNER))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o500
    );
    assert_eq!(
        fs::metadata(&model).unwrap().permissions().mode() & 0o777,
        0o400
    );
    let inventory = inventory(&root, Some(&model)).unwrap();
    assert_eq!(inventory.len(), 1);
    assert_eq!(inventory[0].files.len(), 9);
    assert!(inventory[0].release.running);
    assert!(inventory[0].release.selected);
    assert!(inventory[0].release.can_select);
    assert!(!inventory[0].release.can_remove);
    assert!(
        deactivate(
            &root,
            Running {
                inference: Some(&model),
                ..Running::default()
            },
            request(&release)
        )
        .unwrap()
        .restart_required
    );
    assert!(load_active(&root).unwrap().is_none());

    let mut command = Command::new("/bin/sleep");
    retain_child_lease(&mut command, &lease);
    let mut child = command.arg("30").spawn().unwrap();
    drop(lease);
    let blocked = remove(&root, request(&release)).unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(blocked.blocked, Some("running"));
    assert!(model.is_file());

    assert!(
        select(&root, Running::default(), request(&release))
            .unwrap()
            .restart_required
    );
    deactivate(&root, Running::default(), request(&release)).unwrap();
    assert!(remove(&root, request(&release)).unwrap().storage_reclaimed);
    assert!(!path.exists());
    assert!(source.exists());
    let replayed = install(&Transfers::default(), &root, &review.token).unwrap();
    assert_eq!(
        serde_json::to_value(&release).unwrap(),
        serde_json::to_value(replayed).unwrap()
    );
    assert!(load_active(&root).unwrap().is_none());
    assert!(!path.exists());
}

fn pending_receipt(mut release: Installed, outcome: SourceOutcome) -> journal::Pending<Installed> {
    release.source_outcome = outcome;
    journal::Pending {
        selection: release.fingerprint.clone(),
        fingerprint: release.fingerprint.clone(),
        receipt: journal::Receipt {
            token: new_token().unwrap(),
            delete_original: true,
            result: release,
        },
    }
}

#[test]
fn startup_recovers_a_first_install_before_the_marker_and_keeps_the_archive() {
    let (root, _cleanup) = temp_root();
    let source = root.join("model.tar");
    archive(
        &source,
        &sample("interrupted-selection"),
        false,
        None,
        false,
    );
    let transfers = Transfers::default();
    let preview = preview(&transfers, &root, &source);
    let release = install(&transfers, &root, &preview.token).unwrap();
    let pending = pending_receipt(release, SourceOutcome::Retained);
    {
        let registry = Registry::open(&root, Family::Inference).unwrap();
        fs::remove_file(root.join(ACTIVE)).unwrap();
        journal::begin(&registry.directory, &pending).unwrap();
    }

    let (running, _lease) = load_active(&root).unwrap().unwrap();
    assert_eq!(running, root.join(DIRECTORY).join(&pending.selection));
    assert_eq!(
        fs::read_to_string(root.join(ACTIVE)).unwrap(),
        pending.selection
    );
    assert!(source.is_file());
    let recovered = import_receipt(&root, &pending.receipt.token)
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::to_value(recovered).unwrap(),
        serde_json::to_value(pending.receipt).unwrap()
    );
    assert!(!journal::has_pending(&root.join(DIRECTORY)).unwrap());
}

#[test]
fn model_receipt_probe_does_not_block_a_live_registry_and_recovers_uncertain_trash() {
    let (root, _cleanup) = temp_root();
    let source = root.join("model.tar");
    archive(&source, &sample("interrupted-trash"), true, None, false);
    let transfers = Transfers::default();
    let preview = preview(&transfers, &root, &source);
    let release = install(&transfers, &root, &preview.token).unwrap();
    let mut pending = pending_receipt(release, SourceOutcome::Retained);
    let registry = Registry::open(&root, Family::Inference).unwrap();
    journal::begin(&registry.directory, &pending).unwrap();
    pending.receipt.result.source_outcome = SourceOutcome::Unconfirmed;
    journal::update(&registry.directory, &pending).unwrap();

    let (send, receive) = channel();
    let probe_root = root.clone();
    let token = pending.receipt.token.clone();
    let probe = std::thread::spawn(move || {
        assert!(
            import_receipt(&probe_root, "unrelated-token")
                .unwrap()
                .is_none()
        );
        send.send(import_receipt(&probe_root, &token)).unwrap();
    });
    let busy = receive
        .recv_timeout(Duration::from_secs(2))
        .unwrap()
        .err()
        .unwrap();
    assert_eq!(busy.code, "busy");
    assert!(busy.retryable);
    probe.join().unwrap();
    assert!(journal::has_pending(&registry.directory).unwrap());
    // A concurrent fork can keep a copy of the descriptor until it execs.
    let inherited_lock = registry.lock.try_clone().unwrap();
    drop(registry);

    let recovered = import_receipt(&root, &pending.receipt.token)
        .unwrap()
        .unwrap();
    drop(inherited_lock);
    assert_eq!(
        serde_json::to_value(&recovered.result).unwrap()["sourceOutcome"],
        "unconfirmed"
    );
    assert_eq!(
        serde_json::to_value(recovered).unwrap(),
        serde_json::to_value(pending.receipt).unwrap()
    );
    assert!(source.is_file());
}

#[test]
fn recovery_preserves_the_selected_marker_when_pending_payload_no_longer_matches() {
    let (root, _cleanup) = temp_root();
    let source = root.join("model.tar");
    let transfers = Transfers::default();
    archive(&source, &sample("prior-model"), false, None, false);
    let prior = install(
        &transfers,
        &root,
        &preview(&transfers, &root, &source).token,
    )
    .unwrap();
    archive(&source, &sample("suspect-model"), false, None, false);
    let suspect = install(
        &transfers,
        &root,
        &preview(&transfers, &root, &source).token,
    )
    .unwrap();
    let pending = pending_receipt(suspect, SourceOutcome::Retained);
    {
        let registry = Registry::open(&root, Family::Inference).unwrap();
        registry.select(&prior.fingerprint, None).unwrap();
        let model = registry.directory.join(&pending.selection).join(MODEL);
        fs::set_permissions(&model, fs::Permissions::from_mode(0o600)).unwrap();
        let mut bytes = fs::read(&model).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(model, bytes).unwrap();
        journal::begin(&registry.directory, &pending).unwrap();
    }
    assert!(import_receipt(&root, &pending.receipt.token).is_err());
    assert_eq!(
        fs::read_to_string(root.join(ACTIVE)).unwrap(),
        prior.fingerprint
    );
    assert!(
        journal::read::<Installed>(&root.join(DIRECTORY), &pending.receipt.token)
            .unwrap()
            .is_none()
    );
    assert!(source.is_file());
}

#[test]
fn rejects_noncanonical_payloads_and_an_incompatible_abi() {
    let (root, _cleanup) = temp_root();
    let source = root.join("invalid.tar");
    let items = sample("qwen2.5-1.5b-instruct-q4_k_m");
    for extra in [
        Some(("inference/../outside", b'0', &b"outside"[..])),
        Some(("inference/extra", b'5', &b""[..])),
        Some(("inference/licenses", b'5', &b""[..])),
        Some(("inference/model.gguf", b'2', &b""[..])),
        Some(("inference/model.gguf", b'0', &b"duplicate"[..])),
        Some(("inference/SHA256SUMS", b'0', &b"not sums"[..])),
    ] {
        archive(&source, &items, true, extra, false);
        assert!(
            Staged::open(&root, &source, None, None).is_err(),
            "{extra:?}"
        );
    }
    archive(&source, &items, false, None, true);
    assert!(Staged::open(&root, &source, None, None).is_err());
    let mut wrong = items.clone();
    wrong.get_mut(MODEL).unwrap()[64] = b'x';
    archive(&source, &wrong, false, None, false);
    assert!(Staged::open(&root, &source, None, None).is_err());
    let mut wrong = items.clone();
    let runner = wrong.get_mut(RUNNER).unwrap();
    let position = runner
        .windows(7)
        .position(|bytes| bytes.starts_with(b"GLIBC_") && bytes[6].is_ascii_digit())
        .unwrap();
    runner[position + 6] = b'9';
    archive(&source, &wrong, false, None, false);
    assert_eq!(
        Staged::open(&root, &source, None, None).err().unwrap().code,
        "resource_incompatible"
    );

    let mut wrong = items.clone();
    wrong.get_mut(RUNNER).unwrap()[18] = 0;
    archive(&source, &wrong, false, None, false);
    assert!(Staged::open(&root, &source, None, None).is_err());
    assert!(!root.join(DIRECTORY).exists());
}

#[test]
fn changed_sources_cannot_replace_a_selected_release() {
    let (root, _cleanup) = temp_root();
    let first_path = root.join("first.tar");
    let replacement = root.join("replaced.tar");
    let transfers = Transfers::default();
    archive(&first_path, &sample("approved-first"), true, None, false);
    let first = install(
        &transfers,
        &root,
        &preview(&transfers, &root, &first_path).token,
    )
    .unwrap();
    archive(&replacement, &sample("approved-next"), false, None, false);
    let second = preview(&transfers, &root, &replacement);
    let held = root.join("held.tar");
    fs::rename(&replacement, &held).unwrap();
    fs::copy(&held, &replacement).unwrap();
    assert_eq!(
        install(&transfers, &root, &second.token)
            .err()
            .unwrap()
            .code,
        "resource_changed"
    );
    assert!(held.exists() && replacement.exists());
    assert_eq!(
        Registry::open(&root, Family::Inference)
            .unwrap()
            .active(None)
            .unwrap(),
        Some(first.fingerprint.clone())
    );

    let second = preview(&transfers, &root, &replacement);
    let mut changed = OpenOptions::new().write(true).open(&replacement).unwrap();
    changed.seek(SeekFrom::End(-1)).unwrap();
    changed.write_all(&[1]).unwrap();
    assert_eq!(
        install(&transfers, &root, &second.token)
            .err()
            .unwrap()
            .code,
        "resource_changed"
    );
    let fake = root.join("link.tar");
    symlink(first_path, &fake).unwrap();
    assert!(Staged::open(&root, &fake, None, None).is_err());
    assert_eq!(inventory(&root, None).unwrap().len(), 1);
}

#[test]
fn simultaneous_reinstalls_publish_one_content_addressed_release() {
    let (root, _cleanup) = temp_root();
    let file = root.join("choice.tar");
    archive(&file, &sample("concurrent"), true, None, false);
    let barrier = Arc::new(Barrier::new(2));
    let jobs = (0..2)
        .map(|_| {
            let root = root.clone();
            let file = file.clone();
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                let transfers = Transfers::default();
                let token = preview(&transfers, &root, &file).token;
                barrier.wait();
                install(&transfers, &root, &token).unwrap()
            })
        })
        .collect::<Vec<_>>();
    let results = jobs
        .into_iter()
        .map(|job| job.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(results[0].release_id, results[1].release_id);
    assert_ne!(results[0].already_installed, results[1].already_installed);
    assert_eq!(inventory(&root, None).unwrap().len(), 1);
}

#[test]
fn corrupt_selection_does_not_hide_models_or_allow_removal() {
    let (root, _cleanup) = temp_root();
    let transfers = Transfers::default();
    let source = root.join("model.tar");
    archive(&source, &sample("recoverable"), false, None, false);
    let release = install(
        &transfers,
        &root,
        &preview(&transfers, &root, &source).token,
    )
    .unwrap();
    fs::write(root.join(ACTIVE), "malformed").unwrap();
    let available = inventory(&root, None).unwrap();
    assert_eq!(available.len(), 1);
    assert!(!available[0].release.selected);
    assert!(!available[0].release.can_remove);
    assert!(remove(&root, request(&release)).is_err());
    select(&root, Running::default(), request(&release)).unwrap();
    assert_eq!(
        Registry::open(&root, Family::Inference)
            .unwrap()
            .active(None)
            .unwrap(),
        Some(release.fingerprint)
    );
}

fn speech_archive(path: &Path, language: &str, title: &str, corrupt: bool) {
    write_speech_archive(
        path,
        language,
        title,
        &[(speech::LEXICON, b"he h e\n")],
        corrupt,
    );
}

fn write_speech_archive(
    path: &Path,
    language: &str,
    title: &str,
    frontend: &[(&str, &[u8])],
    corrupt: bool,
) {
    let mut output = File::create(path).unwrap();
    let notice = format!(
        "{}\nTitle {title}\nLanguage {language}\n",
        speech::NOTICE_HEADER
    );
    let mut model = [0; 1024];
    model[..2].copy_from_slice(&[8, 7]);
    let files: [(&str, &[u8]); 4] = [
        (NOTICE, notice.as_bytes()),
        ("LICENSE.txt", b"fixture license"),
        (speech::MODEL, &model),
        (speech::TOKENS, b"h 1\ne 2\n"),
    ];
    let mut sums = String::new();
    for (name, bytes) in files.into_iter().chain(frontend.iter().copied()) {
        records(&mut output, &format!("speech/{name}"), b'0', bytes, false);
        let digest = if corrupt && name == speech::TOKENS {
            Sha256::digest(b"changed")
        } else {
            Sha256::digest(bytes)
        };
        sums.push_str(&format!("{digest:x}  {name}\n"));
    }
    records(
        &mut output,
        "speech/SHA256SUMS",
        b'0',
        sums.as_bytes(),
        false,
    );
    output.write_all(&[0; 1024]).unwrap();
}

#[test]
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn korean_neural_voice_requires_one_complete_frontend() {
    let (root, _cleanup) = temp_root();
    let transfers = Transfers::default();
    let path = root.join("vits-ko.tar");
    let complete = speech::ESPEAK_PAYLOADS
        .iter()
        .map(|&name| (name, b"eSpeak fixture".as_slice()))
        .collect::<Vec<_>>();
    let mut mixed = complete.clone();
    mixed.push((speech::LEXICON, b"he h e\n"));
    for (language, files) in [
        ("en", complete.as_slice()),
        ("ko", &complete[..complete.len() - 1]),
        ("ko", mixed.as_slice()),
    ] {
        write_speech_archive(&path, language, "Test voice", files, false);
        assert!(
            matches!(Staged::open(&root, &path, Some(Kind::SpeechModel), None),
            Err(error) if error.code == "invalid_pack")
        );
    }
    write_speech_archive(&path, "ko", "Test voice", &complete, false);
    let review = preview(&transfers, &root, &path);
    assert_eq!(review.language.as_deref(), Some("ko"));
    let installed = install(&transfers, &root, &review.token).unwrap();
    assert_eq!(review.estimated_installed_bytes, installed.installed_bytes);
    let (release, lease) = load_speech(&root, "ko").unwrap().unwrap();
    for (name, data) in &complete {
        assert_eq!(fs::read(release.join(name)).unwrap(), *data);
    }
    assert!(!release.join(speech::LEXICON).exists());
    drop(lease);
    let definition = release.join("espeak-ng-data/lang/ko");
    fs::remove_file(&definition).unwrap();
    fs::write(&definition, b"modified data").unwrap();
    assert!(load_speech(&root, "ko").is_err());
}

#[test]
fn detached_speech_copy_checks_model_family_and_language_before_installing() {
    let (root, _cleanup) = temp_root();
    let transfers = Transfers::default();
    let path = root.join("typologue-resource-import.archive");
    for (kind, language) in [
        (Kind::TranslationModel, None),
        (Kind::SpeechModel, Some("ja")),
    ] {
        speech_archive(&path, "en", "English voice", false);
        let result =
            transfers.stage_private_model(&root, &path, "voice.tar", Some(kind), language, None);
        assert!(matches!(result, Err(error) if error.code == "resource_wrong_model"));
        assert!(!path.exists());
    }

    speech_archive(&path, "en", "English voice", false);
    let ResourcePreview::Model(preview) = transfers
        .stage_private_model(&root, &path, "voice.tar", None, None, None)
        .unwrap()
    else {
        panic!("expected a speech model preview");
    };
    assert_eq!(preview.kind, Kind::SpeechModel);
    assert_eq!(preview.language.as_deref(), Some("en"));
    assert!(!path.exists());
    let release = install(&transfers, &root, &preview.token).unwrap();
    assert_eq!(release.kind, Kind::SpeechModel);
    assert_eq!(release.language.as_deref(), Some("en"));
}

#[test]
fn neural_voice_updates_preserve_language_and_exact_preview_identity() {
    let (root, _cleanup) = temp_root();
    let transfers = Transfers::default();
    let path = root.join("voice.tar");
    let import = |language: &str, title: &str| {
        speech_archive(&path, language, title, false);
        let preview = preview(&transfers, &root, &path);
        assert_eq!(preview.kind, Kind::SpeechModel);
        assert_eq!(preview.language.as_deref(), Some(language));
        assert_eq!(preview.direction, None);
        let release = install(&transfers, &root, &preview.token).unwrap();
        assert_eq!(release.language.as_deref(), Some(language));
        assert_eq!(release.installed_bytes, preview.estimated_installed_bytes);
        assert!(matches!(
            Transfers::default().completed_result(&root, Token { token: preview.token }).unwrap(),
            Some(ResourceInstalled::Model(result)) if result.release_id == release.release_id
        ));
        release
    };

    let first = import("en", "English voice");
    let japanese = import("ja", "Japanese voice");
    let (exact, lease) = speech_for_preview(&root, &request(&first), "en").unwrap();
    assert!(speech_for_preview(&root, &request(&first), "ja").is_err());
    let updated = import("en", "English voice updated");
    assert_eq!(exact.file_name().unwrap(), first.fingerprint.as_str());
    assert_eq!(
        load_speech(&root, "en")
            .unwrap()
            .unwrap()
            .0
            .file_name()
            .unwrap(),
        updated.fingerprint.as_str()
    );
    assert_eq!(
        load_speech(&root, "ja")
            .unwrap()
            .unwrap()
            .0
            .file_name()
            .unwrap(),
        japanese.fingerprint.as_str()
    );
    assert_eq!(
        remove(&root, request(&first)).unwrap().blocked,
        Some("running")
    );
    drop(lease);
    assert!(remove(&root, request(&first)).unwrap().storage_reclaimed);
    deactivate(&root, Running::default(), request(&updated)).unwrap();
    assert!(load_speech(&root, "en").unwrap().is_none());
    assert!(load_speech(&root, "ja").unwrap().is_some());
}

#[test]
fn neural_voice_archive_rejects_wrong_language_and_corrupt_payload() {
    let (root, _cleanup) = temp_root();
    let path = root.join("voice.tar");
    speech_archive(&path, "en", "English voice", false);
    assert_eq!(
        Staged::open(&root, &path, Some(Kind::SpeechModel), Some("ko"))
            .err()
            .unwrap()
            .code,
        "resource_wrong_model"
    );
    speech_archive(&path, "en", "English voice", true);
    assert_eq!(
        Staged::open(&root, &path, Some(Kind::SpeechModel), Some("en"))
            .err()
            .unwrap()
            .code,
        "invalid_pack"
    );
    assert!(!root.join("installed-speech").exists());
}

#[test]
fn neural_voice_probe_failure_keeps_the_selected_release() {
    let (root, _cleanup) = temp_root();
    let transfers = Transfers::default();
    let path = root.join("voice.tar");
    speech_archive(&path, "en", "Previously installed voice", false);
    let first = preview(&transfers, &root, &path);
    let installed = install(&transfers, &root, &first.token).unwrap();

    let runtime = root.join("speech");
    fs::create_dir(&runtime).unwrap();
    fs::copy("/bin/false", runtime.join("sherpa-onnx-offline-tts")).unwrap();
    speech_archive(&path, "en", "Voice with an invalid graph", false);
    let next = preview(&transfers, &root, &path);
    assert_eq!(
        install(&transfers, &root, &next.token).err().unwrap().code,
        "resource_incompatible"
    );
    assert_eq!(
        fs::read_to_string(root.join("active-speech-en")).unwrap(),
        installed.fingerprint
    );
    assert!(
        !root
            .join("installed-speech")
            .join(next.fingerprint)
            .exists()
    );
    assert!(path.is_file());
}
