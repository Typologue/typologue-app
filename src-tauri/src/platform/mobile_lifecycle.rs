use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

const PRESSURE_PAUSE: Duration = Duration::from_secs(5);

static BACKGROUNDED: AtomicBool = AtomicBool::new(false);
static GENERATION: AtomicU64 = AtomicU64::new(0);
static PRESSURE_UNTIL: Mutex<Option<Instant>> = Mutex::new(None);

pub(super) fn notify(event: i32) {
    match event {
        0 => BACKGROUNDED.store(false, Ordering::Release),
        1 => {
            BACKGROUNDED.store(true, Ordering::Release);
            GENERATION.fetch_add(1, Ordering::AcqRel);
        }
        2 => {
            if let Ok(mut until) = PRESSURE_UNTIL.lock() {
                *until = Some(Instant::now() + PRESSURE_PAUSE);
            }
            GENERATION.fetch_add(1, Ordering::AcqRel);
        }
        _ => (),
    }
}

pub(super) fn paused() -> bool {
    BACKGROUNDED.load(Ordering::Acquire)
        || PRESSURE_UNTIL
            .lock()
            .is_ok_and(|until| until.is_some_and(|until| Instant::now() < until))
}

#[cfg(typologue_mobile_inference)]
pub(super) fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

#[cfg(typologue_mobile_inference)]
pub(super) fn interrupted(generation_at_start: u64) -> bool {
    BACKGROUNDED.load(Ordering::Acquire) || generation() != generation_at_start
}

#[cfg(target_os = "ios")]
unsafe extern "C" {
    fn typologue_ios_watch_inference_lifecycle();
}

#[cfg(target_os = "ios")]
pub(super) fn watch_ios() {
    // The bridge installs process-wide observers once and forwards their notifications here.
    unsafe { typologue_ios_watch_inference_lifecycle() };
}

#[cfg(target_os = "ios")]
#[unsafe(no_mangle)]
extern "C" fn typologue_inference_lifecycle(event: i32) {
    notify(event);
}
