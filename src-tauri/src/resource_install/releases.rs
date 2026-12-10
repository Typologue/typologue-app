use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions, TryLockError},
    path::{Path, PathBuf},
};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use super::{
    DIRECTORY, Installed, InstalledPaths, SourceOutcome, Staging, active_keys, clear_active,
    installed_paths, journal, new_token, pack_paths, set_active, valid_id, validate,
};
use crate::{
    Failure, Result,
    pack::{Lesson, Pack},
};

const BUNDLED: &str = "bundled";
const INSTALLED: &str = "installed:";
const OVERRIDE: &str = "override";

pub(super) fn registry_lock(data: &Path) -> Result<File> {
    let file = registry_file(data)?;
    file.lock().map_err(Failure::storage)?;
    recover_import(data)?;
    Ok(file)
}

pub(super) fn try_registry_lock(data: &Path) -> Result<Option<File>> {
    let file = registry_file(data)?;
    match file.try_lock() {
        Ok(()) => {
            recover_import(data)?;
            Ok(Some(file))
        }
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(Failure::storage(error)),
    }
}

fn registry_file(data: &Path) -> Result<File> {
    let directory = data.join(DIRECTORY);
    fs::create_dir_all(&directory).map_err(Failure::storage)?;
    if !fs::symlink_metadata(&directory)
        .map_err(Failure::storage)?
        .is_dir()
    {
        return Err(Failure::invalid(
            "installed resource storage must be a directory",
        ));
    }
    lock_file(&directory.join(".registry-lock"))
}

fn recover_import(data: &Path) -> Result<()> {
    journal::recover(
        &data.join(DIRECTORY),
        |pending: &journal::Pending<Installed>| {
            let paths = release_paths(data, &pending.selection)?;
            let result = &pending.receipt.result;
            let valid_source = matches!(
                (pending.receipt.delete_original, result.source_outcome),
                (false, SourceOutcome::NotRequested)
                    | (true, SourceOutcome::Retained | SourceOutcome::Unconfirmed)
            );
            if paths.fingerprint != pending.fingerprint
                || paths.pack_id != result.pack_id
                || paths.revision != result.revision
                || !valid_source
                || !result.restart_required
            {
                return Err(Failure::storage("pending language pack release differs"));
            }
            let bytes = paths.files.iter().try_fold(0u64, |total, (path, _)| {
                Ok::<_, Failure>(total + fs::metadata(path).map_err(Failure::storage)?.len())
            })?;
            if bytes != result.installed_bytes {
                return Err(Failure::storage("pending language pack size differs"));
            }
            validate(&paths.root)?;
            set_active(data, &pending.selection)?;
            journal::sync_directory(data)
        },
    )
}

fn lock_file(path: &Path) -> Result<File> {
    OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(path)
        .map_err(Failure::storage)
}

fn lease_file(data: &Path, key: &str) -> Result<File> {
    lock_file(&data.join(DIRECTORY).join(format!(".lease-{key}")))
}

fn validate_key(key: &str) -> Result<()> {
    let Some((id, version)) = key.split_once('@') else {
        return Err(Failure::invalid("invalid resource release ID"));
    };
    if !valid_id(id)
        || !version
            .parse::<u32>()
            .is_ok_and(|value| value != 0 && value.to_string() == version)
    {
        return Err(Failure::invalid("invalid resource release ID"));
    }
    Ok(())
}

fn release_paths(data: &Path, key: &str) -> Result<InstalledPaths> {
    validate_key(key)?;
    let directory = data.join(DIRECTORY).join(key);
    if !fs::symlink_metadata(&directory)
        .map_err(Failure::storage)?
        .is_dir()
    {
        return Err(Failure::invalid(
            "resource release is outside the managed directory",
        ));
    }
    let paths = pack_paths(&directory)?;
    if paths.key != key {
        return Err(Failure::pack(
            "resource release identity does not match its directory",
        ));
    }
    Ok(paths)
}

pub struct Startup {
    pub bundle: PathBuf,
    #[allow(dead_code)]
    pub pack: PathBuf,
    pub packs: Vec<PathBuf>,
    overridden: bool,
    installed_keys: Vec<String>,
    _leases: Vec<File>,
}

