use serde::{Deserialize, Serialize};

use crate::{
    Application, Failure, FoundLesson, FoundWork, OverviewPart, Result, articles, pace,
    pack::{Lesson, LessonView, Summary},
    practice::{InputProfile, Selection},
};

const MAX_OPENING_BYTES: usize = 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    track_id: String,
    article_id: String,
    revision: u32,
    kind: Kind,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Lesson,
    Work,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetailsRequest {
    language: String,
    unit: pace::Unit,
    #[serde(default)]
    input_profile: InputProfile,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Details {
    kind: Kind,
    article_id: String,
    revision: u32,
    characters: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    opening: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    estimate: Option<pace::Estimate>,
}

impl Details {
    fn new(kind: Kind, lesson: &Lesson, unit: pace::Unit, rates: &pace::Rates) -> Self {
        let (characters, words) = counts(&LessonView::from(lesson));
        let quantity = match unit {
            pace::Unit::Characters => characters,
            pace::Unit::Words => words,
        };
        Self {
            kind,
            article_id: lesson.id.clone(),
            revision: lesson.revision,
            characters,
            opening: lesson
                .sentences
                .first()
                .filter(|sentence| sentence.text.len() <= MAX_OPENING_BYTES)
                .map(|sentence| sentence.text.clone()),
            estimate: (quantity > 0).then(|| rates.estimate(quantity)),
        }
    }
}

fn counts(lesson: &LessonView<'_>) -> (usize, usize) {
    lesson.sentences.iter().fold((0, 0), |counts, sentence| {
        (
            counts.0 + pace::character_count(&sentence.text),
            counts.1 + pace::word_count(sentence, lesson.target),
        )
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Preview<'a> {
    opening: Vec<&'a str>,
    sentence_count: usize,
    characters: usize,
    words: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    summary: Option<&'a Summary>,
    summary_audio: bool,
}

impl<'a> Preview<'a> {
    fn from_lesson(lesson: &LessonView<'a>, summary_audio: bool) -> Self {
        let mut remaining = MAX_OPENING_BYTES;
        let opening = lesson
            .sentences
            .iter()
            .take(2)
            .map_while(|sentence| {
                remaining = remaining.checked_sub(sentence.text.len())?;
                Some(sentence.text.as_str())
            })
            .collect();
        let (characters, words) = counts(lesson);
        Self {
            opening,
            sentence_count: lesson.sentences.len(),
            characters,
            words,
            summary: lesson.summary,
            summary_audio,
        }
    }
}

impl Application {
    pub(super) fn list_discover_details(&self, request: DetailsRequest) -> Result<Vec<Details>> {
        let DetailsRequest {
            language,
            unit,
            input_profile,
        } = request;
        if !self
            .pack
            .tracks()
            .iter()
            .any(|track| track.target == language)
        {
            return Err(Failure::invalid("unknown learning language"));
        }
        let (rates, imported) = {
            let db = self.storage()?;
            (
                pace::rates(&db, &language, unit, input_profile)?,
                articles::current_records(&db, &language)?,
            )
        };
        let mut details: Vec<_> = self
            .pack
            .lessons()
            .iter()
            .filter(|lesson| lesson.target == language)
            .map(|lesson| Details::new(Kind::Lesson, lesson, unit, &rates))
            .collect();
        details.extend(
            self.pack
                .current_works()
                .filter(|work| work.lesson.target == language)
                .map(|work| Details::new(Kind::Work, &work.lesson, unit, &rates)),
        );
        for record in imported {
            let article: articles::Article =
                serde_json::from_str(&record).map_err(Failure::storage)?;
            details.push(Details::new(Kind::Lesson, &article.lesson, unit, &rates));
        }
        Ok(details)
    }

    fn discover_lesson(&self, request: Request) -> Result<FoundLesson<'_>> {
        let Request {
            track_id,
            article_id,
            revision,
            kind,
        } = request;
        match kind {
            Kind::Lesson => {
                let selection = Selection {
                    track_id,
                    lesson_id: article_id,
                    revision,
                };
                self.find(&selection).map(|(_, found)| found)
            }
            Kind::Work => {
                let track = self.track(&track_id)?;
                Ok(
                    match self.find_work(&article_id, &track.target, revision)? {
                        FoundWork::Bundled(work) => {
                            FoundLesson::Bundled(LessonView::from(&work.lesson), None)
                        }
                        FoundWork::Imported(article) => FoundLesson::Imported(article, None, None),
                    },
                )
            }
        }
    }

    pub(super) fn discover_preview(&self, request: Request) -> Result<serde_json::Value> {
        let found = self.discover_lesson(request)?;
        let lesson = found.view();
        let audio = self.can_speak_editorial_summary(&found);
        serde_json::to_value(Preview::from_lesson(&lesson, audio)).map_err(Failure::storage)
    }

    pub(super) fn speak_discover_summary(&self, request: Request) -> Result<String> {
        let found = self.discover_lesson(request)?;
        if found.view().summary.is_none() {
            return Err(Failure::missing("editorial summary"));
        }
        self.speak_overview_found(&found, &OverviewPart::Summary, None)
    }
}
