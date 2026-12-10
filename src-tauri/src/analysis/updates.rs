use std::{
    collections::VecDeque,
    sync::{
        Condvar, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use crate::{Failure, Result};

const CAPACITY: usize = 64;
const PORTION_WATCH_CAPACITY: usize = 64;
const OVERVIEW_WAIT: Duration = Duration::from_millis(750);
const SENTENCE_WAIT: Duration = Duration::from_secs(3);
static NEXT_STREAM: AtomicU64 = AtomicU64::new(1);

pub(super) struct Updates {
    stream: String,
    state: Mutex<Buffer>,
    available: Condvar,
}

#[derive(Default)]
struct Buffer {
    last_sequence: u64,
    events: VecDeque<Event>,
    last_task_id: u64,
    portion_watches: VecDeque<PortionWatch>,
}

struct PortionWatch {
    task: PortionTask,
    article_id: String,
    jobs: Vec<String>,
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct PortionTask {
    view_id: String,
    task_id: u64,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Cursor {
    article_id: String,
    sequence: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    job: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    portion: Option<PortionTask>,
}

struct Event {
    article_id: String,
    sequence: u64,
    job: Option<String>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Update {
    sequence: u64,
    changed: bool,
    reset: bool,
}

impl Buffer {
    fn read(&self, after: &Cursor, stream: &str) -> Update {
        let expired = after.portion.as_ref().is_some_and(|task| {
            !self.portion_watches.iter().any(|watch| {
                watch.task == *task
                    && watch.article_id == after.article_id
                    && after
                        .job
                        .as_ref()
                        .is_some_and(|job| watch.jobs.contains(job))
            })
        });
        let reset = expired
            || after
                .stream
                .as_deref()
                .is_some_and(|requested| requested != stream)
            || after.sequence > self.last_sequence
            || self
                .events
                .front()
                .is_some_and(|first| after.sequence < first.sequence.saturating_sub(1));
        Update {
            sequence: self.last_sequence,
            changed: !expired
                && self.events.iter().any(|event| {
                    event.sequence > after.sequence
                        && event.article_id == after.article_id
                        && event.job == after.job
                }),
            reset,
        }
    }
}

impl Default for Updates {
    fn default() -> Self {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let process = std::process::id();
        let instance = NEXT_STREAM.fetch_add(1, Ordering::Relaxed);
        Self {
            stream: format!("{process}-{}-{instance}", time.as_nanos()),
            state: Mutex::default(),
            available: Condvar::new(),
        }
    }
}

impl Updates {
    pub(super) fn cursor(&self, article_id: &str) -> Result<Cursor> {
        self.snapshot(article_id, None)
    }

    pub(super) fn sentence_cursor(&self, article_id: &str, job: &str) -> Result<Cursor> {
        self.snapshot(article_id, Some(job))
    }

    fn snapshot(&self, article_id: &str, job: Option<&str>) -> Result<Cursor> {
        let state = self.state.lock().map_err(Failure::storage)?;
        Ok(Cursor {
            article_id: article_id.into(),
            sequence: state.last_sequence,
            job: job.map(str::to_owned),
            stream: job.map(|_| self.stream.clone()),
            portion: None,
        })
    }

    pub(super) fn watch_portion<'a>(
        &self,
        view: &str,
        cursors: impl Iterator<Item = &'a mut Cursor>,
    ) -> Result<Option<u64>> {
        let mut state = self.state.lock().map_err(Failure::storage)?;
        state
            .portion_watches
            .retain(|watch| watch.task.view_id != view);
        let mut cursors = cursors.peekable();
        let task_id = if let Some(first) = cursors.peek() {
            state.last_task_id += 1;
            let task = PortionTask {
                view_id: view.into(),
                task_id: state.last_task_id,
            };
            let article_id = first.article_id.clone();
            let mut jobs = Vec::new();
            for cursor in cursors {
                jobs.extend(cursor.job.iter().cloned());
                cursor.portion = Some(task.clone());
            }
            if state.portion_watches.len() == PORTION_WATCH_CAPACITY {
                state.portion_watches.pop_front();
            }
            let task_id = task.task_id;
            state.portion_watches.push_back(PortionWatch {
                task,
                article_id,
                jobs,
            });
            Some(task_id)
        } else {
            None
        };
        self.available.notify_all();
        Ok(task_id)
    }

    pub(super) fn overview_changed(&self, article_id: &str) -> Result<()> {
        self.publish(article_id, None)
    }

    pub(super) fn sentence_finished(&self, article_id: &str, job: &str) -> Result<()> {
        self.publish(article_id, Some(job))
    }

    fn publish(&self, article_id: &str, job: Option<&str>) -> Result<()> {
        let mut state = self.state.lock().map_err(Failure::storage)?;
        state.last_sequence += 1;
        let sequence = state.last_sequence;
        if state.events.len() == CAPACITY {
            state.events.pop_front();
        }
        state.events.push_back(Event {
            article_id: article_id.into(),
            sequence,
            job: job.map(str::to_owned),
        });
        self.available.notify_all();
        Ok(())
    }

    pub(super) fn wait(&self, after: &Cursor) -> Result<Update> {
        if after.article_id.is_empty()
            || after.article_id.len() > 256
            || after.job.as_ref().is_some_and(|job| {
                job.len() != 64 || !job.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
            || after
                .stream
                .as_ref()
                .is_some_and(|stream| stream.len() > 128)
        {
            return Err(Failure::invalid("invalid analysis cursor"));
        }
        let timeout = if after.job.is_some() {
            SENTENCE_WAIT
        } else {
            OVERVIEW_WAIT
        };
        let state = self.state.lock().map_err(Failure::storage)?;
        let (state, _) = self
            .available
            .wait_timeout_while(state, timeout, |buffer| {
                let change = buffer.read(after, &self.stream);
                !change.changed && !change.reset
            })
            .map_err(Failure::storage)?;
        Ok(state.read(after, &self.stream))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replays_overview_changes_and_resets_an_expired_cursor() {
        let updates = Updates::default();
        let first = updates.cursor("first").unwrap();
        updates.overview_changed("another").unwrap();
        updates.overview_changed("first").unwrap();
        let change = updates.wait(&first).unwrap();
        assert!(change.changed);
        assert!(!change.reset);
        assert_eq!(change.sequence, 2);
        for _ in 0..CAPACITY {
            updates.overview_changed("another").unwrap();
        }
        let reset = updates.wait(&first).unwrap();
        assert!(reset.reset);
        assert!(!reset.changed);
        assert_eq!(reset.sequence, CAPACITY as u64 + 2);
    }

    #[test]
    fn sentence_cursors_filter_exact_jobs_and_reset_after_restart() {
        let updates = Updates::default();
        let job = "1".repeat(64);
        let another = "2".repeat(64);
        let pending = updates.sentence_cursor("article", &job).unwrap();
        let overview = updates.cursor("article").unwrap();
        updates.overview_changed("article").unwrap();
        updates.sentence_finished("other-article", &job).unwrap();
        updates.sentence_finished("article", &another).unwrap();
        {
            let buffer = updates.state.lock().unwrap();
            assert!(!buffer.read(&pending, &updates.stream).changed);
            assert!(buffer.read(&overview, &updates.stream).changed);
        }
        updates.sentence_finished("article", &job).unwrap();
        assert!(updates.wait(&pending).unwrap().changed);
        let restarted = Updates::default();
        let result = restarted.wait(&pending).unwrap();
        assert!(result.reset);
        assert!(!result.changed);
    }
}
