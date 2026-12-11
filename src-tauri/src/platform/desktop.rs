use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use sha2::{Digest, Sha256};

use super::{
    Platform, pcm_wave, system_speech,
    warm_server::{self, WarmServer},
};
use crate::{Failure, Result, resource_install::inference};

struct Desktop {
    name: &'static str,
    runner: Option<(PathBuf, PathBuf)>,
    warm_server: Option<WarmServer>,
    decomposed_harness: bool,
    inference_leases: Vec<fs::File>,
    analysis_file_source: &'static str,
    threads: usize,
    inference: Mutex<()>,
    translator: Option<super::translation::LocalTranslator>,
    neural_speech: Option<super::sherpa::Sherpa>,
}

pub fn create(data: &Path, name: &'static str) -> Box<dyn Platform> {
    let executable = env::current_exe().ok();
    let completion = env::var_os("TYPOLOGUE_LLAMA_COMPLETION")
        .or_else(|| env::var_os("TYPOLOGUE_LLAMA_SERVER"))
        .map(PathBuf::from);
    let weights = env::var_os("TYPOLOGUE_MODEL").map(PathBuf::from);
    let override_paths = completion.is_some() || weights.is_some();
    let managed = if override_paths {
        None
    } else {
        match inference::load_active(data) {
            Ok(release) => release,
            Err(error) => {
                eprintln!("load active model companion: {error}");
                None
            }
        }
    };
    let using_managed = managed.is_some();
    let (runner, inference_leases) = if let Some((release, lease)) = managed {
        let bundled_runner = if cfg!(target_os = "linux") {
            companion_runner(&release)
        } else {
            release.join(inference::RUNNER)
        };
        let resolved_runner = if is_executable(&bundled_runner) {
            Some(bundled_runner)
        } else {
            discover_runner(data, executable.as_deref())
        };
        let weights_path = release.join("model.gguf");
        (resolved_runner.map(|eng| (eng, weights_path)), vec![lease])
    } else {
        let runner = discover(data, executable.as_deref(), completion, weights);
        match runner
            .as_ref()
            .map(|(engine, weights)| inference::lease_overridden_paths(data, engine, weights))
            .transpose()
        {
            Ok(leases) => (runner, leases.unwrap_or_default()),
            Err(error) => {
                eprintln!("lease inference files: {error}");
                (None, Vec::new())
            }
        }
    };
    let analysis_file_source = if override_paths {
        "override"
    } else if using_managed {
        "managed"
    } else if runner
        .as_ref()
        .is_some_and(|(runner, _)| runner.starts_with(data.join("inference")))
    {
        "profile"
    } else {
        "adjacent"
    };
    let auto_threads = std::thread::available_parallelism()
        .map(|n| (n.get() / 2).clamp(2, 6))
        .unwrap_or(2);
    let threads = env::var("TYPOLOGUE_INFERENCE_THREADS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|threads| (1..=8).contains(threads))
        .unwrap_or_else(|| {
            if runner
                .as_ref()
                .and_then(|(eng, _)| warm_server::discover_server_binary(eng))
                .is_some()
            {
                auto_threads
            } else {
                2
            }
        });
    let warm_server = runner.as_ref().and_then(|(eng, model)| {
        let bin = warm_server::discover_server_binary(eng)?;
        Some(WarmServer::new(bin, model.clone(), threads))
    });
    let decomposed_harness = warm_server.is_some()
        || env::var("TYPOLOGUE_LOCAL_HARNESS")
            .ok()
            .is_some_and(|v| v == "decomposed");
    Box::new(Desktop {
        name,
        runner,
        warm_server,
        decomposed_harness,
        inference_leases,
        analysis_file_source,
        threads,
        inference: Mutex::new(()),
        translator: super::translation::LocalTranslator::discover(data),
        neural_speech: super::sherpa::Sherpa::discover(data),
    })
}

fn discover(
    data: &Path,
    executable: Option<&Path>,
    engine: Option<PathBuf>,
    model: Option<PathBuf>,
) -> Option<(PathBuf, PathBuf)> {
    if let (Some(engine), Some(model)) = (&engine, &model) {
        return Some((engine.clone(), model.clone()));
    }
    let adjacent = executable.and_then(Path::parent);
    [Some(data), adjacent]
        .into_iter()
        .flatten()
        .map(|directory| {
            let inference = directory.join("inference");
            (
                engine
                    .clone()
                    .unwrap_or_else(|| companion_runner(&inference)),
                model
                    .clone()
                    .unwrap_or_else(|| inference.join("model.gguf")),
            )
        })
        .find(|(engine, model)| is_executable(engine) && model.is_file())
}

#[cfg(target_arch = "x86_64")]
const OPTIMIZED_RUNNER: &str = if cfg!(windows) {
    "llama-completion-avx2.exe"
} else {
    "llama-completion-avx2"
};

fn companion_runner(inference: &Path) -> PathBuf {
    #[cfg(target_arch = "x86_64")]
    {
        let optimized = inference.join(OPTIMIZED_RUNNER);
        if std::arch::is_x86_feature_detected!("avx2")
            && std::arch::is_x86_feature_detected!("bmi2")
            && std::arch::is_x86_feature_detected!("fma")
            && std::arch::is_x86_feature_detected!("f16c")
            && std::arch::is_x86_feature_detected!("sse4.2")
            && is_executable(&optimized)
        {
            return optimized;
        }
    }
    inference.join(inference::RUNNER)
}

fn discover_runner(data: &Path, executable: Option<&Path>) -> Option<PathBuf> {
    let server_name = if cfg!(windows) {
        "llama-server.exe"
    } else {
        "llama-server"
    };
    let mut dirs = vec![data.join("inference")];
    if let Some(parent) = executable.and_then(Path::parent) {
        dirs.push(parent.join("inference"));
        dirs.push(parent.to_path_buf());
    }
    if let Some(path_var) = env::var_os("PATH") {
        dirs.extend(env::split_paths(&path_var));
    }
    for dir in dirs {
        let server = dir.join(server_name);
        if is_executable(&server) {
            return Some(server);
        }
        let completion = companion_runner(&dir);
        if is_executable(&completion) {
            return Some(completion);
        }
    }
    None
}

fn is_executable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|metadata| metadata.is_file() && executable_metadata(path, &metadata))
}

