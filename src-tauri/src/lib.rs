mod analysis;
mod analysis_cache;
mod articles;
mod backup;
mod boundary;
mod compaction;
mod contextual_cards;
mod discover_preview;
mod grammar_catalog;
mod history;
mod kanji;
mod levels;
mod lexical_relations;
mod local_agent;
mod mistakes;
mod pace;
mod pack;
mod passage_context;
mod personal;
mod platform;
mod practice;
mod remote_llm;
mod resource_install;
mod review;
pub mod romaji;
mod sentence_translation;
mod speech;
mod storage_inventory;
mod study_preferences;
mod works;

use std::{
    borrow::Cow,
    collections::BTreeMap,
    fmt::Display,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
    time::{Duration, Instant},
};

use analysis::{OverviewAnalysis, OverviewRequest};
use base64::{Engine as _, engine::general_purpose::STANDARD};
pub use pack::Pack;
use pack::{LessonView, Source, Track};
use practice::{Checkpoint, Edit, Selection};
use rusqlite::{Connection, ErrorCode, params};
use serde::{Deserialize, Serialize};

pub type Result<T> = std::result::Result<T, Failure>;

const PROFILE_BUSY_TIMEOUT: Duration = Duration::from_secs(3);
const WAL_RETRY_DELAY: Duration = Duration::from_millis(10);

#[derive(Clone, Debug, Serialize)]
pub struct Failure {
    code: &'static str,
    retryable: bool,
    detail: String,
}

impl Failure {
    fn new(code: &'static str, retryable: bool, detail: impl Display) -> Self {
        Self {
            code,
            retryable,
            detail: detail.to_string(),
        }
    }

    fn invalid(detail: impl Display) -> Self {
        Self::new("invalid_request", false, detail)
    }
    fn missing(detail: impl Display) -> Self {
        Self::new("resource_unavailable", false, detail)
    }
    fn pack(detail: impl Display) -> Self {
        Self::new("invalid_pack", false, detail)
    }
    fn storage(detail: impl Display) -> Self {
        Self::new("storage_failure", true, detail)
    }
    fn inference(detail: impl Display) -> Self {
        Self::new("inference_failure", true, detail)
    }
    fn busy(detail: impl Display) -> Self {
        Self::new("busy", true, detail)
    }
}

impl Display for Failure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.code, self.detail)
    }
}

impl std::error::Error for Failure {}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildInfo {
    pub version: &'static str,
    pub git_commit: &'static str,
    pub git_timestamp: &'static str,
    pub git_tag: &'static str,
    pub git_dirty: &'static str,
    pub compiler: &'static str,
    pub build_glibc: &'static str,
    pub minimum_glibc: &'static str,
    pub frontend: &'static str,
}

pub const BUILD: BuildInfo = BuildInfo {
    version: env!("CARGO_PKG_VERSION"),
    git_commit: env!("TYPOLOGUE_GIT_COMMIT"),
    git_timestamp: env!("TYPOLOGUE_GIT_TIMESTAMP"),
    git_tag: env!("TYPOLOGUE_GIT_TAG"),
    git_dirty: env!("TYPOLOGUE_GIT_DIRTY"),
    compiler: env!("TYPOLOGUE_COMPILER"),
    build_glibc: env!("TYPOLOGUE_BUILD_GLIBC"),
    minimum_glibc: env!("TYPOLOGUE_MIN_GLIBC"),
    frontend: env!("TYPOLOGUE_FRONTEND"),
};

#[derive(Deserialize)]
#[serde(tag = "operation", content = "payload", rename_all = "camelCase")]
pub enum Request {
    Library,
    ListRemoteProviderProfiles(Option<remote_llm::Empty>),
    SaveRemoteProviderProfile(remote_llm::SaveProfile),
    DeleteRemoteProviderProfile(remote_llm::ProfileId),
    TestRemoteProviderProfile(remote_llm::Probe),
    FetchRemoteProviderModels(remote_llm::ProfileId),
    StartProviderSubscriptionAuth(remote_llm::ProfileId),
    PollProviderSubscriptionAuth(remote_llm::SessionId),
    SignOutProviderSubscription(remote_llm::ProfileId),
    GetTaskModelRoutes(Option<remote_llm::Empty>),
    SaveTaskModelRoutes(remote_llm::RoutingConfig),
    ResolveWordSpelling(remote_llm::spelling::Request),
    ListLocalAgentWebSources(Option<remote_llm::Empty>),
    GetStorageOverview,
    ListStorageEntries(storage_inventory::ListRequest),
    PreviewResourceRecording(resource_install::recordings::Request),
    PreviewSystemVoice(speech::Preview),
    PreviewNeuralVoice(speech::NeuralPreview),
    GetPersonalItem(personal::Target),
    ListSavedItems(personal::ListRequest),
    EditPersonalItem(personal::Change),
    DiscardPersonalNoteDraft(personal::DiscardNoteDraft),
    GetPersonalSource(personal::SourceRequest),
    GetPassageContext(passage_context::Request),
    SpeakPersonalSource(personal::AudioRequest),
    SpeakPersonalWord(personal::Target),
    ListArticleElements(personal::ElementsRequest),
    ListPersonalOccurrences(personal::studied::OccurrencesRequest),
    SetCrossArticleReview { enabled: bool },
    ListRelatedExpressions(personal::relations::Seed),
    GetRelatedGrammarSuggestions(personal::relations::suggestions::Request),
    ListLexicalRelations(lexical_relations::Request),
    CommitResourceImport(resource_install::Commit),
    GetResourceImportProgress(resource_install::Token),
    GetResourceImportResult(resource_install::Token),
    CancelResourceImport(resource_install::Token),
    SelectResourceRelease(resource_install::releases::ReleaseRequest),
    RemoveResourceRelease(resource_install::releases::ReleaseRequest),
    SelectInferenceRelease(resource_install::inference::ReleaseRequest),
    DeactivateInferenceRelease(resource_install::inference::ReleaseRequest),
    RemoveInferenceRelease(resource_install::inference::ReleaseRequest),
    ListModelHubCatalog(Option<remote_llm::Empty>),
    StartModelDownload(resource_install::hub::DownloadRequest),
    GetModelDownloadStatus(Option<remote_llm::Empty>),
    CancelModelDownload(Option<remote_llm::Empty>),
    EstimateAnalysisCleanup(analysis_cache::Cleanup),
    TrimArticleAnalysis(analysis_cache::Trim),
    ListAnalysisRebuildTargets(analysis_cache::Scope),
    RequestAnalysisRebuild(analysis::RebuildRequest),
    PreparePassageAnalysis(analysis::PassageAnalysisRequest),
    GetAnalysisRebuild(analysis::RebuildToken),
    CancelAnalysisRebuild(analysis::RebuildToken),
    ExportStudy(backup::Export),
    StageBackup(backup::StageRequest),
    CancelBackup(backup::Token),
    RestoreBackup(backup::Token),
    AcknowledgeRestore(backup::Acknowledge),
    ImportArticle(articles::ImportRequest),
    OfflineArticleCopyStatus(articles::offline::CopyRequest),
    ListRemovedArticleCopies,
    RemoveOfflineArticleCopy(articles::offline::CopyRequest),
    RecoverOfflineArticleCopy(articles::offline::CopyRequest),
    LoadArticle(articles::LoadRequest),
    ListDiscoverDetails(discover_preview::DetailsRequest),
    DiscoverPreview(discover_preview::Request),
    SpeakDiscoverSummary(discover_preview::Request),
    PreviewArticleOverview(Selection),
    ListFeeds(articles::feeds::ListRequest),
    SaveFeed(articles::feeds::SaveRequest),
    RefreshFeeds(articles::feeds::RefreshRequest),
    ListFeedArticles(articles::feeds::CacheRequest),
    Open(Selection),
    ConfigurePractice(practice::Configure),
    BeginPractice(practice::sessions::Begin),
    ResumePractice(practice::sessions::Resume),
    ListPracticeSessions(practice::sessions::List),
    ListPracticeAttempts(history::AttemptsRequest),
    WorkPreview(works::PreviewRequest),
    PreviewStudyPortion(works::PreviewRequest),
    ReviseStudyPortion(works::ReviseRequest),
    GetArticleProgress(works::ProgressRequest),
    RequestStudyBoundaryRecommendation(boundary::RecommendationRequest),
    ReleaseStudyBoundaryRecommendation(boundary::Release),
    EstimateStudyTime(pace::EstimateRequest),
    GetStudyPreferences(study_preferences::Read),
    UpdateStudyPreferences(study_preferences::Update),
    MigrateStudyPreferences(serde_json::Value),
    SetDailyStudyTarget(pace::SetTarget),
    MigrateDailyStudyTargets(pace::Targets),
    BeginWorkPortion(works::BeginRequest),
    Input(Input),
    SavePracticeProgress(practice::SaveProgress),
    Restart(Restart),
    RetrySentence(PracticeShortcut),
    SkipWord(PracticeShortcut),
    Lookup(Address),
    LookupKanji(Address),
    ReviewVocabulary(Selection),
    GenerateMistakeDrill(mistakes::DrillRequest),
    CheckMistakeWord(mistakes::AnswerRequest),
    GetMistakeSource(Address),
    SetReviewUnfamiliar(review::Familiarity),
    Speak(Address),
    SpeakOverview(OverviewAddress),
    OverviewAnalysis(OverviewRequest),
    WaitForOverview(analysis::AnalysisCursor),
    WaitForAnalysis(analysis::AnalysisCursor),
    SentenceTranslations(sentence_translation::Request),
    RequestPortionPreviewTranslations(sentence_translation::PreviewRequest),
    ReleasePortionPreviewTranslations(sentence_translation::ReleasePreview),
    ContextualSentenceCards(contextual_cards::Request),
    ReviewGrammarNotes(contextual_cards::ReviewNotesRequest),
    ReleaseSentencePreview,
    Examples(Address),
    Analyze(Address),
}

#[derive(Deserialize)]
pub struct Input {
    pub selection: Selection,
    pub sequence: u64,
    pub key: String,
    #[serde(default, rename = "elapsedMs")]
    pub elapsed_ms: u64,
    #[serde(flatten)]
    mutation: practice::MutationAddress,
}

#[derive(Deserialize)]
pub struct Restart {
    pub selection: Selection,
    pub sequence: u64,
    #[serde(flatten)]
    mutation: practice::MutationAddress,
}

