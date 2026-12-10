use std::{borrow::Cow, collections::VecDeque, sync::OnceLock};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    Failure, Result, boundary,
    pace::{self, Estimate, Unit},
    pack::{Lesson, LessonView, Sentence},
    practice::{Checkpoint, InputProfile, Selection},
};

const WINDOW_SENTENCES: usize = 36;
const MAX_PORTION_DRAFTS: usize = 128;

#[derive(Deserialize)]
pub struct Work {
    #[serde(flatten)]
    pub lesson: Lesson,
    chapters: Vec<Chapter>,
    #[serde(skip)]
    pub(crate) historical: bool,
    #[serde(skip)]
    parse_id: OnceLock<String>,
}

pub struct WorkView<'a> {
    lesson: &'a Lesson,
    chapters: &'a [Chapter],
    feed: Option<&'a crate::articles::FeedAttribution>,
    source_url: Option<&'a str>,
    parse_provenance: Option<(&'a str, &'a str, &'a str)>,
    cached_parse_id: Option<&'a OnceLock<String>>,
    historical: bool,
}

#[derive(Deserialize, Serialize)]
struct Chapter {
    title: Option<String>,
    start: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkSummary<'a> {
    id: &'a str,
    revision: u32,
    target: &'a str,
    title: &'a str,
    author: &'a str,
    source: &'a str,
    sentence_count: usize,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    historical: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    feed: Option<&'a crate::articles::FeedAttribution>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_url: Option<&'a str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedPortion {
    work_id: String,
    revision: u32,
    lesson_id: String,
    range: Range,
    characters: usize,
    chapter: Option<String>,
}

#[derive(Serialize)]
pub struct ResumablePortion {
    #[serde(flatten)]
    portion: SavedPortion,
    checkpoint: Checkpoint,
}

#[derive(Default)]
pub(crate) struct PortionHistory {
    pub(crate) completed: Vec<SavedPortion>,
    pub(crate) resumable: Vec<ResumablePortion>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Range {
    pub start: usize,
    pub end: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewRequest {
    pub track_id: String,
    #[serde(alias = "articleId")]
    pub work_id: String,
    pub revision: u32,
    parse_id: Option<String>,
    expected_progress_version: Option<String>,
    #[serde(default)]
    next_unread: bool,
    target_characters: Option<usize>,
    target_quantity: Option<usize>,
    target_unit: Option<Unit>,
    input_profile: Option<InputProfile>,
    #[serde(alias = "preferOverTarget")]
    prefer_over: Option<bool>,
    start: Option<usize>,
    end: Option<usize>,
    window_start: Option<usize>,
    suggestion_id: Option<String>,
}

impl PreviewRequest {
    pub fn require_deterministic(&self) -> Result<()> {
        if self.start.is_some() || self.end.is_some() || self.suggestion_id.is_some() {
            return Err(Failure::invalid(
                "deterministic preview does not accept a range",
            ));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviseRequest {
    pub proposal_id: String,
    #[serde(flatten)]
    pub range: Range,
    pub window_start: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BeginRequest {
    pub track_id: String,
    pub work_id: String,
    pub revision: u32,
    pub proposal_id: Option<String>,
    range_token: Option<String>,
    #[serde(flatten)]
    pub range: Range,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview<'a> {
    #[serde(skip)]
    pub draft: Draft,
    pub draft_id: String,
    parse_id: String,
    progress_version: String,
    work: WorkSummary<'a>,
    range: Range,
    resume: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    resumable_portion: Option<ResumablePortion>,
    target_characters: usize,
    target_quantity: usize,
    target_unit: Unit,
    prefer_over: bool,
    characters: usize,
    words: usize,
    estimate: Option<Estimate>,
    covered_sentences: usize,
    typed_sentences: usize,
    unknown_covered_sentences: usize,
    exceeds_target: bool,
    finished: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    proposal_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    range_token: Option<String>,
    chapters: &'a [Chapter],
    sentences: Vec<PreviewSentence<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PreviewSentence<'a> {
    index: usize,
    text: &'a str,
    chapter: Option<&'a str>,
    paragraph_end: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    coverage: Option<Coverage>,
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
// Later variants take precedence when portions or attempts overlap.
enum Coverage {
    Unknown = 1,
    Automatic,
    Skipped,
    Typed,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressRequest {
    pub track_id: String,
    pub article_id: String,
    pub revision: u32,
    parse_id: Option<String>,
}

#[derive(Serialize)]
struct CoveredRange {
    #[serde(flatten)]
    range: Range,
    disposition: Coverage,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProgressSession {
    session_id: String,
    selection: Selection,
    sequence: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ArticleProgress<'a> {
    article_id: &'a str,
    revision: u32,
    parse_id: String,
    progress_version: String,
    covered_ranges: Vec<CoveredRange>,
    next_unvisited_sentence: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    unfinished_session: Option<ProgressSession>,
}

struct Progress {
    coverage: Vec<Option<Coverage>>,
    unfinished: Vec<Range>,
    version: [u8; 32],
}

impl Progress {
    fn version_id(&self, parse_id: &str) -> String {
        let hash = Sha256::new()
            .chain_update(b"typologue-article-progress")
            .chain_update(parse_id)
            .chain_update(self.version);
        format!("{:x}", hash.finalize())
    }

    fn latest_unfinished(&self) -> Option<Range> {
        self.unfinished.first().copied()
    }

    fn unread_range(&self) -> Option<Range> {
        let start = self.coverage.iter().position(Option::is_none)?;
        let end = self.coverage[start..]
            .iter()
            .position(Option::is_some)
            .map_or(self.coverage.len(), |offset| start + offset);
        Some(Range { start, end })
    }
}

#[derive(Clone, Serialize)]
struct Target {
    quantity: usize,
    unit: Unit,
    prefer_over: bool,
    input_profile: InputProfile,
}

#[derive(Clone, Serialize)]
pub struct Draft {
    track_id: String,
    work_id: String,
    revision: u32,
    parse_id: String,
    progress_version: String,
    next_unread: bool,
    target: Target,
    kind: DraftKind,
    pub range: Range,
    pub shortlist_id: Option<String>,
}

#[derive(Clone, Serialize)]
enum DraftKind {
    Deterministic,
    Manual,
    Recommended,
}

impl Draft {
    fn id(&self) -> Result<String> {
        let bytes = serde_json::to_vec(self).map_err(Failure::storage)?;
        Ok(format!("{:x}", Sha256::digest(bytes)))
    }

    pub fn request(
        &self,
        range: Option<Range>,
        window_start: Option<usize>,
        suggestion_id: Option<String>,
    ) -> PreviewRequest {
        PreviewRequest {
            track_id: self.track_id.clone(),
            work_id: self.work_id.clone(),
            revision: self.revision,
            parse_id: Some(self.parse_id.clone()),
            expected_progress_version: Some(self.progress_version.clone()),
            next_unread: self.next_unread,
            target_characters: None,
            target_quantity: Some(self.target.quantity),
            target_unit: Some(self.target.unit),
            input_profile: Some(self.target.input_profile),
            prefer_over: Some(self.target.prefer_over),
            start: range.map(|range| range.start),
            end: range.map(|range| range.end),
            window_start,
            suggestion_id,
        }
    }
}

#[derive(Default)]
pub struct Drafts(VecDeque<(String, Draft)>);

impl Drafts {
    pub fn remember(&mut self, preview: &Preview<'_>) {
        self.0.retain(|(id, _)| *id != preview.draft_id);
        if self.0.len() == MAX_PORTION_DRAFTS {
            self.0.pop_front();
        }
        self.0
            .push_back((preview.draft_id.clone(), preview.draft.clone()));
    }

    pub fn get(&self, id: &str) -> Option<&Draft> {
        self.0
            .iter()
            .find(|(saved, _)| saved == id)
            .map(|(_, draft)| draft)
    }
}

#[derive(Clone, Copy)]
struct Stop {
    end: usize,
    distance: usize,
    chapter_break: bool,
    paragraph_break: bool,
}

impl Stop {
    fn priority(&self) -> (bool, u8, usize, usize) {
        let tier = if self.chapter_break {
            0
        } else if self.paragraph_break {
            1
        } else {
            2
        };
        (self.distance != 0, tier, self.distance, self.end)
    }
}

impl Work {
    pub fn view(&self) -> WorkView<'_> {
        WorkView {
            lesson: &self.lesson,
            chapters: &self.chapters,
            feed: None,
            source_url: None,
            parse_provenance: None,
            cached_parse_id: Some(&self.parse_id),
            historical: self.historical,
        }
    }

    pub fn summary(&self) -> WorkSummary<'_> {
        self.view().summary()
    }

    pub fn portion(&self, range: Range) -> Result<LessonView<'_>> {
        self.view().portion(range)
    }

    pub fn valid_chapters(&self) -> bool {
        self.chapters
            .first()
            .is_some_and(|chapter| chapter.start == 0)
            && self
                .chapters
                .iter()
                .all(|chapter| chapter.start < self.lesson.sentences.len())
            && self
                .chapters
                .windows(2)
                .all(|pair| pair[0].start < pair[1].start)
    }
}

impl<'a> WorkView<'a> {
    pub fn unchaptered(lesson: &'a Lesson) -> Self {
        const OPENING: &[Chapter] = &[Chapter {
            start: 0,
            title: None,
        }];
        Self {
            lesson,
            chapters: OPENING,
            feed: None,
            source_url: None,
            parse_provenance: None,
            cached_parse_id: None,
            historical: false,
        }
    }

    pub fn imported(article: &'a crate::articles::Article) -> Self {
        Self {
            feed: article.feed_attribution(),
            source_url: article.source_url(),
            parse_provenance: Some(article.practice_parse_provenance()),
            cached_parse_id: Some(&article.practice_parse_id),
            ..Self::unchaptered(&article.lesson)
        }
    }

    fn summary(&self) -> WorkSummary<'a> {
        let lesson = self.lesson;
        WorkSummary {
            id: &lesson.id,
            revision: lesson.revision,
            target: &lesson.target,
            title: &lesson.title,
            author: &lesson.author,
            source: &lesson.source,
            sentence_count: lesson.sentences.len(),
            historical: self.historical,
            feed: self.feed,
            source_url: self.source_url,
        }
    }

    pub(crate) fn parse_id(&self, pack: &str) -> Cow<'a, str> {
        let compute =
            || crate::practice::sessions::parse_id(pack, self.lesson, self.parse_provenance);
        match self.cached_parse_id {
            Some(cache) => Cow::Borrowed(cache.get_or_init(compute).as_str()),
            None => Cow::Owned(compute()),
        }
    }

    fn saved_portion(&self, lesson_id: String, range: Range) -> SavedPortion {
        let chapter = self
            .chapters
            .partition_point(|chapter| chapter.start <= range.start)
            .saturating_sub(1);
        SavedPortion {
            work_id: self.lesson.id.clone(),
            revision: self.lesson.revision,
            lesson_id,
            range,
            characters: self.count(range, Unit::Characters),
            chapter: self.chapters[chapter].title.clone(),
        }
    }

    fn resumable(&self, db: &Connection, pack: &str, range: Range) -> Result<ResumablePortion> {
        let view = self.portion(range)?;
        Ok(ResumablePortion {
            checkpoint: Checkpoint::load(db, &view, pack)?,
            portion: self.saved_portion(view.id.into_owned(), range),
        })
    }

    pub(crate) fn append_history(
        &self,
        db: &Connection,
        pack: &str,
        history: &mut PortionHistory,
    ) -> Result<()> {
        let mut query = db
            .prepare(
                "SELECT portion, start, end, complete FROM work_portions
                 WHERE pack = ?1 AND work = ?2 AND revision = ?3
                 ORDER BY opened DESC, portion",
            )
            .map_err(Failure::storage)?;
        let mut rows = query
            .query(params![pack, self.lesson.id, self.lesson.revision])
            .map_err(Failure::storage)?;
        let mut found_unfinished = false;
        while let Some(row) = rows.next().map_err(Failure::storage)? {
            let range = Range {
                start: row.get(1).map_err(Failure::storage)?,
                end: row.get(2).map_err(Failure::storage)?,
            };
            if row.get(3).map_err(Failure::storage)? {
                self.check(range)?;
                history
                    .completed
                    .push(self.saved_portion(row.get(0).map_err(Failure::storage)?, range));
            } else if !found_unfinished {
                history.resumable.push(self.resumable(db, pack, range)?);
                found_unfinished = true;
            }
        }
        Ok(())
    }

    pub fn check(&self, range: Range) -> Result<()> {
        if range.start >= range.end || range.end > self.lesson.sentences.len() {
            return Err(Failure::invalid("invalid whole-sentence portion bounds"));
        }
        Ok(())
    }

    pub fn portion(&self, range: Range) -> Result<LessonView<'a>> {
        self.check(range)?;
        Ok(portion_view(self.lesson, range))
    }

    pub(crate) fn sentences(&self) -> &'a [Sentence] {
        &self.lesson.sentences
    }

    fn count(&self, range: Range, unit: Unit) -> usize {
        self.lesson.sentences[range.start..range.end]
            .iter()
            .map(|sentence| unit.count(sentence, &self.lesson.target))
            .sum()
    }

    fn suggest(&self, unread: Range, target: &Target) -> (Range, Vec<Stop>) {
        let Range { start, end: limit } = unread;
        let window = (target.quantity * 15).div_ceil(100);
        let mut length = 0;
        let mut closest = (usize::MAX, start + 1);
        let mut eligible = Vec::with_capacity(boundary::LIMITS.max_candidates + 1);
        for (offset, sentence) in self.lesson.sentences[start..limit].iter().enumerate() {
            let end = start + offset + 1;
            length += target.unit.count(sentence, &self.lesson.target);
            if end == limit && length <= target.quantity {
                return (Range { start, end }, Vec::new());
            }
            if !target.prefer_over && length > target.quantity {
                break;
            }
            if target.prefer_over && length < target.quantity {
                continue;
            }
            let distance = target.quantity.abs_diff(length);
            if distance < closest.0 {
                closest = (distance, end);
            }
            if distance <= window {
                eligible.push(Stop {
                    end,
                    distance,
                    paragraph_break: sentence.paragraph_end,
                    chapter_break: self
                        .chapters
                        .binary_search_by_key(&end, |chapter| chapter.start)
                        .is_ok(),
                });
                eligible.sort_unstable_by_key(Stop::priority);
                eligible.truncate(boundary::LIMITS.max_candidates);
            } else if target.prefer_over {
                break;
            }
        }
        let end = eligible
            .first()
            .map_or(closest.1, |candidate| candidate.end);
        (Range { start, end }, eligible)
    }

    fn progress(&self, db: &Connection, pack: &str) -> Result<Progress> {
        let mut statement = db
            .prepare(
                "SELECT start, end, covered_end, complete, opened FROM work_portions
             WHERE pack = ?1 AND work = ?2 AND revision = ?3 ORDER BY opened DESC, portion",
            )
            .map_err(Failure::storage)?;
        let mut rows = statement
            .query(params![pack, self.lesson.id, self.lesson.revision])
            .map_err(Failure::storage)?;
        let mut coverage = vec![None; self.lesson.sentences.len()];
        let mut unfinished = Vec::new();
        let mut version = Sha256::new();
        while let Some(row) = rows.next().map_err(Failure::storage)? {
            let range = Range {
                start: row.get(0).map_err(Failure::storage)?,
                end: row.get(1).map_err(Failure::storage)?,
            };
            self.check(range)?;
            let covered_end: usize = row.get(2).map_err(Failure::storage)?;
            let complete: bool = row.get(3).map_err(Failure::storage)?;
            let opened: u64 = row.get(4).map_err(Failure::storage)?;
            if !(range.start..=range.end).contains(&covered_end) {
                return Err(Failure::storage("invalid covered sentence range"));
            }
            coverage[range.start..covered_end].fill(Some(Coverage::Unknown));
            for value in [
                range.start as u64,
                range.end as u64,
                covered_end as u64,
                opened,
            ] {
                version.update(value.to_le_bytes());
            }
            version.update([u8::from(complete)]);
            if !complete {
                unfinished.push(range);
            }
        }
        self.merge_attempt_coverage(db, pack, &mut coverage)?;
        for state in &coverage {
            version.update([state.map_or(0, |state| state as u8)]);
        }
        Ok(Progress {
            coverage,
            unfinished,
            version: version.finalize().into(),
        })
    }

    pub(crate) fn article_progress(
        &self,
        db: &Connection,
        pack: &str,
        request: &ProgressRequest,
    ) -> Result<ArticleProgress<'a>> {
        let parse_id = self.parse_id(pack);
        if request
            .parse_id
            .as_ref()
            .is_some_and(|expected| expected != parse_id.as_ref())
        {
            return Err(Failure::new(
                "version_conflict",
                true,
                "article parse changed",
            ));
        }
        let progress = self.progress(db, pack)?;
        let mut covered_ranges = Vec::new();
        let mut start = 0;
        for group in progress.coverage.chunk_by(|left, right| left == right) {
            let end = start + group.len();
            if let Some(disposition) = group[0] {
                covered_ranges.push(CoveredRange {
                    range: Range { start, end },
                    disposition,
                });
            }
            start = end;
        }

        let mut unfinished_session = None;
        let selections = progress
            .unfinished
            .iter()
            .map(|&range| self.portion(range))
            .chain(std::iter::once(Ok(LessonView::from(self.lesson))));
        for lesson in selections {
            let lesson = lesson?;
            let checkpoint = Checkpoint::load(db, &lesson, pack)?;
            if !checkpoint.complete
                && let Some(session_id) = checkpoint.session_id
            {
                unfinished_session = Some(ProgressSession {
                    session_id,
                    selection: Selection {
                        track_id: request.track_id.clone(),
                        lesson_id: lesson.id.into_owned(),
                        revision: self.lesson.revision,
                    },
                    sequence: checkpoint.sequence,
                });
                break;
            }
        }
        let progress_version = progress.version_id(&parse_id);
        Ok(ArticleProgress {
            article_id: &self.lesson.id,
            revision: self.lesson.revision,
            parse_id: parse_id.into_owned(),
            progress_version,
            covered_ranges,
            next_unvisited_sentence: progress.unread_range().map(|range| range.start),
            unfinished_session,
        })
    }

    fn range_token(&self, pack: &str, range: Range, progress: &Progress) -> Result<String> {
        let identity = serde_json::to_vec(&(
            "typologue-work-range-v2",
            pack,
            &self.lesson.id,
            &self.lesson.target,
            self.lesson.revision,
            self.parse_provenance,
            range,
            progress.version,
        ))
        .map_err(Failure::storage)?;
        Ok(format!("{:x}", Sha256::digest(identity)))
    }

    fn merge_attempt_coverage(
        &self,
        db: &Connection,
        pack: &str,
        coverage: &mut [Option<Coverage>],
    ) -> Result<()> {
        let mut query = db
            .prepare_cached(
                "WITH selections AS (
                    SELECT pack, portion AS lesson, revision, start, end, covered_end FROM work_portions
                    WHERE pack = ?1 AND work = ?2 AND revision = ?3 AND start < covered_end
                    UNION ALL SELECT ?1, ?2, ?3, 0, ?5, ?5
                 )
                 SELECT p.start, p.end, p.covered_end, c.value
                 FROM selections p JOIN checkpoints c
                    ON c.pack = p.pack AND c.lesson = p.lesson AND c.revision = p.revision
                 WHERE c.track = ?4 OR c.track LIKE ?4 || '-%'
                 UNION ALL
                 SELECT p.start, p.end, p.covered_end, a.value
                 FROM selections p JOIN practice_attempts a
                    ON a.pack = p.pack AND a.lesson = p.lesson AND a.revision = p.revision
                 WHERE a.track = ?4 OR a.track LIKE ?4 || '-%'",
            )
            .map_err(Failure::storage)?;
        let mut rows = query
            .query(params![
                pack,
                self.lesson.id,
                self.lesson.revision,
                self.lesson.target,
                self.lesson.sentences.len(),
            ])
            .map_err(Failure::storage)?;
        while let Some(row) = rows.next().map_err(Failure::storage)? {
            let start: usize = row.get(0).map_err(Failure::storage)?;
            let end: usize = row.get(1).map_err(Failure::storage)?;
            let covered_end: usize = row.get(2).map_err(Failure::storage)?;
            if coverage[start..covered_end]
                .iter()
                .all(|item| *item == Some(Coverage::Typed))
            {
                continue;
            }
            let value: String = row.get(3).map_err(Failure::storage)?;
            let checkpoint: Checkpoint = serde_json::from_str(&value).map_err(Failure::storage)?;
            let view = portion_view(self.lesson, Range { start, end });
            if !checkpoint.valid_for(&view) {
                return Err(Failure::storage(
                    "invalid practice checkpoint for work coverage",
                ));
            }
            let reached = checkpoint.sentence.min(covered_end - start);
            let profile = checkpoint.profile();
            for (index, item) in coverage[start..start + reached].iter_mut().enumerate() {
                if *item == Some(Coverage::Typed) {
                    continue;
                }
                let line = &view.sentences[index];
                let observed = if checkpoint
                    .skipped
                    .range((index, 0)..=(index, usize::MAX))
                    .next()
                    .is_some()
                {
                    Coverage::Skipped
                } else if line.units.iter().any(|unit| !profile.keys(unit).is_empty()) {
                    Coverage::Typed
                } else {
                    Coverage::Automatic
                };
                *item = (*item).max(Some(observed));
            }
        }
        Ok(())
    }