#[cfg(unix)]
fn executable_metadata(_path: &Path, metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    metadata.mode() & 0o111 != 0
}

#[cfg(windows)]
fn executable_metadata(path: &Path, _metadata: &fs::Metadata) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
}

fn fingerprint_files(engine: &Path, model: &Path) -> Option<String> {
    let mut digest = Sha256::new();
    digest.update(b"typologue-llama-cli-v1");
    for input in [engine, model] {
        let path = input.canonicalize().ok()?;
        let metadata = path.metadata().ok()?;
        if !metadata.is_file() || (input == engine && !executable_metadata(&path, &metadata)) {
            return None;
        }
        let path = path.as_os_str().as_encoded_bytes();
        digest.update((path.len() as u64).to_le_bytes());
        digest.update(path);
        file_metadata(&mut digest, &metadata);
    }
    Some(format!("{:x}", digest.finalize()))
}

#[cfg(unix)]
fn file_metadata(digest: &mut Sha256, metadata: &fs::Metadata) {
    use std::os::unix::fs::MetadataExt;
    digest.update(metadata.dev().to_le_bytes());
    digest.update(metadata.ino().to_le_bytes());
    digest.update(metadata.len().to_le_bytes());
    digest.update(metadata.mtime().to_le_bytes());
    digest.update(metadata.mtime_nsec().to_le_bytes());
    digest.update(metadata.ctime().to_le_bytes());
    digest.update(metadata.ctime_nsec().to_le_bytes());
}

#[cfg(windows)]
fn file_metadata(digest: &mut Sha256, metadata: &fs::Metadata) {
    use std::os::windows::fs::MetadataExt;
    digest.update(metadata.file_size().to_le_bytes());
    digest.update(metadata.creation_time().to_le_bytes());
    digest.update(metadata.last_write_time().to_le_bytes());
}

