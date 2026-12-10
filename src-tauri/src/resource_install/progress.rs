use std::{
    io::{self, Read},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use serde::Serialize;

use crate::{Failure, Result};

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Stage {
    Staging,
    Verifying,
    Publishing,
    RemovingOriginal,
}

impl Stage {
    fn can_cancel(self) -> bool {
        matches!(self, Self::Staging | Self::Verifying)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub(super) stage: Stage,
    pub(super) bytes_read: u64,
    pub(super) total_bytes: u64,
    pub(super) can_cancel: bool,
}

pub(super) struct Work {
    stage: Mutex<Stage>,
    cancelled: AtomicBool,
    bytes_read: AtomicU64,
    total_bytes: u64,
}

impl Work {
    pub(super) fn new(total_bytes: u64) -> Self {
        Self {
            stage: Mutex::new(Stage::Staging),
            cancelled: AtomicBool::new(false),
            bytes_read: AtomicU64::new(0),
            total_bytes,
        }
    }

    pub(super) fn status(&self) -> Result<Status> {
        let stage = self.stage.lock().map_err(Failure::storage)?;
        Ok(Status {
            stage: *stage,
            bytes_read: self.bytes_read.load(Ordering::Relaxed),
            total_bytes: self.total_bytes,
            can_cancel: stage.can_cancel() && !self.is_cancelled(),
        })
    }

    pub(super) fn cancel(&self) -> Result<bool> {
        let stage = self.stage.lock().map_err(Failure::storage)?;
        Ok(stage.can_cancel() && !self.cancelled.swap(true, Ordering::Relaxed))
    }

    pub(super) fn advance(&self, next: Stage) -> Result<()> {
        let mut stage = self.stage.lock().map_err(Failure::storage)?;
        self.check_cancelled()?;
        *stage = next;
        Ok(())
    }

    pub(super) fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    pub(super) fn check_cancelled(&self) -> Result<()> {
        if self.is_cancelled() {
            Err(Failure::new(
                "resource_cancelled",
                false,
                "resource import was cancelled",
            ))
        } else {
            Ok(())
        }
    }
}

pub(super) struct Reader<'a, R> {
    source: R,
    work: Option<&'a Work>,
    pub(super) position: u64,
}

impl<'a, R> Reader<'a, R> {
    pub(super) fn new(source: R, work: Option<&'a Work>, position: u64) -> Self {
        Self {
            source,
            work,
            position,
        }
    }
}

impl<R: Read> Read for Reader<'_, R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if self.work.is_some_and(Work::is_cancelled) {
            return Err(io::Error::other("resource import cancelled"));
        }
        let read = self.source.read(bytes)?;
        self.position += read as u64;
        if read != 0
            && let Some(work) = self.work
        {
            work.bytes_read
                .fetch_max(self.position.min(work.total_bytes), Ordering::Relaxed);
        }
        Ok(read)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_report_archive_offsets_and_publication_prevents_cancellation() {
        let work = Work::new(12);
        let mut bytes = [0; 2];
        Reader::new(b"data".as_slice(), Some(&work), 4)
            .read_exact(&mut bytes)
            .unwrap();
        assert_eq!(work.status().unwrap().bytes_read, 6);
        Reader::new(b"data".as_slice(), Some(&work), 0)
            .read_exact(&mut bytes)
            .unwrap();
        assert_eq!(work.status().unwrap().bytes_read, 6);
        work.advance(Stage::Verifying).unwrap();
        assert!(work.status().unwrap().can_cancel);
        work.advance(Stage::Publishing).unwrap();
        assert!(!work.status().unwrap().can_cancel);
        assert!(!work.cancel().unwrap());
    }
}
