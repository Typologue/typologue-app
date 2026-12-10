use std::{
    ffi::{CStr, CString, c_char, c_void},
    fs::File,
    path::{Path, PathBuf},
    ptr::{self, NonNull},
    sync::{
        Mutex, TryLockError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use sha2::{Digest, Sha256};

use super::{LocalInference, defer_inference, mobile_lifecycle};
use crate::{Failure, Result, resource_install::inference};

const OUTPUT_BYTES: usize = 16 * 1024;
const THREADS: i32 = 2;
const DEFAULT_IDLE_SECONDS: u64 = 30;
type AbortCallback = extern "C" fn(*mut c_void) -> bool;

unsafe extern "C" {
    fn typologue_gguf_version() -> *const c_char;
    fn typologue_gguf_load(
        path: *const c_char,
        threads: i32,
        should_abort: AbortCallback,
        user_data: *mut c_void,
    ) -> *mut c_void;
    fn typologue_gguf_free(model: *mut c_void);
    fn typologue_gguf_generate(
        model: *mut c_void,
        prompt: *const c_char,
        grammar: *const c_char,
        output: *mut c_char,
        capacity: usize,
        length: *mut usize,
        should_abort: AbortCallback,
        user_data: *mut c_void,
    ) -> i32;
}

struct Model(NonNull<c_void>);

// The bridge uses this opaque handle synchronously, under the resident mutex.
unsafe impl Send for Model {}

impl Drop for Model {
    fn drop(&mut self) {
        unsafe { typologue_gguf_free(self.0.as_ptr()) };
    }
}

struct Resident {
    model: Model,
    generation: u64,
    last_used: Instant,
}

struct Interrupt<'a> {
    stopped: &'a AtomicBool,
    generation: u64,
    deadline: Instant,
}

impl Interrupt<'_> {
    fn deferred(&self) -> bool {
        self.stopped.load(Ordering::Acquire) || mobile_lifecycle::interrupted(self.generation)
    }

    fn error(&self, operation: &str) -> Failure {
        if self.deferred() {
            defer_inference()
        } else if Instant::now() >= self.deadline {
            Failure::inference("local inference timed out")
        } else {
            Failure::inference(operation)
        }
    }
}

extern "C" fn should_abort(user_data: *mut c_void) -> bool {
    // Both native calls use this pointer only before returning.
    let interrupt = unsafe { &*user_data.cast::<Interrupt<'_>>() };
    interrupt.deferred() || Instant::now() >= interrupt.deadline
}

pub(super) struct MobileInference {
    weights: PathBuf,
    identity: String,
    idle: Duration,
    resident: Mutex<Option<Resident>>,
    stopped: AtomicBool,
    _lease: File,
}

impl MobileInference {
    pub(super) fn discover(data: &Path) -> Option<Self> {
        let (root, lease) = match inference::load_active(data) {
            Ok(selected) => selected?,
            Err(error) => {
                eprintln!("load selected local model: {error}");
                return None;
            }
        };
        let release = root.file_name()?.to_str()?;
        // The native version is a static, NUL-terminated ABI identifier.
        let version = NonNull::new(unsafe { typologue_gguf_version() }.cast_mut())?;
        let version = unsafe { CStr::from_ptr(version.as_ptr()) };
        let mut identity = Sha256::new();
        identity.update(b"typologue-linked-llama-v1\0");
        identity.update(version.to_bytes_with_nul());
        identity.update(release.as_bytes());
        let idle = std::env::var("TYPOLOGUE_INFERENCE_IDLE_SECONDS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|seconds| *seconds <= 300)
            .unwrap_or(DEFAULT_IDLE_SECONDS);
        Some(Self {
            weights: root.join("model.gguf"),
            identity: format!("{:x}", identity.finalize()),
            idle: Duration::from_secs(idle),
            resident: Mutex::new(None),
            stopped: AtomicBool::new(false),
            _lease: lease,
        })
    }

    fn evict(&self, resident: &mut Option<Resident>) {
        if resident.as_ref().is_some_and(|loaded| {
            loaded.generation != mobile_lifecycle::generation()
                || self.stopped.load(Ordering::Acquire)
                || loaded.last_used.elapsed() >= self.idle
        }) {
            resident.take();
        }
    }
}

impl LocalInference for MobileInference {
    fn identity(&self) -> &str {
        &self.identity
    }

    fn weights(&self) -> &Path {
        &self.weights
    }

    fn generate(&self, prompt: &str, grammar: Option<&str>, timeout: Duration) -> Result<String> {
        let interrupt = Interrupt {
            stopped: &self.stopped,
            generation: mobile_lifecycle::generation(),
            deadline: Instant::now() + timeout,
        };
        if self.paused() {
            return Err(defer_inference());
        }
        let prompt = CString::new(prompt).map_err(Failure::invalid)?;
        let grammar = grammar
            .map(CString::new)
            .transpose()
            .map_err(Failure::invalid)?;
        let mut resident = self.resident.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock if grammar.is_some() => defer_inference(),
            TryLockError::WouldBlock => Failure::busy("local inference is already running"),
            TryLockError::Poisoned(_) => Failure::storage("local inference worker stopped"),
        })?;
        self.evict(&mut resident);
        if interrupt.deferred() {
            return Err(defer_inference());
        }
        let user_data = ptr::from_ref(&interrupt).cast_mut().cast();
        if resident.is_none() {
            let weights = CString::new(self.weights.as_os_str().as_encoded_bytes())
                .map_err(Failure::invalid)?;
            let model =
                unsafe { typologue_gguf_load(weights.as_ptr(), THREADS, should_abort, user_data) };
            let model = NonNull::new(model)
                .map(Model)
                .ok_or_else(|| interrupt.error("cannot load the selected GGUF model"))?;
            *resident = Some(Resident {
                model,
                generation: interrupt.generation,
                last_used: Instant::now(),
            });
        }
        let loaded = resident.as_mut().expect("loaded local model");
        let mut output = vec![0; OUTPUT_BYTES];
        let mut length = 0;
        let status = unsafe {
            typologue_gguf_generate(
                loaded.model.0.as_ptr(),
                prompt.as_ptr(),
                grammar
                    .as_ref()
                    .map_or(ptr::null(), |grammar| grammar.as_ptr()),
                output.as_mut_ptr().cast(),
                output.len(),
                &mut length,
                should_abort,
                user_data,
            )
        };
        loaded.last_used = Instant::now();
        let result = if status == 0 && !interrupt.deferred() && (1..=output.len()).contains(&length)
        {
            output.truncate(length);
            String::from_utf8(output).map_err(Failure::inference)
        } else {
            Err(interrupt.error("local model did not return valid text"))
        };
        self.evict(&mut resident);
        result
    }

    fn paused(&self) -> bool {
        self.stopped.load(Ordering::Acquire) || mobile_lifecycle::paused()
    }

    fn maintain(&self) {
        if let Ok(mut resident) = self.resident.try_lock() {
            self.evict(&mut resident);
        }
    }

    fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
    }
}