    fn target(&self, db: &Connection, request: &PreviewRequest) -> Result<Target> {
        let default = pace::saved_target(db, &self.lesson.target)?;
        let quantity = request
            .target_quantity
            .or(request.target_characters)
            .unwrap_or(default.quantity);
        if !(1..=pace::MAX_TARGET).contains(&quantity) {
            return Err(Failure::invalid("portion target outside supported range"));
        }
        let unit = request
            .target_unit
            .unwrap_or(if request.target_characters.is_some() {
                Unit::Characters
            } else {
                default.unit
            });
        Ok(Target {
            quantity,
            unit,
            prefer_over: request.prefer_over.unwrap_or(default.prefer_over_target),
            input_profile: request.input_profile.unwrap_or_default(),
        })
    }

    fn proposal_for(
        &self,
        pack: &str,
        target: &Target,
        progress: &Progress,
        range: Range,
        mut eligible: Vec<Stop>,
    ) -> Result<Option<boundary::Proposal>> {
        if eligible.len() < 2 {
            return Ok(None);
        }
        eligible.sort_unstable_by_key(|stop| stop.end);
        let bytes = boundary::LIMITS.context_bytes / (eligible.len() * 2);
        let candidates = eligible
            .into_iter()
            .enumerate()
            .map(|(index, stop)| {
                let before = &self.lesson.sentences[stop.end - 1].text;
                let after = self
                    .lesson
                    .sentences
                    .get(stop.end)
                    .map_or("", |next| next.text.as_str());
                boundary::Candidate {
                    id: index + 1,
                    end: stop.end,
                    before: boundary::context(before, bytes, true),
                    after: boundary::context(after, bytes, false),
                    paragraph_break: stop.paragraph_break,
                    chapter_break: stop.chapter_break,
                }
            })
            .collect();
        let identity = (self.parse_id(pack), self.chapters, progress.version, target);
        boundary::Proposal::new(&identity, range, &self.lesson.target, candidates).map(Some)
    }