impl Startup {
    pub fn bundled(bundle: &Path) -> Self {
        let packs = if bundle.join("manifest.json").is_file() {
            vec![bundle.to_owned()]
        } else {
            Pack::discover_all_in(bundle)
        };
        Self {
            bundle: bundle.to_owned(),
            pack: packs.first().cloned().unwrap_or_else(|| bundle.to_owned()),
            packs,
            overridden: false,
            installed_keys: Vec::new(),
            _leases: Vec::new(),
        }
    }

    #[cfg(feature = "desktop-shell")]
    pub fn installed(&self) -> bool {
        !self.installed_keys.is_empty() && !self.overridden
    }

    #[cfg(any(test, feature = "desktop-shell"))]
    pub fn discover(data: &Path, bundle: &Path, force_pack: Option<&Path>) -> Result<Self> {
        let _registry = registry_lock(data)?;
        let mut startup = Self::bundled(bundle);
        if let Some(path) = force_pack {
            startup.overridden = true;
            let canonical = path.canonicalize().map_err(Failure::pack)?;
            let discovered = Pack::discover_all_in(&canonical);
            startup.packs = if discovered.is_empty() {
                vec![canonical.clone()]
            } else {
                discovered
            };
            startup.pack = startup.packs[0].clone();
            let installs = data
                .join(DIRECTORY)
                .canonicalize()
                .map_err(Failure::storage)?;
            for pack_root in startup.packs.clone() {
                if pack_root.parent() == Some(installs.as_path()) {
                    let name = pack_root
                        .file_name()
                        .and_then(|item| item.to_str())
                        .unwrap_or_default();
                    let paths = release_paths(data, name)?;
                    startup.attach(data, paths.key)?;
                }
            }
        } else {
            let keys = active_keys(data)?;
            if !keys.is_empty() {
                startup.packs.clear();
                for key in keys {
                    let paths = release_paths(data, &key)?;
                    startup.packs.push(paths.root);
                    startup.attach(data, key)?;
                }
                startup.pack = startup.packs[0].clone();
            }
        }
        Ok(startup)
    }

    #[cfg(any(test, feature = "desktop-shell"))]
    fn attach(&mut self, data: &Path, key: String) -> Result<()> {
        let lease = lease_file(data, &key)?;
        lease.lock_shared().map_err(Failure::storage)?;
        self.installed_keys.push(key);
        self._leases.push(lease);
        Ok(())
    }