#[derive(Deserialize)]
pub struct PracticeShortcut {
    pub selection: Selection,
    pub sequence: u64,
    #[serde(default, rename = "elapsedMs")]
    pub elapsed_ms: u64,
    #[serde(flatten)]
    mutation: practice::MutationAddress,
}

#[derive(Deserialize)]
pub struct Address {
    pub selection: Selection,
    pub sentence: usize,
    pub unit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OverviewPart {
    Passage,
    Summary,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverviewAddress {
    pub selection: Selection,
    pub part: OverviewPart,
    pub summary_digest: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Library<'a> {
    protocol_version: u32,
    can_rebuild_analysis: bool,
    can_prepare_passage_analysis: bool,
    can_review_across_articles: bool,
    can_use_personal_records: bool,
    can_clean_analysis: bool,
    can_save_study_export: bool,
    can_choose_study_backup: bool,
    restored_preferences: Option<backup::Restored>,
    study_preferences: Option<study_preferences::Saved>,
    daily_study: &'static pace::Defaults,
    daily_study_targets: pace::Targets,
    pack_id: &'a str,
    pack_revision: u32,
    platform: &'static str,
    can_analyze: bool,
    can_import_url: bool,
    can_import_resources: bool,
    can_import_models: bool,
    can_import_translation_models: bool,
    can_import_speech_models: bool,
    can_manage_practice_sessions: bool,
    can_pause_practice_sessions: bool,
    can_review_archived_practice: bool,
    can_preview_article_overview: bool,
    has_examples: bool,
    tracks: &'a [Track],
    lessons: Vec<LessonSummary<'a>>,
    removed_article_copies: Vec<articles::offline::RemovedCopy>,
    works: Vec<works::WorkSummary<'a>>,
    completed_portions: Vec<works::SavedPortion>,
    resumable_portions: Vec<works::ResumablePortion>,
    recent_practice: Vec<history::Day>,
    completion_dates: Vec<history::Completion>,
    sources: &'a BTreeMap<String, Source>,
    build: BuildInfo,
}

#[derive(Serialize)]
struct LessonSummary<'a> {
    id: Cow<'a, str>,
    revision: u32,
    #[serde(rename = "importOrder", skip_serializing_if = "Option::is_none")]
    import_order: Option<i64>,
    target: Cow<'a, str>,
    title: Cow<'a, str>,
    author: Cow<'a, str>,
    source: Cow<'a, str>,
    level: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    feed: Option<articles::FeedAttribution>,
    #[serde(rename = "sourceUrls", skip_serializing_if = "Option::is_none")]
    source_urls: Option<articles::PublicUrls>,
    checkpoint: Checkpoint,
    #[serde(rename = "sentenceCount")]
    sentence_count: usize,
    #[serde(rename = "hasPortions")]
    has_portions: bool,
    historical: bool,
    #[serde(rename = "nextLessonId", skip_serializing_if = "Option::is_none")]
    next_lesson_id: Option<&'a str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Study<'a> {
    lesson: FoundLesson<'a>,
    checkpoint: Checkpoint,
    metrics: practice::metrics::Metrics,
    plan_id: String,
    session: practice::sessions::Summary,
    has_audio: bool,
    overview_speech: speech::OverviewAvailability,
    #[serde(skip_serializing_if = "Option::is_none")]
    native_speech: Option<speech::Availability>,
    #[serde(skip_serializing_if = "Option::is_none")]
    input_keys: Option<Vec<Vec<Vec<String>>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    romaji_rules: Option<&'a romaji::Table>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ArticleOverview<'a> {
    lesson: FoundLesson<'a>,
    checkpoint: Checkpoint,
    has_audio: bool,
    overview_speech: speech::OverviewAvailability,
}

enum FoundLesson<'a> {
    Bundled(LessonView<'a>, Option<Arc<[pack::Sentence]>>),
    Imported(
        Arc<articles::Article>,
        Option<works::Range>,
        Option<Arc<[pack::Sentence]>>,
    ),
}

impl FoundLesson<'_> {
    fn view(&self) -> LessonView<'_> {
        let (mut view, grammar) = match self {
            Self::Bundled(lesson, grammar) => (lesson.clone(), grammar),
            Self::Imported(article, range, grammar) => (
                LessonView {
                    source_url: article.source_url(),
                    feed: article.feed_attribution(),
                    ..range.map_or_else(
                        || LessonView::from(&article.lesson),
                        |range| works::portion_view(&article.lesson, range),
                    )
                },
                grammar,
            ),
        };
        if let Some(sentences) = grammar {
            view.sentences = sentences;
        }
        view
    }

    fn checkpoint_scope<'a>(&self, pack: &'a str) -> &'a str {
        match self {
            Self::Bundled(..) => pack,
            Self::Imported(..) => articles::CHECKPOINT_SCOPE,
        }
    }
}

enum FoundWork<'a> {
    Bundled(&'a works::Work),
    Imported(Arc<articles::Article>),
}

impl FoundWork<'_> {
    fn view(&self) -> works::WorkView<'_> {
        match self {
            Self::Bundled(work) => work.view(),
            Self::Imported(article) => works::WorkView::imported(article),
        }
    }

    fn checkpoint_scope<'a>(&self, pack: &'a str) -> &'a str {
        match self {
            Self::Bundled(_) => pack,
            Self::Imported(_) => articles::CHECKPOINT_SCOPE,
        }
    }
}

impl Serialize for FoundLesson<'_> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        self.view().serialize(serializer)
    }
}

#[derive(Serialize)]
pub struct InputResult {
    checkpoint: Checkpoint,
    rejected: bool,
    status: practice::sessions::Status,
    metrics: practice::metrics::Metrics,
}

#[derive(Clone, Serialize)]
struct Sense {
    headword: String,
    reading: String,
    gloss: String,
    source: String,
    entry: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    locator: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    classifications: Option<review::Classifications>,
    #[serde(rename = "levelAssignments", skip_serializing_if = "Vec::is_empty")]
    level_assignments: Vec<levels::Assignment>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Example {
    original_id: i64,
    reference_id: i64,
    original_contributor: String,
    reference_contributor: String,
    text: String,
}

pub struct Application {
    pack: Pack,
    data_root: PathBuf,
    mobile_cache_root: Option<PathBuf>,
    profile_access: RwLock<()>,
    transfers: backup::Transfers,
    oauth_sessions: remote_llm::oauth::Sessions,
    resource_transfers: resource_install::Transfers,
    model_downloads: resource_install::hub::Downloader,
    resource_startup: resource_install::releases::Startup,
    storage: Mutex<Connection>,
    note_drafts: Mutex<personal::NoteDrafts>,
    portion_drafts: Mutex<works::Drafts>,
    last_imported_article: Mutex<Option<(Arc<articles::Article>, Option<analysis_cache::Epoch>)>>,
    last_grammar_scope: Mutex<Option<grammar_catalog::Scope>>,
    practice_metrics: practice::metrics::Cache,
    platform: Arc<dyn platform::Platform>,
    analysis: Option<analysis::Service>,
    compaction: compaction::Maintenance,
}

impl Application {
    pub fn preview_resource_file(
        &self,
        path: &Path,
        expected_pack_id: Option<&str>,
        expected_kind: Option<resource_install::Kind>,
        expected_variant: Option<&str>,
    ) -> Result<resource_install::ResourcePreview> {
        self.resource_transfers.stage_resource(
            &self.data_root,
            path,
            expected_pack_id,
            expected_kind,
            expected_variant,
        )
    }

    pub fn open(pack: &Path, data: &Path) -> Result<Self> {
        Self::open_with_platform(pack, data, Arc::from(platform::create(data)))
    }

    pub fn open_optional(pack: Option<&Path>, data: &Path) -> Result<Self> {
        Self::open_optional_with_platform(pack, data, Arc::from(platform::create(data)))
    }

    /// Finish active analysis and release the profile when an external host stops.
    pub fn shutdown(mut self) -> Result<()> {
        self.compaction.stop();
        if let Some(analysis) = self.analysis.take() {
            analysis.shutdown()?;
        }
        Ok(())
    }

    fn open_with_platform(
        pack: &Path,
        data: &Path,
        platform: Arc<dyn platform::Platform>,
    ) -> Result<Self> {
        let resource_startup = resource_install::releases::Startup::bundled(pack);
        let loaded = if resource_startup.packs.is_empty() {
            Pack::open(pack)?
        } else {
            Pack::open_many(&resource_startup.packs)?
        };
        Self::open_loaded(resource_startup, loaded, data, platform)
    }

    fn open_optional_with_platform(
        pack: Option<&Path>,
        data: &Path,
        platform: Arc<dyn platform::Platform>,
    ) -> Result<Self> {
        let root = pack.map_or_else(|| data.join("packless"), Path::to_path_buf);
        let resource_startup = resource_install::releases::Startup::bundled(&root);
        let loaded = Pack::open_or_empty(&root)?;
        Self::open_loaded(resource_startup, loaded, data, platform)
    }

    #[cfg(feature = "desktop-shell")]
    fn open_startup_with_platform(
        resource_startup: resource_install::releases::Startup,
        data: &Path,
        platform: Arc<dyn platform::Platform>,
    ) -> Result<Self> {
        let loaded = if resource_startup.packs.is_empty() {
            Pack::empty(resource_startup.pack.clone())?
        } else {
            Pack::open_many(&resource_startup.packs)?
        };
        Self::open_loaded(resource_startup, loaded, data, platform)
    }

