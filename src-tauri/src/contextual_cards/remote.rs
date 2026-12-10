use serde_json::{Value, json};

use super::*;
use crate::remote_llm::RemoteRoute;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Notes {
    word_selections: Vec<WordSelection>,
    grammar_notes: Vec<GrammarNote>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WordSelection {
    unit_index: usize,
    entry_id: String,
    note: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GrammarNote {
    anchor_start: usize,
    anchor_end: usize,
    construction_id: Option<String>,
    form: String,
    explanation: String,
}

impl Candidate {
    fn construction(&self) -> (Option<&str>, &str) {
        match &self.catalog_form {
            Some(form) => (Some(&self.identity.entry), form),
            None => (None, &self.identity.entry),
        }
    }

    fn remote_evidence(&self) -> Value {
        match self.kind {
            CandidateKind::Word => json!({
                "kind": "word",
                "unitIndex": self.span[0],
                "surface": self.surface,
                "entryId": self.identity.entry,
                "gloss": self.evidence
            }),
            CandidateKind::Grammar => {
                let (construction_id, form) = self.construction();
                json!({
                    "kind": "grammar",
                    "anchorStart": self.span[0],
                    "anchorEnd": self.span[1],
                    "constructionId": construction_id,
                    "form": form,
                    "surface": self.surface,
                    "explanation": self.evidence
                })
            }
        }
    }

    fn card(&self, note: String) -> GeneratedCard {
        GeneratedCard {
            id: self.id,
            span: self.span,
            note: (!note.is_empty()).then_some(note),
        }
    }
}

impl ModelInput {
    pub(crate) fn remote(
        &self,
        route: &RemoteRoute,
        source: &str,
        reference: &str,
    ) -> Result<Overlay> {
        let response = route.call(&json!({
            "sourceLanguage": source,
            "targetLanguage": reference,
            "sentence": self.sentence,
            "candidates": self.candidates.iter().map(Candidate::remote_evidence).collect::<Vec<_>>()
        }))?;
        self.remote_notes(response, reference)
    }

    fn remote_notes(&self, response: Value, language: &str) -> Result<Overlay> {
        let notes: Notes = serde_json::from_value(response).map_err(Failure::inference)?;
        let mut cards = Vec::new();
        for word in notes.word_selections {
            let mut matches = self.candidates.iter().filter(|candidate| {
                matches!(candidate.kind, CandidateKind::Word)
                    && candidate.span[0] == word.unit_index
                    && candidate.identity.entry == word.entry_id
            });
            let candidate = matches
                .next()
                .filter(|_| matches.next().is_none())
                .ok_or_else(|| Failure::inference("invalid remote word selection"))?;
            cards.push(candidate.card(word.note));
        }
        for note in notes.grammar_notes {
            let candidate = self
                .candidates
                .iter()
                .find(|candidate| {
                    matches!(candidate.kind, CandidateKind::Grammar)
                        && candidate.span == [note.anchor_start, note.anchor_end]
                        && candidate.construction()
                            == (note.construction_id.as_deref(), note.form.as_str())
                })
                .ok_or_else(|| {
                    Failure::inference("invalid remote grammar anchor or construction")
                })?;
            cards.push(candidate.card(note.explanation));
        }
        self.validated_remote(Overlay { cards }, language)
    }

    pub(crate) fn validated_remote(&self, overlay: Overlay, language: &str) -> Result<Overlay> {
        self.validated_cards(overlay, language, self.candidates.len())
    }
}
