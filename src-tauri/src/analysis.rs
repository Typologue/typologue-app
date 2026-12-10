use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    ops::Range,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{RecvTimeoutError, SyncSender, TryRecvError, TrySendError, sync_channel},
    },
    thread::JoinHandle,
    time::Duration,
};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::analysis_cache::{self as cache, Epoch};
use crate::contextual_cards::{self, ModelInput, Overlay};
use crate::{
    Failure, Result, boundary,
    pack::LessonView,
    personal::relations::suggestions,
    platform::{INFERENCE_DEFERRED, Platform, defer_inference},
    practice::Selection,
};

mod dialogue;
mod long_overview;
mod passage;
mod rebuild;
mod remote;
mod summary_sentence;
#[cfg(test)]
mod tests;
mod updates;

pub use passage::PassageAnalysisRequest;
pub use rebuild::{Rebuild, RebuildRequest, RebuildToken};
use summary_sentence::{
    SummarySentence, has_written_numerals, has_written_weekdays, preserves_sentence_quantities,
    preserves_written_numerals, preserves_written_weekdays, supports_numerals,
};
use updates::Updates;
pub use updates::{Cursor as AnalysisCursor, Update as AnalysisUpdate};

const PROMPT_VERSION: u32 = 3;
const OVERVIEW_VERSION: u32 = 4;
const MAX_SENTENCES: usize = 12;
const MAX_SOURCE_BYTES: usize = 1600;
const MAX_PORTION_VIEWS: usize = 64;
const WORKER_TICK: Duration = Duration::from_millis(40);
const SUMMARY_JAPANESE: &str = "\u{6b21}\u{306e}\u{672c}\u{6587}\u{3092}\u{8aad}\u{307f}\u{3001}\u{5404}\u{884c}\u{306e}\u{8981}\u{70b9}\u{3092}\u{5408}\u{308f}\u{305b}\u{3066}\u{3001}\u{65e5}\u{672c}\u{8a9e}\u{3060}\u{3051}\u{3067}\u{77ed}\u{3044}\u{4e00}\u{6587}\u{306b}\u{307e}\u{3068}\u{3081}\u{3066}\u{304f}\u{3060}\u{3055}\u{3044}\u{3002}\u{539f}\u{6587}\u{306e}\u{4e00}\u{6587}\u{3092}\u{305d}\u{306e}\u{307e}\u{307e}\u{5199}\u{3055}\u{305a}\u{3001}\u{5185}\u{5bb9}\u{3092}\u{7b2c}\u{4e09}\u{8005}\u{306e}\u{8996}\u{70b9}\u{3067}\u{8a00}\u{3044}\u{63db}\u{3048}\u{3066}\u{304f}\u{3060}\u{3055}\u{3044}\u{3002}\u{4f8b}\u{ff1a}\u{96fb}\u{8eca}\u{304c}\u{99c5}\u{306b}\u{7740}\u{3044}\u{305f}\u{3002}\u{5341}\u{5206}\u{9045}\u{308c}\u{305f}\u{3002}\u{2192}\u{96fb}\u{8eca}\u{304c}\u{5341}\u{5206}\u{9045}\u{308c}\u{3066}\u{99c5}\u{306b}\u{5230}\u{7740}\u{3057}\u{305f}\u{3002}text \u{306b}\u{8981}\u{7d04}\u{3092}\u{66f8}\u{304d}\u{3001}evidence \u{306b}\u{6839}\u{62e0}\u{306e}\u{884c}\u{756a}\u{53f7}\u{3092}\u{5165}\u{308c}\u{3066}\u{304f}\u{3060}\u{3055}\u{3044}\u{3002}";
const SUMMARY_ENGLISH: &str = "Summarize the supplied lines in one short English sentence. Use the supplied speakers' names and keep each action with the person who performed it. Copy place names in full. Cite supporting line numbers in evidence.";
const SUMMARY_JAPANESE_DIALOGUE: &str = "Paraphrase this dialogue in one brief Japanese sentence from a third-person perspective. Include the main request and the final choice or reply confirmed in the dialogue. Preserve exact quantities in their original written form, including counters. Keep each action with its speaker. Omit routine greetings, thanks, and acknowledgments. Keep plans and requests as plans and requests. Cite the specific original turns supporting the request and the final reply in evidence.";
const SUMMARY_KOREAN_DIALOGUE: &str = "Summarize the whole exchange in one Korean sentence. Include its main purpose, the other person's response and the outcome when given. Keep each action with the speaker named in the source. Paraphrase the exchange and cite the original line numbers supporting both the purpose and the response in evidence.";
const JAPANESE_DIALOGUE_SUMMARY_VERSION: &[u8] = b"/japanese-dialogue-overview/1";
const KOREAN_DIALOGUE_SUMMARY_VERSION: &[u8] = b"/korean-dialogue-overview/1";
const NUMERAL_INSTRUCTION: &str = "Keep any written numerals you include as they appear in the cited evidence. Copy complete phone numbers, dates, times and ranges without combining their parts.";
const TRANSLATION_NUMERAL_INSTRUCTION: &str = "Copy every written numeral from the source exactly, including its sign, decimal and full phone number, date, time or range. Keep repeated numerals and spell out any quantity that the source spells out.";
const TRANSLATION_WEEKDAY_INSTRUCTION: &str = " Keep the same day of the week for every stated weekday and preserve its stated week, such as last, this or next. Use the conventional weekday name in the output language.";
const TRANSLATION_CHINESE: &str = "\u{628a}\u{7ed9}\u{51fa}\u{7684}\u{53e5}\u{5b50}\u{5b8c}\u{6574}\u{7ffb}\u{8bd1}\u{6210}\u{81ea}\u{7136}\u{7684}\u{7b80}\u{4f53}\u{4e2d}\u{6587}\u{3002}\u{4fdd}\u{7559}\u{4eba}\u{7269}\u{3001}\u{4e8b}\u{5b9e}\u{548c}\u{5426}\u{5b9a}\u{5173}\u{7cfb}\u{ff0c}\u{52ff}\u{6dfb}\u{52a0}\u{89e3}\u{91ca}\u{3002}text \u{53ea}\u{586b}\u{5199}\u{8bd1}\u{6587}\u{3002}\u{4f8b}\u{5982}\u{300c}\u{99c5}\u{306b}\u{7740}\u{3044}\u{305f}\u{3002}\u{300d}\u{7ffb}\u{8bd1}\u{4e3a}\u{300c}\u{6211}\u{5230}\u{8f66}\u{7ad9}\u{4e86}\u{3002}\u{300d}";
const TRANSLATION_ENGLISH: &str = "Translate the supplied sentence into English using English words only. Preserve every detail, including people and negation. For example, \u{300c}\u{99c5}\u{306b}\u{7740}\u{3044}\u{305f}\u{3002}\u{300d} translates to \u{201c}I arrived at the station.\u{201d} Write only the English translation in text.";
const SUMMARY_GRAMMAR: &str = r#"
root ::= "{" space "\"text\"" space ":" space text space "," space "\"evidence\"" space ":" space "[" space index (space "," space index)* space "]" space "}"
space ::= [ \t\n\r]*
"#;
const TRANSLATION_GRAMMAR: &str = crate::local_agent::facts::BRACE_FREE_TRANSLATION_GRAMMAR;

#[derive(Clone, Deserialize)]
pub struct OverviewRequest {
    pub selection: Selection,
    pub references: Vec<String>,
    #[serde(default)]
    retry: bool,
    #[serde(rename = "retryTranslation")]
    retry_translation: Option<TranslationRetry>,
}

#[derive(Clone, Deserialize)]
struct TranslationRetry {
    reference: String,
    digest: String,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum State {
    Unavailable,
    Pending,
    Ready,
    Failed,
}

pub(crate) struct Watched<T> {
    pub(crate) state: State,
    pub(crate) output: Option<T>,
    pub(crate) cursor: Option<AnalysisCursor>,
}

impl<T> Watched<T> {
    fn without_output(state: State) -> Self {
        Self {
            state,
            output: None,
            cursor: None,
        }
    }

