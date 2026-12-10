use super::*;
use crate::resource_install::{Staging, new_token, process};
use serde_json::json;
use std::{env, fs, path::PathBuf};

fn temporary() -> (PathBuf, Staging) {
    let path = env::temp_dir().join(format!(
        "typologue-exchange-estimate-{}",
        new_token().unwrap()
    ));
    fs::create_dir(&path).unwrap();
    (path.clone(), Staging(Some(path)))
}

fn manifest(rows: usize, data: &[u8]) -> Manifest {
    Manifest::parse(&serde_json::to_vec(&json!({
        "format": FORMAT,
        "exchangeVersion": 1,
        "id": "estimate",
        "revision": 1,
        "tracks": [
            {"id":"ko-en","target":"ko","reference":"en"},
            {"id":"ko-ja","target":"ko","reference":"ja"},
            {"id":"ko-zh-CN","target":"ko","reference":"zh-CN"}
        ],
        "sources": {"editorial": {"name":"Test source","license":"Original","url":"","terms":""}},
        "files": [
            {"kind":"curriculum","path":"lessons.json","bytes":2,"sha256":"0".repeat(64)}
        ],
        "datasets": [{
            "id":"dictionary-senses", "path":"dictionary.jsonl", "schemaVersion":1,
            "entryCount":rows, "bytes":data.len(), "sha256":format!("{:x}", Sha256::digest(data))
        }]
    })).unwrap()).unwrap()
}

fn dataset(rows: u64) -> Vec<u8> {
    let mut data = Vec::new();
    for ordinal in 0..rows {
        let index = ordinal / 3;
        let reference = ["en", "ja", "zh-CN"][ordinal as usize % 3];
        let width = (38 + 70 * (8 * ordinal / rows)) as usize;
        // Three references share one written form and source locator. The
        // longer definitions are grouped together to exercise sampling spread.
        serde_json::to_writer(
            &mut data,
            &json!({
                "target":"ko", "reference":reference,
                "form":format!("form {index:06}"), "headword":format!("form {index:06}"),
                "reading":format!("reading {index:06}"), "gloss":"a".repeat(width),
                "source":"editorial", "entry":format!("sense-{index:06}"),
                "locator":format!("editorial:sense-{index:06}"), "rank":0,
            }),
        )
        .unwrap();
        data.push(b'\n');
    }
    data
}

#[test]
fn exact_preview_measures_the_compiled_pages_for_small_inputs() {
    let data = dataset(900);
    let manifest = manifest(900, &data);
    let (root, _cleanup) = temporary();
    let preview = process_dictionary(&manifest, &mut data.as_slice(), None)
        .unwrap()
        .estimate;
    let committed = process_dictionary(&manifest, &mut data.as_slice(), Some(&root)).unwrap();
    let actual = committed.payload.unwrap().bytes;
    assert_eq!((preview.minimum, preview.maximum), (actual, actual));
    assert_eq!(preview.peak, manifest.upper_dictionary_bytes() * 3);
}

#[test]
fn sampled_preview_builds_uniform_windows_and_bounds_a_varied_dictionary() {
    let count = EXACT_ROWS + 5000;
    let data = dataset(count);
    let manifest = manifest(count as usize, &data);
    let mut sample = DictionarySample::new(manifest.dataset());
    let lower = read_dictionary(
        &manifest,
        &mut data.as_slice(),
        |ordinal, bytes, row, search| {
            sample.collect(ordinal, bytes, row, search);
            Ok(())
        },
    )
    .unwrap();
    assert!(!sample.exact);
    assert!(!sample.over_budget);
    assert_eq!(sample.rows.len(), SAMPLE_WINDOWS * WINDOW_ROWS as usize);
    assert!(sample.window_bytes.iter().all(|bytes| *bytes > 0));
    let (minimum, maximum) = sample
        .measure(lower, manifest.upper_dictionary_bytes())
        .unwrap()
        .unwrap();
    let (root, _cleanup) = temporary();
    let actual = process_dictionary(&manifest, &mut data.as_slice(), Some(&root))
        .unwrap()
        .payload
        .unwrap()
        .bytes;
    assert!(
        (minimum..=maximum).contains(&actual),
        "{minimum}..={maximum}, actual {actual}"
    );
    assert!(maximum - minimum < actual * 3 / 4);
    assert!(maximum < manifest.upper_dictionary_bytes() / 2);
}

#[test]
fn preview_keeps_its_validation_scope_when_measurement_cannot_compile_rows() {
    let one = dataset(1);
    let mut data = one.clone();
    data.extend(one);
    let manifest = manifest(2, &data);
    let size = process_dictionary(&manifest, &mut data.as_slice(), None)
        .unwrap()
        .estimate;
    assert_eq!(size.maximum, manifest.upper_dictionary_bytes());
    let (root, _cleanup) = temporary();
    assert!(process_dictionary(&manifest, &mut data.as_slice(), Some(&root)).is_err());
}

#[test]
#[ignore = "requires a real starter exchange archive in TYPOLOGUE_EXCHANGE_ESTIMATE_PACK"]
fn real_starter_exchange_preview_matches_the_compiled_installation() {
    let path =
        PathBuf::from(env::var_os("TYPOLOGUE_EXCHANGE_ESTIMATE_PACK").expect("archive path"));
    let mut archive = File::open(path).unwrap();
    let length = archive.metadata().unwrap().len();
    let started = std::time::Instant::now();
    let preview = process(&mut archive, length, None, None)
        .unwrap()
        .estimate
        .unwrap();
    let elapsed = started.elapsed();
    let (root, _cleanup) = temporary();
    let actual = process(&mut archive, length, Some(&root), None)
        .unwrap()
        .bytes;
    assert!((preview.minimum..=preview.maximum).contains(&actual));
    assert!(preview.maximum - preview.minimum < actual / 5);
    println!(
        "starter preview {}..={} bytes, actual {} bytes, peak {} bytes, preview {:?}",
        preview.minimum, preview.maximum, actual, preview.peak, elapsed
    );
}