    fn open_loaded(
        resource_startup: resource_install::releases::Startup,
        pack: Pack,
        data: &Path,
        platform: Arc<dyn platform::Platform>,
    ) -> Result<Self> {
        std::fs::create_dir_all(data).map_err(Failure::storage)?;
        let data_root = data.canonicalize().map_err(Failure::storage)?;
        let database = data_root.join("study.sqlite3");
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            let profile = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o600)
                .open(&database)
                .map_err(Failure::storage)?;
            profile
                .set_permissions(std::fs::Permissions::from_mode(0o600))
                .map_err(Failure::storage)?;
            // Existing profiles can already have an active WAL and shared-memory file.
            for name in [
                "study.sqlite3-wal",
                "study.sqlite3-shm",
                "study.sqlite3-journal",
            ] {
                match std::fs::set_permissions(
                    data_root.join(name),
                    std::fs::Permissions::from_mode(0o600),
                ) {
                    Ok(()) => (),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                    Err(e) => return Err(Failure::storage(e)),
                }
            }
        }
        let mut storage = Connection::open(&database).map_err(Failure::storage)?;
        enable_profile_wal(&storage)?;
        initialize_user_tables(&storage)?;
        analysis_cache::retention::open(&mut storage)?;
        let compaction = compaction::Maintenance::start(&database)?;
        let analysis = Some(analysis::Service::open(
            &database,
            Arc::clone(&platform),
            compaction.activity(),
        )?);
        Ok(Self {
            pack,
            data_root,
            mobile_cache_root: None,
            profile_access: RwLock::new(()),
            transfers: backup::Transfers::default(),
            oauth_sessions: remote_llm::oauth::Sessions::default(),
            resource_transfers: resource_install::Transfers::default(),
            model_downloads: resource_install::hub::Downloader::default(),
            resource_startup,
            storage: Mutex::new(storage),
            note_drafts: Mutex::default(),
            portion_drafts: Mutex::new(works::Drafts::default()),
            last_imported_article: Mutex::new(None),
            last_grammar_scope: Mutex::new(None),
            practice_metrics: practice::metrics::Cache::default(),
            platform,
            analysis,
            compaction,
        })
    }

    fn running_models<'a>(
        &'a self,
        translation: &'a [&'a Path],
    ) -> resource_install::inference::Running<'a> {
        resource_install::inference::Running {
            inference: self.platform.analysis_weights(),
            translation,
            speech: self.platform.neural_speech(),
        }
    }

    fn track(&self, track_id: &str) -> Result<&Track> {
        self.pack
            .tracks()
            .iter()
            .find(|track| track.id == track_id)
            .ok_or_else(|| Failure::invalid("unknown study track"))
    }

    fn find_work(&self, work_id: &str, target: &str, revision: u32) -> Result<FoundWork<'_>> {
        if articles::is_local_id(work_id)
            && let Some(article) = self.imported_article(work_id, Some(revision))?
        {
            if article.lesson.target != target {
                return Err(Failure::invalid("article is outside the study track"));
            }
            return Ok(FoundWork::Imported(article));
        }
        let matches =
            |work: &&works::Work| work.lesson.id == work_id && work.lesson.target == target;
        if let Some(work) = self
            .pack
            .works()
            .iter()
            .filter(matches)
            .find(|work| work.lesson.revision == revision)
        {
            return Ok(FoundWork::Bundled(work));
        }
        if self.pack.current_works().any(|work| matches(&work)) {
            return Err(Failure::new(
                "revision_changed",
                false,
                "work revision is unavailable",
            ));
        }
        Err(Failure::invalid("work is outside the study track"))
    }

    fn check_revision(&self, current: u32, requested: u32) -> Result<()> {
        if current != requested {
            return Err(Failure::new(
                "revision_changed",
                false,
                "lesson revision changed",
            ));
        }
        Ok(())
    }

    fn find_with_grammar(&self, selection: &Selection) -> Result<(&Track, FoundLesson<'_>)> {
        let (track, mut lesson) = self.find(selection)?;
        if matches!(track.target.as_str(), "ja" | "ko")
            || self.pack.levels().has_constructions(&track.target)
        {
            let article = match &lesson {
                FoundLesson::Imported(article, ..) => Some(article),
                FoundLesson::Bundled(..) => None,
            };
            let mut cache = self.last_grammar_scope.lock().map_err(Failure::storage)?;
            let sentences =
                grammar_catalog::for_scope(&mut cache, &lesson.view(), article, &self.pack)?;
            match &mut lesson {
                FoundLesson::Bundled(_, grammar) | FoundLesson::Imported(_, _, grammar) => {
                    *grammar = sentences;
                }
            }
        }
        Ok((track, lesson))
    }

    fn find(&self, selection: &Selection) -> Result<(&Track, FoundLesson<'_>)> {
        let track = self.track(&selection.track_id)?;
        if articles::is_local_id(&selection.lesson_id)
            && let Some(article) =
                self.imported_article(&selection.lesson_id, Some(selection.revision))?
        {
            if article.lesson.target != track.target {
                return Err(Failure::invalid("article is outside the study track"));
            }
            return Ok((track, FoundLesson::Imported(article, None, None)));
        }
        if let Some(lesson) = self
            .pack
            .lessons()
            .iter()
            .find(|lesson| lesson.id == selection.lesson_id && lesson.target == track.target)
        {
            self.check_revision(lesson.revision, selection.revision)?;
            return Ok((track, FoundLesson::Bundled(LessonView::from(lesson), None)));
        }
        if let Some((work_id, _)) = selection.lesson_id.split_once("--") {
            let work = self.find_work(work_id, &track.target, selection.revision)?;
            let db = self.storage()?;
            let scope = work.checkpoint_scope(self.pack.identity().0);
            if let Some((stored_work, range)) = works::started(&db, scope, selection)?
                && stored_work == work_id
            {
                let lesson = match work {
                    FoundWork::Bundled(work) => FoundLesson::Bundled(work.portion(range)?, None),
                    FoundWork::Imported(article) => {
                        works::WorkView::unchaptered(&article.lesson).check(range)?;
                        FoundLesson::Imported(article, Some(range), None)
                    }
                };
                return Ok((track, lesson));
            }
            return Err(Failure::invalid("portion was not accepted"));
        }
        Err(Failure::invalid("lesson is outside the study track"))
    }

    fn storage(&self) -> Result<std::sync::MutexGuard<'_, Connection>> {
        self.storage.lock().map_err(Failure::storage)
    }

    fn imported_article(
        &self,
        id: &str,
        revision: Option<u32>,
    ) -> Result<Option<Arc<articles::Article>>> {
        let mut cached = self
            .last_imported_article
            .lock()
            .map_err(Failure::storage)?;
        if let Some((article, None)) = cached.as_ref()
            && article.article_id == id
            && revision == Some(article.revision)
        {
            return Ok(Some(Arc::clone(article)));
        }
        let db = self.storage()?;
        let epoch = analysis_cache::epoch(&db, id)?;
        if let Some((article, Some(published))) = cached.as_ref()
            && article.article_id == id
            && revision == Some(article.revision)
            && epoch == *published
        {
            return Ok(Some(Arc::clone(article)));
        }
        let article = articles::load(&db, id, revision)?;
        drop(db);
        let article = article.map(|mut article| {
            if let Err(error) = article.enrich_pinned_japanese(&self.pack) {
                eprintln!("resolve saved Japanese lexical evidence: {error}");
            }
            Arc::new(article)
        });
        if let Some(article) = &article {
            let publication = article.source_url().is_some().then_some(epoch);
            *cached = Some((Arc::clone(article), publication));
        }
        Ok(article)
    }

    fn library(&self) -> Result<Library<'_>> {
        let (pack_id, pack_revision) = self.pack.identity();
        let db = self.storage()?;
        let mut lessons = self
            .pack
            .lessons()
            .iter()
            .map(|lesson| {
                Ok(LessonSummary {
                    id: Cow::Borrowed(&lesson.id),
                    revision: lesson.revision,
                    import_order: None,
                    target: Cow::Borrowed(&lesson.target),
                    title: Cow::Borrowed(&lesson.title),
                    author: Cow::Borrowed(&lesson.author),
                    source: Cow::Borrowed(&lesson.source),
                    level: &lesson.level,
                    feed: None,
                    source_urls: None,
                    checkpoint: Checkpoint::load(&db, &LessonView::from(lesson), pack_id)?,
                    sentence_count: lesson.sentences.len(),
                    has_portions: false,
                    historical: false,
                    next_lesson_id: self.pack.next_lesson_id(&lesson.id),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let imported = db.unchecked_transaction().map_err(Failure::storage)?;
        let removed_article_copies = articles::offline::list(&imported)?;
        lessons.extend(
            articles::summaries(&imported)?
                .into_iter()
                .map(|article| LessonSummary {
                    id: Cow::Owned(article.id),
                    revision: article.revision,
                    import_order: Some(article.import_order),
                    target: Cow::Owned(article.target),
                    title: Cow::Owned(article.title),
                    author: Cow::Owned(article.author),
                    source: Cow::Owned(article.source),
                    level: "",
                    feed: article.feed,
                    source_urls: article.source_urls,
                    checkpoint: article.checkpoint,
                    sentence_count: article.sentence_count,
                    has_portions: article.has_portions,
                    historical: article.historical,
                    next_lesson_id: None,
                }),
        );
        imported.commit().map_err(Failure::storage)?;
        let mut portion_history = works::PortionHistory::default();
        for work in self.pack.works() {
            work.view()
                .append_history(&db, pack_id, &mut portion_history)?;
        }
        articles::append_portion_history(&db, &mut portion_history)?;
        let remote_available = |task: &str| -> Result<bool> {
            db.query_row(
                "SELECT EXISTS(SELECT 1 FROM task_model_routes r
                JOIN remote_provider_profiles p ON p.id=r.profile_id
                WHERE r.task_key=?1 AND r.route_kind='remote' AND p.enabled=1)",
                [task],
                |row| row.get(0),
            )
            .map_err(Failure::storage)
        };
        let can_analyze = self.platform.analysis_available()
            || remote_available("articleSummary")?
            || remote_available("contextualAnalysis")?;
        let can_prepare = can_analyze
            || self.platform.sentence_translator().is_some()
            || remote_available("sentenceTranslation")?;
        Ok(Library {
            protocol_version: 1,
            can_rebuild_analysis: can_prepare,
            can_prepare_passage_analysis: can_prepare,
            can_review_across_articles: personal::occurrence_index::enabled(&db)?,
            can_use_personal_records: true,
            can_clean_analysis: true,
            can_save_study_export: cfg!(feature = "desktop-shell"),
            can_choose_study_backup: cfg!(feature = "desktop-shell"),
            restored_preferences: backup::restored_preferences(&db)?,
            study_preferences: study_preferences::saved(&db)?,
            daily_study: &pace::DEFAULTS,
            daily_study_targets: pace::saved_targets(&db)?.unwrap_or_default(),
            pack_id,
            pack_revision,
            platform: self.platform.name(),
            can_analyze,
            can_import_url: articles::can_import_url(self.platform.as_ref()),
            can_import_resources: cfg!(feature = "desktop-shell"),
            can_import_models: cfg!(feature = "desktop-shell")
                && resource_install::inference::supported(),
            can_import_translation_models: cfg!(feature = "desktop-shell")
                && resource_install::inference::translation_supported(),
            can_import_speech_models: cfg!(feature = "desktop-shell")
                && resource_install::inference::speech_supported(),
            can_manage_practice_sessions: true,
            can_pause_practice_sessions: true,
            can_review_archived_practice: true,
            can_preview_article_overview: true,
            has_examples: self.pack.has_translations(),
            tracks: self.pack.tracks(),
            lessons,
            removed_article_copies,
            works: self.pack.works().iter().map(works::Work::summary).collect(),
            completed_portions: portion_history.completed,
            resumable_portions: portion_history.resumable,
            recent_practice: history::week(&db)?,
            completion_dates: history::completions(&db, pack_id)?,
            sources: self.pack.sources(),
            build: BUILD,
        })
    }

    fn preview_article_overview(&self, selection: &Selection) -> Result<ArticleOverview<'_>> {
        let (_, lesson) = self.find(selection)?;
        let view = lesson.view();
        let scope = lesson.checkpoint_scope(self.pack.identity().0);
        let checkpoint = {
            let db = self.storage()?;
            Checkpoint::load(&db, &view, scope)?
        };
        let native_speech = self.native_speech(&view);
        let overview_speech = self.overview_speech(&lesson, &view, native_speech.as_ref());
        let has_audio = self.has_pack_recording(&lesson);
        Ok(ArticleOverview {
            lesson,
            checkpoint,
            has_audio,
            overview_speech,
        })
    }

    fn open_study(
        &self,
        selection: &Selection,
        requested: Option<practice::InputProfile>,
    ) -> Result<Study<'_>> {
        use practice::sessions::{Metadata, article_id, conflict};

        let (_, lesson) = self.find_with_grammar(selection)?;
        let view = lesson.view();
        let scope = lesson.checkpoint_scope(self.pack.identity().0);
        let parse = self.practice_parse_id(&lesson)?;
        let mut db = self.storage()?;
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(Failure::storage)?;
        let romaji = self.pack.japanese_romaji();
        let mut stored = Checkpoint::load_stored(&tx, &view, scope)?;
        let receipt = stored.latest_mutation.take();
        let mut session = stored.practice_session.take();
        let mut checkpoint = stored.into_checkpoint_with_romaji(&view, romaji);
        let created = checkpoint.ensure_session(&tx)?;
        let plan = practice::plan_id_with_romaji(scope, &view, checkpoint.profile(), romaji);
        let legacy_plan = practice::plan_id(scope, &view, checkpoint.profile());
        let mut upgraded_plan = false;
        if let Some(existing) = session.as_mut() {
            if existing.parse_id != parse {
                return Err(conflict());
            }
            if !existing.matches_plan(&plan) {
                if existing.matches_plan(&legacy_plan) {
                    existing.repin(plan.clone(), checkpoint.complete)?;
                    upgraded_plan = true;
                } else {
                    return Err(conflict());
                }
            }
        }
        let pinned =
            receipt.is_none() && requested.is_some_and(|profile| checkpoint.pin(&view, profile));
        let plan = if pinned {
            practice::plan_id_with_romaji(scope, &view, checkpoint.profile(), romaji)
        } else {
            plan
        };
        let migrated = session.is_none();
        if let Some(session) = &mut session {
            if pinned {
                session.repin(plan, checkpoint.complete)?;
            }
        } else {
            session = Some(Metadata::new(
                None,
                selection,
                article_id(&view),
                parse,
                plan,
                &checkpoint,
            )?);
        }
        if created || pinned || migrated || upgraded_plan {
            checkpoint.save_state(&tx, &view, scope, receipt.as_ref(), session.as_ref())?;
        }
        let summary = session
            .expect("practice session metadata only created once")
            .summary(selection.clone(), &checkpoint, true);
        tx.commit().map_err(Failure::storage)?;
        drop(db);
        Ok(self.study_response(lesson, checkpoint, summary))
    }

    fn work_preview(&self, request: &works::PreviewRequest) -> Result<(String, serde_json::Value)> {
        let track = self.track(&request.track_id)?;
        let work = self.find_work(&request.work_id, &track.target, request.revision)?;
        let mut db = self.storage()?;
        let snapshot = db.transaction().map_err(Failure::storage)?;
        let preview = work.view().preview(
            &snapshot,
            work.checkpoint_scope(self.pack.identity().0),
            request,
        )?;
        snapshot.commit().map_err(Failure::storage)?;
        drop(db);
        self.portion_drafts
            .lock()
            .map_err(Failure::storage)?
            .remember(&preview);
        let value = serde_json::to_value(&preview).map_err(Failure::storage)?;
        Ok((preview.draft_id, value))
    }

    fn validate_daily_target(&self, language: &str, quantity: usize) -> Result<()> {
        if !self
            .pack
            .tracks()
            .iter()
            .any(|track| track.target == language)
        {
            return Err(Failure::invalid("unknown learning language"));
        }
        if !(1..=pace::MAX_TARGET).contains(&quantity) {
            return Err(Failure::invalid("daily target outside supported range"));
        }
        Ok(())
    }

    fn set_daily_study_target(&self, request: pace::SetTarget) -> Result<pace::Target> {
        self.validate_daily_target(&request.language, request.quantity)?;
        let mut db = self.storage()?;
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(Failure::storage)?;
        let target = pace::set_target(&tx, request)?;
        tx.commit().map_err(Failure::storage)?;
        Ok(target)
    }

    fn migrate_daily_study_targets(&self, legacy: pace::Targets) -> Result<pace::Targets> {
        for (language, target) in &legacy {
            self.validate_daily_target(language, target.quantity)?;
        }
        let mut db = self.storage()?;
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(Failure::storage)?;
        let targets = pace::migrate_targets(&tx, legacy)?;
        tx.commit().map_err(Failure::storage)?;
        Ok(targets)
    }

    fn portion_draft(&self, id: &str) -> Result<works::Draft> {
        self.portion_drafts
            .lock()
            .map_err(Failure::storage)?
            .get(id)
            .cloned()
            .ok_or_else(|| Failure::new("version_conflict", true, "study portion proposal expired"))
    }

    fn portion_proposal(&self, request: &works::PreviewRequest) -> Result<serde_json::Value> {
        let (id, preview) = self.work_preview(request)?;
        Ok(serde_json::json!({"proposalId": id, "preview": preview}))
    }

    fn recommend_portion(&self, request: boundary::Release) -> Result<serde_json::Value> {
        let draft = self.portion_draft(&request.proposal_id)?;
        let result = match &draft.shortlist_id {
            Some(id) => self.boundary_recommendation(boundary::Request {
                proposal_id: id.clone(),
                preview: draft.request(None, None, None),
            })?,
            None => boundary::Recommendation::Retained,
        };
        match result {
            boundary::Recommendation::Ready { range } if range != draft.range => {
                let (id, preview) = self.work_preview(&draft.request(
                    Some(range),
                    None,
                    draft.shortlist_id.clone(),
                ))?;
                Ok(serde_json::json!({
                    "state": "ready", "inputProposalId": request.proposal_id,
                    "range": range, "proposalId": id, "preview": preview
                }))
            }
            result => Ok(serde_json::json!({
                "state": if matches!(result, boundary::Recommendation::Pending) {
                    "pending"
                } else {
                    "retained"
                },
                "inputProposalId": request.proposal_id
            })),
        }
    }

    fn article_progress(&self, request: &works::ProgressRequest) -> Result<serde_json::Value> {
        let target = &self.track(&request.track_id)?.target;
        let pack = self.pack.identity().0;
        let read = |view: works::WorkView<'_>, scope| {
            let mut db = self.storage()?;
            let snapshot = db.transaction().map_err(Failure::storage)?;
            let progress = view.article_progress(&snapshot, scope, request)?;
            snapshot.commit().map_err(Failure::storage)?;
            serde_json::to_value(progress).map_err(Failure::storage)
        };
        if let Some(lesson) = self
            .pack
            .lessons()
            .iter()
            .find(|lesson| lesson.id == request.article_id && lesson.target == *target)
        {
            self.check_revision(lesson.revision, request.revision)?;
            return read(works::WorkView::unchaptered(lesson), pack);
        }
        let work = self.find_work(&request.article_id, target, request.revision)?;
        read(work.view(), work.checkpoint_scope(pack))
    }

    fn boundary_recommendation(
        &self,
        request: boundary::Request,
    ) -> Result<boundary::Recommendation> {
        let Some(analysis) = &self.analysis else {
            return Ok(boundary::Recommendation::Retained);
        };
        let preview = &request.preview;
        let track = self.track(&preview.track_id)?;
        let work = self.find_work(&preview.work_id, &track.target, preview.revision)?;
        let pack = work.checkpoint_scope(self.pack.identity().0);
        let proposal = {
            let mut db = self.storage()?;
            let snapshot = db.transaction().map_err(Failure::storage)?;
            let proposal = work.view().proposal(&snapshot, pack, preview)?;
            snapshot.commit().map_err(Failure::storage)?;
            proposal
        };
        if let Some(proposal) = proposal
            && proposal.id == request.proposal_id
        {
            analysis.recommend_boundary(proposal)
        } else {
            analysis.release_boundary(&request.proposal_id)?;
            Ok(boundary::Recommendation::Retained)
        }
    }

    fn begin_work(&self, request: works::BeginRequest) -> Result<Selection> {
        let track = self.track(&request.track_id)?;
        let work = self.find_work(&request.work_id, &track.target, request.revision)?;
        let draft = request
            .proposal_id
            .as_deref()
            .map(|id| self.portion_draft(id))
            .transpose()?;
        let mut db = self.storage()?;
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(Failure::storage)?;
        let selection = work.view().begin(
            &tx,
            work.checkpoint_scope(self.pack.identity().0),
            request,
            draft.as_ref(),
        )?;
        tx.commit().map_err(Failure::storage)?;
        Ok(selection)
    }

    fn overview_analysis(
        &self,
        request: &OverviewRequest,
        rebuild: Option<Arc<analysis::Rebuild>>,
    ) -> Result<OverviewAnalysis> {
        let (_, found) = self.find(&request.selection)?;
        let lesson = found.view();
        self.validate_overview_references(lesson.target, &request.references)?;
        let db = self.storage()?;
        self.validate_saved_references(&db, lesson.target, &request.references)?;
        match &self.analysis {
            Some(analysis) => {
                let result = {
                    analysis.overview(
                        &db,
                        found.checkpoint_scope(self.pack.identity().0),
                        &lesson,
                        request,
                        rebuild,
                    )?
                };
                Ok(result
                    .with_speech_digest(|text| self.summary_speech_digest(lesson.target, text)))
            }
            None => Ok(OverviewAnalysis::unavailable()),
        }
    }

    fn validate_overview_references(&self, target: &str, references: &[String]) -> Result<()> {
        if references.len() > 2
            || references.iter().enumerate().any(|(index, reference)| {
                references[..index].contains(reference)
                    || !self
                        .pack
                        .tracks()
                        .iter()
                        .any(|track| track.target == target && &track.reference == reference)
            })
        {
            return Err(Failure::invalid("invalid overview reference languages"));
        }
        Ok(())
    }

    fn write_checkpoint(
        &self,
        selection: &Selection,
        sequence: u64,
        edit: Edit<'_>,
        elapsed_ms: u64,
        mutation: &practice::MutationAddress,
    ) -> Result<InputResult> {
        let (_, found) = self.find(selection)?;
        let lesson = found.view();
        let mut db = self.storage()?;
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(Failure::storage)?;
        let pack = found.checkpoint_scope(self.pack.identity().0);
        let mut receipt = mutation.receipt(pack, &lesson, selection, sequence, edit, elapsed_ms)?;
        let mut stored = Checkpoint::load_stored(&tx, &lesson, pack)?;
        if let (Some(latest), Some(request)) = (&stored.latest_mutation, &receipt)
            && latest.matches(request)?
        {
            drop(tx);
            drop(db);
            return Ok(self.input_result(
                &lesson,
                pack,
                stored.checkpoint,
                latest.rejected,
                stored.practice_session.as_ref(),
            ));
        }
        let romaji = self.pack.japanese_romaji();
        let session = stored.practice_session.take();
        let mut checkpoint = stored.into_checkpoint_with_romaji(&lesson, romaji);
        if checkpoint.sequence != sequence
            || receipt.as_ref().is_some_and(|request| {
                checkpoint.session_id.as_deref() != Some(request.session_id.as_str())
            })
        {
            return Err(Failure::new(
                "version_conflict",
                true,
                "reopen study to load its current checkpoint",
            ));
        }
        checkpoint.ensure_session(&tx)?;
        let current_plan =
            practice::plan_id_with_romaji(pack, &lesson, checkpoint.profile(), romaji);
        let legacy_plan = practice::plan_id(pack, &lesson, checkpoint.profile());
        let mut session = if let Some(mut session) = session {
            let plan_matches = match edit {
                Edit::SavePracticeProgress(progress) => {
                    if session.matches_plan(progress.plan_id()) {
                        true
                    } else if session.matches_plan(&legacy_plan)
                        && progress.plan_id() == current_plan
                    {
                        session.repin(current_plan.clone(), checkpoint.complete)?;
                        true
                    } else {
                        false
                    }
                }
                _ => {
                    if session.matches_plan(&current_plan) {
                        true
                    } else if session.matches_plan(&legacy_plan) {
                        session.repin(current_plan.clone(), checkpoint.complete)?;
                        true
                    } else {
                        false
                    }
                }
            };
            if !plan_matches {
                return Err(practice::sessions::conflict());
            }
            session
        } else {
            practice::sessions::Metadata::new(
                None,
                selection,
                practice::sessions::article_id(&lesson),
                self.practice_parse_id(&found)?,
                current_plan,
                &checkpoint,
            )?
        };
        let previous = checkpoint.clone();
        if !checkpoint.complete && !matches!(edit, Edit::Restart) {
            checkpoint.elapsed_ms = checkpoint
                .elapsed_ms
                .saturating_add(elapsed_ms.min(86_400_000));
        }
        let rejected = match edit {
            Edit::Key(key) => checkpoint.apply_with_romaji(&lesson, key, romaji)?,
            Edit::SavePracticeProgress(progress) => progress.apply(
                &mut checkpoint,
                &lesson,
                pack,
                session.paused,
                elapsed_ms,
                romaji,
            )?,
            Edit::Restart => {
                let parse = session.parse_id.clone();
                let plan = session.plan_id.clone();
                history::archive_attempt(&tx, pack, &lesson, &previous, Some(session))?;
                checkpoint =
                    Checkpoint::with_profile(&lesson, sequence + 1, checkpoint.input_profile);
                checkpoint.ensure_session(&tx)?;
                session = practice::sessions::Metadata::new(
                    None,
                    selection,
                    practice::sessions::article_id(&lesson),
                    parse,
                    plan,
                    &checkpoint,
                )?;
                false
            }
            Edit::RetrySentence => {
                checkpoint.retry_sentence(&lesson);
                false
            }
            Edit::SkipWord => {
                checkpoint.skip_word(&lesson);
                false
            }
        };
        if matches!(
            edit,
            Edit::Key(_) | Edit::SkipWord | Edit::SavePracticeProgress(_)
        ) && checkpoint.sentence != previous.sentence
        {
            pace::finish_sentence(&tx, &lesson, &previous, &mut checkpoint)?;
        }
        if let Some(receipt) = &mut receipt {
            receipt.rejected = rejected;
        }
        if !matches!(edit, Edit::Restart) && checkpoint.sequence != previous.sequence {
            let paused = matches!(edit, Edit::SavePracticeProgress(progress) if progress.pauses());
            session.progressed(checkpoint.complete, paused)?;
        }
        checkpoint.save_state(&tx, &lesson, pack, receipt.as_ref(), Some(&session))?;
        works::update_progress(&tx, pack, &lesson, &checkpoint)?;
        let completed = checkpoint.complete && !previous.complete;
        if completed || checkpoint.accepted > previous.accepted {
            history::record(&tx, pack, &lesson, completed)?;
        }
        tx.commit().map_err(Failure::storage)?;
        drop(db);
        Ok(self.input_result(&lesson, pack, checkpoint, rejected, Some(&session)))
    }

    fn input_result(
        &self,
        lesson: &LessonView<'_>,
        pack: &str,
        checkpoint: Checkpoint,
        rejected: bool,
        session: Option<&practice::sessions::Metadata>,
    ) -> InputResult {
        let plan = session.map_or_else(
            || {
                Cow::Owned(practice::plan_id_with_romaji(
                    pack,
                    lesson,
                    checkpoint.profile(),
                    self.pack.japanese_romaji(),
                ))
            },
            |session| Cow::Borrowed(session.plan_id.as_str()),
        );
        InputResult {
            status: practice::sessions::status(&checkpoint, true, session),
            metrics: self.practice_metrics.project(&plan, lesson, &checkpoint),
            checkpoint,
            rejected,
        }
    }

    fn has_pack_recording(&self, found: &FoundLesson<'_>) -> bool {
        matches!(found, FoundLesson::Bundled(view, ..)
            if view.work_id.is_none() && self.pack.has_lesson_voice(&view.id))
    }

    fn lookup(&self, address: &Address) -> Result<Vec<Sense>> {
        let (track, found) = self.find(&address.selection)?;
        self.validate_saved_references(
            &*self.storage()?,
            &track.target,
            std::slice::from_ref(&track.reference),
        )?;
        let lesson = found.view();
        let sentence = lesson
            .sentences
            .get(address.sentence)
            .ok_or_else(|| Failure::invalid("invalid lookup address"))?;
        let index = address
            .unit
            .ok_or_else(|| Failure::invalid("invalid lookup address"))?;
        let unit = sentence
            .units
            .get(index)
            .ok_or_else(|| Failure::invalid("invalid lookup address"))?;
        let db = self.pack.dictionary_for(&track.target)?;
        let mut lookup =
            review::WordLookup::new(&db, track, self.pack.levels(), self.pack.grammar_catalogs())?;
        let korean_predicates = lookup.korean_predicates(sentence)?;
        let mut rows = lookup.senses(
            unit,
            korean_predicates.get(&index),
            &sentence.units[..index],
        )?;
        if let Some(sense) = lookup.editorial(unit)? {
            rows.insert(0, sense);
        }
        Ok(rows)
    }

    fn examples(&self, address: &Address) -> Result<Vec<Example>> {
        let (track, found) = self.find(&address.selection)?;
        self.validate_saved_references(
            &*self.storage()?,
            &track.target,
            std::slice::from_ref(&track.reference),
        )?;
        let lesson = found.view();
        let sentence = lesson
            .sentences
            .get(address.sentence)
            .ok_or_else(|| Failure::invalid("invalid sentence address"))?;
        if !self.pack.has_translations() {
            return Ok(Vec::new());
        }
        let db = self.pack.database("translations")?;
        let mut statement = db
            .prepare(
                "SELECT a.id, b.id, a.contributor, b.contributor, b.text
             FROM sentences a
             JOIN links ON links.target_id = a.id
             JOIN sentences b ON b.id = links.reference_id
             WHERE a.language = ?1 AND a.text = ?2 AND b.language = ?3
             ORDER BY a.id, b.id LIMIT 4",
            )
            .map_err(Failure::pack)?;
        statement
            .query_map(
                params![track.target, sentence.text, track.reference],
                |row| {
                    Ok(Example {
                        original_id: row.get(0)?,
                        reference_id: row.get(1)?,
                        original_contributor: row.get(2)?,
                        reference_contributor: row.get(3)?,
                        text: row.get(4)?,
                    })
                },
            )
            .map_err(Failure::pack)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Failure::pack)
    }

    fn audio(&self, clip: Vec<u8>) -> Result<String> {
        let clip = self.platform.voice(clip)?;
        Ok(format!("data:audio/wav;base64,{}", STANDARD.encode(clip)))
    }

    fn analyze(&self, address: &Address) -> Result<String> {
        let (track, found) = self.find(&address.selection)?;
        self.validate_saved_references(
            &*self.storage()?,
            &track.target,
            std::slice::from_ref(&track.reference),
        )?;
        let lesson = found.view();
        let sentence = lesson
            .sentences
            .get(address.sentence)
            .ok_or_else(|| Failure::invalid("invalid sentence address"))?;
        let language = match track.reference.as_str() {
            "en" => "English",
            "ja" => "Japanese",
            _ => "Simplified Chinese",
        };
        let notes = sentence
            .grammar
            .iter()
            .filter_map(|item| {
                item.explanation
                    .get(&track.reference)
                    .map(|text| format!("{}: {}", item.form, text))
            })
            .collect::<Vec<_>>()
            .join("\n");
        let reference = sentence
            .translations
            .get(&track.reference)
            .ok_or_else(|| Failure::pack("missing reference translation"))?;
        let prompt = format!(
            "<|im_start|>system\nYou are a language tutor. Use only the given study notes. Write a short explanation in {language}.<|im_end|>\n<|im_start|>user\nSentence: {}\nTranslation: {reference}\nStudy notes:\n{notes}<|im_end|>\n<|im_start|>assistant\n",
            sentence.text
        );
        self.platform.analyze(&prompt)
    }

    pub fn dispatch(&self, request: Request) -> Result<serde_json::Value> {
        let _activity = (!matches!(
            &request,
            Request::GetStorageOverview
                | Request::ListStorageEntries(_)
                | Request::WaitForOverview(_)
                | Request::WaitForAnalysis(_)
        ))
        .then(|| self.compaction.enter());
        let _profile = if matches!(
            &request,
            Request::RestoreBackup(_)
                | Request::RemoveOfflineArticleCopy(_)
                | Request::StageBackup(_)
                | Request::ExportStudy(_)
                | Request::WaitForOverview(_)
                | Request::WaitForAnalysis(_)
        ) {
            None
        } else {
            Some(self.profile_access.read().map_err(Failure::storage)?)
        };
        match request {
            Request::ListRemoteProviderProfiles(_) => {
                serde_json::to_value(remote_llm::list(&*self.storage()?)?)
            }
            Request::SaveRemoteProviderProfile(request) => {
                let saved = remote_llm::save(&mut *self.storage()?, request)?;
                self.oauth_sessions
                    .invalidate(&*self.storage()?, &saved.id)?;
                serde_json::to_value(saved)
            }
            Request::DeleteRemoteProviderProfile(request) => {
                let result = remote_llm::delete(&mut *self.storage()?, &request.profile_id)?;
                self.oauth_sessions
                    .invalidate(&*self.storage()?, &request.profile_id)?;
                return Ok(result);
            }
            Request::TestRemoteProviderProfile(request) => {
                return remote_llm::wire::probe(
                    self,
                    &request.profile_id,
                    request.model.as_deref(),
                );
            }
            Request::FetchRemoteProviderModels(request) => {
                return remote_llm::wire::fetch(self, &request.profile_id);
            }
            Request::StartProviderSubscriptionAuth(request) => {
                return remote_llm::oauth::start(self, &request.profile_id);
            }
            Request::PollProviderSubscriptionAuth(request) => {
                return remote_llm::oauth::poll(self, &request.auth_session_id);
            }
            Request::SignOutProviderSubscription(request) => {
                return remote_llm::oauth::sign_out(self, &request.profile_id);
            }
            Request::GetTaskModelRoutes(_) => {
                let mut db = self.storage()?;
                let snapshot = db.transaction().map_err(Failure::storage)?;
                let config = remote_llm::get_routes(&snapshot)?;
                snapshot.commit().map_err(Failure::storage)?;
                serde_json::to_value(config)
            }
            Request::SaveTaskModelRoutes(request) => {
                serde_json::to_value(remote_llm::save_routes(&mut *self.storage()?, request)?)
            }
            Request::ResolveWordSpelling(request) => {
                return remote_llm::spelling::resolve(self, request);
            }
            Request::ListLocalAgentWebSources(_) => {
                serde_json::to_value(&self.pack.harness().web_sources)
            }
            Request::Library => serde_json::to_value(self.library()?),
            Request::WaitForOverview(cursor) | Request::WaitForAnalysis(cursor) => {
                serde_json::to_value(
                    self.analysis
                        .as_ref()
                        .map(|analysis| analysis.wait_for_analysis(&cursor))
                        .transpose()?
                        .unwrap_or_default(),
                )
            }
            Request::GetStorageOverview => serde_json::to_value(storage_inventory::overview(self)?),
            Request::ListStorageEntries(request) => {
                serde_json::to_value(storage_inventory::list(self, request)?)
            }
            Request::PreviewResourceRecording(request) => {
                let clip = resource_install::recordings::preview(
                    &self.data_root,
                    &self.resource_startup,
                    request,
                )?;
                Ok(serde_json::Value::String(self.audio(clip)?))
            }
            Request::PreviewSystemVoice(request) => {
                serde_json::to_value(self.preview_system_voice(&request)?)
            }
            Request::PreviewNeuralVoice(request) => {
                serde_json::to_value(self.preview_neural_voice(&request)?)
            }
            Request::GetPersonalItem(target) => serde_json::to_value(self.personal_item(&target)?),
            Request::ListSavedItems(request) => serde_json::to_value(self.personal_list(request)?),
            Request::EditPersonalItem(request) => Ok(self.personal_change(request)?),
            Request::DiscardPersonalNoteDraft(request) => {
                serde_json::to_value(self.discard_personal_note_draft(request)?)
            }
            Request::GetPersonalSource(request) => {
                serde_json::to_value(self.personal_source(request)?)
            }
            Request::GetPassageContext(request) => {
                serde_json::to_value(self.passage_context(request)?)
            }
            Request::SpeakPersonalSource(request) => {
                serde_json::to_value(self.personal_speak(request)?)
            }
            Request::SpeakPersonalWord(target) => {
                serde_json::to_value(self.speak_personal_word(&target)?)
            }
            Request::ListArticleElements(request) => {
                serde_json::to_value(self.personal_elements(request)?)
            }
            Request::ListPersonalOccurrences(request) => {
                serde_json::to_value(self.studied_occurrences(request)?)
            }
            Request::SetCrossArticleReview { enabled } => serde_json::to_value(
                personal::occurrence_index::set_enabled(&*self.storage()?, enabled)?,
            ),
            Request::ListRelatedExpressions(request) => {
                serde_json::to_value(self.related_expressions(request)?)
            }
            Request::GetRelatedGrammarSuggestions(request) => {
                serde_json::to_value(self.related_grammar_suggestions(request)?)
            }
            Request::ListLexicalRelations(request) => {
                serde_json::to_value(self.lexical_relations(request)?)
            }
            Request::CommitResourceImport(request) => {
                let translation = self
                    .platform
                    .sentence_translator()
                    .map_or_else(Vec::new, sentence_translation::Translator::managed_weights);
                let running = self.running_models(&translation);
                serde_json::to_value(self.resource_transfers.commit(
                    &self.data_root,
                    running,
                    request,
                )?)
            }
            Request::GetResourceImportProgress(request) => {
                serde_json::to_value(self.resource_transfers.progress(request)?)
            }
            Request::GetResourceImportResult(request) => serde_json::to_value(
                self.resource_transfers
                    .completed_result(&self.data_root, request)?,
            ),
            Request::CancelResourceImport(request) => {
                serde_json::to_value(self.resource_transfers.cancel(request)?)
            }
            Request::SelectResourceRelease(request) => {
                serde_json::to_value(resource_install::releases::select(
                    &self.data_root,
                    &self.resource_startup,
                    request,
                )?)
            }
            Request::RemoveResourceRelease(request) => {
                let db = self.storage()?;
                serde_json::to_value(resource_install::releases::remove(
                    &self.data_root,
                    &self.resource_startup,
                    &db,
                    request,
                )?)
            }
            Request::SelectInferenceRelease(request) => {
                let translation = self
                    .platform
                    .sentence_translator()
                    .map_or_else(Vec::new, sentence_translation::Translator::managed_weights);
                let running = self.running_models(&translation);
                serde_json::to_value(resource_install::inference::select(
                    &self.data_root,
                    running,
                    request,
                )?)
            }
            Request::DeactivateInferenceRelease(request) => {
                let translation = self
                    .platform
                    .sentence_translator()
                    .map_or_else(Vec::new, sentence_translation::Translator::managed_weights);
                let running = self.running_models(&translation);
                serde_json::to_value(resource_install::inference::deactivate(
                    &self.data_root,
                    running,
                    request,
                )?)
            }
            Request::RemoveInferenceRelease(request) => serde_json::to_value(
                resource_install::inference::remove(&self.data_root, request)?,
            ),
            Request::ListModelHubCatalog(_) => {
                serde_json::to_value(self.model_downloads.catalog(&self.data_root))
            }
            Request::StartModelDownload(request) => {
                serde_json::to_value(self.model_downloads.start(&self.data_root, request)?)
            }
            Request::GetModelDownloadStatus(_) => {
                serde_json::to_value(self.model_downloads.status())
            }
            Request::CancelModelDownload(_) => serde_json::to_value(self.model_downloads.cancel()),
            Request::EstimateAnalysisCleanup(request) => {
                serde_json::to_value(analysis_cache::estimate(self, request)?)
            }
            Request::TrimArticleAnalysis(request) => {
                serde_json::to_value(analysis_cache::trim(self, request)?)
            }
            Request::ListAnalysisRebuildTargets(request) => {
                serde_json::to_value(analysis_cache::targets(self, request)?)
            }
            Request::RequestAnalysisRebuild(request) => {
                serde_json::to_value(self.start_analysis_rebuild(request)?)
            }
            Request::GetAnalysisRebuild(token) => {
                serde_json::to_value(self.poll_analysis_rebuild(token.task_id)?)
            }
            Request::CancelAnalysisRebuild(token) => serde_json::to_value(match &self.analysis {
                Some(service) => service.cancel_rebuild(token.task_id)?,
                None => false,
            }),
            Request::ExportStudy(request) => serde_json::to_value(self.encoded_export(&request)?),
            Request::StageBackup(request) => serde_json::to_value(self.stage_backup(request)?),
            Request::CancelBackup(request) => serde_json::to_value(self.cancel_backup(request)?),
            Request::RestoreBackup(request) => serde_json::to_value(self.restore_backup(request)?),
            Request::AcknowledgeRestore(request) => {
                serde_json::to_value(self.acknowledge_restore(request)?)
            }
            Request::ImportArticle(request) => {
                serde_json::to_value(articles::import(self, request)?)
            }
            Request::OfflineArticleCopyStatus(request) => {
                serde_json::to_value(articles::offline::status(self, request)?)
            }
            Request::ListRemovedArticleCopies => {
                let db = self.storage()?;
                serde_json::to_value(articles::offline::list(&db)?)
            }
            Request::RemoveOfflineArticleCopy(request) => {
                serde_json::to_value(articles::offline::remove(self, request)?)
            }
            Request::RecoverOfflineArticleCopy(request) => {
                serde_json::to_value(articles::offline::recover(self, request)?)
            }
            Request::LoadArticle(request) => {
                let article = self
                    .imported_article(&request.article_id, request.revision)?
                    .ok_or_else(|| Failure::invalid("unknown imported article"))?;
                let db = self.storage()?;
                serde_json::to_value(articles::with_checkpoint(&db, &article)?)
            }
            Request::ListDiscoverDetails(request) => {
                serde_json::to_value(self.list_discover_details(request)?)
            }
            Request::DiscoverPreview(request) => return self.discover_preview(request),
            Request::SpeakDiscoverSummary(request) => {
                serde_json::to_value(self.speak_discover_summary(request)?)
            }
            Request::ListFeeds(request) => {
                let db = self.storage()?;
                serde_json::to_value(articles::feeds::list(&db, request)?)
            }
            Request::SaveFeed(request) => {
                let mut db = self.storage()?;
                serde_json::to_value(articles::feeds::save(&mut db, request)?)
            }
            Request::RefreshFeeds(request) => {
                serde_json::to_value(articles::feeds::refresh(self, request)?)
            }
            Request::ListFeedArticles(request) => {
                let db = self.storage()?;
                serde_json::to_value(articles::feeds::cached(&db, request)?)
            }
            Request::Open(selection) => serde_json::to_value(self.open_study(&selection, None)?),
            Request::PreviewArticleOverview(selection) => {
                serde_json::to_value(self.preview_article_overview(&selection)?)
            }
            Request::ListPracticeAttempts(request) => {
                let (_, found) = self.find(&request.selection)?;
                let scope = found.checkpoint_scope(self.pack.identity().0);
                let db = self.storage()?;
                serde_json::to_value(history::attempts(
                    &db,
                    scope,
                    &found.view(),
                    request.before,
                )?)
            }
            Request::ConfigurePractice(request) => serde_json::to_value(
                self.open_study(&request.selection, Some(request.input_profile))?,
            ),
            Request::BeginPractice(request) => serde_json::to_value(self.begin_practice(request)?),
            Request::ResumePractice(request) => {
                serde_json::to_value(self.resume_practice(request)?)
            }
            Request::ListPracticeSessions(request) => {
                serde_json::to_value(self.list_practice_sessions(request)?)
            }
            Request::WorkPreview(request) => return Ok(self.work_preview(&request)?.1),
            Request::PreviewStudyPortion(request) => {
                request.require_deterministic()?;
                return self.portion_proposal(&request);
            }
            Request::ReviseStudyPortion(request) => {
                let draft = self.portion_draft(&request.proposal_id)?;
                return self.portion_proposal(&draft.request(
                    Some(request.range),
                    request.window_start,
                    None,
                ));
            }
            Request::GetArticleProgress(request) => return self.article_progress(&request),
            Request::RequestStudyBoundaryRecommendation(
                boundary::RecommendationRequest::Shortlist(request),
            ) => serde_json::to_value(self.boundary_recommendation(request)?),
            Request::RequestStudyBoundaryRecommendation(
                boundary::RecommendationRequest::Draft(request),
            ) => {
                return self.recommend_portion(request);
            }
            Request::ReleaseStudyBoundaryRecommendation(request) => {
                if let Some(analysis) = &self.analysis {
                    let shortlist_id = self
                        .portion_drafts
                        .lock()
                        .map_err(Failure::storage)?
                        .get(&request.proposal_id)
                        .and_then(|draft| draft.shortlist_id.clone());
                    analysis.release_boundary(
                        shortlist_id.as_deref().unwrap_or(&request.proposal_id),
                    )?;
                }
                serde_json::to_value(())
            }
            Request::EstimateStudyTime(request) => {
                self.validate_daily_target(&request.language, request.quantity)?;
                let db = self.storage()?;
                serde_json::to_value(pace::estimate(
                    &db,
                    &request.language,
                    request.quantity,
                    request.unit,
                    request.input_profile,
                )?)
            }
            Request::GetStudyPreferences(request) => {
                serde_json::to_value(self.study_preferences(request)?)
            }
            Request::UpdateStudyPreferences(request) => {
                serde_json::to_value(self.update_study_preferences(request)?)
            }
            Request::MigrateStudyPreferences(study) => {
                serde_json::to_value(self.migrate_study_preferences(study)?)
            }
            Request::SetDailyStudyTarget(request) => {
                serde_json::to_value(self.set_daily_study_target(request)?)
            }
            Request::MigrateDailyStudyTargets(targets) => {
                serde_json::to_value(self.migrate_daily_study_targets(targets)?)
            }
            Request::BeginWorkPortion(request) => serde_json::to_value(self.begin_work(request)?),
            Request::Input(input) => serde_json::to_value(self.write_checkpoint(
                &input.selection,
                input.sequence,
                Edit::Key(&input.key),
                input.elapsed_ms,
                &input.mutation,
            )?),
            Request::SavePracticeProgress(request) => {
                let mutation =
                    practice::MutationAddress::tracked(request.session_id, request.mutation_id);
                serde_json::to_value(self.write_checkpoint(
                    &request.selection,
                    request.expected_version,
                    Edit::SavePracticeProgress(&request.progress),
                    request.elapsed_ms,
                    &mutation,
                )?)
            }
            Request::Restart(restart) => serde_json::to_value(self.write_checkpoint(
                &restart.selection,
                restart.sequence,
                Edit::Restart,
                0,
                &restart.mutation,
            )?),
            Request::RetrySentence(edit) => serde_json::to_value(self.write_checkpoint(
                &edit.selection,
                edit.sequence,
                Edit::RetrySentence,
                edit.elapsed_ms,
                &edit.mutation,
            )?),
            Request::SkipWord(edit) => serde_json::to_value(self.write_checkpoint(
                &edit.selection,
                edit.sequence,
                Edit::SkipWord,
                edit.elapsed_ms,
                &edit.mutation,
            )?),
            Request::Lookup(address) => serde_json::to_value(self.lookup(&address)?),
            Request::LookupKanji(address) => serde_json::to_value(self.lookup_kanji(&address)?),
            Request::ReviewVocabulary(selection) => {
                serde_json::to_value(self.review_vocabulary(&selection)?)
            }
            Request::GenerateMistakeDrill(request) => {
                serde_json::to_value(self.mistake_drill(request)?)
            }
            Request::CheckMistakeWord(request) => {
                serde_json::to_value(self.answer_mistake(request)?)
            }
            Request::GetMistakeSource(address) => {
                serde_json::to_value(self.mistake_source(address)?)
            }
            Request::SetReviewUnfamiliar(request) => {
                serde_json::to_value(self.set_review_unfamiliar(request)?)
            }
            Request::Speak(address) => serde_json::to_value(self.speak(&address)?),
            Request::SpeakOverview(address) => serde_json::to_value(self.speak_overview(&address)?),
            Request::OverviewAnalysis(request) => {
                serde_json::to_value(self.overview_analysis(&request, None)?)
            }
            Request::SentenceTranslations(request) => {
                serde_json::to_value(self.translations(request)?)
            }
            Request::RequestPortionPreviewTranslations(request) => {
                serde_json::to_value(self.portion_preview_translations(request)?)
            }
            Request::ReleasePortionPreviewTranslations(request) => {
                serde_json::to_value(self.release_portion_preview(request)?)
            }
            Request::ContextualSentenceCards(request) => {
                serde_json::to_value(self.contextual_sentence_cards(request)?)
            }
            Request::ReviewGrammarNotes(request) => {
                serde_json::to_value(self.review_grammar_notes(request)?)
            }
            Request::PreparePassageAnalysis(request) => {
                serde_json::to_value(self.prepare_passage_analysis(request)?)
            }
            Request::ReleaseSentencePreview => {
                serde_json::to_value(self.release_sentence_preview()?)
            }
            Request::Examples(address) => serde_json::to_value(self.examples(&address)?),
            Request::Analyze(address) => serde_json::to_value(self.analyze(&address)?),
        }
        .map_err(Failure::storage)
    }
}