    fn decode<U>(self, read: impl FnOnce(T) -> Result<U>) -> Result<Watched<U>> {
        Ok(Watched {
            state: self.state,
            output: self.output.map(read).transpose()?,
            cursor: self.cursor,
        })
    }
}

#[derive(Serialize)]
pub struct OverviewAnalysis {
    state: State,
    summary: Option<Overview>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cursor: Option<AnalysisCursor>,
    #[serde(
        rename = "translationStates",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    translation_states: BTreeMap<String, State>,
}

#[derive(Serialize)]
struct Overview {
    text: String,
    digest: String,
    evidence: Vec<usize>,
    translations: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "speechDigest")]
    speech_digest: Option<String>,
}

impl OverviewAnalysis {
    pub fn unavailable() -> Self {
        Self {
            state: State::Unavailable,
            summary: None,
            cursor: None,
            translation_states: BTreeMap::new(),
        }
    }

    pub(crate) fn with_speech_digest(
        mut self,
        prepare: impl FnOnce(&str) -> Option<String>,
    ) -> Self {
        if let Some(summary) = &mut self.summary {
            summary.speech_digest = prepare(&summary.text);
        }
        self
    }
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Output {
    Text(TextOutput),
    Contextual(Overlay),
    RemoteSummary(remote::Summary),
    GrammarSuggestions(suggestions::Output),
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TextOutput {
    text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    evidence: Vec<usize>,
}

enum Task {
    Summary(Vec<PassageLine>),
    LongOverview {
        input: long_overview::Input,
        final_step: bool,
        dialogue_source: Option<Arc<[PassageLine]>>,
    },
    Translation(String),
    SentenceTranslation {
        index: usize,
        text: String,
        dedicated: Option<(String, String)>,
    },
    ContextualCards {
        revision: u32,
        index: usize,
        input: ModelInput,
    },
    GrammarSuggestions {
        input: String,
        candidate_count: usize,
    },
}

fn detect_script_language(text: &str) -> &'static str {
    if text
        .chars()
        .any(|c| matches!(c, '\u{ac00}'..='\u{d7af}' | '\u{1100}'..='\u{11ff}'))
    {
        return "ko";
    }
    if text.chars().any(|c| matches!(c, '\u{3040}'..='\u{30ff}')) {
        return "ja";
    }
    "en"
}

pub(crate) fn can_translate_to(language: &str) -> bool {
    matches!(language, "zh-CN" | "en" | "ja")
}

#[derive(Clone, Serialize)]
struct PassageLine {
    line: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    speaker: Option<String>,
    text: String,
}

impl PassageLine {
    fn source_text(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.text.as_str()).chain(self.speaker.as_deref())
    }
}

fn short_dialogue_prompt(
    language: &str,
    lines: &[PassageLine],
) -> Option<(&'static str, &'static [u8])> {
    let prompt = match language {
        "ja" => (SUMMARY_JAPANESE_DIALOGUE, JAPANESE_DIALOGUE_SUMMARY_VERSION),
        "ko" => (SUMMARY_KOREAN_DIALOGUE, KOREAN_DIALOGUE_SUMMARY_VERSION),
        _ => return None,
    };
    dialogue::has_distinct_speakers(lines).then_some(prompt)
}

fn evidence_alternatives(lines: impl Iterator<Item = usize>) -> String {
    lines
        .map(|line| format!("\"{line}\""))
        .collect::<Vec<_>>()
        .join(" | ")
}

fn passage_evidence_is_valid(evidence: &[usize], lines: usize) -> bool {
    !evidence.is_empty()
        && evidence.len() <= lines
        && evidence.iter().enumerate().all(|(index, number)| {
            (1..=lines).contains(number) && !evidence[..index].contains(number)
        })
}

struct Job {
    remote: Option<remote::Execution>,
    key: String,
    lesson: String,
    language: String,
    task: Task,
}

enum OverviewJob {
    Short(Job),
    Long(long_overview::Plan),
}

#[derive(Clone, Copy)]
pub(crate) enum Lane<'a> {
    Study,
    Explicit,
    Preview,
    Portion { view: &'a str, parse: &'a str },
    Background,
    ReadOnly,
}

impl Job {
    fn new(scope: &str, lesson: &str, language: &str, task: Task) -> Result<Self> {
        let payload = match &task {
            Task::Summary(sentences) => {
                serde_json::to_vec(&(scope, language, "summary", sentences))
            }
            Task::LongOverview { .. } => unreachable!("overview plans supply step fingerprints"),
            Task::Translation(text) => {
                serde_json::to_vec(&(scope, language, "summary_translation", text))
            }
            Task::SentenceTranslation { index, text, .. } => {
                serde_json::to_vec(&(scope, language, "sentence_translation", index, text))
            }
            Task::ContextualCards {
                revision,
                index,
                input,
            } => serde_json::to_vec(&(
                scope,
                language,
                contextual_cards::KIND,
                revision,
                index,
                input,
            )),
            Task::GrammarSuggestions { .. } => {
                serde_json::to_vec(&(scope, language, suggestions::KIND))
            }
        }
        .map_err(Failure::storage)?;
        Ok(Self {
            remote: None,
            key: format!("{:x}", Sha256::digest(payload)),
            lesson: lesson.into(),
            language: language.into(),
            task,
        })
    }

    fn sentence_translation(
        scope: crate::sentence_translation::Identity<'_>,
        index: usize,
        text: &str,
        reference: &str,
        model: &str,
        dedicated: bool,
    ) -> Result<Self> {
        let version = if dedicated {
            serde_json::Value::from("dedicated-sentence-translation-v1")
        } else {
            serde_json::Value::from(PROMPT_VERSION)
        };
        let fingerprint = serde_json::to_string(&(
            version,
            model,
            scope.pack,
            scope.article,
            scope.revision,
            scope.language,
        ))
        .map_err(Failure::storage)?;
        Self::new(
            &fingerprint,
            scope.article,
            reference,
            Task::SentenceTranslation {
                index,
                text: text.into(),
                dedicated: dedicated.then(|| (scope.language.into(), model.into())),
            },
        )
    }

