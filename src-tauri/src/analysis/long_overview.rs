use std::{
    collections::{HashMap, VecDeque},
    ops::Range,
    sync::{Arc, Mutex},
};

use rusqlite::Connection;
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::{
    Job, JobKey, NUMERAL_INSTRUCTION, PassageLine, Rebuild, State, Task, TextOutput, Updates,
    cache, canceled, dialogue, echoes_serialized_passage, evidence_alternatives, read_output,
    run_job, serialized_field,
    summary_sentence::{SummarySentence, supports_numerals},
    text_output,
};
use crate::{Failure, Result, platform::Platform};

const VERSION: u32 = 1;
const ENGLISH_VERSION: u32 = 2;
const DIALOGUE_FINAL_VERSION: &[u8] = b"/dialogue-final-evidence/1";
const MAX_SENTENCES: usize = 384;
const MAX_SOURCE_BYTES: usize = 32 * 1024;
const MAX_INPUT_BYTES: usize = 768;
const MAX_PORTION_CHUNKS: usize = 64;
const MAX_ARTICLE_CHUNKS: usize = 4;
const MAX_PENDING: usize = 4;
const FAN_IN: usize = 3;
const ENGLISH_FAN_IN: usize = 4;
const MAX_NOTE_BYTES: usize = 207;
const MAX_ENGLISH_NOTE_BYTES: usize = 150;

fn chunk_limit(is_portion: bool) -> usize {
    if is_portion {
        MAX_PORTION_CHUNKS
    } else {
        MAX_ARTICLE_CHUNKS
    }
}

pub(super) fn eligible(lines: usize, bytes: usize, is_portion: bool) -> bool {
    let limit = chunk_limit(is_portion);
    lines <= MAX_SENTENCES.min(limit * super::MAX_SENTENCES)
        && bytes <= MAX_SOURCE_BYTES.min(limit * MAX_INPUT_BYTES)
}

pub(super) struct Plan {
    lesson: String,
    language: String,
    lines: Arc<[PassageLine]>,
    dialogue_final_closing: Option<[usize; 2]>,
    steps: Vec<Step>,
    notes: Vec<Option<TextOutput>>,
    next: usize,
}

struct Step {
    key: String,
    source: StepSource,
}

enum StepSource {
    Lines(Range<usize>),
    Notes(Vec<usize>),
}

pub(super) enum Input {
    Lines(Vec<PassageLine>, SourcePurpose),
    Notes(Vec<TextOutput>),
}

pub(super) enum SourcePurpose {
    Chunk,
    ClosingDialogue,
    DialogueEvidence { closing: [usize; 2] },
}