fn enable_profile_wal(storage: &Connection) -> Result<()> {
    retry_profile_wal(|remaining| {
        storage.busy_timeout(remaining)?;
        compaction::configure_empty_database(storage)?;
        storage.execute_batch("PRAGMA journal_mode = WAL;")
    })
    .map_err(Failure::storage)?;
    storage
        .busy_timeout(PROFILE_BUSY_TIMEOUT)
        .map_err(Failure::storage)
}

fn retry_profile_wal(
    mut set_wal: impl FnMut(Duration) -> rusqlite::Result<()>,
) -> rusqlite::Result<()> {
    // SQLite can skip its busy handler during the initial WAL lock upgrade.
    let deadline = Instant::now() + PROFILE_BUSY_TIMEOUT;
    let mut remaining = PROFILE_BUSY_TIMEOUT;
    loop {
        match set_wal(remaining) {
            Err(error) if error.sqlite_error_code() == Some(ErrorCode::DatabaseBusy) => {
                if deadline.saturating_duration_since(Instant::now()) <= WAL_RETRY_DELAY {
                    return Err(error);
                }
                std::thread::sleep(WAL_RETRY_DELAY);
                remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(error);
                }
            }
            outcome => return outcome,
        }
    }
}

fn initialize_user_tables(storage: &Connection) -> Result<()> {
    storage
        .execute_batch(
            "PRAGMA foreign_keys = ON;
         CREATE TABLE IF NOT EXISTS checkpoints (
             pack TEXT NOT NULL,
             track TEXT NOT NULL,
             lesson TEXT NOT NULL,
             revision INTEGER NOT NULL,
             value TEXT NOT NULL,
             PRIMARY KEY (pack, track, lesson, revision)
         );",
        )
        .map_err(Failure::storage)?;
    remote_llm::initialize(storage)?;
    analysis::initialize(storage)?;
    analysis_cache::initialize(storage)?;
    articles::initialize(storage)?;
    works::initialize(storage)?;
    review::initialize(storage)?;
    personal::initialize(storage)?;
    pace::initialize(storage)?;
    history::initialize(storage)?;
    practice::sessions::initialize(storage)?;
    backup::initialize(storage)?;
    study_preferences::initialize(storage)?;
    analysis_cache::retention::initialize(storage)
}