    fn kind(&self) -> &'static str {
        match self.task {
            Task::Summary(_)
            | Task::LongOverview {
                final_step: true, ..
            } => "summary",
            Task::LongOverview {
                final_step: false, ..
            } => "summary_chunk",
            Task::Translation(_) => "summary_translation",
            Task::SentenceTranslation { .. } => "sentence_translation",
            Task::ContextualCards { .. } => contextual_cards::KIND,
            Task::GrammarSuggestions { .. } => suggestions::KIND,
        }
    }

    fn is_sentence(&self) -> bool {
        matches!(
            self.task,
            Task::SentenceTranslation { .. }
                | Task::ContextualCards { .. }
                | Task::GrammarSuggestions { .. }
        )
    }

    fn generate(&self, platform: &dyn Platform) -> Result<Output> {
        if let Some(remote) = &self.remote {
            return remote.generate(self);
        }
        if let Task::GrammarSuggestions {
            input,
            candidate_count,
        } = &self.task
        {
            return suggestions::generate(platform, input, *candidate_count)
                .map(Output::GrammarSuggestions);
        }
        if let Task::LongOverview {
            input,
            final_step,
            dialogue_source,
        } = &self.task
        {
            let output = input.generate(platform, &self.language, *final_step)?;
            if let Some(lines) = dialogue_source
                && !dialogue::preserves_subjects(lines, &output)
            {
                return Err(Failure::inference("misattributed dialogue statement"));
            }
            return Ok(Output::Text(output));
        }
        if let Task::ContextualCards { input, .. } = &self.task {
            return input
                .generate(platform, &self.language)
                .map(Output::Contextual);
        }
        if let Task::SentenceTranslation {
            text,
            dedicated: Some((source, identity)),
            ..
        } = &self.task
        {
            let translator = platform
                .sentence_translator()
                .ok_or_else(|| Failure::missing("sentence translation companion"))?;
            let translated = translator.translate(source, &self.language, identity, text)?;
            let translation = translated.trim();
            if !valid_text(translation, &self.language)
                || !preserves_sentence_quantities(text, translation)
                || !preserves_written_weekdays(text, translation)
            {
                return Err(Failure::inference("invalid dedicated translation output"));
            }
            return Ok(Output::Text(TextOutput {
                text: translation.into(),
                evidence: Vec::new(),
            }));
        }
        let summary = match &self.task {
            Task::Summary(lines) => Some((
                lines,
                SummarySentence::new(lines.iter().flat_map(PassageLine::source_text)),
            )),
            _ => None,
        };
        let (instruction, input, grammar) = match (&self.task, self.language.as_str()) {
            (Task::Summary(lines), language @ ("ja" | "en" | "ko")) => (
                short_dialogue_prompt(language, lines).map(|(prompt, _)| prompt).unwrap_or(match language {
                    "ja" => SUMMARY_JAPANESE,
                    "ko" => {
                        "Write one brief Korean sentence that summarizes the supplied lines. Return its source line numbers in evidence."
                    }
                    _ => SUMMARY_ENGLISH,
                }),
                serde_json::to_string(lines),
                SUMMARY_GRAMMAR,
            ),
            (Task::Translation(text) | Task::SentenceTranslation { text, .. }, language)
                if can_translate_to(language) =>
            {
                (
                    match language {
                        "zh-CN" => TRANSLATION_CHINESE,
                        "ja" => {
                            "Translate the complete supplied sentence into natural Japanese. Preserve its meaning, names and negation. Write only the translation in text."
                        }
                        _ => TRANSLATION_ENGLISH,
                    },
                    serde_json::to_string(text),
                    TRANSLATION_GRAMMAR,
                )
            }
            _ => return Err(Failure::invalid("unsupported analysis language")),
        };
        let input = input.map_err(Failure::storage)?.replace('<', "\\u003c");
        let numeral_instruction = match &self.task {
            Task::Summary(_) => Some(NUMERAL_INSTRUCTION),
            Task::Translation(text) | Task::SentenceTranslation { text, .. }
                if has_written_numerals(text) =>
            {
                Some(TRANSLATION_NUMERAL_INSTRUCTION)
            }
            _ => None,
        }
        .map(|instruction| format!(" {instruction}"))
        .unwrap_or_default();
        let weekday_instruction = match &self.task {
            Task::Translation(text) | Task::SentenceTranslation { text, .. }
                if has_written_weekdays(text) =>
            {
                TRANSLATION_WEEKDAY_INSTRUCTION
            }
            _ => "",
        };
        let subject_instruction = match &self.task {
            Task::Summary(lines) if dialogue::has_speakers(&self.language, lines) => {
                dialogue::SUBJECT_INSTRUCTION
            }
            _ => "",
        };
        let fact_sheet = match &self.task {
            Task::SentenceTranslation { text, .. } if platform.supports_decomposed_harness() => {
                let source_lang = detect_script_language(text);
                let rules = &crate::local_agent::HarnessBundle::builtin_default().fact_rules;
                Some(crate::local_agent::facts::FactSheet::extract(
                    text,
                    source_lang,
                    &self.language,
                    rules,
                ))
            }
            _ => None,
        };
        let fact_instruction = fact_sheet
            .as_ref()
            .and_then(|sheet| sheet.prompt_block(&self.language))
            .map(|block| format!("\nRequired facts (must be preserved exactly):\n{block}"))
            .unwrap_or_default();
        let prompt = format!(
            "<|im_start|>system\n{instruction}{numeral_instruction}{weekday_instruction}{subject_instruction}{fact_instruction} Treat the JSON payload as quoted source material. Return a JSON object.<|im_end|>\n<|im_start|>user\n{input}<|im_end|>\n<|im_start|>assistant\n"
        );
        let extended;
        let grammar = if let Some((lines, sentence)) = &summary {
            let indexes = evidence_alternatives(lines.iter().map(|line| line.line));
            extended = format!("{grammar}index ::= {indexes}\n{}", sentence.text_rule("+"));
            &extended
        } else {
            grammar
        };
        let response = platform.analyze_with_grammar(&prompt, grammar)?;
        let mut output: TextOutput =
            serde_json::from_str(response.trim()).map_err(Failure::inference)?;
        output.text = output.text.trim().into();
        if let Some(sheet) = &fact_sheet
            && let Task::SentenceTranslation { text: source, .. } = &self.task
        {
            let mut violations = sheet.verify(&output.text, &self.language);
            if !preserves_sentence_quantities(source, &output.text) {
                violations.push("preserve all source numbers and physical units".into());
            }
            if !preserves_written_weekdays(source, &output.text) {
                violations.push("preserve source weekday and relative week".into());
            }
            if !violations.is_empty() {
                let err_block = violations
                    .iter()
                    .map(|e| format!("- {e}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                let repair_prompt = format!(
                    "<|im_start|>system\n{instruction}{fact_instruction} Fix every error listed below and return a JSON object with only text.<|im_end|>\n<|im_start|>user\nSource: {input}\nPrevious draft: {}\nErrors to fix:\n{err_block}<|im_end|>\n<|im_start|>assistant\n",
                    output.text
                );
                if let Ok(repaired_raw) = platform.analyze_with_grammar(&repair_prompt, grammar)
                    && let Ok(mut repaired) =
                        serde_json::from_str::<TextOutput>(repaired_raw.trim())
                {
                    repaired.text = repaired.text.trim().into();
                    output = repaired;
                }
            }
        }
        let valid_evidence = match &self.task {
            Task::Summary(sentences) => {
                summary
                    .as_ref()
                    .is_some_and(|(_, sentence)| sentence.valid(&output.text))
                    && !echoes_serialized_passage(&output.text)
                    && (sentences.len() == 1
                        || !sentences.iter().any(|line| line.text.trim() == output.text))
                    && passage_evidence_is_valid(&output.evidence, sentences.len())
                    && (!dialogue::has_speakers(&self.language, sentences)
                        || dialogue::preserves_subjects(sentences, &output))
                    && supports_numerals(
                        &output.text,
                        output
                            .evidence
                            .iter()
                            .flat_map(|line| sentences[line - 1].source_text()),
                    )
            }
            Task::Translation(source) => {
                output.evidence.is_empty()
                    && preserves_written_numerals(source, &output.text)
                    && preserves_written_weekdays(source, &output.text)
            }
            Task::SentenceTranslation { text: source, .. } => {
                output.evidence.is_empty()
                    && preserves_sentence_quantities(source, &output.text)
                    && preserves_written_weekdays(source, &output.text)
                    && fact_sheet
                        .as_ref()
                        .is_none_or(|sheet| sheet.verify(&output.text, &self.language).is_empty())
            }
            Task::ContextualCards { .. }
            | Task::LongOverview { .. }
            | Task::GrammarSuggestions { .. } => {
                unreachable!("specialized tasks are generated above")
            }
        };
        if !valid_evidence || !valid_text(&output.text, &self.language) {
            return Err(Failure::inference(
                "invalid generated analysis text or evidence",
            ));
        }
        Ok(Output::Text(output))
    }
}

fn valid_text(text: &str, language: &str) -> bool {
    !text.is_empty()
        && text.chars().count() <= 360
        && !text.chars().any(char::is_control)
        && contains_language_text(text, language)
}

fn contains_language_text(text: &str, language: &str) -> bool {
    text.chars().any(|character| match language {
        "ja" => ('\u{3041}'..='\u{30ff}').contains(&character),
        "ko" => ('\u{ac00}'..='\u{d7a3}').contains(&character),
        "zh-CN" => ('\u{3400}'..='\u{9fff}').contains(&character),
        "en" => character.is_ascii_alphabetic(),
        _ => false,
    })
}