impl Platform for Desktop {
    fn name(&self) -> &'static str {
        self.name
    }
    fn voice(&self, clip: Vec<u8>) -> Result<Vec<u8>> {
        pcm_wave(clip)
    }

    fn native_speech_provider(&self) -> Option<&'static str> {
        system_speech::system().map(|speech| speech.provider())
    }

    fn native_speech_available(&self, language: &str) -> bool {
        system_speech::system().is_some_and(|speech| speech.supports(language))
    }

    fn synthesize_speech(&self, language: &str, text: &str) -> Result<Vec<u8>> {
        system_speech::system()
            .ok_or_else(|| Failure::missing("local speech provider"))?
            .synthesize(language, text)
    }

    fn sentence_translator(&self) -> Option<&dyn crate::sentence_translation::Translator> {
        self.translator.as_ref().map(|translator| translator as &_)
    }

    fn neural_speech(&self) -> Option<&dyn crate::speech::Provider> {
        self.neural_speech.as_ref().map(|provider| provider as &_)
    }

    fn analysis_available(&self) -> bool {
        self.analysis_identity().is_some()
    }

    fn analysis_identity(&self) -> Option<String> {
        let (engine, model) = self.runner.as_ref()?;
        fingerprint_files(engine, model)
    }

    fn analysis_files(&self) -> Option<(&Path, &Path)> {
        self.runner
            .as_ref()
            .map(|(runner, model)| (runner.as_path(), model.as_path()))
    }

    fn analysis_file_source(&self) -> Option<&'static str> {
        self.runner.as_ref().map(|_| self.analysis_file_source)
    }

    fn analyze(&self, prompt: &str) -> Result<String> {
        self.run_analysis(prompt, None, 128, None)
    }

    fn analyze_with_grammar(&self, prompt: &str, grammar: &str) -> Result<String> {
        self.run_analysis(prompt, Some(grammar), 128, None)
    }

    fn analyze_with_grammar_timeout(
        &self,
        prompt: &str,
        grammar: &str,
        timeout: Duration,
    ) -> Result<String> {
        self.run_analysis(prompt, Some(grammar), 128, Some(timeout))
    }

    fn analyze_micro(&self, prompt: &str, grammar: &str, max_tokens: u32) -> Result<String> {
        self.run_analysis(prompt, Some(grammar), max_tokens, None)
    }

    fn supports_decomposed_harness(&self) -> bool {
        self.decomposed_harness
    }
}

impl Desktop {
    fn run_analysis(
        &self,
        prompt: &str,
        grammar: Option<&str>,
        max_tokens: u32,
        timeout: Option<Duration>,
    ) -> Result<String> {
        let (engine, model) = self
            .runner
            .as_ref()
            .ok_or_else(|| Failure::missing("local inference configuration"))?;
        let _guard = if grammar.is_some() && timeout.is_none() {
            self.inference.lock().map_err(Failure::inference)?
        } else {
            self.inference
                .try_lock()
                .map_err(|_| Failure::busy("local inference is running"))?
        };
        if let Some(warm) = &self.warm_server {
            return warm.generate(
                prompt,
                grammar,
                max_tokens,
                timeout.unwrap_or(Duration::from_secs(60)),
            );
        }
        let job = Scratch::create().map_err(Failure::inference)?;
        let engine = engine.canonicalize().map_err(Failure::inference)?;
        let model = model.canonicalize().map_err(Failure::inference)?;
        run_inference(
            (&engine, &model),
            &job.0,
            self.threads,
            prompt,
            grammar,
            timeout.unwrap_or(Duration::from_secs(60)),
            &self.inference_leases,
        )
    }
}

pub(super) struct Scratch(pub(super) PathBuf);

impl Scratch {
    pub(super) fn create() -> std::io::Result<Self> {
        static NEXT_JOB: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(std::io::Error::other)?
            .as_nanos();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = fs::DirBuilder::new();
            builder.mode(0o700);
            builder
        };
        #[cfg(windows)]
        let builder = fs::DirBuilder::new();
        for _ in 0..32 {
            let sequence = NEXT_JOB.fetch_add(1, Ordering::Relaxed);
            let path = env::temp_dir().join(format!(
                "typologue-job-{}-{stamp}-{sequence}",
                std::process::id()
            ));
            match builder.create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(std::io::Error::other(
            "unable to allocate scratch directory",
        ))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!("Unable to clean local job scratch directory: {error}");
        }
    }
}