    fn running_ids(&self) -> BTreeSet<String> {
        if !self.installed_keys.is_empty() {
            self.installed_keys
                .iter()
                .map(|key| format!("{INSTALLED}{key}"))
                .collect()
        } else if self.overridden {
            BTreeSet::from([OVERRIDE.into()])
        } else {
            BTreeSet::from([BUNDLED.into()])
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    pub pack_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pack_kind: Option<String>,
    pub revision: u32,
    pub languages: Vec<String>,
    pub contents: Vec<&'static str>,
    pub fingerprint: String,
    pub origin: &'static str,
    pub running: bool,
    pub selected: bool,
    pub can_select: bool,
    pub can_remove: bool,
    pub installed_bytes: u64,
}

pub struct ReleaseFiles {
    pub entry_id: String,
    pub release: Release,
    pub root: PathBuf,
    pub files: Vec<(PathBuf, bool)>,
}

pub fn inventory(data: &Path, startup: &Startup) -> Result<Vec<ReleaseFiles>> {
    let _registry = registry_lock(data)?;
    inventory_locked(data, startup)
}

pub(super) fn inventory_locked(data: &Path, startup: &Startup) -> Result<Vec<ReleaseFiles>> {
    let running = startup.running_ids();
    let selected: BTreeSet<String> = match active_keys(data) {
        Ok(keys) if keys.is_empty() => BTreeSet::from([BUNDLED.into()]),
        Ok(keys) => keys
            .into_iter()
            .map(|key| format!("{INSTALLED}{key}"))
            .collect(),
        Err(error) => {
            eprintln!("read selected language pack: {error}");
            BTreeSet::new()
        }
    };
    let mut installed = installed_paths(data)?
        .into_iter()
        .map(|paths| (format!("{INSTALLED}{}", paths.key), "installed", paths))
        .collect::<Vec<_>>();
    if startup.bundle.join("manifest.json").is_file() {
        installed.insert(0, (BUNDLED.into(), BUNDLED, pack_paths(&startup.bundle)?));
    } else if !startup.overridden && startup.installed_keys.is_empty() {
        for (idx, pack_root) in startup.packs.iter().enumerate() {
            if pack_root.join("manifest.json").is_file()
                && !installed
                    .iter()
                    .any(|(_, _, files)| pack_root == &files.root)
            {
                let id = if idx == 0 {
                    BUNDLED.to_owned()
                } else {
                    format!("{BUNDLED}-{idx}")
                };
                installed.insert(idx, (id, BUNDLED, pack_paths(pack_root)?));
            }
        }
    }
    if running.contains(OVERRIDE) {
        for (idx, pack_root) in startup.packs.iter().enumerate() {
            if pack_root.join("manifest.json").is_file()
                && !installed
                    .iter()
                    .any(|(_, _, files)| pack_root == &files.root)
            {
                let id = if idx == 0 {
                    OVERRIDE.to_owned()
                } else {
                    format!("{OVERRIDE}-{idx}")
                };
                installed.insert(idx, (id, OVERRIDE, pack_paths(pack_root)?));
            }
        }
    }
    installed
        .into_iter()
        .map(|(entry_id, origin, paths)| {
            let is_running = running.contains(&entry_id)
                || ((running.contains(OVERRIDE) || running.contains(BUNDLED))
                    && startup.packs.iter().any(|root| root == &paths.root));
            let is_selected =
                selected.contains(&entry_id) || (selected.contains(BUNDLED) && origin == BUNDLED);
            let mut bytes = 0;
            for (path, _) in &paths.files {
                bytes += path.metadata().map_err(Failure::storage)?.len();
            }
            Ok(ReleaseFiles {
                release: Release {
                    pack_id: paths.pack_id,
                    pack_kind: paths.pack_kind,
                    revision: paths.revision,
                    languages: paths.languages,
                    contents: paths.contents,
                    fingerprint: paths.fingerprint,
                    origin,
                    running: is_running,
                    selected: is_selected,
                    installed_bytes: bytes,
                    can_select: !startup.overridden && !(is_running && is_selected),
                    can_remove: origin == "installed" && !is_running && !is_selected,
                },
                entry_id,
                root: paths.root,
                files: paths.files,
            })
        })
        .collect()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseRequest {
    release_id: String,
    fingerprint: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectionResult {
    restart_required: bool,
}

fn stale() -> Failure {
    Failure::new(
        "resource_changed",
        true,
        "the selected resource release changed",
    )
}

pub fn select(data: &Path, startup: &Startup, request: ReleaseRequest) -> Result<SelectionResult> {
    if startup.overridden {
        return Err(Failure::new(
            "resource_override",
            false,
            "startup uses an external pack override",
        ));
    }
    let _registry = registry_lock(data)?;
    let keys = request.release_id.strip_prefix(INSTALLED);
    let paths = match keys {
        Some(key) => release_paths(data, key)?,
        None if request.release_id == BUNDLED => pack_paths(&startup.bundle)?,
        _ => return Err(Failure::invalid("unknown resource release")),
    };
    if paths.fingerprint != request.fingerprint {
        return Err(stale());
    }
    validate(&paths.root)?;
    if let Some(key) = keys {
        set_active(data, key)?;
    } else {
        clear_active(data)?;
    }
    let next_selected: BTreeSet<String> = match active_keys(data)? {
        keys if keys.is_empty() => BTreeSet::from([BUNDLED.into()]),
        keys => keys
            .into_iter()
            .map(|key| format!("{INSTALLED}{key}"))
            .collect(),
    };
    Ok(SelectionResult {
        restart_required: startup.running_ids() != next_selected,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemovalResult {
    removed: bool,
    storage_reclaimed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    blocked: Option<&'static str>,
}

impl RemovalResult {
    fn blocked(reason: &'static str) -> Self {
        Self {
            removed: false,
            storage_reclaimed: false,
            blocked: Some(reason),
        }
    }
}

pub fn remove(
    data: &Path,
    startup: &Startup,
    db: &Connection,
    request: ReleaseRequest,
) -> Result<RemovalResult> {
    let key = request
        .release_id
        .strip_prefix(INSTALLED)
        .ok_or_else(|| Failure::invalid("only installed releases can be removed"))?;
    let _registry = registry_lock(data)?;
    let paths = release_paths(data, key)?;
    if paths.fingerprint != request.fingerprint {
        return Ok(RemovalResult::blocked("changed"));
    }
    if active_keys(data)
        .ok()
        .is_some_and(|keys| keys.iter().any(|active| active == key))
    {
        return Ok(RemovalResult::blocked("selected"));
    }
    if startup.installed_keys.iter().any(|running| running == key) {
        return Ok(RemovalResult::blocked("running"));
    }
    let lease = lease_file(data, key)?;
    match lease.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(RemovalResult::blocked("running")),
        Err(TryLockError::Error(error)) => return Err(Failure::storage(error)),
    }
    if has_pinned_content(data, startup, db, &paths)? {
        return Ok(RemovalResult::blocked("pinned"));
    }
    let retired = data
        .join(DIRECTORY)
        .join(format!(".removed-{}", new_token()?));
    fs::rename(&paths.root, &retired).map_err(Failure::storage)?;
    let mut cleanup = Staging(Some(retired.clone()));
    let storage_reclaimed = match fs::remove_dir_all(&retired) {
        Ok(()) => {
            cleanup.0 = None;
            true
        }
        Err(error) => {
            eprintln!("reclaim removed language pack: {error}");
            false
        }
    };
    Ok(RemovalResult {
        removed: true,
        storage_reclaimed,
        blocked: None,
    })
}

fn has_pinned_content(
    data: &Path,
    startup: &Startup,
    db: &Connection,
    paths: &InstalledPaths,
) -> Result<bool> {
    let mut query = db
        .prepare(
            "SELECT lesson, revision FROM checkpoints WHERE pack = ?1
              AND (json_type(value, '$.sessionId') IS NULL
                   OR json_extract(value, '$.sequence') > 0
                   OR json_type(value, '$.inputProfile') = 'object'
                   OR json_type(value, '$.latestMutation') = 'object')
         UNION SELECT work, revision FROM work_portions WHERE pack = ?1",
        )
        .map_err(Failure::storage)?;
    let mut references = BTreeSet::new();
    for result in query
        .query_map([&paths.pack_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?))
        })
        .map_err(Failure::storage)?
    {
        let (id, revision) = result.map_err(Failure::storage)?;
        let id = id.split_once("--").map_or(id.as_str(), |(work, _)| work);
        references.insert((id.to_owned(), revision));
    }
    if references.is_empty() {
        return Ok(false);
    }
    let requested = Pack::open(&paths.root)?;
    let mut needed = lessons(&requested)
        .filter(|lesson| references.contains(&(lesson.id.clone(), lesson.revision)))
        .collect::<Vec<_>>();
    if needed.is_empty() {
        return Ok(false);
    }
    let other = installed_paths(data)?
        .into_iter()
        .filter(|release| release.key != paths.key && release.pack_id == paths.pack_id)
        .map(|release| release.root);
    let alternatives: BTreeSet<_> = [startup.bundle.clone()]
        .into_iter()
        .chain(startup.packs.iter().cloned())
        .chain(other)
        .collect();
    for root in alternatives {
        if root
            .canonicalize()
            .ok()
            .as_ref()
            .is_none_or(|root| root == &paths.root)
        {
            continue;
        }
        let Ok(metadata) = pack_paths(&root) else {
            continue;
        };
        if metadata.pack_id != paths.pack_id {
            continue;
        }
        let Ok(pack) = Pack::open(&root) else {
            continue;
        };
        needed
            .retain(|original| !lessons(&pack).any(|replacement| same_plan(original, replacement)));
        if needed.is_empty() {
            return Ok(false);
        }
    }
    Ok(true)
}

fn lessons(pack: &Pack) -> impl Iterator<Item = &Lesson> {
    pack.lessons()
        .iter()
        .chain(pack.works().iter().map(|work| &work.lesson))
}

fn same_plan(left: &Lesson, right: &Lesson) -> bool {
    left.id == right.id
        && left.revision == right.revision
        && left.target == right.target
        && left.sentences.len() == right.sentences.len()
        && left.sentences.iter().zip(&right.sentences).all(|(a, b)| {
            a.text == b.text
                && a.units.len() == b.units.len()
                && a.units
                    .iter()
                    .zip(&b.units)
                    .all(|(a, b)| a.text == b.text && a.keys == b.keys)
        })
}

#[cfg(all(
    test,
    any(target_os = "linux", target_os = "macos", target_os = "windows")
))]
mod tests {
    use super::super::active_key;
    use super::*;
    use crate::Application;
    use serde_json::{Value, json};