    pub(crate) fn proposal(
        &self,
        db: &Connection,
        pack: &str,
        request: &PreviewRequest,
    ) -> Result<Option<boundary::Proposal>> {
        let target = self.target(db, request)?;
        if request.start.is_some() || request.end.is_some() {
            return Ok(None);
        }
        let progress = self.progress(db, pack)?;
        self.check_snapshot(pack, request, &progress)?;
        self.current_proposal(pack, &target, &progress, request.next_unread)
    }

    fn check_snapshot(
        &self,
        pack: &str,
        request: &PreviewRequest,
        progress: &Progress,
    ) -> Result<(String, String)> {
        let parse_id = self.parse_id(pack);
        if request
            .parse_id
            .as_deref()
            .is_some_and(|expected| expected != parse_id)
        {
            return Err(Failure::new(
                "version_conflict",
                true,
                "article parse changed",
            ));
        }
        let progress_version = progress.version_id(&parse_id);
        if request
            .expected_progress_version
            .as_ref()
            .is_some_and(|expected| *expected != progress_version)
        {
            return Err(Failure::new(
                "version_conflict",
                true,
                "article progress changed",
            ));
        }
        Ok((parse_id.into_owned(), progress_version))
    }

    fn current_proposal(
        &self,
        pack: &str,
        target: &Target,
        progress: &Progress,
        next_unread: bool,
    ) -> Result<Option<boundary::Proposal>> {
        if !next_unread && progress.latest_unfinished().is_some() {
            return Ok(None);
        }
        let Some(unread) = progress.unread_range() else {
            return Ok(None);
        };
        let (range, eligible) = self.suggest(unread, target);
        self.proposal_for(pack, target, progress, range, eligible)
    }