#[cfg(test)]
mod profile_storage_tests {
    use super::*;

    #[test]
    fn wal_startup_retries_a_busy_rollback_journal_upgrade() {
        struct TempProfile(PathBuf);

        impl Drop for TempProfile {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let temporary =
            std::env::temp_dir().join(format!("typologue-profile-wal-{}", std::process::id()));
        std::fs::create_dir(&temporary).unwrap();
        let profile = TempProfile(temporary);
        let path = profile.0.join("study.sqlite3");
        let mut writer = Connection::open(&path).unwrap();
        writer
            .execute_batch("CREATE TABLE study(id INTEGER);")
            .unwrap();
        let mut locked = Some(
            writer
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .unwrap(),
        );
        let opener = Connection::open(path).unwrap();
        let mut attempts = 0;
        retry_profile_wal(|remaining| {
            attempts += 1;
            opener.busy_timeout(remaining)?;
            let outcome = opener.execute_batch("PRAGMA journal_mode = WAL;");
            if let Some(transaction) = locked.take() {
                assert_eq!(
                    outcome.as_ref().unwrap_err().sqlite_error_code(),
                    Some(ErrorCode::DatabaseBusy)
                );
                transaction.rollback().unwrap();
            }
            outcome
        })
        .unwrap();
        assert_eq!(attempts, 2);
        let mode: String = opener
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
    }
}

#[cfg(feature = "desktop-shell")]
mod shell {
    use std::{
        path::PathBuf,
        sync::{Arc, OnceLock, RwLock, RwLockReadGuard},
    };
    use tauri::{Manager, State};