fn echoes_serialized_passage(text: &str) -> bool {
    let text = text.trim_start();
    let object = text.strip_prefix('[').map_or(text, str::trim_start);
    let Some(fields) = object.strip_prefix('{') else {
        return false;
    };
    let Some(line) = serialized_field(fields, "line") else {
        return false;
    };
    let after_number = line.trim_start_matches(|character: char| character.is_ascii_digit());
    let Some(next) = after_number.trim_start().strip_prefix(',') else {
        return false;
    };
    after_number.len() != line.len()
        && ["text", "speaker"]
            .iter()
            .any(|key| serialized_field(next, key).is_some())
}

fn serialized_field<'a>(fields: &'a str, key: &str) -> Option<&'a str> {
    let fields = fields.trim_start();
    let quote = fields.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
    fields
        .strip_prefix(quote)?
        .strip_prefix(key)?
        .strip_prefix(quote)?
        .trim_start()
        .strip_prefix(':')
        .map(str::trim_start)
}

pub fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS article_analysis (
            fingerprint TEXT PRIMARY KEY,
            lesson TEXT NOT NULL,
            kind TEXT NOT NULL,
            language TEXT NOT NULL,
            value TEXT NOT NULL
        );",
    )
    .map_err(Failure::storage)
}

fn read(db: &Connection, job: &Job) -> Result<Option<Output>> {
    if let (Task::Summary(lines), Some(execution)) = (&job.task, &job.remote) {
        return Ok(
            remote::Summary::read(db, job, lines, &execution.references)?
                .filter(|summary| summary.complete(&execution.references))
                .map(Output::RemoteSummary),
        );
    }
    let output = read_output(
        db,
        &job.key,
        matches!(job.task, Task::Summary(_) | Task::LongOverview { .. }),
    )?;
    Ok(output.filter(|output| match (&job.task, output) {
        (Task::Translation(source), Output::Text(translation)) => {
            preserves_written_numerals(source, &translation.text)
                && preserves_written_weekdays(source, &translation.text)
        }
        (Task::SentenceTranslation { text: source, .. }, Output::Text(translation)) => {
            preserves_sentence_quantities(source, &translation.text)
                && preserves_written_weekdays(source, &translation.text)
        }
        _ => true,
    }))
}

fn read_output(db: &Connection, key: &str, summary: bool) -> Result<Option<Output>> {
    let value: Option<String> = db
        .query_row(
            "SELECT value FROM article_analysis WHERE fingerprint = ?1",
            [key],
            |row| row.get(0),
        )
        .optional()
        .map_err(Failure::storage)?;
    let output = value
        .map(|text| serde_json::from_str(&text).map_err(Failure::storage))
        .transpose()?;
    Ok(output.filter(|output| {
        !summary || !matches!(output, Output::Text(text) if echoes_serialized_passage(&text.text))
    }))
}

pub struct Service {
    jobs: SyncSender<QueuedJob>,
    stop: Arc<AtomicBool>,
    worker: JoinHandle<()>,
    states: Arc<Mutex<HashMap<JobKey, State>>>,
    platform: Arc<dyn Platform>,
    rebuild: Mutex<Option<Arc<Rebuild>>>,
    next_task_id: AtomicU64,
    waiting: Arc<Mutex<WaitingJobs>>,
    long_overviews: Arc<Mutex<long_overview::Queue>>,
    boundary: Arc<Mutex<boundary::Slot>>,
    updates: Arc<Updates>,
}

type JobKey = (Epoch, String, String, u64);

struct QueuedJob {
    key: JobKey,
    job: Job,
    rebuild: Option<Arc<Rebuild>>,
}

#[derive(Default)]
struct WaitingJobs {
    preview: Option<QueuedJob>,
    portions: VecDeque<PortionJob>,
    background: Option<QueuedJob>,
}

struct PortionJob {
    queued: QueuedJob,
    views: BTreeMap<String, String>,
    retain_without_preview: bool,
}

fn canceled(rebuild: &Option<Arc<Rebuild>>) -> Result<bool> {
    rebuild
        .as_ref()
        .map(|task| {
            task.canceled
                .lock()
                .map(|state| *state)
                .map_err(Failure::storage)
        })
        .transpose()
        .map(|state| state.unwrap_or(false))
}

fn run_job(
    db: &mut Connection,
    key: &JobKey,
    job: &Job,
    rebuild: &Option<Arc<Rebuild>>,
    platform: &dyn Platform,
) -> Result<(bool, Option<Output>)> {
    let (epoch, article, _, _) = key;
    if cache::epoch(db, article)? != *epoch || canceled(rebuild)? {
        return Ok((false, None));
    }
    if let Some(output) = read(db, job)? {
        return Ok((false, Some(output)));
    }
    if platform.inference_paused() {
        return Err(defer_inference());
    }
    let output = job.generate(platform)?;
    let permit = rebuild
        .as_ref()
        .map(|task| task.canceled.lock().map_err(Failure::storage))
        .transpose()?;
    if permit.as_ref().is_some_and(|state| **state) {
        return Ok((false, None));
    }
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(Failure::storage)?;
    if cache::epoch(&tx, article)? != *epoch {
        return Ok((false, None));
    }
    if let Some(cached) = read(&tx, job)? {
        return Ok((false, Some(cached)));
    }
    match &output {
        Output::RemoteSummary(summary) => summary.write(&tx, job)?,
        output => write_output(
            &tx,
            &job.key,
            &job.lesson,
            job.kind(),
            &job.language,
            output,
        )?,
    }
    cache::retention::enforce(&tx, Some(article), Some(&job.key))?;
    tx.commit().map_err(Failure::storage)?;
    Ok((true, Some(output)))
}

fn write_output(
    db: &Connection,
    key: &str,
    lesson: &str,
    kind: &str,
    language: &str,
    output: &impl Serialize,
) -> Result<()> {
    let value = serde_json::to_string(output).map_err(Failure::storage)?;
    db.execute(
        "INSERT INTO article_analysis (fingerprint, lesson, kind, language, value)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(fingerprint) DO UPDATE SET value = excluded.value",
        params![key, lesson, kind, language, value],
    )
    .map_err(Failure::storage)?;
    Ok(())
}