    pub fn preview(
        &self,
        db: &Connection,
        pack: &str,
        request: &PreviewRequest,
    ) -> Result<Preview<'a>> {
        let target = self.target(db, request)?;
        let unit = target.unit;
        let progress = self.progress(db, pack)?;
        let (parse_id, progress_version) = self.check_snapshot(pack, request, &progress)?;
        let coverage = &progress.coverage;
        let limit = self.lesson.sentences.len();
        let mut proposal_id = None;
        let (range, resume, finished) = match (request.start, request.end) {
            (Some(start), Some(end)) => {
                let range = Range { start, end };
                self.check(range)?;
                if let Some(id) = &request.suggestion_id
                    && !self
                        .current_proposal(pack, &target, &progress, request.next_unread)?
                        .is_some_and(|proposal| proposal.id == *id && proposal.includes(range))
                {
                    return Err(Failure::new(
                        "version_conflict",
                        true,
                        "study boundary suggestion changed",
                    ));
                }
                (range, progress.unfinished.contains(&range), false)
            }
            (None, None) if request.suggestion_id.is_none() => {
                if let Some(active) = progress
                    .latest_unfinished()
                    .filter(|_| !request.next_unread)
                {
                    (active, true, false)
                } else if let Some(unread) = progress.unread_range() {
                    let (range, eligible) = self.suggest(unread, &target);
                    proposal_id = self
                        .proposal_for(pack, &target, &progress, range, eligible)?
                        .map(|proposal| proposal.id);
                    (range, false, false)
                } else {
                    (
                        Range {
                            start: limit,
                            end: limit,
                        },
                        false,
                        true,
                    )
                }
            }
            _ => return Err(Failure::invalid("both portion boundaries are required")),
        };
        let window = request
            .window_start
            .or_else(|| {
                if finished {
                    coverage
                        .iter()
                        .position(|&state| state == Some(Coverage::Skipped))
                } else {
                    None
                }
            })
            .unwrap_or_else(|| range.start.saturating_sub(3))
            .min(limit - 1);
        let sentences = self.lesson.sentences[window..]
            .iter()
            .take(WINDOW_SENTENCES)
            .enumerate()
            .map(|(offset, sentence)| {
                let index = window + offset;
                let chapter_index = self
                    .chapters
                    .partition_point(|chapter| chapter.start <= index)
                    - 1;
                let chapter = &self.chapters[chapter_index];
                PreviewSentence {
                    index,
                    text: &sentence.text,
                    chapter: (index == window || index == chapter.start)
                        .then_some(chapter.title.as_deref())
                        .flatten(),
                    paragraph_end: sentence.paragraph_end,
                    coverage: coverage[index],
                }
            })
            .collect();
        let characters = self.count(range, Unit::Characters);
        let words = self.count(range, Unit::Words);
        let actual = match unit {
            Unit::Characters => characters,
            Unit::Words => words,
        };
        let resumable_portion = resume
            .then(|| self.resumable(db, pack, range))
            .transpose()?;
        let estimate = if actual == 0 {
            None
        } else {
            let input_profile = resumable_portion
                .as_ref()
                .map_or(target.input_profile, |portion| portion.checkpoint.profile());
            Some(pace::estimate(
                db,
                &self.lesson.target,
                actual,
                unit,
                input_profile,
            )?)
        };
        let exceeds_target = self
            .lesson
            .sentences
            .iter()
            .scan(0, |sum, sentence| {
                *sum += unit.count(sentence, &self.lesson.target);
                Some(*sum)
            })
            .any(|total| total > target.quantity);
        let draft = Draft {
            track_id: request.track_id.clone(),
            work_id: self.lesson.id.clone(),
            revision: self.lesson.revision,
            parse_id: parse_id.clone(),
            progress_version: progress_version.clone(),
            next_unread: request.next_unread,
            target: target.clone(),
            kind: if request.suggestion_id.is_some() {
                DraftKind::Recommended
            } else if request.start.is_some() {
                DraftKind::Manual
            } else {
                DraftKind::Deterministic
            },
            range,
            shortlist_id: proposal_id.clone(),
        };
        Ok(Preview {
            draft_id: draft.id()?,
            draft,
            parse_id,
            progress_version,
            work: self.summary(),
            range,
            resume,
            resumable_portion,
            target_characters: match unit {
                Unit::Characters => target.quantity,
                Unit::Words => characters,
            },
            target_quantity: target.quantity,
            target_unit: unit,
            prefer_over: target.prefer_over,
            characters,
            words,
            estimate,
            covered_sentences: coverage.iter().flatten().count(),
            typed_sentences: coverage
                .iter()
                .filter(|item| **item == Some(Coverage::Typed))
                .count(),
            unknown_covered_sentences: coverage
                .iter()
                .filter(|item| **item == Some(Coverage::Unknown))
                .count(),
            exceeds_target,
            finished,
            proposal_id,
            range_token: (!finished)
                .then(|| self.range_token(pack, range, &progress))
                .transpose()?,
            chapters: self.chapters,
            sentences,
        })
    }