    use super::backup::dialog::{
        __cmd__choose_study_backup, __tauri_command_name_choose_study_backup, choose_study_backup,
    };
    use super::backup::dialog::{
        __cmd__save_study_export, __tauri_command_name_save_study_export, save_study_export,
    };
    use super::resource_install::dialog::{
        __cmd__activate_imported_resource, __cmd__choose_resource_file,
        __tauri_command_name_activate_imported_resource, __tauri_command_name_choose_resource_file,
        activate_imported_resource, choose_resource_file,
    };
    use super::{Application, Failure, Request, Result};

    #[derive(Default)]
    pub(crate) struct AppStartup(OnceLock<Result<RwLock<Application>>>);

    impl AppStartup {
        fn instance(&self) -> Result<&RwLock<Application>> {
            self.0.wait().as_ref().map_err(Clone::clone)
        }

        pub(crate) fn ready(&self) -> Result<RwLockReadGuard<'_, Application>> {
            self.instance()?.read().map_err(Failure::storage)
        }

        #[cfg(any(target_os = "android", target_os = "ios"))]
        pub(crate) fn reload_pack(
            &self,
            #[cfg(all(
                target_os = "android",
                any(
                    typologue_mobile_translation,
                    typologue_mobile_speech,
                    typologue_mobile_inference
                )
            ))]
            host: &super::platform::android::Host,
        ) -> Result<()> {
            use super::resource_install::releases::Startup;

            let mut current = self.instance()?.write().map_err(Failure::storage)?;
            let forced = std::env::var_os("TYPOLOGUE_PACK_DIR").map(PathBuf::from);
            let startup = Startup::discover(
                &current.data_root,
                &current.resource_startup.bundle,
                forced.as_deref(),
            )?;
            #[cfg(all(
                target_os = "android",
                any(
                    typologue_mobile_translation,
                    typologue_mobile_speech,
                    typologue_mobile_inference
                )
            ))]
            let platform = host.platform(&current.data_root);
            #[cfg(all(
                target_os = "ios",
                any(
                    typologue_mobile_translation,
                    typologue_mobile_speech,
                    typologue_mobile_inference
                )
            ))]
            let platform = Arc::from(super::platform::create(&current.data_root));
            #[cfg(not(any(
                typologue_mobile_translation,
                typologue_mobile_speech,
                typologue_mobile_inference
            )))]
            let platform = Arc::clone(&current.platform);
            let mut next =
                Application::open_startup_with_platform(startup, &current.data_root, platform)?;
            next.mobile_cache_root
                .clone_from(&current.mobile_cache_root);
            if let Err(error) = std::mem::replace(&mut *current, next).shutdown() {
                eprintln!("stop the previous analysis worker: {error}");
            }
            Ok(())
        }
    }

    #[tauri::command]
    async fn engine(
        request: Request,
        app: State<'_, Arc<AppStartup>>,
    ) -> Result<serde_json::Value> {
        let app = Arc::clone(app.inner());
        tauri::async_runtime::spawn_blocking(move || app.ready()?.dispatch(request))
            .await
            .map_err(Failure::storage)?
    }

    #[tauri::command]
    async fn set_study_keyboard_capture(app: tauri::AppHandle, enabled: bool) -> Result<bool> {
        #[cfg(target_os = "android")]
        {
            let host = app
                .state::<super::platform::android::Host>()
                .inner()
                .clone();
            tauri::async_runtime::spawn_blocking(move || host.set_study_keyboard_capture(enabled))
                .await
                .map_err(Failure::storage)?
        }
        #[cfg(not(target_os = "android"))]
        {
            let _ = (app, enabled);
            Ok(false)
        }
    }

    #[tauri::command]
    async fn has_study_hardware_keyboard(app: tauri::AppHandle) -> Result<bool> {
        #[cfg(target_os = "ios")]
        {
            super::platform::ios::has_study_hardware_keyboard(app).await
        }
        #[cfg(not(target_os = "ios"))]
        {
            let _ = app;
            Ok(false)
        }
    }

    fn initialize(app: &tauri::App) -> Result<Application> {
        let data = std::env::var_os("TYPOLOGUE_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or(app.path().app_local_data_dir().map_err(Failure::storage)?);
        #[cfg(not(target_os = "android"))]
        let bootstrap = {
            let bundled = app
                .path()
                .resource_dir()
                .map_err(Failure::storage)?
                .join("pack");
            bundled
                .is_dir()
                .then_some(bundled.clone())
                .or_else(|| {
                    std::env::current_exe()
                        .ok()
                        .and_then(|binary| binary.parent().map(|parent| parent.join("pack")))
                        .filter(|path| path.is_dir())
                })
                .unwrap_or(bundled)
        };
        #[cfg(target_os = "android")]
        let host = app.state::<super::platform::android::Host>();
        #[cfg(target_os = "android")]
        let bundled_android_pack = host.prepare_pack(false)?;
        #[cfg(target_os = "android")]
        let bootstrap = bundled_android_pack
            .clone()
            .unwrap_or_else(|| data.join("bundled-pack"));
        #[cfg(target_os = "android")]
        let platform = host.platform(&data);
        let open_startup = |startup: Startup| {
            #[cfg(target_os = "android")]
            return Application::open_startup_with_platform(startup, &data, Arc::clone(&platform));
            #[cfg(not(target_os = "android"))]
            return Application::open_startup_with_platform(
                startup,
                &data,
                Arc::from(super::platform::create(&data)),
            );
        };
        use super::resource_install::releases::Startup;
        let forced = std::env::var_os("TYPOLOGUE_PACK_DIR").map(PathBuf::from);
        let startup = match Startup::discover(&data, &bootstrap, forced.as_deref()) {
            Ok(item) => item,
            Err(error) if forced.is_none() => {
                eprintln!("load active language pack: {error}");
                Startup::bundled(&bootstrap)
            }
            Err(error) => return Err(error),
        };
        let was_installed = startup.installed();
        let opened = open_startup(startup).or_else(|error| {
            if !was_installed {
                return Err(error);
            }
            eprintln!("load active language pack: {error}");
            open_startup(Startup::bundled(&bootstrap))
        });
        #[cfg(target_os = "android")]
        let opened = opened.or_else(|error| {
            if forced.is_some() || bundled_android_pack.is_none() || error.code != "invalid_pack" {
                return Err(error);
            }
            eprintln!("restore the bundled Android language pack: {error}");
            let Some(restored) = host.prepare_pack(true)? else {
                return Err(error);
            };
            open_startup(Startup::bundled(&restored))
        });
        let mut application = opened?;
        #[cfg(any(target_os = "android", target_os = "ios"))]
        match app.path().app_cache_dir() {
            Ok(cache) => {
                if let Err(error) = super::resource_install::dialog::discard_abandoned_copy(&cache)
                {
                    eprintln!("discard abandoned resource file: {error}");
                }
                application.mobile_cache_root = Some(cache);
            }
            Err(error) => eprintln!("resolve mobile cache for storage: {error}"),
        }
        Ok(application)
    }

    #[cfg_attr(mobile, tauri::mobile_entry_point)]
    pub fn run() {
        // A mobile WebView can invoke commands while setup is still opening the pack.
        let shell = tauri::Builder::default().manage(Arc::<AppStartup>::default());
        #[cfg(target_os = "android")]
        let shell = shell.plugin(super::platform::android::init_host());
        let shell = shell.setup(|app| {
            let opened = initialize(app).map(RwLock::new);
            let status = opened.as_ref().map(|_| ()).map_err(Clone::clone);
            assert!(app.state::<Arc<AppStartup>>().0.set(opened).is_ok());
            Ok(status?)
        });
        let shell = shell.invoke_handler(tauri::generate_handler![
            engine,
            set_study_keyboard_capture,
            has_study_hardware_keyboard,
            save_study_export,
            choose_study_backup,
            choose_resource_file,
            activate_imported_resource
        ]);
        shell
            .run(tauri::generate_context!())
            .expect("Typologue could not start");
    }
}

#[cfg(test)]
pub(crate) fn optional_starter_pack() -> Option<PathBuf> {
    let root = std::env::var_os("TYPOLOGUE_TEST_PACK")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources"));
    let builds = root.join("language-packs/builds");
    if builds.is_dir() && !pack::Pack::discover_all_in(&builds).is_empty() {
        return Some(builds);
    }
    if root.is_dir() && !pack::Pack::discover_all_in(&root).is_empty() {
        return Some(root);
    }
    None
}

#[cfg(test)]
pub(crate) fn optional_single_corpus_pack() -> Option<PathBuf> {
    let root = optional_starter_pack()?;
    if root.join("manifest.json").is_file() {
        return Some(root);
    }
    let packs = pack::Pack::discover_all_in(&root);
    packs
        .iter()
        .find(|dir| dir.file_name().and_then(|n| n.to_str()) == Some("typologue-corpus-ja"))
        .or_else(|| packs.iter().find(|dir| dir.join("lessons.json").is_file()))
        .or_else(|| packs.first())
        .cloned()
}

#[cfg(feature = "desktop-shell")]
pub use shell::run;