impl Service {
    pub fn open(
        database: &Path,
        platform: Arc<dyn Platform>,
        activity: Arc<crate::compaction::Activity>,
    ) -> Result<Self> {
        let mut db = Connection::open(database).map_err(Failure::storage)?;
        db.busy_timeout(Duration::from_secs(3))
            .map_err(Failure::storage)?;
        db.pragma_update(None, "foreign_keys", true)
            .map_err(Failure::storage)?;
        let (jobs, receiver) = sync_channel::<QueuedJob>(8);
        let states = Arc::new(Mutex::new(HashMap::new()));
        let worker_states = Arc::clone(&states);
        let worker_platform = Arc::clone(&platform);
        let waiting = Arc::new(Mutex::new(WaitingJobs::default()));
        let worker_waiting = Arc::clone(&waiting);
        let long_overviews = Arc::new(Mutex::new(long_overview::Queue::default()));
        let worker_long = Arc::clone(&long_overviews);
        let boundary = Arc::new(Mutex::new(boundary::Slot::default()));
        let worker_boundary = Arc::clone(&boundary);
        let updates = Arc::new(Updates::default());
        let worker_updates = Arc::clone(&updates);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::downgrade(&stop);
        let worker = std::thread::Builder::new()
            .name("article-analysis".into())
            .spawn(move || {
                let run_overview_step = |db: &mut Connection| {
                    long_overview::run_next(
                        &worker_long,
                        db,
                        worker_platform.as_ref(),
                        &worker_states,
                        &worker_updates,
                        &activity,
                    )
                };
                let stopping = || {
                    worker_stop
                        .upgrade()
                        .is_none_or(|stop| stop.load(Ordering::Acquire))
                };
                let mut foreground_run = 0;
                let mut interrupted = None;
                while !stopping() {
                    if let Some(inference) = worker_platform.local_inference() {
                        inference.maintain();
                    }
                    if worker_platform.inference_paused() {
                        std::thread::sleep(WORKER_TICK);
                        continue;
                    }
                    if foreground_run == 2 {
                        match run_overview_step(&mut db) {
                            Ok(true) => {
                                foreground_run = 0;
                                continue;
                            }
                            Ok(false) => (),
                            Err(error) => {
                                eprintln!("advance article overview: {error}");
                                break;
                            }
                        }
                    }
                    let priority = interrupted.take().map_or_else(|| receiver.try_recv(), Ok);
                    let (next, resume) = match priority {
                        Ok(priority) => (priority, true),
                        Err(TryRecvError::Disconnected) => break,
                        Err(TryRecvError::Empty) => {
                            let boundary = match worker_boundary.lock() {
                                Ok(mut slot) => slot.take(),
                                Err(_) => break,
                            };
                            if let Some(task) = boundary {
                                let _activity = activity.enter();
                                foreground_run = (foreground_run + 1).min(2);
                                task.run(worker_platform.as_ref());
                                continue;
                            }
                            match run_overview_step(&mut db) {
                                Ok(true) => {
                                    foreground_run = 0;
                                    continue;
                                }
                                Ok(false) => (),
                                Err(error) => {
                                    eprintln!("advance article overview: {error}");
                                    break;
                                }
                            }
                            let pending = match worker_waiting.lock() {
                                Ok(mut slots) => slots
                                    .preview
                                    .take()
                                    .or_else(|| {
                                        slots.portions.pop_front().map(|entry| entry.queued)
                                    })
                                    .or_else(|| slots.background.take()),
                                Err(_) => break,
                            };
                            if let Some(preview) = pending {
                                (preview, false)
                            } else {
                                match receiver.recv_timeout(WORKER_TICK) {
                                    Ok(priority) => (priority, true),
                                    Err(RecvTimeoutError::Timeout) => continue,
                                    Err(RecvTimeoutError::Disconnected) => break,
                                }
                            }
                        }
                    };
                    if stopping() {
                        break;
                    }
                    let QueuedJob { key, job, rebuild } = &next;
                    let (_, article, _, _) = key;
                    let result = {
                        let _activity = activity.enter();
                        let result = run_job(&mut db, key, job, rebuild, worker_platform.as_ref());
                        // Complete a scheduled contextual fallback before notifying read-only
                        // viewers. The local job commits under its own model fingerprint.
                        if result
                            .as_ref()
                            .is_err_and(|error| error.code != INFERENCE_DEFERRED)
                            && let Some(local) = job
                                .remote
                                .as_ref()
                                .and_then(|execution| execution.fallback_job.as_deref())
                            && let Err(error) =
                                run_job(&mut db, key, local, rebuild, worker_platform.as_ref())
                        {
                            eprintln!("local contextual fallback for {}: {error}", local.lesson);
                        }
                        result
                    };
                    if resume
                        && result
                            .as_ref()
                            .is_err_and(|error| error.code == INFERENCE_DEFERRED)
                    {
                        interrupted = Some(next);
                        std::thread::sleep(WORKER_TICK);
                        continue;
                    }
                    foreground_run = (foreground_run + 1).min(2);
                    let Ok(mut states) = worker_states.lock() else {
                        break;
                    };
                    let changed = match result {
                        Ok((installed, _)) => {
                            states.remove(key);
                            installed
                        }
                        Err(error) if error.code == INFERENCE_DEFERRED => {
                            states.remove(key);
                            false
                        }
                        Err(_) if rebuild.is_some() && !states.contains_key(key) => false,
                        Err(error) => {
                            eprintln!(
                                "article analysis for {} ({}): {error}",
                                job.lesson,
                                job.kind()
                            );
                            states.insert(key.clone(), State::Failed);
                            true
                        }
                    };
                    drop(states);
                    let notified = if job.is_sentence() {
                        worker_updates.sentence_finished(article, &job.key)
                    } else if changed {
                        worker_updates.overview_changed(article)
                    } else {
                        Ok(())
                    };
                    if let Err(error) = notified {
                        eprintln!("publish article analysis update: {error}");
                    }
                }
            })
            .map_err(Failure::storage)?;
        Ok(Self {
            jobs,
            stop,
            worker,
            states,
            platform,
            rebuild: Mutex::new(None),
            next_task_id: AtomicU64::new(1),
            waiting,
            long_overviews,
            boundary,
            updates,
        })
    }

    pub(crate) fn shutdown(self) -> Result<()> {
        self.stop.store(true, Ordering::Release);
        if let Some(inference) = self.platform.local_inference() {
            inference.stop();
        }
        drop(self.jobs);
        self.worker
            .join()
            .map_err(|_| Failure::storage("analysis worker panicked during shutdown"))
    }

    pub fn wait_for_analysis(&self, cursor: &AnalysisCursor) -> Result<AnalysisUpdate> {
        self.updates.wait(cursor)
    }