    pub fn begin(
        &self,
        db: &Connection,
        pack: &str,
        request: BeginRequest,
        draft: Option<&Draft>,
    ) -> Result<Selection> {
        let lesson = self.portion(request.range)?;
        if request.range_token.is_some() || draft.is_some() {
            let progress = self.progress(db, pack)?;
            let token_matches = match &request.range_token {
                Some(token) => *token == self.range_token(pack, request.range, &progress)?,
                None => true,
            };
            if !token_matches
                || draft.is_some_and(|draft| {
                    let parse_id = self.parse_id(pack);
                    draft.track_id != request.track_id
                        || draft.work_id != self.lesson.id
                        || draft.revision != self.lesson.revision
                        || draft.range != request.range
                        || draft.parse_id != parse_id
                        || draft.progress_version != progress.version_id(&parse_id)
                })
            {
                return Err(Failure::new(
                    "version_conflict",
                    true,
                    "work preview changed before portion acceptance",
                ));
            }
        }
        let initial = Checkpoint::initial(&lesson, 0);
        let id = lesson.id.into_owned();
        db.execute(
            "INSERT INTO work_portions (pack, work, revision, portion, start, end, covered_end, complete, opened)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
                (SELECT COALESCE(MAX(opened), 0) + 1 FROM work_portions WHERE pack = ?1 AND work = ?2 AND revision = ?3))
             ON CONFLICT (pack, portion, revision) DO UPDATE SET opened = excluded.opened",
            params![
                pack, self.lesson.id, self.lesson.revision, id, request.range.start,
                request.range.end, request.range.start + initial.sentence, initial.complete,
            ],
        ).map_err(Failure::storage)?;
        Ok(Selection {
            track_id: request.track_id,
            lesson_id: id,
            revision: self.lesson.revision,
        })
    }
}

