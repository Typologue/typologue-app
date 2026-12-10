use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};

use super::{Checkpoint, Edit, Selection};
use crate::{Failure, Result, pack::LessonView};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MutationAddress {
    #[serde(default, deserialize_with = "present_id")]
    session_id: Option<String>,
    #[serde(default, deserialize_with = "present_id")]
    mutation_id: Option<String>,
}

fn present_id<'de, D: Deserializer<'de>>(
    value: D,
) -> std::result::Result<Option<String>, D::Error> {
    String::deserialize(value).map(Some)
}

pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn scope(pack: &str, target: &str, lesson: &str, revision: u32) -> String {
    let mut digest = Sha256::new();
    digest.update(b"typologue-practice-checkpoint-v1");
    for part in [pack, target, lesson] {
        digest.update((part.len() as u64).to_le_bytes());
        digest.update(part.as_bytes());
    }
    digest.update(revision.to_le_bytes());
    format!("{:x}", digest.finalize())
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Operation {
    Input,
    Restart,
    RetrySentence,
    SkipWord,
    SavePracticeProgress,
}

impl From<Edit<'_>> for Operation {
    fn from(edit: Edit<'_>) -> Self {
        match edit {
            Edit::Key(_) => Self::Input,
            Edit::Restart => Self::Restart,
            Edit::RetrySentence => Self::RetrySentence,
            Edit::SkipWord => Self::SkipWord,
            Edit::SavePracticeProgress(_) => Self::SavePracticeProgress,
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct MutationReceipt {
    pub(crate) session_id: String,
    pub(crate) mutation_id: String,
    sequence: u64,
    scope: String,
    fingerprint: String,
    operation: Operation,
    pub(crate) rejected: bool,
}

impl MutationAddress {
    pub(crate) fn tracked(session_id: String, mutation_id: String) -> Self {
        Self {
            session_id: Some(session_id),
            mutation_id: Some(mutation_id),
        }
    }

    pub(crate) fn receipt(
        &self,
        pack: &str,
        lesson: &LessonView<'_>,
        selection: &Selection,
        sequence: u64,
        edit: Edit<'_>,
        elapsed_ms: u64,
    ) -> Result<Option<MutationReceipt>> {
        let (session_id, mutation_id) = match (&self.session_id, &self.mutation_id) {
            (None, None) => return Ok(None),
            (Some(session), Some(mutation)) if valid_id(session) && valid_id(mutation) => {
                (session, mutation)
            }
            _ => return Err(Failure::invalid("invalid practice session or mutation ID")),
        };
        let scope = scope(pack, lesson.target, &lesson.id, lesson.revision);
        let payload = serde_json::to_vec(&(
            &scope,
            &selection.track_id,
            session_id,
            mutation_id,
            sequence,
            edit,
            elapsed_ms,
        ))
        .map_err(Failure::storage)?;
        Ok(Some(MutationReceipt {
            session_id: session_id.clone(),
            mutation_id: mutation_id.clone(),
            sequence,
            scope,
            fingerprint: format!("{:x}", Sha256::digest(payload)),
            operation: edit.into(),
            rejected: false,
        }))
    }
}

impl MutationReceipt {
    pub(crate) fn matches(&self, request: &Self) -> Result<bool> {
        if self.mutation_id != request.mutation_id {
            return Ok(false);
        }
        if self.fingerprint != request.fingerprint
            || self.session_id != request.session_id
            || self.sequence != request.sequence
            || self.operation != request.operation
        {
            return Err(Failure::invalid("practice mutation payload changed"));
        }
        Ok(true)
    }

    pub(super) fn valid_for(&self, state: &Checkpoint) -> bool {
        let Some(active) = state.session_id.as_deref() else {
            return false;
        };
        if !valid_id(&self.session_id)
            || !valid_id(&self.mutation_id)
            || !valid_digest(&self.scope)
            || !valid_digest(&self.fingerprint)
        {
            return false;
        }
        let advanced = self.sequence.checked_add(1) == Some(state.sequence);
        if self.operation == Operation::Restart {
            return self.session_id != active
                && advanced
                && !self.rejected
                && state.accepted == 0
                && state.errors == 0
                && state.elapsed_ms == 0
                && state.typed.is_empty()
                && state.skipped.is_empty()
                && state.mistyped.is_empty()
                && state.mistake_counts.is_empty()
                && !state.sentence_retried;
        }
        if self.operation == Operation::SavePracticeProgress {
            return self.session_id == active && advanced;
        }
        self.session_id == active
            && (advanced || (state.sequence == self.sequence && state.complete && !self.rejected))
            && (!self.rejected || self.operation == Operation::Input)
    }

    pub(super) fn matches_scope(
        &self,
        pack: &str,
        target: &str,
        lesson: &str,
        revision: u32,
    ) -> bool {
        self.scope == scope(pack, target, lesson, revision)
    }
}