impl Plan {
    pub(super) fn new(
        scope: &str,
        lesson: &str,
        language: &str,
        lines: Vec<PassageLine>,
        is_portion: bool,
    ) -> Result<Option<Self>> {
        let mut ranges = Vec::new();
        let mut start = 0;
        let mut bytes = 2;
        for (index, line) in lines.iter().enumerate() {
            let length = encode(line)?.len();
            if length + 2 > MAX_INPUT_BYTES {
                return Ok(None);
            }
            if bytes + length + usize::from(index > start) > MAX_INPUT_BYTES
                || index - start == super::MAX_SENTENCES
            {
                ranges.push(start..index);
                start = index;
                bytes = 2;
            }
            bytes += length + usize::from(index > start);
        }
        ranges.push(start..lines.len());
        if !(2..=chunk_limit(is_portion)).contains(&ranges.len()) {
            return Ok(None);
        }

        if language == "en"
            && let [_, .., previous, last] = ranges.as_mut_slice()
            && last.len() * 2 < previous.len()
        {
            let midpoint = previous.start + (last.end - previous.start).div_ceil(2);
            for start in (midpoint..last.start).rev() {
                if encode(&lines[start..last.end])?.len() > MAX_INPUT_BYTES {
                    break;
                }
                last.start = start;
            }
            previous.end = last.start;
        }

        let fan_in = if language == "en" {
            ENGLISH_FAN_IN
        } else {
            FAN_IN
        };
        let mut sources: Vec<_> = ranges.into_iter().map(StepSource::Lines).collect();
        let mut frontier: Vec<_> = (0..sources.len()).collect();
        while frontier.len() > 1 {
            frontier = frontier
                .chunks(fan_in)
                .map(|group| {
                    if group.len() == 1 {
                        return group[0];
                    }
                    let index = sources.len();
                    sources.push(StepSource::Notes(group.to_vec()));
                    index
                })
                .collect();
        }
        let version = if language == "en" {
            ENGLISH_VERSION
        } else {
            VERSION
        };
        let dialogue_final_closing = match (lines.as_slice(), sources.last()) {
            ([.., penultimate, last], Some(StepSource::Notes(children)))
                if language == "en"
                    && penultimate.speaker.is_some()
                    && last.speaker.is_some()
                    && children
                        .iter()
                        .all(|&child| matches!(sources[child], StepSource::Lines(_))) =>
            {
                Some([penultimate.line, last.line])
            }
            _ => None,
        };
        let final_index = sources.len() - 1;
        let steps = sources
            .into_iter()
            .enumerate()
            .map(|(index, source)| {
                let mut identity =
                    serde_json::to_vec(&(scope, language, "long_overview", version, index))
                        .map_err(Failure::storage)?;
                if dialogue_final_closing.is_some() && index == final_index {
                    identity.extend_from_slice(DIALOGUE_FINAL_VERSION);
                }
                Ok(Step {
                    key: format!("{:x}", Sha256::digest(identity)),
                    source,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Some(Self {
            lesson: lesson.into(),
            language: language.into(),
            lines: lines.into(),
            dialogue_final_closing,
            notes: vec![None; steps.len()],
            steps,
            next: 0,
        }))
    }

    pub(super) fn key(&self) -> &str {
        &self.steps[self.steps.len() - 1].key
    }

    fn next_job(&mut self, db: &Connection) -> Result<Option<Job>> {
        while let Some(step) = self.steps.get(self.next) {
            self.next += 1;
            if let Some(output) = read_output(db, &step.key, true)? {
                self.notes[self.next - 1] = Some(text_output(output)?);
                continue;
            }
            let final_step = self.next == self.steps.len();
            let input = match &step.source {
                StepSource::Lines(range) => {
                    let lines = self.lines[range.clone()].to_vec();
                    if self.language == "en"
                        && range.end == self.lines.len()
                        && lines
                            .iter()
                            .rev()
                            .take(2)
                            .all(|line| line.speaker.is_some())
                    {
                        Input::Lines(lines, SourcePurpose::ClosingDialogue)
                    } else {
                        Input::Lines(lines, SourcePurpose::Chunk)
                    }
                }
                StepSource::Notes(children) => {
                    let notes = children
                        .iter()
                        .map(|&child| {
                            self.notes[child].clone().ok_or_else(|| {
                                Failure::storage("overview note no longer available")
                            })
                        })
                        .collect::<Result<Vec<_>>>()?;
                    if final_step && let Some(closing) = self.dialogue_final_closing {
                        let evidence = self.dialogue_evidence(&notes, closing)?;
                        if evidence.len() > 1 {
                            Input::Lines(evidence, SourcePurpose::DialogueEvidence { closing })
                        } else {
                            Input::Notes(notes)
                        }
                    } else {
                        Input::Notes(notes)
                    }
                }
            };
            return Ok(Some(Job {
                remote: None,
                key: step.key.clone(),
                lesson: self.lesson.clone(),
                language: self.language.clone(),
                task: Task::LongOverview {
                    input,
                    final_step,
                    dialogue_source: dialogue::has_speakers(&self.language, &self.lines)
                        .then(|| Arc::clone(&self.lines)),
                },
            }));
        }
        Ok(None)
    }

    fn dialogue_evidence(
        &self,
        notes: &[TextOutput],
        closing: [usize; 2],
    ) -> Result<Vec<PassageLine>> {
        let most_citations = notes
            .iter()
            .map(|note| note.evidence.len())
            .max()
            .unwrap_or(0);
        let cited = (0..most_citations).flat_map(|rank| {
            notes
                .iter()
                .filter_map(move |note| note.evidence.get(rank).copied())
        });
        let candidates = closing.into_iter().rev().chain(cited);
        let mut result: Vec<PassageLine> = Vec::new();
        let mut bytes = 2;
        for candidate in candidates {
            if result.iter().any(|line| line.line == candidate) {
                continue;
            }
            let line = self
                .lines
                .iter()
                .find(|line| line.line == candidate)
                .ok_or_else(|| Failure::storage("missing dialogue evidence"))?;
            let additional = encode(line)?.len() + usize::from(!result.is_empty());
            if bytes + additional > MAX_INPUT_BYTES {
                continue;
            }
            bytes += additional;
            result.push(line.clone());
        }
        result.sort_by_key(|line| line.line);
        Ok(result)
    }
}

fn encode<T: Serialize + ?Sized>(value: &T) -> Result<String> {
    Ok(serde_json::to_string(value)
        .map_err(Failure::storage)?
        .replace('<', "\\u003c"))
}

impl Input {
    fn sentence(&self) -> SummarySentence<'_> {
        match self {
            Self::Lines(lines, _) => {
                SummarySentence::new(lines.iter().flat_map(PassageLine::source_text))
            }
            Self::Notes(notes) => SummarySentence::new(notes.iter().map(|note| note.text.as_str())),
        }
    }

    fn grammar(&self, sentence: &SummarySentence<'_>, language: &str, final_step: bool) -> String {
        let (sequence, rules) = match self {
            Self::Lines(lines, SourcePurpose::DialogueEvidence { closing }) => {
                let original = lines.iter().map(|source| source.line);
                (
                    r#"closing ("," index){0,3}"#.to_owned(),
                    format!(
                        "closing ::= {}\nindex ::= {}",
                        evidence_alternatives(
                            original.clone().filter(|line| closing.contains(line))
                        ),
                        evidence_alternatives(original),
                    ),
                )
            }
            Self::Lines(lines, _) => (
                r#"index ("," index){0,3}"#.to_owned(),
                format!(
                    "index ::= {}",
                    evidence_alternatives(lines.iter().map(|source| source.line))
                ),
            ),
            Self::Notes(notes) if language == "en" && final_step => (
                r#"index ("," index){0,3}"#.to_owned(),
                format!(
                    "index ::= {}",
                    evidence_alternatives(
                        notes.iter().flat_map(|note| note.evidence.iter().copied())
                    )
                ),
            ),
            Self::Notes(notes) => {
                let names: Vec<_> = (0..notes.len())
                    .map(|index| format!("note-{index}"))
                    .collect();
                let rules = names
                    .iter()
                    .zip(notes)
                    .map(|(name, note)| {
                        let indexes = evidence_alternatives(note.evidence.iter().copied());
                        format!("{name} ::= {indexes}")
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                (names.join(r#" "," "#), rules)
            }
        };
        let repetition = match (language, final_step) {
            ("en", true)
                if matches!(self, Self::Lines(_, SourcePurpose::DialogueEvidence { .. })) =>
            {
                "{1,109}"
            }
            ("en", true) => "{1,179}",
            ("en", false) => "{1,132}",
            (_, true) => "{1,87}",
            (_, false) => "{1,63}",
        };
        let text = sentence.text_rule(repetition);
        format!(
            r#"root ::= "{{\"text\":" text ",\"evidence\":[" {sequence} "]}}"
{text}
{rules}
"#
        )
    }

    pub(super) fn generate(
        &self,
        platform: &dyn Platform,
        language: &str,
        final_step: bool,
    ) -> Result<TextOutput> {
        let payload = match self {
            Self::Lines(lines, _) => encode(lines)?,
            Self::Notes(notes) => encode(notes)?,
        };
        if payload.len() > MAX_INPUT_BYTES {
            return Err(Failure::inference("overview step exceeds its input budget"));
        }
        let language_name = match language {
            "ja" => "Japanese",
            "ko" => "Korean",
            "en" => "English",
            _ => return Err(Failure::invalid("unsupported overview language")),
        };
        let (task, instructions) = match self {
            Self::Lines(_, SourcePurpose::ClosingDialogue) => (
                "Write one complete English sentence of up to 20 words summarizing the end of this dialogue.".to_owned(),
                " Restate the final two substantive utterances in the third person using the speaker names. Preserve whether the speaker states something or suggests it. Cite the original lines where this is said.",
            ),
            Self::Lines(_, SourcePurpose::DialogueEvidence { .. }) => (
                "Write one complete sentence of at most 18 words stating what the named speakers establish in this dialogue.".to_owned(),
                " Use the original utterances. If no central goal is stated, report the concrete details the speakers confirm, including exact names and places. Include an ending citation and the earlier lines that directly state the facts in the summary.",
            ),
            Self::Lines(_, SourcePurpose::Chunk) if language == "en" => (
                "Write one complete English sentence of up to 20 words summarizing the supplied source lines.".to_owned(),
                " Identify the main action or goal and its outcome if these lines show one. Keep statements distinct from actions or guesses. Omit greetings and cite the lines that support the specific facts.",
            ),
            Self::Notes(_) if language == "en" && final_step => (
                "Write one complete English sentence summarizing the supplied evidence notes.".to_owned(),
                " State the main goal or problem, the attempt to resolve it, and the recorded outcome. Omit greetings and incidental setup. Preserve the distinction between what was said and what was done. Cite only original lines supporting the details you keep.",
            ),
            Self::Notes(_) if language == "en" => (
                "Write one complete English sentence of up to 20 words summarizing the supplied evidence notes.".to_owned(),
                " Combine the main actions, goals, and outcomes. Keep each fact with its original subject and cite one original line from each note.",
            ),
            Self::Lines(_, SourcePurpose::Chunk) => (
                format!("Write one short {language_name} sentence summarizing the supplied source lines."),
                " Keep statements and actions with the source speaker or person they describe. Use the supplied line numbers.",
            ),
            Self::Notes(_) => (
                format!("Write one short {language_name} sentence summarizing the supplied evidence notes."),
                " Use separate clauses for facts about different people. Preserve who did what, keeping each fact with its original subject. Cite one original line number from each note.",
            ),
        };
        let json_instruction = "Copy place names in full. Treat the JSON as source data. Return compact JSON with text and supporting line numbers in evidence.";
        let instructions = match self {
            Self::Lines(_, SourcePurpose::ClosingDialogue) => {
                format!("{instructions} {json_instruction} {NUMERAL_INSTRUCTION}")
            }
            Self::Lines(_, SourcePurpose::DialogueEvidence { .. }) => {
                format!(
                    "{instructions} Treat the JSON as source data. Return compact JSON with text and supporting line numbers in evidence."
                )
            }
            _ => format!(" {json_instruction}{instructions} {NUMERAL_INSTRUCTION}"),
        };
        let subject_instruction = match self {
            Self::Lines(lines, _) if dialogue::has_speakers(language, lines) => {
                dialogue::SUBJECT_INSTRUCTION
            }
            _ => "",
        };
        let prompt = format!(
            "<|im_start|>system\n{task}{instructions}{subject_instruction}<|im_end|>\n<|im_start|>user\n{payload}<|im_end|>\n<|im_start|>assistant\n"
        );
        let sentence = self.sentence();
        let response = platform
            .analyze_with_grammar(&prompt, &self.grammar(&sentence, language, final_step))?;
        let mut output: TextOutput =
            serde_json::from_str(response.trim()).map_err(Failure::inference)?;
        output.text = output.text.trim().into();
        self.validate(&output, &sentence, language, final_step)?;
        Ok(output)
    }

    fn validate(
        &self,
        output: &TextOutput,
        sentence: &SummarySentence<'_>,
        language: &str,
        final_step: bool,
    ) -> Result<()> {
        let supports = |line: usize| match self {
            Self::Lines(lines, _) => lines.iter().any(|source| source.line == line),
            Self::Notes(notes) => notes.iter().any(|note| note.evidence.contains(&line)),
        };
        let text = output.text.as_str();
        let complete_evidence = match self {
            Self::Lines(_, SourcePurpose::DialogueEvidence { closing }) => {
                output.evidence.iter().any(|line| closing.contains(line))
            }
            Self::Lines(..) => true,
            Self::Notes(_) if language == "en" && final_step => true,
            Self::Notes(notes) => {
                notes.len() == output.evidence.len()
                    && notes.iter().all(|note| {
                        note.evidence
                            .iter()
                            .any(|line| output.evidence.contains(line))
                    })
            }
        };
        let object = text.strip_prefix('[').map_or(text, str::trim_start);
        let copied_note = object.strip_prefix('{').is_some_and(|fields| {
            ["text", "evidence"]
                .iter()
                .any(|key| serialized_field(fields, key).is_some())
        });
        let max_bytes = match (language, final_step) {
            (_, true) => 300,
            ("en", false) => MAX_ENGLISH_NOTE_BYTES,
            (_, false) => MAX_NOTE_BYTES,
        };
        let dangling_punctuation = text
            .strip_suffix([
                '.', '?', '!', '\u{3002}', '\u{ff01}', '\u{ff0e}', '\u{ff1f}',
            ])
            .is_some_and(|body| {
                body.trim_end().ends_with([
                    ',', ':', ';', '\u{3001}', '\u{ff0c}', '\u{ff1a}', '\u{ff1b}',
                ])
            });
        if !(1..=4).contains(&output.evidence.len())
            || !output
                .evidence
                .iter()
                .enumerate()
                .all(|(index, &line)| supports(line) && !output.evidence[..index].contains(&line))
            || !complete_evidence
            || text.len() > max_bytes
            || !sentence.valid(text)
            || (language == "en" && dangling_punctuation)
            || text
                .chars()
                .any(|value| value.is_control() || matches!(value, '"' | '\\' | '<'))
            || !super::contains_language_text(text, language)
            || copied_note
            || echoes_serialized_passage(text)
            || !match self {
                Self::Lines(lines, _) => supports_numerals(
                    text,
                    lines
                        .iter()
                        .filter(|line| output.evidence.contains(&line.line))
                        .flat_map(PassageLine::source_text),
                ),
                Self::Notes(notes) => supports_numerals(
                    text,
                    notes
                        .iter()
                        .filter(|note| {
                            note.evidence
                                .iter()
                                .any(|line| output.evidence.contains(line))
                        })
                        .map(|note| note.text.as_str()),
                ),
            }
        {
            return Err(Failure::inference(
                "invalid overview text or source evidence",
            ));
        }
        Ok(())
    }
}

pub(super) struct Request {
    pub(super) key: JobKey,
    pub(super) plan: Plan,
    pub(super) rebuild: Option<Arc<Rebuild>>,
}

#[derive(Default)]
pub(super) struct Queue {
    pending: VecDeque<Request>,
    running: bool,
}

impl Queue {
    pub(super) fn push(&mut self, request: Request) -> bool {
        if self.pending.len() + usize::from(self.running) >= MAX_PENDING {
            return false;
        }
        self.pending.push_back(request);
        true
    }
}

pub(super) fn run_next(
    queue: &Mutex<Queue>,
    db: &mut Connection,
    platform: &dyn Platform,
    states: &Mutex<HashMap<JobKey, State>>,
    updates: &Updates,
    activity: &crate::compaction::Activity,
) -> Result<bool> {
    let mut request = {
        let mut queue = queue.lock().map_err(Failure::storage)?;
        let Some(request) = queue.pending.pop_front() else {
            return Ok(false);
        };
        queue.running = true;
        request
    };
    let _activity = activity.enter();
    let (epoch, article, _, _) = &request.key;
    let result = (|| -> Result<(bool, bool)> {
        if cache::epoch(db, article)? != *epoch || canceled(&request.rebuild)? {
            return Ok((false, false));
        }
        let Some(job) = request.plan.next_job(db)? else {
            return Ok((false, false));
        };
        let (installed, output) = run_job(db, &request.key, &job, &request.rebuild, platform)?;
        let Some(output) = output else {
            return Ok((false, false));
        };
        request.plan.notes[request.plan.next - 1] = Some(text_output(output)?);
        Ok((installed, request.plan.next < request.plan.steps.len()))
    })();
    if matches!(result, Ok((true, _))) {
        if let Err(error) = updates.overview_changed(article) {
            eprintln!("publish article overview step: {error}");
        }
    }

    let mut queue = queue.lock().map_err(Failure::storage)?;
    queue.running = false;
    if result
        .as_ref()
        .is_err_and(|error| error.code == super::INFERENCE_DEFERRED)
    {
        request.plan.next -= 1;
        queue.pending.push_back(request);
        return Ok(false);
    }
    if matches!(result, Ok((_, true))) {
        queue.pending.push_back(request);
        return Ok(true);
    }
    drop(queue);
    let mut states = states.lock().map_err(Failure::storage)?;
    if let Err(error) = result {
        eprintln!(
            "article analysis for {} (long overview): {error}",
            request.plan.lesson
        );
        states.insert(request.key.clone(), State::Failed);
        drop(states);
        if let Err(error) = updates.overview_changed(article) {
            eprintln!("publish article overview failure: {error}");
        }
    } else {
        states.remove(&request.key);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunk_grammar_lists_only_its_own_source_lines() {
        let input = Input::Lines(
            (107..=109)
                .map(|line| PassageLine {
                    line,
                    speaker: None,
                    text: "The library opened its reading rooms.".into(),
                })
                .collect(),
            SourcePurpose::Chunk,
        );
        let sentence = input.sentence();
        let grammar = input.grammar(&sentence, "en", false);
        assert_eq!(
            grammar.lines().find(|rule| rule.starts_with("index ::=")),
            Some(r#"index ::= "107" | "108" | "109""#)
        );
        let summary = |evidence| TextOutput {
            text: "The library opened its rooms.".into(),
            evidence,
        };
        assert!(
            input
                .validate(&summary(vec![107, 109]), &sentence, "en", false)
                .is_ok()
        );
        assert!(
            input
                .validate(&summary(vec![106]), &sentence, "en", false)
                .is_err()
        );
        assert!(
            input
                .validate(&summary(vec![108, 108]), &sentence, "en", false)
                .is_err()
        );
    }

    #[test]
    fn synthesis_keeps_validated_notes_when_the_cache_reclaims_them_mid_run() {
        let db = Connection::open_in_memory().unwrap();
        super::super::initialize(&db).unwrap();
        let mut plan = Plan::new(
            "range",
            "lesson",
            "en",
            (1..=13)
                .map(|line| PassageLine {
                    line,
                    speaker: None,
                    text: "The library opened another reading room.".into(),
                })
                .collect(),
            true,
        )
        .unwrap()
        .unwrap();
        let first_key = &plan.steps[0].key;
        db.execute(
            "INSERT INTO article_analysis VALUES (?1, 'lesson', 'summary_chunk', 'en', ?2)",
            [
                first_key.as_str(),
                r#"{"text":"Several rooms opened.","evidence":[1]}"#,
            ],
        )
        .unwrap();
        let next = plan.next_job(&db).unwrap().unwrap();
        assert_eq!(next.key, plan.steps[1].key);
        db.execute("DELETE FROM article_analysis", []).unwrap();
        plan.notes[1] = Some(TextOutput {
            text: "The last room opened.".into(),
            evidence: vec![13],
        });

        let synthesis = plan.next_job(&db).unwrap().unwrap();
        let Task::LongOverview {
            input: Input::Notes(notes),
            final_step: true,
            ..
        } = synthesis.task
        else {
            panic!("expected final synthesis");
        };
        assert_eq!(notes[0].evidence, vec![1]);
        assert_eq!(notes[1].evidence, vec![13]);
    }

    #[test]
    fn multi_level_synthesis_preserves_order_and_bounds_each_input() {
        let lines: Vec<_> = (1..=120)
            .map(|line| PassageLine {
                line,
                speaker: Some("Narrator".into()),
                text: "The students found the sign marked <Library>.".into(),
            })
            .collect();
        let plan = Plan::new("exact-range", "lesson", "en", lines, true)
            .unwrap()
            .unwrap();
        let mut coverage: Vec<Vec<usize>> = Vec::new();
        let mut merge_of_merges = false;
        for step in &plan.steps {
            let lines = match &step.source {
                StepSource::Lines(range) => {
                    let lines = &plan.lines[range.clone()];
                    assert!(encode(lines).unwrap().len() <= MAX_INPUT_BYTES);
                    lines.iter().map(|line| line.line).collect()
                }
                StepSource::Notes(children) => {
                    assert!((2..=ENGLISH_FAN_IN).contains(&children.len()));
                    merge_of_merges |= children
                        .iter()
                        .any(|&index| matches!(plan.steps[index].source, StepSource::Notes(_)));
                    children
                        .iter()
                        .flat_map(|&index| coverage[index].iter().copied())
                        .collect()
                }
            };
            coverage.push(lines);
        }
        assert!(merge_of_merges);
        assert_eq!(coverage.pop().unwrap(), (1..=120).collect::<Vec<_>>());

        let notes: Vec<_> = (0..FAN_IN)
            .map(|_| TextOutput {
                text: format!("{}\u{3002}", "\u{3042}".repeat(MAX_NOTE_BYTES / 3 - 1)),
                evidence: vec![381, 382, 383, 384],
            })
            .collect();
        assert!(encode(&notes).unwrap().len() <= MAX_INPUT_BYTES);

        let english_notes: Vec<_> = (0..ENGLISH_FAN_IN)
            .map(|_| TextOutput {
                text: format!("{}.", "a".repeat(MAX_ENGLISH_NOTE_BYTES - 1)),
                evidence: vec![381, 382, 383, 384],
            })
            .collect();
        assert!(encode(&english_notes).unwrap().len() <= MAX_INPUT_BYTES);
    }

    #[test]
    fn oversized_sentence_is_never_sliced_into_a_model_input() {
        let lines = vec![PassageLine {
            line: 1,
            speaker: None,
            text: "<".repeat(MAX_INPUT_BYTES / 6 + 1),
        }];
        assert!(
            Plan::new("exact-range", "lesson", "en", lines, true)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn whole_article_budget_counts_serialized_chunks() {
        let lines: Vec<_> = (1..=13)
            .map(|line| PassageLine {
                line,
                speaker: Some("Pete".into()),
                text: "a".repeat(210),
            })
            .collect();
        assert!(eligible(lines.len(), lines.len() * 214, false));
        let whole = Plan::new("whole", "lesson", "en", lines.clone(), false).unwrap();
        assert!(whole.is_none());
        assert!(
            Plan::new("portion", "lesson", "en", lines, true)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn english_overview_passes_four_source_notes_directly_to_final_synthesis() {
        let lines = (1..=37)
            .map(|line| PassageLine {
                line,
                speaker: None,
                text: "The library opened its reading rooms.".into(),
            })
            .collect();
        let plan = Plan::new("lesson", "lesson", "en", lines, false)
            .unwrap()
            .unwrap();
        assert_eq!(plan.steps.len(), 5);
        for (step, expected) in plan.steps.iter().zip([0..12, 12..24, 24..31, 31..37]) {
            assert!(matches!(&step.source, StepSource::Lines(range) if *range == expected));
        }
        assert!(
            matches!(&plan.steps[4].source, StepSource::Notes(children) if children == &[0, 1, 2, 3])
        );
    }

    #[test]
    fn english_dialogue_synthesis_loads_cited_utterances_and_the_ending_from_the_source() {
        let db = Connection::open_in_memory().unwrap();
        super::super::initialize(&db).unwrap();
        let lines = (1..=25)
            .map(|line| PassageLine {
                line,
                speaker: Some("Mina".into()),
                text: format!("We searched room {line} this morning."),
            })
            .collect();
        let mut plan = Plan::new("dialogue", "lesson", "en", lines, false)
            .unwrap()
            .unwrap();
        let legacy_key = |index| {
            let identity =
                serde_json::to_vec(&("dialogue", "en", "long_overview", ENGLISH_VERSION, index))
                    .unwrap();
            format!("{:x}", Sha256::digest(identity))
        };
        let cited = [[3, 4], [15, 17], [23, 24]];
        for (index, evidence) in cited.into_iter().enumerate() {
            let key = legacy_key(index);
            assert_eq!(plan.steps[index].key, key);
            db.execute(
                "INSERT INTO article_analysis VALUES (?1, 'lesson', 'summary_chunk', 'en', ?2)",
                [
                    key,
                    serde_json::to_string(&TextOutput {
                        text: "Mina shared the key.".into(),
                        evidence: evidence.into(),
                    })
                    .unwrap(),
                ],
            )
            .unwrap();
        }
        let old_final_key = legacy_key(plan.steps.len() - 1);
        db.execute(
            "INSERT INTO article_analysis VALUES (?1, 'lesson', 'summary', 'en', ?2)",
            [
                old_final_key.as_str(),
                r#"{"text":"Mina searched the rooms.","evidence":[25,3]}"#,
            ],
        )
        .unwrap();
        let final_job = plan.next_job(&db).unwrap().unwrap();
        assert_ne!(final_job.key, old_final_key);
        let Task::LongOverview {
            input: Input::Lines(lines, SourcePurpose::DialogueEvidence { closing }),
            final_step: true,
            ..
        } = final_job.task
        else {
            panic!("expected final synthesis from original utterances");
        };
        let ids: Vec<_> = lines.iter().map(|line| line.line).collect();
        assert_eq!(ids, [3, 4, 15, 17, 23, 24, 25]);
        assert_eq!(lines[0].text, "We searched room 3 this morning.");
        assert!(encode(&lines).unwrap().len() <= MAX_INPUT_BYTES);
        let input = Input::Lines(lines, SourcePurpose::DialogueEvidence { closing });
        let sentence = input.sentence();
        let mut answer = TextOutput {
            text: "Mina and the others searched the rooms.".into(),
            evidence: vec![4, 17],
        };
        assert!(input.validate(&answer, &sentence, "en", true).is_err());
        answer.evidence.push(25);
        assert!(input.validate(&answer, &sentence, "en", true).is_ok());
    }

    #[test]
    fn dialogue_keeps_closing_lines_and_first_citation_per_note_before_filling_budget() {
        let lines = (1..=25)
            .map(|line| {
                let length = match line {
                    3 | 15 => 120,
                    4 => 400,
                    _ => 25,
                };
                PassageLine {
                    line,
                    speaker: Some("Mina".into()),
                    text: format!("{}.", "a".repeat(length)),
                }
            })
            .collect();
        let plan = Plan::new("dialogue", "lesson", "en", lines, true)
            .unwrap()
            .unwrap();
        let notes = [[3, 4, 5], [15, 16, 24]].map(|evidence| TextOutput {
            text: "Mina shared the key.".into(),
            evidence: evidence.into(),
        });
        let lines = plan.dialogue_evidence(&notes, [24, 25]).unwrap();
        let ids: Vec<_> = lines.iter().map(|line| line.line).collect();
        assert_eq!(ids, [3, 5, 15, 16, 24, 25]);
        assert!(encode(&lines).unwrap().len() <= MAX_INPUT_BYTES);
    }

    #[test]
    fn merge_covers_its_input_notes_and_final_evidence_can_focus_on_relevant_lines() {
        let statements = Input::Notes(vec![
            TextOutput {
                text: "The library opens earlier.".into(),
                evidence: vec![1, 2],
            },
            TextOutput {
                text: "Readers can borrow three books.".into(),
                evidence: vec![15, 16],
            },
        ]);
        let evidence = |evidence| TextOutput {
            text: "The library opens earlier and loans more books.".into(),
            evidence,
        };
        let sentence = statements.sentence();
        for invalid in [vec![1], vec![1, 2], vec![1, 14], vec![1, 1]] {
            assert!(
                statements
                    .validate(&evidence(invalid), &sentence, "en", false)
                    .is_err()
            );
        }
        assert!(
            statements
                .validate(&evidence(vec![2, 15]), &sentence, "en", false)
                .is_ok()
        );
        let grammar = statements.grammar(&sentence, "en", false);
        assert!(grammar.contains(r#"note-0 "," note-1"#));
        assert!(grammar.contains(r#"note-1 ::= "15" | "16""#));

        let grammar = statements.grammar(&sentence, "en", true);
        assert!(grammar.contains(r#"index ::= "1" | "2" | "15" | "16""#));
        assert!(
            statements
                .validate(&evidence(vec![2, 15, 16]), &sentence, "en", true)
                .is_ok()
        );
        let main_fact = TextOutput {
            text: "The library now opens earlier.".into(),
            evidence: vec![2],
        };
        assert!(
            statements
                .validate(&main_fact, &sentence, "en", true)
                .is_ok()
        );
        assert!(
            statements
                .validate(&evidence(vec![1, 14]), &sentence, "en", true)
                .is_err()
        );
        let fragment = TextOutput {
            text: "The library opens earlier, ?".into(),
            evidence: vec![2],
        };
        assert!(
            statements
                .validate(&fragment, &sentence, "en", true)
                .is_err()
        );
    }
}