pub fn portion_view(lesson: &Lesson, range: Range) -> LessonView<'_> {
    let mut view = LessonView::from(lesson);
    view.id = format!("{}--{}-{}", lesson.id, range.start, range.end).into();
    view.sentences = &lesson.sentences[range.start..range.end];
    view.sentence_offset = range.start;
    view.work_id = Some(&lesson.id);
    view
}

pub fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS work_portions (
            pack TEXT NOT NULL, work TEXT NOT NULL, revision INTEGER NOT NULL,
            portion TEXT NOT NULL, start INTEGER NOT NULL, end INTEGER NOT NULL,
            covered_end INTEGER NOT NULL, complete INTEGER NOT NULL, opened INTEGER NOT NULL,
            PRIMARY KEY (pack, portion, revision)
        );
        CREATE INDEX IF NOT EXISTS work_portions_recent ON work_portions (pack, work, revision, opened);",
    )
    .map_err(Failure::storage)
}

pub fn started(
    db: &Connection,
    pack: &str,
    selection: &Selection,
) -> Result<Option<(String, Range)>> {
    db.query_row(
        "SELECT work, start, end FROM work_portions WHERE pack = ?1 AND portion = ?2 AND revision = ?3",
        params![pack, selection.lesson_id, selection.revision],
        |row| Ok((row.get(0)?, Range { start: row.get(1)?, end: row.get(2)? })),
    )
    .optional()
    .map_err(Failure::storage)
}

pub fn update_progress(
    db: &Connection,
    pack: &str,
    lesson: &LessonView<'_>,
    checkpoint: &crate::practice::Checkpoint,
) -> Result<()> {
    if lesson.work_id.is_some() {
        db.execute(
            "UPDATE work_portions SET covered_end = MAX(covered_end, start + ?4), complete = ?5
             WHERE pack = ?1 AND portion = ?2 AND revision = ?3
               AND (covered_end < start + ?4 OR complete <> ?5)",
            params![
                pack,
                lesson.id.as_ref(),
                lesson.revision,
                checkpoint.sentence,
                checkpoint.complete
            ],
        )
        .map_err(Failure::storage)?;
    }
    Ok(())
}