pub(super) fn wait_for_child(mut child: Child, timeout: Duration) -> io::Result<ExitStatus> {
    let deadline = Instant::now() + timeout;
    let failure = loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break io::Error::new(io::ErrorKind::TimedOut, "local process timed out");
                }
                std::thread::sleep(left.min(Duration::from_millis(25)));
            }
            Err(error) => break error,
        }
    };
    if let Err(error) = child.kill()
        && !matches!(child.try_wait(), Ok(Some(_)))
    {
        return Err(error);
    }
    child.wait()?;
    Err(failure)
}

fn run_inference(
    runner: (&Path, &Path),
    directory: &Path,
    threads: usize,
    prompt: &str,
    grammar: Option<&str>,
    timeout: Duration,
    leases: &[fs::File],
) -> Result<String> {
    let (engine, model) = runner;
    let output = directory.join("output");
    let log = directory.join("stderr");
    let request = directory.join("prompt");
    fs::write(&request, prompt).map_err(Failure::inference)?;
    let mut command = Command::new(engine);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    for lease in leases {
        inference::retain_child_lease(&mut command, lease);
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let _ = leases;
    command
        .args(["--model"])
        .arg(model)
        .args(["--file"])
        .arg(&request)
        .args([
            "--ctx-size",
            "1024",
            "--n-predict",
            "128",
            "--threads",
            &threads.to_string(),
            "--gpu-layers",
            "0",
            "--temp",
            "0",
            "--no-display-prompt",
            "--no-conversation",
            "--no-warmup",
            "--simple-io",
        ]);
    if let Some(grammar) = grammar {
        let grammar_file = directory.join("grammar.gbnf");
        fs::write(&grammar_file, grammar).map_err(Failure::inference)?;
        command.arg("--grammar-file").arg(grammar_file);
    }
    let child = command
        .stdin(Stdio::null())
        .stdout(fs::File::create(&output).map_err(Failure::inference)?)
        .stderr(fs::File::create(&log).map_err(Failure::inference)?)
        .spawn()
        .map_err(Failure::inference)?;
    let status = wait_for_child(child, timeout).map_err(|error| {
        if error.kind() == io::ErrorKind::TimedOut {
            Failure::inference("local inference timed out")
        } else {
            Failure::inference(error)
        }
    })?;
    if !status.success() {
        let detail = fs::read_to_string(log).map_err(Failure::inference)?;
        return Err(Failure::inference(
            detail.lines().rev().take(3).collect::<Vec<_>>().join(" "),
        ));
    }
    let answer = fs::read_to_string(output).map_err(Failure::inference)?;
    let answer = answer.trim().trim_end_matches("[end of text]").trim();
    if answer.is_empty() {
        return Err(Failure::inference("model returned no text"));
    }
    Ok(answer.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_scratch_is_private_and_removed_after_use() {
        let first = Scratch::create().unwrap();
        let second = Scratch::create().unwrap();
        assert_ne!(first.0, second.0);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(first.0.metadata().unwrap().mode() & 0o077, 0);
        }
        fs::write(first.0.join("prompt"), "fixture").unwrap();
        let completed = first.0.clone();
        drop(first);
        assert!(!completed.exists());
        assert!(second.0.is_dir());
    }

    #[test]
    fn companion_discovery_prefers_user_data_and_fingerprints_updates() {
        let directory = Scratch::create().unwrap();
        let root = &directory.0;
        let data = root.join("data");
        let application = root.join("application");
        let executable = application.join("typologue");
        let make_companion = |directory: &Path| {
            let directory = directory.join("inference");
            fs::create_dir_all(&directory).unwrap();
            let runner = directory.join(inference::RUNNER);
            let model = directory.join("model.gguf");
            fs::write(&runner, "cli").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&runner, fs::Permissions::from_mode(0o755)).unwrap();
            }
            fs::write(&model, "weights").unwrap();
            (runner, model)
        };

        let portable = make_companion(&application);
        assert_eq!(
            discover(&data, Some(&executable), None, None),
            Some(portable.clone())
        );
        let installed = make_companion(&data);
        assert_eq!(
            discover(&data, Some(&executable), None, None),
            Some(installed.clone())
        );
        let first = fingerprint_files(&installed.0, &installed.1).unwrap();
        fs::write(&installed.1, "updated weights").unwrap();
        assert_ne!(
            fingerprint_files(&installed.0, &installed.1).unwrap(),
            first
        );
        assert_eq!(
            discover(&data, Some(&executable), Some(portable.0.clone()), None),
            Some((portable.0, installed.1))
        );
    }
}