    fn call(app: &Application, operation: &str, payload: Value) -> Value {
        app.dispatch(
            serde_json::from_value(json!({"operation": operation, "payload": payload})).unwrap(),
        )
        .unwrap()
    }

    fn copy_release(data: &Path, bundle: &Path, id: &str, revision: u32) -> String {
        let key = format!("{id}@{revision}");
        let root = data.join(DIRECTORY).join(&key);
        fs::create_dir_all(&root).unwrap();
        let mut manifest: Value =
            serde_json::from_slice(&fs::read(bundle.join("manifest.json")).unwrap()).unwrap();
        manifest["id"] = json!(id);
        manifest["revision"] = json!(revision);
        for entry in manifest["files"].as_array().unwrap() {
            let path = entry["path"].as_str().unwrap();
            let destination = root.join(path);
            fs::create_dir_all(destination.parent().unwrap()).unwrap();
            if fs::hard_link(bundle.join(path), &destination).is_err() {
                fs::copy(bundle.join(path), &destination).unwrap();
            }
        }
        fs::write(
            root.join("manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        key
    }

    fn row(app: &Application, id: &str) -> Value {
        call(app, "getStorageOverview", Value::Null)["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["id"] == id)
            .cloned()
            .unwrap_or(Value::Null)
    }

    fn request(app: &Application, id: &str) -> Value {
        json!({"releaseId": id, "fingerprint": row(app, id)["release"]["fingerprint"]})
    }

    #[test]
    fn selection_and_removal_keep_the_running_release_and_pinned_input() {
        let data =
            std::env::temp_dir().join(format!("typologue-releases-{}", new_token().unwrap()));
        let _cleanup = Staging(Some(data.clone()));
        let Some(bundle) = crate::optional_single_corpus_pack() else {
            return;
        };
        let original = Pack::open(&bundle).unwrap();
        let (id, revision) = original.identity();
        let key = copy_release(&data, &bundle, id, revision + 1);
        let managed = format!("installed:{key}");
        let unique = copy_release(&data, &bundle, "study-copy-only-test", 1);
        let unique_root = data.join(DIRECTORY).join(&unique);
        let unique_id = format!("installed:{unique}");

        let app = Application::open(&bundle, &data).unwrap();
        let scope = json!({"trackId": "ja-zh-CN", "lessonId": "soseki-cat-opening", "revision": 1});
        let progress = call(
            &app,
            "input",
            json!({"selection": scope, "sequence": 0, "key": "w"}),
        );
        let choose = request(&app, &managed);
        assert_eq!(
            call(&app, "selectResourceRelease", choose.clone())["restartRequired"],
            true
        );
        assert_eq!(row(&app, &managed)["release"]["selected"], true);
        assert_eq!(row(&app, "bundled")["release"]["running"], true);
        assert_eq!(
            call(&app, "removeResourceRelease", choose.clone())["blocked"],
            "selected"
        );

        let using_pack = Startup::discover(&data, &bundle, None).unwrap();
        assert_eq!(using_pack.pack.file_name().unwrap(), key.as_str());
        let expected = request(&app, "bundled");
        assert_eq!(
            call(&app, "selectResourceRelease", expected)["restartRequired"],
            false
        );
        assert!(active_key(&data).unwrap().is_none());
        assert_eq!(
            call(&app, "removeResourceRelease", choose.clone())["blocked"],
            "running"
        );
        drop(using_pack);
        let stale_request = json!({"releaseId": managed, "fingerprint": "stale"});
        assert_eq!(
            call(&app, "removeResourceRelease", stale_request)["blocked"],
            "changed"
        );
        assert_eq!(call(&app, "removeResourceRelease", choose)["removed"], true);
        assert!(row(&app, &managed).is_null());
        assert_eq!(
            call(&app, "open", scope.clone())["checkpoint"],
            progress["checkpoint"]
        );

        let sole = Application::open(&unique_root, &data).unwrap();
        call(
            &sole,
            "input",
            json!({"selection": scope, "sequence": 0, "key": "w"}),
        );
        drop(sole);
        let remove = request(&app, &unique_id);
        assert_eq!(
            call(&app, "removeResourceRelease", remove)["blocked"],
            "pinned"
        );
        assert!(unique_root.is_dir());
        assert!(bundle.join("manifest.json").is_file());
    }
}