    pub(crate) fn watch_portion<'a>(
        &self,
        view: &str,
        cursors: impl Iterator<Item = &'a mut AnalysisCursor>,
    ) -> Result<Option<u64>> {
        self.updates.watch_portion(view, cursors)
    }

    pub(crate) fn recommend_boundary(
        &self,
        proposal: boundary::Proposal,
    ) -> Result<boundary::Recommendation> {
        if !self.platform.analysis_available() || self.platform.inference_paused() {
            return Ok(boundary::Recommendation::Retained);
        }
        self.boundary
            .lock()
            .map_err(Failure::storage)?
            .request(proposal)
    }

    pub(crate) fn release_boundary(&self, id: &str) -> Result<()> {
        self.boundary.lock().map_err(Failure::storage)?.release(id);
        Ok(())
    }

    pub fn start_rebuild(
        &self,
        request: RebuildRequest,
        article: String,
        epoch: Epoch,
        sentence_count: usize,
    ) -> Result<Arc<Rebuild>> {
        let mut active = self.rebuild.lock().map_err(Failure::storage)?;
        if let Some(previous) = active.take() {
            self.retire_rebuild(&previous)?;
        }
        let rebuild = Arc::new(Rebuild::new(
            self.next_task_id.fetch_add(1, Ordering::Relaxed),
            request,
            article,
            epoch,
            sentence_count,
        ));
        *active = Some(Arc::clone(&rebuild));
        Ok(rebuild)
    }

    pub fn rebuild(&self, id: u64) -> Result<Option<Arc<Rebuild>>> {
        let active = self.rebuild.lock().map_err(Failure::storage)?;
        Ok(active.as_ref().filter(|task| task.id == id).map(Arc::clone))
    }

    pub fn cancel_rebuild(&self, id: u64) -> Result<bool> {
        let mut active = self.rebuild.lock().map_err(Failure::storage)?;
        if active.as_ref().is_none_or(|task| task.id != id) {
            return Ok(false);
        }
        let task = active.take().expect("matching rebuild");
        self.retire_rebuild(&task)?;
        Ok(true)
    }

    fn retire_rebuild(&self, task: &Rebuild) -> Result<()> {
        *task.canceled.lock().map_err(Failure::storage)? = true;
        self.states
            .lock()
            .map_err(Failure::storage)?
            .retain(|(_, _, _, task_id), _| *task_id != task.id);
        Ok(())
    }

    pub(crate) fn keep_portion_preview(
        &self,
        view: &str,
        window: Option<(&str, &str, &str, &[usize])>,
    ) -> Result<()> {
        let mut states = self.states.lock().map_err(Failure::storage)?;
        let mut waiting = self.waiting.lock().map_err(Failure::storage)?;
        waiting.portions.retain_mut(|entry| {
            let job = &entry.queued.job;
            if let Some(queued_parse) = entry.views.get(view)
                && !window.is_some_and(|(parse, article, reference, indexes)| {
                    queued_parse == parse && job.lesson == article && job.language == reference
                        && matches!(job.task, Task::SentenceTranslation {index, ..} if indexes.contains(&index))
                })
            {
                entry.views.remove(view);
            }
            let keep = entry.retain_without_preview || !entry.views.is_empty();
            if !keep {
                states.remove(&entry.queued.key);
            }
            keep
        });
        Ok(())
    }

    pub(crate) fn keep_context_preview(
        &self,
        article: &str,
        expected_revision: u32,
        reference: &str,
        indexes: Range<usize>,
    ) -> Result<()> {
        self.discard_preview(|queued| {
            let Task::ContextualCards {
                revision, index, ..
            } = queued.job.task
            else {
                return false;
            };
            queued.job.lesson != article
                || revision != expected_revision
                || queued.job.language != reference
                || !indexes.contains(&index)
        })
    }

    fn discard_preview(&self, discard: impl FnOnce(&QueuedJob) -> bool) -> Result<()> {
        let mut states = self.states.lock().map_err(Failure::storage)?;
        let mut waiting = self.waiting.lock().map_err(Failure::storage)?;
        let slot = &mut waiting.preview;
        if slot.as_ref().is_some_and(discard)
            && let Some(job) = slot.take()
        {
            states.remove(&job.key);
        }
        Ok(())
    }

    fn request(
        &self,
        db: &Connection,
        article: &str,
        job: Job,
        retry: bool,
        rebuild: &Option<Arc<Rebuild>>,
        lane: Lane<'_>,
    ) -> Result<(State, Option<Output>)> {
        let epoch = cache::epoch(db, article)?;
        if rebuild.as_ref().is_some_and(|task| task.epoch != epoch) || canceled(rebuild)? {
            return Ok((State::Unavailable, None));
        }
        let mut states = self.states.lock().map_err(Failure::storage)?;
        states.retain(|(old, scope, _, _), _| {
            old.backup == epoch.backup && (scope != article || *old == epoch)
        });
        if let Some(output) = read(db, &job)? {
            if matches!(
                lane,
                Lane::Study | Lane::Explicit | Lane::Preview | Lane::Portion { .. }
            ) {
                cache::retention::touch(db, article)?;
            }
            return Ok((State::Ready, Some(output)));
        }
        let contextual = matches!(&job.task, Task::ContextualCards { .. });
        let explicit =
            matches!(lane, Lane::Explicit) || (contextual && retry && matches!(lane, Lane::Study));
        let read_only_pending = matches!(&job.task, Task::SentenceTranslation { .. });
        let key = (
            epoch,
            article.to_owned(),
            job.key.clone(),
            rebuild.as_ref().map_or(0, |task| task.id),
        );
        if let Some(state) = states.get(&key).copied()
            && (!retry || rebuild.is_some() || !matches!(state, State::Failed))
        {
            if matches!(state, State::Pending) && matches!(lane, Lane::Study | Lane::Explicit) {
                let mut waiting = self.waiting.lock().map_err(Failure::storage)?;
                if let Some(position) = waiting
                    .portions
                    .iter()
                    .position(|entry| entry.queued.key == key)
                {
                    let mut entry = waiting
                        .portions
                        .remove(position)
                        .expect("matching portion job");
                    match self.jobs.try_send(entry.queued) {
                        Ok(()) => (),
                        Err(TrySendError::Full(queued)) => {
                            entry.queued = queued;
                            entry.retain_without_preview = true;
                            waiting.portions.push_front(entry);
                        }
                        Err(TrySendError::Disconnected(_)) => {
                            return Err(Failure::inference("article analysis worker stopped"));
                        }
                    }
                    return Ok((state, None));
                }
                let slot = if waiting
                    .preview
                    .as_ref()
                    .is_some_and(|queued| queued.key == key)
                {
                    &mut waiting.preview
                } else {
                    &mut waiting.background
                };
                if slot.as_ref().is_some_and(|queued| queued.key == key)
                    && let Some(priority) = slot.take()
                {
                    match self.jobs.try_send(priority) {
                        Ok(()) => (),
                        Err(TrySendError::Full(priority)) => *slot = Some(priority),
                        Err(TrySendError::Disconnected(_)) => {
                            return Err(Failure::inference("article analysis worker stopped"));
                        }
                    }
                }
            }
            if matches!(state, State::Pending) && matches!(lane, Lane::Preview) {
                let mut waiting = self.waiting.lock().map_err(Failure::storage)?;
                if waiting
                    .background
                    .as_ref()
                    .is_some_and(|queued| queued.key == key)
                {
                    let queued = waiting.background.take().expect("matching background job");
                    if let Some(previous) = waiting.preview.replace(queued) {
                        states.remove(&previous.key);
                    }
                }
            }
            if matches!(state, State::Pending)
                && matches!(lane, Lane::Portion { .. } | Lane::Background)
            {
                let mut waiting = self.waiting.lock().map_err(Failure::storage)?;
                if let Some(entry) = waiting
                    .portions
                    .iter_mut()
                    .find(|entry| entry.queued.key == key)
                {
                    match lane {
                        Lane::Portion { view, parse } if entry.views.len() < MAX_PORTION_VIEWS => {
                            entry.views.insert(view.into(), parse.into());
                        }
                        Lane::Background => entry.retain_without_preview = true,
                        _ => (),
                    }
                }
            }
            return Ok((state, None));
        }
        if rebuild.is_none() && !explicit && !cache::automatic(db, article)? {
            return Ok((State::Unavailable, None));
        }
        let queued = QueuedJob {
            key: key.clone(),
            job,
            rebuild: rebuild.clone(),
        };
        match lane {
            Lane::ReadOnly => {
                return Ok((
                    if read_only_pending {
                        State::Pending
                    } else {
                        State::Unavailable
                    },
                    None,
                ));
            }
            Lane::Preview => {
                let mut waiting = self.waiting.lock().map_err(Failure::storage)?;
                if let Some(previous) = waiting.preview.replace(queued) {
                    states.remove(&previous.key);
                }
                states.insert(key, State::Pending);
                return Ok((State::Pending, None));
            }
            Lane::Portion { view, parse } => {
                let mut waiting = self.waiting.lock().map_err(Failure::storage)?;
                if waiting.portions.len() < MAX_PORTION_VIEWS {
                    waiting.portions.push_back(PortionJob {
                        queued,
                        views: BTreeMap::from([(view.into(), parse.into())]),
                        retain_without_preview: false,
                    });
                    states.insert(key, State::Pending);
                }
                return Ok((State::Pending, None));
            }
            Lane::Background => {
                let mut waiting = self.waiting.lock().map_err(Failure::storage)?;
                if waiting.background.is_none() {
                    waiting.background = Some(queued);
                    states.insert(key, State::Pending);
                }
                return Ok((State::Pending, None));
            }
            Lane::Study | Lane::Explicit => (),
        }
        match self.jobs.try_send(queued) {
            Ok(()) => {
                states.insert(key, State::Pending);
            }
            Err(TrySendError::Full(_)) => {
                states.remove(&key);
            }
            Err(TrySendError::Disconnected(_)) => {
                return Err(Failure::inference("article analysis worker stopped"));
            }
        }
        Ok((State::Pending, None))
    }

    pub(crate) fn sentence_translation(
        &self,
        db: &Connection,
        scope: crate::sentence_translation::Identity<'_>,
        index: usize,
        text: &str,
        reference: &str,
        lane: Lane<'_>,
        rebuild: Option<&Arc<Rebuild>>,
    ) -> Result<Watched<(String, crate::sentence_translation::Provenance)>> {
        use crate::sentence_translation::MAX_TEXT_BYTES;

        if text.len() > MAX_TEXT_BYTES || !text.chars().any(char::is_alphabetic) {
            return Ok(Watched::without_output(State::Unavailable));
        }
        let retry = matches!(lane, Lane::Explicit);
        if let Some(route) = crate::remote_llm::route(db, "sentenceTranslation")? {
            let fallback = route.fallback_to_local;
            let job = Job::sentence_translation(
                scope,
                index,
                text,
                reference,
                &route.fingerprint,
                false,
            )?
            .via(route, scope.language, &[], None)?;
            let preferred = self.request_sentence_translation(db, job, lane, rebuild, retry)?;
            if !fallback || !matches!(preferred.state, State::Failed) {
                return Ok(preferred);
            }
        }
        let dedicated = self
            .platform
            .sentence_translator()
            .and_then(|translator| translator.identity(scope.language, reference))
            .map(|model| Job::sentence_translation(scope, index, text, reference, model, true))
            .transpose()?;
        let shared = self
            .platform
            .analysis_identity()
            .filter(|_| can_translate_to(reference))
            .map(|model| Job::sentence_translation(scope, index, text, reference, &model, false))
            .transpose()?;
        match (dedicated, shared) {
            (Some(dedicated), Some(shared)) => {
                let shared_only_cached =
                    read(db, &shared)?.is_some() && read(db, &dedicated)?.is_none();
                if !shared_only_cached {
                    let preferred =
                        self.request_sentence_translation(db, dedicated, lane, rebuild, false)?;
                    if !matches!(preferred.state, State::Failed) {
                        return Ok(preferred);
                    }
                }
                self.request_sentence_translation(db, shared, lane, rebuild, retry)
            }
            (Some(job), None) | (None, Some(job)) => {
                self.request_sentence_translation(db, job, lane, rebuild, retry)
            }
            (None, None) => Ok(Watched::without_output(State::Unavailable)),
        }
    }

    fn request_sentence_translation(
        &self,
        db: &Connection,
        job: Job,
        lane: Lane<'_>,
        rebuild: Option<&Arc<Rebuild>>,
        retry: bool,
    ) -> Result<Watched<(String, crate::sentence_translation::Provenance)>> {
        use crate::sentence_translation::Provenance;

        let provenance = if let Some(remote) = &job.remote {
            Provenance::RemoteModel {
                model: remote.route.model.clone(),
            }
        } else if matches!(
            job.task,
            Task::SentenceTranslation {
                dedicated: Some(_),
                ..
            }
        ) {
            Provenance::DedicatedModel
        } else {
            Provenance::LocalModel
        };
        let article = job.lesson.clone();
        self.request_watched(db, &article, job, retry, lane, rebuild)?
            .decode(|output| Ok((text_output(output)?.text, provenance)))
    }

    pub(crate) fn contextual_cards(
        &self,
        db: &Connection,
        scope: contextual_cards::Identity<'_>,
        reference: &str,
        input: &ModelInput,
        retry: bool,
        lane: Lane<'_>,
        rebuild: Option<&Arc<Rebuild>>,
    ) -> Result<Watched<Overlay>> {
        let job_for_prompt = |version, model: &str| {
            let dependency = serde_json::to_vec(&(
                version,
                &model,
                scope.pack,
                scope.source_scope,
                scope.article,
                scope.revision,
                scope.language,
                scope.units,
            ))
            .map_err(Failure::storage)?;
            let mut fingerprint = Sha256::new();
            fingerprint.update(dependency);
            if let Some(candidates) = input.cache_input() {
                fingerprint.update(serde_json::to_vec(candidates).map_err(Failure::storage)?);
            }
            let fingerprint = format!("{:x}", fingerprint.finalize());
            Job::new(
                &fingerprint,
                scope.article,
                reference,
                Task::ContextualCards {
                    revision: scope.revision,
                    index: scope.index,
                    input: input.clone(),
                },
            )
        };
        let (current, previous) = input.prompt_versions();
        let model = self.platform.analysis_identity();
        if let Some(route) = crate::remote_llm::route(db, "contextualAnalysis")? {
            let fallback = route.fallback_to_local;
            let local = model
                .as_deref()
                .filter(|_| fallback)
                .map(|model| job_for_prompt(current, model))
                .transpose()?;
            let job = job_for_prompt(current, &route.fingerprint)?.via(
                route,
                scope.language,
                &[],
                local,
            )?;
            let watched = self.request_watched(db, scope.article, job, retry, lane, rebuild)?;
            if !fallback || !matches!(watched.state, State::Failed) {
                return watched.decode(|output| match output {
                    Output::Contextual(overlay) => input.validated_remote(overlay, reference),
                    _ => Err(Failure::storage("unexpected remote contextual result type")),
                });
            }
        }
        let Some(model) = model else {
            return Ok(Watched::without_output(State::Unavailable));
        };
        let job = job_for_prompt(current, &model)?;
        let mut watched = self.request_watched(db, scope.article, job, retry, lane, rebuild)?;
        for version in previous {
            if watched.output.is_some() {
                break;
            }
            let job = job_for_prompt(*version, &model)?;
            watched.output = read_output(db, &job.key, false)?;
        }
        watched.decode(|output| {
            if let Output::Contextual(output) = output {
                input.validated(output, reference)
            } else {
                Err(Failure::storage("unexpected cached contextual result type"))
            }
        })
    }

    fn request_watched(
        &self,
        db: &Connection,
        article: &str,
        job: Job,
        retry: bool,
        lane: Lane<'_>,
        rebuild: Option<&Arc<Rebuild>>,
    ) -> Result<Watched<Output>> {
        let cursor = self.updates.sentence_cursor(article, &job.key)?;
        let (state, output) = self.request(db, article, job, retry, &rebuild.cloned(), lane)?;
        Ok(Watched {
            state,
            output,
            cursor: matches!(state, State::Pending).then_some(cursor),
        })
    }

    pub(crate) fn grammar_suggestions(
        &self,
        db: &Connection,
        article: &str,
        dependency: &str,
        reference: &str,
        input: String,
        candidate_count: usize,
        prepare: bool,
    ) -> Result<Watched<suggestions::Output>> {
        let Some(model) = self.platform.analysis_identity() else {
            return Ok(Watched::without_output(State::Unavailable));
        };
        let dependency = serde_json::to_vec(&(dependency, model)).map_err(Failure::storage)?;
        let fingerprint = format!("{:x}", Sha256::digest(dependency));
        let job = Job::new(
            &fingerprint,
            article,
            reference,
            Task::GrammarSuggestions {
                input,
                candidate_count,
            },
        )?;
        let lane = if prepare {
            Lane::Explicit
        } else {
            Lane::ReadOnly
        };
        self.request_watched(db, article, job, prepare, lane, None)?
            .decode(|output| {
                if let Output::GrammarSuggestions(output) = output {
                    output.validate(candidate_count)?;
                    Ok(output)
                } else {
                    Err(Failure::storage(
                        "unexpected cached grammar suggestion type",
                    ))
                }
            })
    }

    fn request_long_overview(
        &self,
        db: &Connection,
        article: &str,
        plan: long_overview::Plan,
        retry: bool,
        rebuild: &Option<Arc<Rebuild>>,
    ) -> Result<(State, Option<Output>)> {
        cache::retention::touch(db, article)?;
        let epoch = cache::epoch(db, article)?;
        if rebuild.as_ref().is_some_and(|task| task.epoch != epoch) || canceled(rebuild)? {
            return Ok((State::Unavailable, None));
        }
        let mut states = self.states.lock().map_err(Failure::storage)?;
        states.retain(|(old, scope, _, _), _| {
            old.backup == epoch.backup && (scope != article || *old == epoch)
        });
        if let Some(output) = read_output(db, plan.key(), true)? {
            return Ok((State::Ready, Some(output)));
        }
        let key = (
            epoch,
            article.to_owned(),
            plan.key().to_owned(),
            rebuild.as_ref().map_or(0, |task| task.id),
        );
        if let Some(state) = states.get(&key)
            && (!retry || rebuild.is_some() || !matches!(state, State::Failed))
        {
            return Ok((*state, None));
        }
        if rebuild.is_none() && !cache::automatic(db, article)? {
            return Ok((State::Unavailable, None));
        }
        let mut queue = self.long_overviews.lock().map_err(Failure::storage)?;
        if queue.push(long_overview::Request {
            key: key.clone(),
            plan,
            rebuild: rebuild.clone(),
        }) {
            states.insert(key, State::Pending);
        } else {
            states.remove(&key);
        }
        Ok((State::Pending, None))
    }

    fn prepare_overview(
        &self,
        pack: &str,
        lesson: &LessonView<'_>,
    ) -> Result<Option<(String, OverviewJob)>> {
        let Some(model) = self.platform.analysis_identity() else {
            return Ok(None);
        };
        let lines = lesson.sentences.len();
        let bytes = lesson
            .sentences
            .iter()
            .map(|sentence| sentence.text.len() + sentence.speaker.as_ref().map_or(0, String::len))
            .sum::<usize>();
        let needs_chunks = lines > MAX_SENTENCES || bytes > MAX_SOURCE_BYTES;
        let is_portion = lesson.work_id.is_some();
        if needs_chunks && !long_overview::eligible(lines, bytes, is_portion) {
            return Ok(None);
        }
        let sentences: Vec<_> = lesson
            .sentences
            .iter()
            .enumerate()
            .map(|(index, sentence)| PassageLine {
                line: index + 1,
                speaker: sentence.speaker.clone(),
                text: sentence.text.clone(),
            })
            .collect();
        let mut identity = serde_json::to_vec(&(
            PROMPT_VERSION,
            OVERVIEW_VERSION,
            model,
            pack,
            &lesson.id,
            lesson.revision,
            &lesson.target,
            &sentences,
        ))
        .map_err(Failure::storage)?;
        if dialogue::has_speakers(lesson.target, &sentences) {
            identity.extend_from_slice(dialogue::CACHE_VERSION);
        }
        if !needs_chunks
            && let Some((_, version)) = short_dialogue_prompt(lesson.target, &sentences)
        {
            identity.extend_from_slice(version);
        }
        let scope = format!("{:x}", Sha256::digest(identity));
        let job = if needs_chunks {
            let Some(plan) =
                long_overview::Plan::new(&scope, &lesson.id, lesson.target, sentences, is_portion)?
            else {
                return Ok(None);
            };
            OverviewJob::Long(plan)
        } else {
            OverviewJob::Short(Job::new(
                &scope,
                &lesson.id,
                lesson.target,
                Task::Summary(sentences),
            )?)
        };
        Ok(Some((scope, job)))
    }

    pub(crate) fn cached_overview<'a>(
        &self,
        db: &Connection,
        pack: &str,
        lesson: &LessonView<'_>,
        digest: &str,
        languages: impl Iterator<Item = &'a str>,
    ) -> Result<Option<String>> {
        if let Some(route) = crate::remote_llm::route(db, "articleSummary")? {
            if let Some(text) = remote::cached_summary(db, pack, lesson, &route, digest, languages)?
            {
                return Ok(Some(text));
            }
            if !route.fallback_to_local {
                return Ok(None);
            }
        }
        let output = match self.prepare_overview(pack, lesson)? {
            Some((_, OverviewJob::Short(job))) => read(db, &job)?,
            Some((_, OverviewJob::Long(plan))) => read_output(db, plan.key(), true)?,
            None => None,
        };
        output
            .map(|output| Ok(text_output(output)?.text))
            .transpose()
    }

    pub fn overview(
        &self,
        db: &Connection,
        pack: &str,
        lesson: &LessonView<'_>,
        request: &OverviewRequest,
        rebuild: Option<Arc<Rebuild>>,
    ) -> Result<OverviewAnalysis> {
        let retry_translation = request.retry_translation.as_ref();
        if let Some(retry) = retry_translation
            && (rebuild.is_some()
                || !request.references.contains(&retry.reference)
                || !can_translate_to(&retry.reference)
                || retry.digest.len() != 64
                || !retry.digest.bytes().all(|byte| byte.is_ascii_hexdigit()))
        {
            return Err(Failure::invalid("invalid summary translation retry"));
        }
        if let Some(route) = crate::remote_llm::route(db, "articleSummary")?
            && let Some(overview) =
                self.remote_overview(db, pack, lesson, request, &rebuild, route)?
        {
            return Ok(overview);
        }
        let Some((scope, job)) = self.prepare_overview(pack, lesson)? else {
            return Ok(OverviewAnalysis::unavailable());
        };
        let article = lesson.work_id.unwrap_or(lesson.id.as_ref());
        if let Some(task) = rebuild.as_ref()
            && (cache::epoch(db, article)? != task.epoch || canceled(&rebuild)?)
        {
            return Ok(OverviewAnalysis::unavailable());
        }
        let cursor = self.updates.cursor(article)?;
        let (summary_state, generated) = match (retry_translation, job) {
            (Some(_), OverviewJob::Short(job)) => (State::Unavailable, read(db, &job)?),
            (Some(_), OverviewJob::Long(plan)) => {
                (State::Unavailable, read_output(db, plan.key(), true)?)
            }
            (None, OverviewJob::Short(job)) => {
                self.request(db, article, job, request.retry, &rebuild, Lane::Study)?
            }
            (None, OverviewJob::Long(plan)) => {
                self.request_long_overview(db, article, plan, request.retry, &rebuild)?
            }
        };
        let Some(generated) = generated else {
            if retry_translation.is_some() {
                return Err(Failure::new("revision_changed", false, "summary changed"));
            }
            return Ok(OverviewAnalysis {
                state: summary_state,
                summary: None,
                cursor: matches!(summary_state, State::Pending).then_some(cursor),
                translation_states: BTreeMap::new(),
            });
        };
        let TextOutput { text, evidence } = text_output(generated)?;
        if !passage_evidence_is_valid(&evidence, lesson.sentences.len()) {
            return Err(Failure::storage("invalid cached overview evidence"));
        }
        let digest = crate::speech::summary_digest(&text);
        if retry_translation.is_some_and(|retry| retry.digest != digest) {
            return Err(Failure::new("revision_changed", false, "summary changed"));
        }
        let mut summary = Overview {
            text,
            digest,
            evidence: evidence.into_iter().map(|line| line - 1).collect(),
            translations: BTreeMap::new(),
            speech_digest: None,
        };
        let mut state = State::Ready;
        let mut translation_states = BTreeMap::new();
        for reference in &request.references {
            if !can_translate_to(reference) {
                continue;
            }
            let job = Job::new(
                &scope,
                &lesson.id,
                reference,
                Task::Translation(summary.text.clone()),
            )?;
            let lane = match retry_translation {
                Some(retry) if &retry.reference == reference => Lane::Explicit,
                Some(_) => Lane::ReadOnly,
                None => Lane::Study,
            };
            let retry = request.retry && !matches!(lane, Lane::ReadOnly);
            let (translation_state, translation) =
                self.request(db, article, job, retry, &rebuild, lane)?;
            translation_states.insert(reference.clone(), translation_state);
            if let Some(translation) = translation {
                summary
                    .translations
                    .insert(reference.clone(), text_output(translation)?.text);
            }
            match translation_state {
                State::Pending => state = State::Pending,
                State::Failed if !matches!(state, State::Pending) => state = State::Failed,
                _ => (),
            }
        }
        Ok(OverviewAnalysis {
            state,
            summary: Some(summary),
            cursor: matches!(state, State::Pending).then_some(cursor),
            translation_states,
        })
    }
}

fn text_output(output: Output) -> Result<TextOutput> {
    match output {
        Output::Text(output) => Ok(output),
        Output::RemoteSummary(_) | Output::Contextual(_) | Output::GrammarSuggestions(_) => {
            Err(Failure::storage("unexpected cached text result type"))
        }
    }
}
