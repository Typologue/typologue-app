use std::{
    ffi::OsString,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
    time::Duration,
};

#[cfg(unix)]
use crate::platform::process::capture;
#[cfg(windows)]
use crate::platform::windows::translation_process::capture;
use crate::platform::{
    desktop::Scratch,
    wave::{MAX_WAVE_BYTES, normalize_wave},
};
#[cfg(unix)]
use crate::resource_install::inference;
use crate::{Failure, Result};

use super::{release, speech_error};

const TIMEOUT: Duration = Duration::from_secs(12);
const MAX_OUTPUT: usize = 64 * 1024;

pub(super) struct Runtime {
    runner: PathBuf,
    running: Mutex<()>,
}

impl Runtime {
    pub(super) fn discover(data: &Path) -> Option<Self> {
        Some(Self {
            runner: release::runner(data)?,
            running: Mutex::new(()),
        })
    }

    pub(super) fn render(&self, root: &Path, lease: Option<&File>, text: &str) -> Result<Vec<u8>> {
        let _guard = self
            .running
            .try_lock()
            .map_err(|_| Failure::busy("local neural speech is running"))?;
        render(&self.runner, root, lease, text)
    }
}

fn render(runner: &Path, root: &Path, lease: Option<&File>, text: &str) -> Result<Vec<u8>> {
    let scratch = Scratch::create().map_err(speech_error)?;
    let wave = scratch.0.join("speech.wav");
    let mut command = Command::new(runner);
    // The Windows capture waits for the process while the caller holds the lease.
    #[cfg(windows)]
    let _ = lease;
    #[cfg(unix)]
    if let Some(lease) = lease {
        inference::retain_child_lease(&mut command, lease);
    }
    command
        .args(["--num-threads=2", "--provider=cpu", "--print-args=false"])
        .arg(path_argument("--vits-model=", &root.join(release::MODEL)))
        .arg(path_argument("--vits-tokens=", &root.join(release::TOKENS)));
    let espeak = root.join(release::ESPEAK_DATA);
    if espeak.is_dir() {
        command.arg(path_argument("--vits-data-dir=", &espeak));
    } else {
        command.arg(path_argument(
            "--vits-lexicon=",
            &root.join(release::LEXICON),
        ));
    }
    command
        .arg(path_argument("--output-filename=", &wave))
        .arg("--")
        .arg(text);
    capture(command, None, MAX_OUTPUT, TIMEOUT).map_err(speech_error)?;
    let mut bytes = Vec::new();
    File::open(&wave)
        .map_err(speech_error)?
        .take(MAX_WAVE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(speech_error)?;
    normalize_wave(bytes).ok_or_else(|| speech_error("invalid neural speech waveform"))
}

fn path_argument(flag: &str, path: &Path) -> OsString {
    let mut argument = OsString::from(flag);
    argument.push(path);
    argument
}
