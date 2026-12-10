use serde::{Deserialize, Serialize};

use crate::{Application, Failure, FoundLesson, Result, pack::Unit, practice::Selection};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    selection: Selection,
    sentence: usize,
    units: [usize; 2],
}

#[derive(Serialize)]
pub(crate) struct Line {
    sentence: usize,
    text: String,
    highlighted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    speaker: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    span: Option<[String; 3]>,
}

impl Application {
    pub(crate) fn passage_context(&self, request: Request) -> Result<Vec<Line>> {
        let (_, found) = self.find(&request.selection)?;
        self.source_context(&found, request.sentence, Some(request.units), 5)
    }

    pub(crate) fn source_context(
        &self,
        found: &FoundLesson<'_>,
        local_sentence: usize,
        units: Option<[usize; 2]>,
        radius: usize,
    ) -> Result<Vec<Line>> {
        let lesson = found.view();
        let observed = lesson
            .sentences
            .get(local_sentence)
            .ok_or_else(|| Failure::invalid("invalid source sentence anchor"))?;
        if units.is_some_and(|[start, end]| start >= end || end > observed.units.len()) {
            return Err(Failure::invalid("invalid source unit range"));
        }
        let sentence = lesson.sentence_offset + local_sentence;
        let work = lesson
            .work_id
            .map(|id| self.find_work(id, lesson.target, lesson.revision))
            .transpose()?;
        let sentences = work
            .as_ref()
            .map_or(lesson.sentences, |work| work.view().sentences());
        if !sentences
            .get(sentence)
            .is_some_and(|line| line.text == observed.text)
        {
            return Err(Failure::missing("pinned source sentence"));
        }
        let first = sentence.saturating_sub(radius);
        let end = (sentence + radius + 1).min(sentences.len());
        Ok(sentences[first..end]
            .iter()
            .enumerate()
            .map(|(index, line)| {
                let index = first + index;
                let highlighted = index == sentence;
                let span = units
                    .filter(|_| highlighted)
                    .map(|[start, end]| {
                        let text = |units: &[Unit]| {
                            units
                                .iter()
                                .map(|unit| unit.text.as_str())
                                .collect::<String>()
                        };
                        [
                            text(&observed.units[..start]),
                            text(&observed.units[start..end]),
                            text(&observed.units[end..]),
                        ]
                    })
                    .filter(|parts| parts.concat() == line.text);
                Line {
                    sentence: index,
                    text: line.text.clone(),
                    highlighted,
                    speaker: line.speaker.clone(),
                    span,
                }
            })
            .collect())
    }
}
