export interface Track {id: string; target: string; reference: string}
export interface Source {name: string; url: string; license: string; terms: string; discoverGroup?: string}
export interface FeedAttribution {sourceId: string; itemId: string; sourceName?: string; difficulty?: string; publishedAt: number | null}
export interface PublicUrls {requested: string; resolved: string}
export interface LessonMetadata {id: string; revision: number; target: string; title: string; author: string; source: string; level: string; feed?: FeedAttribution; sourceUrls?: PublicUrls}
export interface LessonSummary extends LessonMetadata {checkpoint: Checkpoint; sentenceCount: number; importOrder?: number; hasPortions?: boolean; historical?: boolean; nextLessonId?: string}
export interface ReadingFragment {text: string; kana: string; romaji: string}
export interface JapaneseLexical {
  lemma: string;
  surfaceReading: string;
  lemmaReadings: string[];
  partOfSpeech: string;
  conjugationType?: string;
  conjugationForm?: string;
}
export interface Unit {text: string; reading: string | null; romaji: string | null; pronunciation: string | null; speechReading?: string; keys: string[]; readingFragments?: ReadingFragment[]; japaneseLexical?: JapaneseLexical}
export interface Grammar {
  form: string;
  source: string;
  anchor: [number, number];
  explanation: Record<string, string>;
  constructionId?: string;
  evidence?: {catalogId: string; revision: number; entryId: string; edition?: string; locator?: string; url?: string};
  levelAssignments?: LevelAssignment[];
}
export interface Sentence {text: string; speaker: string | null; units: Unit[]; translations: Record<string, string>; grammar: Grammar[]}
export interface ArticleSummary {text: string; translations: Record<string, string>}
export interface Lesson extends LessonMetadata {summary?: ArticleSummary; sentences: Sentence[]; workId?: string; sourceUrl?: string}
export interface Selection {trackId: string; lessonId: string; revision: number}
export type FeedSelection = {sourceId: string; itemId: string};
export type ArticleSource = {kind: "text"; text: string} | {kind: "file"; name: string; base64: string} |
  {kind: "epub"; name: string; chapter: string; xhtml: string; chapterTitle?: string; publicationAuthor?: string} |
  {kind: "url"; url: string} | ({kind: "feed"} & FeedSelection);
export interface ArticleEdit {articleId: string; expectedRevision: number}
export interface ImportArticleRequest {requestId: string; language: string; title?: string; source: ArticleSource; edit?: ArticleEdit}
export interface OfflineCopyAddress {articleId: string; revision: number}
export interface RemovedArticleCopy extends OfflineCopyAddress {
  target: string; title: string; author: string; source: string; sourceUrl: string; importOrder?: number; feed?: FeedAttribution | null;
  sourceUrls?: PublicUrls;
}
export interface FeedSource {id: string; lang: string; name: string; type: string; url: string; enabled: boolean; difficulty?: string}
export interface FeedInput {id?: string; language: string; name: string; url: string; enabled: boolean}
export interface FeedArticle {sourceId: string; itemId: string; language: string; title: string; url: string; publishedAt: number | null}
export interface DiscoverPreviewRequest {trackId: string; articleId: string; revision: number; kind: "lesson" | "work"}
export interface DiscoverDetails {kind: "lesson" | "work"; articleId: string; revision: number; characters: number; opening?: string; estimate?: StudyEstimate}
export interface DiscoverPreview {
  opening: string[];
  sentenceCount: number;
  characters: number;
  words: number;
  summary?: ArticleSummary;
  summaryAudio?: boolean;
}
export interface Work {id: string; revision: number; target: string; title: string; author: string; source: string; sentenceCount: number; feed?: FeedAttribution; sourceUrl?: string; historical?: boolean}
export interface WorkAddress {trackId: string; workId: string; revision: number}
export interface WorkRange {start: number; end: number}
export interface CompletedPortion {
  lessonId: string;
  workId: string;
  revision: number;
  range: WorkRange;
  characters: number;
  chapter: string | null;
}
export interface ResumablePortion extends CompletedPortion {checkpoint: Checkpoint}
export type StudyUnit = "characters" | "words";
export interface DailyTarget {quantity: number; unit: StudyUnit; preferOverTarget: boolean}
export interface DailyDefaults {defaultTarget: DailyTarget; targetsByLanguage: Record<string, DailyTarget>}
export interface StudyEstimate {minMinutes: number; maxMinutes: number; personalized: boolean}
export type StorageCategory = "languagePack" | "languageModel" | "translationModel" | "voicePack" | "articleCache" | "otherLocalData";
export type ResourceDetails =
  | {kind: "languageModel"; runtime: string; source?: "override" | "profile" | "adjacent" | "managed"}
  | {kind: "translation"; modelEntry: string; sharedBytes: number; directions: Record<string, string[]>}
  | {kind: "dedicatedTranslation"; runtime: string; directions: Record<string, string[]>; direction?: string; runnerConfigured?: boolean}
  | {kind: "recordings"; releaseEntry: string; packId: string; revision: number; fingerprint: string; languages: {tag: string; clipCount: number; canPreview: boolean}[]}
  | {kind: "systemSpeech"; provider: string; languages: string[]}
  | {kind: "neuralSpeech"; provider: string; language: string; runnerConfigured: boolean};
export interface StorageEntry {
  id: string;
  category: StorageCategory;
  title?: string;
  labelKey?: string;
  sizeBytes: number;
  sizeBasis: "measured" | "estimated";
  protectedBytes?: number;
  children?: StorageEntry[];
  release?: ResourceRelease;
  packLanguage?: string;
  modelRelease?: ModelRelease;
  details?: ResourceDetails;
}
export interface ResourceRelease {
  packId: string;
  packKind?: "language" | "corpus";
  revision: number;
  languages: string[];
  contents?: string[];
  fingerprint: string;
  origin: "bundled" | "installed" | "override";
  running: boolean;
  selected: boolean;
  canSelect: boolean;
  canRemove: boolean;
  installedBytes: number;
}
export interface ModelRelease extends Pick<ResourceRelease, "fingerprint" | "running" | "selected" | "canSelect" | "canRemove" | "installedBytes"> {
  title: string;
  restartRequired: boolean;
}
export interface StorageOverview {
  generation: string;
  totalBytes: number;
  categories: Record<StorageCategory, number>;
  entries: StorageEntry[];
  recommendedPacks?: {
    packId: string;
    packKind?: "language" | "corpus";
    revision: number;
    language: string;
    descriptionKey: string;
    archiveBytes: number;
    archiveSha256: string;
  }[];
  compactionPending?: boolean;
}
export type ModelHubSource = "huggingface" | "modelscope";
export interface ModelHubEntry {
  id: string;
  title: string;
  filename: string;
  descriptionKey: string;
  sizeBytes: number;
  huggingfaceUrl: string;
  modelscopeUrl: string;
}
export interface ModelDownloadStatus {
  downloadId: string;
  modelId: string;
  title: string;
  source: ModelHubSource;
  stage: "downloading" | "verifying" | "completed" | "failed" | "cancelled";
  downloadedBytes: number;
  totalBytes: number;
  error?: string;
  releaseId?: string;
}
export interface ModelHubCatalog {
  canDownload: boolean;
  runnerConfigured: boolean;
  sources: ModelHubSource[];
  models: ModelHubEntry[];
  activeDownload?: ModelDownloadStatus | null;
}
export type ModelKind = "languageModel" | "translationModel" | "speechModel";
export interface ResourceImportProgress {
  stage: "staging" | "verifying" | "publishing" | "removingOriginal";
  bytesRead: number;
  totalBytes: number;
  canCancel: boolean;
}

export type ResourcePreview = {token: string; filename: string; sourceBytes: number; estimatedInstalledBytes: number; canDeleteOriginal: boolean; originalRemoval?: "delete"}
  & ({
    kind?: "languagePack"; packId: string; revision: number;
    buildsDatabase?: boolean; estimatedInstalledMinBytes?: number; estimatedPeakAdditionalBytes?: number;
  } | {kind: ModelKind; title: string; fingerprint: string; direction?: string; language?: string; runnerConfigured?: boolean; includesExecutable?: boolean});
export type ImportedResource = {installedBytes: number; sourceOutcome: "retained" | "deleted" | "trashed" | "notRequested" | "unconfirmed"; restartRequired: boolean}
  & ({kind?: "languagePack"; packId: string; revision: number} | {kind: ModelKind; title: string; releaseId: string; direction?: string; language?: string; runnerConfigured?: boolean});
export interface WorkPreviewRequest extends WorkAddress, Partial<WorkRange> {parseId?: string; nextUnread?: boolean; targetQuantity?: number; targetUnit?: StudyUnit; preferOver?: boolean; windowStart?: number; inputProfile?: InputProfile; suggestionId?: string}
export interface WorkPreview {
  draftId?: string;
  parseId: string;
  progressVersion?: string;
  work: Work;
  range: WorkRange;
  resume: boolean;
  resumablePortion?: ResumablePortion;
  exceedsTarget?: boolean;
  targetQuantity: number;
  targetUnit: StudyUnit;
  preferOver: boolean;
  characters: number;
  words: number;
  estimate: StudyEstimate | null;
  coveredSentences: number;
  typedSentences?: number;
  unknownCoveredSentences?: number;
  finished: boolean;
  proposalId?: string;
  rangeToken?: string;
  chapters?: {title: string | null; start: number}[];
  sentences: {index: number; text: string; chapter?: string | null; paragraphEnd: boolean; coverage?: "typed" | "skipped" | "automatic" | "unknown"}[];
}
export type BoundaryRecommendation = {state: "pending" | "retained"} | {state: "ready"; range: WorkRange};
interface OverviewCursor {articleId: string; sequence: number}
export interface SentenceCursor extends OverviewCursor {
  job: string;
  stream: string;
  portion?: {viewId: string; taskId: number};
}
type OverviewState = "unavailable" | "pending" | "ready" | "failed";
export interface OverviewAnalysis {
  state: OverviewState;
  summary: (ArticleSummary & {digest?: string; speechDigest?: string; evidence?: number[]}) | null;
  translationStates?: Record<string, OverviewState>;
  cursor?: OverviewCursor;
}
export interface SummaryTranslationRetry {reference: string; digest: string}
export type CleanupTier = "slim" | "clear";
export interface CleanupScope {articleId?: string; tier: CleanupTier}
export interface CleanupEstimate {generation: string; bytes: number}
export interface AnalysisRebuildTarget {selection: Selection; language: string; start: number | null; end: number | null}
export interface AnalysisRebuild extends Omit<OverviewAnalysis, "state"> {
  taskId: number | null;
  state: OverviewAnalysis["state"] | "partial";
  overviewState?: OverviewAnalysis["state"];
  sentenceProgress?: {prepared: number; processed: number; total: number};
}
export interface Address {selection: Selection; sentence: number; unit?: number}
export interface KanjiLookupResult {
  source?: {name: string; edition: string; url: string};
  entries: {
    character: string; strokeCount: number; onReadings: string[]; kunReadings: string[];
    nameReadings: string[]; meanings: string[];
  }[];
}
export type SentenceSource = ({kind: "work"} & WorkAddress) | {kind: "study"; selection: Selection};
export interface SentenceTranslation {
  index: number;
  state: "unavailable" | "pending" | "ready" | "failed";
  text: string | null;
  provenance: {kind: "authored" | "localModel" | "dedicatedModel"} | {kind: "corpus"; referenceId: number; contributor: string} | null;
  cursor?: SentenceCursor;
}
export interface PortionTranslations {
  viewId: string;
  articleId: string;
  revision: number;
  parseId: string;
  reference: string;
  translations: SentenceTranslation[];
  taskId?: number;
}
export interface Checkpoint {sequence: number; sessionId?: string; sentence: number; unit: number; typed: string; accepted: number; errors: number; complete: boolean; elapsedMs: number; reachedUnit?: number; skipped?: [number, number][]; mistyped?: [number, number][]; inputProfile?: InputProfile}
type RequestedPracticeStatus = "inProgress" | "paused";
type PracticeStatus = RequestedPracticeStatus | "completed" | "abandoned";
export interface PracticeSession {
  id: string; selection: Selection; articleId: string; revision: number; parseId: string; portionId?: string;
  planId: string; status: PracticeStatus; current: boolean;
  sequence: number; accepted: number; errors: number; elapsedMs: number;
  createdAt?: number; updatedAt?: number; endedAt?: number; archivedAt?: number;
  title?: string; range?: WorkRange;
}
export interface PracticeMetrics {characters: number; words: number; typedCharacters: number; typedWords: number}
export interface NativeSpeech {sentences: boolean[]; words: boolean[][]}
export interface OverviewSpeech {passageClip: boolean; sentenceClips?: number[]; summary: boolean}
export interface RomajiRules {
  schemaVersion: number; id: string; language: string; edition: string;
  single: Record<string, string[]>;
  digraphs: Record<string, string[]>;
  sokuon: {kana: string; geminateExcludeInitials: string; extraPrefixes: Record<string, string[]>};
  moraicN: {kana: string; singleBeforeExcludeInitials: string};
}
export interface Study {lesson: Lesson; checkpoint: Checkpoint; metrics?: PracticeMetrics; hasAudio?: boolean; nativeSpeech?: NativeSpeech; overviewSpeech?: OverviewSpeech; inputKeys?: string[][][]; romajiRules?: RomajiRules; planId?: string; session?: PracticeSession}
export interface InputResult {checkpoint: Checkpoint; rejected: boolean; status?: PracticeStatus; metrics?: PracticeMetrics}
export interface PracticeBatch {
  checkpoint: Pick<Checkpoint, "sentence" | "unit" | "typed" | "complete">;
  completed: {unit: number; variant: number; spelling?: string; mistakes: number; imeOffsets?: number[]}[];
  tailMistakes: number;
  tailImeOffsets?: number[];
  acceptedDelta: number;
  errorDelta: number;
  lastRejected: boolean;
}
export interface PracticeCollection {consumed: number; batch?: PracticeBatch}
type PracticeOperation = "input" | "restart" | "retrySentence" | "skipWord";
type PracticeMutation = {selection: Selection; sequence: number; key?: string; elapsedMs?: number}
  & ({sessionId: string; mutationId: string} | {sessionId?: never; mutationId?: never});
type PracticeStartOptions = {parseId?: string; replace?: {sessionId: string; expectedVersion: number}};
type PracticeStartRequest = {selection: Selection; sessionId: string; inputProfile: InputProfile} & PracticeStartOptions;
type PracticeBatchRequest = PracticeBatch & {
  selection: Selection; sessionId: string; planId: string; expectedVersion: number; mutationId: string; elapsedMs: number;
  requestedStatus?: RequestedPracticeStatus;
};
type PracticeStatusRequest = {
  selection: Selection; checkpoint: Checkpoint; planId: string; mutationId: string; elapsedMs: number;
  requestedStatus: RequestedPracticeStatus;
};
export type InputMode = "direct" | "japaneseIme";
export interface InputProfile {mode: InputMode; lenient: boolean; autoSkipPunctuation: boolean}
export interface MistakeSource {selection: Selection; sentence: number; unit: number; title: string; excerpt: string}
export interface SourceContextLine {sentence: number; text: string; speaker?: string | null; highlighted: boolean; span?: [string, string, string]}
export interface MistakeDrillWord {word: string; reading: string | null; inputProfile: InputProfile; sources: MistakeSource[]}
export interface MistakeAnswer {correct: boolean; expected: string[]}
export type ClassificationAxis = "partOfSpeech" | "entity" | "lexical" | "publisherGrade";
export interface LevelAssignment {
  scheme: "curriculum" | "exam";
  status: "mapped" | "estimated" | "uncertain";
  source: string;
  sourceName: string;
  edition: string;
  revision: number;
  entryId: string;
  levelId: string;
  label: Record<string, string>;
  unit?: Record<string, string>;
  locator: string;
}
export interface Sense {
  headword: string; reading: string; gloss: string; source: string; entry: string;
  locator?: string;
  classifications?: {edition: string; tags: {axis: ClassificationAxis; value: string; sourceTag: string}[]};
  levelAssignments?: LevelAssignment[];
}
export interface ContextualSentence {
  cursor?: SentenceCursor;
  index: number;
  state: "unavailable" | "pending" | "ready" | "failed";
  canGenerate: boolean;
  grammar: {point: number; note?: string; levelAssignments?: LevelAssignment[]}[];
  words: {unit: number; senses: Sense[]; selected?: Pick<Sense, "source" | "entry">; note?: string}[];
}
export interface ContextualRequest {
  selection: Selection; reference: string; sentence: number; schedule: boolean;
}
export interface ReviewGrammarNotes {
  index: number; notes: {point: number; note: string}[];
}
export type Occurrence = [sentence: number, unit: number];
export interface ReviewWord {id: string; sense: Sense; occurrences: Occurrence[]; unfamiliar: boolean}
export interface Example {referenceId: number; referenceContributor: string; text: string}
export interface Library {
  protocolVersion: number;
  canSaveStudyExport?: boolean;
  canChooseStudyBackup?: boolean;
  restoredPreferences?: RestoredPreferences | null;
  studyPreferences?: StudyPreferences | null;
  canImportUrl: boolean;
  canImportResources?: boolean;
  canImportModels?: boolean;
  canImportTranslationModels?: boolean;
  canImportSpeechModels?: boolean;
  canManagePracticeSessions?: boolean;
  canPausePracticeSessions?: boolean;
  canReviewArchivedPractice?: boolean;
  canPreviewArticleOverview?: boolean;
  dailyStudy: DailyDefaults;
  dailyStudyTargets: Record<string, DailyTarget>;
  packId: string;
  packRevision: number;
  platform: string;
  canAnalyze: boolean;
  canRebuildAnalysis?: boolean;
  canPreparePassageAnalysis?: boolean;
  canReviewAcrossArticles?: boolean;
  hasExamples: boolean;
  tracks: Track[];
  lessons: LessonSummary[];
  removedArticleCopies?: RemovedArticleCopy[];
  works?: Work[];
  completedPortions?: CompletedPortion[];
  resumablePortions?: ResumablePortion[];
  recentPractice?: {language: string; day: string; passages: number; completed: number}[];
  completionDates?: {lessonId: string; revision: number; day: string}[];
  sources: Record<string, Source>;
  build: Record<string, string>;
}

declare global {
  interface Window {
    __TAURI__?: {core: {invoke<T>(command: string, arguments_: object): Promise<T>}};
  }
}

function invoke<T>(operation: string, payload?: object): Promise<T> {
  const core = window.__TAURI__?.core;
  if (!core) return Promise.reject(new Error("The Tauri bridge is unavailable"));
  return core.invoke<T>("engine", {request: {operation, payload}});
}

export async function waitForSentenceResult(cursor?: SentenceCursor): Promise<void> {
  if (cursor) {
    try {
      await invoke("waitForAnalysis", cursor);
      return;
    } catch (failure) {
      console.error(failure);
    }
  }
  await new Promise<void>((resolve) => window.setTimeout(resolve, 850));
}

export function isPracticeTransportFailure(failure: unknown): boolean {
  if (failure && typeof failure === "object" && "code" in failure && typeof failure.code === "string") {
    return (failure.code === "connection_lost" || failure.code === "engine_unavailable") &&
      "retryable" in failure && failure.retryable === true;
  }
  return failure instanceof Error || failure instanceof DOMException;
}

async function sendPractice<T>(
  operation: PracticeOperation | "savePracticeProgress" | "beginPractice",
  payload: PracticeMutation | PracticeBatchRequest | PracticeStartRequest, current: () => boolean,
) {
  try {
    return await invoke<T>(operation, payload);
  } catch (failure) {
    if (!payload.sessionId || !current() || !isPracticeTransportFailure(failure)) throw failure;
    return invoke<T>(operation, payload);
  }
}

export const engine = {
  listDiscoverDetails: (language: string, unit: DailyTarget["unit"], inputProfile: InputProfile) =>
    invoke<DiscoverDetails[]>("listDiscoverDetails", {language, unit, inputProfile}),
  discoverPreview: (request: DiscoverPreviewRequest) => invoke<DiscoverPreview>("discoverPreview", request),
  speakDiscoverSummary: (request: DiscoverPreviewRequest) => invoke<string>("speakDiscoverSummary", request),
  library: () => invoke<Library>("library"),
  exportStudy: (request: StudyExport) => invoke<EncodedExport>("exportStudy", request),
  saveStudyExport: (request: StudyExport, labels: {title: string; save: string; cancel: string}) =>
    window.__TAURI__!.core.invoke<boolean>("save_study_export", {request, labels}),
  chooseStudyBackup: (labels: {title: string; open: string; cancel: string}) =>
    window.__TAURI__!.core.invoke<BackupPreview | null>("choose_study_backup", {labels}),
  stageBackup: (filename: string, base64: string) =>
    invoke<BackupPreview>("stageBackup", {filename, base64}),
  cancelBackup: (token: string) => invoke<void>("cancelBackup", {token}),
  restoreBackup: (token: string) => invoke<RestoredPreferences>("restoreBackup", {token}),
  acknowledgeRestore: (generation: number) => invoke<void>("acknowledgeRestore", {generation}),
  storageOverview: () => invoke<StorageOverview>("getStorageOverview"),
  setCrossArticleReview: (enabled: boolean) => invoke<boolean>("setCrossArticleReview", {enabled}),
  previewResourceRecording: (releaseId: string, fingerprint: string, language: string) =>
    invoke<string>("previewResourceRecording", {releaseId, fingerprint, language}),
  previewSystemVoice: (language: string) => invoke<string>("previewSystemVoice", {language}),
  previewNeuralVoice: (releaseId: string, fingerprint: string, language: string) =>
    invoke<string>("previewNeuralVoice", {releaseId, fingerprint, language}),
  chooseResource: (labels: {title: string; open: string; cancel: string}, expectedPackId?: string, expectedKind?: ModelKind, variant?: string) =>
    window.__TAURI__!.core.invoke<ResourcePreview | null>("choose_resource_file", {labels, expectedPackId, expectedKind,
      expectedDirection: expectedKind === "translationModel" ? variant : undefined,
      expectedLanguage: expectedKind === "speechModel" ? variant : undefined}),
  installResource: (token: string, deleteOriginal: boolean) =>
    invoke<ImportedResource>("commitResourceImport", {token, deleteOriginal}),
  resourceImportProgress: (token: string) => invoke<ResourceImportProgress | null>("getResourceImportProgress", {token}),
  resourceImportResult: (token: string) => invoke<ImportedResource | null>("getResourceImportResult", {token}),
  cancelResource: (token: string) => invoke<boolean>("cancelResourceImport", {token}),
  activateResource: () => window.__TAURI__!.core.invoke<void>("activate_imported_resource", {}),
  selectResourceRelease: (releaseId: string, fingerprint: string) =>
    invoke<{restartRequired: boolean}>("selectResourceRelease", {releaseId, fingerprint}),
  removeResourceRelease: (releaseId: string, fingerprint: string) =>
    invoke<{removed: boolean; storageReclaimed: boolean; blocked?: "changed" | "selected" | "running" | "pinned"}>("removeResourceRelease", {releaseId, fingerprint}),
  selectInferenceRelease: (releaseId: string, fingerprint: string, deactivate: boolean) =>
    invoke<{restartRequired: boolean}>(deactivate ? "deactivateInferenceRelease" : "selectInferenceRelease", {releaseId, fingerprint}),
  removeInferenceRelease: (releaseId: string, fingerprint: string) =>
    invoke<{removed: boolean; storageReclaimed: boolean; blocked?: "changed" | "selected" | "running"}>("removeInferenceRelease", {releaseId, fingerprint}),
  estimateCleanup: (request: CleanupScope) => invoke<CleanupEstimate>("estimateAnalysisCleanup", request),
  cleanupAnalysis: (request: CleanupScope, expectedGeneration: string, mutationId: string) =>
    invoke<CleanupEstimate>("trimArticleAnalysis", {...request, expectedGeneration, mutationId}),
  rebuildTargets: (articleId: string) => invoke<AnalysisRebuildTarget[]>("listAnalysisRebuildTargets", {articleId}),
  startRebuild: (selection: Selection, references: string[]) =>
    invoke<AnalysisRebuild>("requestAnalysisRebuild", {selection, references, includeSentences: true}),
  pollRebuild: (taskId: number) => invoke<AnalysisRebuild>("getAnalysisRebuild", {taskId}),
  cancelRebuild: (taskId: number) => invoke<boolean>("cancelAnalysisRebuild", {taskId}),
  importArticle: (request: ImportArticleRequest) =>
    invoke<{articleId: string; revision: number; selection: Selection}>("importArticle", request),
  offlineArticleCopyStatus: (request: OfflineCopyAddress) =>
    invoke<{available: boolean; removable: boolean}>("offlineArticleCopyStatus", request),
  removeOfflineArticleCopy: (request: OfflineCopyAddress) => invoke<boolean>("removeOfflineArticleCopy", request),
  recoverOfflineArticleCopy: (request: OfflineCopyAddress) =>
    invoke<{articleId: string; revision: number; selection: Selection}>("recoverOfflineArticleCopy", request),
  loadArticle: (articleId: string, revision: number) =>
    invoke<{body: string; lesson: Lesson}>("loadArticle", {articleId, revision}),
  listFeeds: (language?: string) => invoke<FeedSource[]>("listFeeds", {language}),
  listFeedArticles: (language: string) => invoke<FeedArticle[]>("listFeedArticles", {language}),
  saveFeed: (input: FeedInput) => invoke<FeedSource>("saveFeed", input),
  refreshFeeds: (sourceIds: string[]) =>
    invoke<{items: FeedArticle[]; statuses: {sourceId: string; error: unknown}[]}>("refreshFeeds", {sourceIds}),
  open: (selection: Selection) => invoke<Study>("open", selection),
  previewArticleOverview: (selection: Selection) =>
    invoke<Pick<Study, "lesson" | "checkpoint" | "hasAudio" | "overviewSpeech">>("previewArticleOverview", selection),
  configurePractice: (selection: Selection, inputProfile: InputProfile) =>
    invoke<Study>("configurePractice", {selection, inputProfile}),
  beginPractice: (selection: Selection, sessionId: string, inputProfile: InputProfile,
    current: () => boolean, options: PracticeStartOptions = {}) =>
    sendPractice<Study>("beginPractice", {selection, sessionId, inputProfile, ...options}, current),
  resumePractice: (sessionId: string, trackId?: string) => invoke<Study>("resumePractice", {sessionId, trackId}),
  listPracticeSessions: (filters: {articleId?: string; current?: boolean; language?: string; limit: number; cursor?: string}) =>
    invoke<{sessions: PracticeSession[]; nextCursor?: string}>("listPracticeSessions", filters),
  workPreview: (request: WorkPreviewRequest) => invoke<WorkPreview>("workPreview", request),
  previewStudyPortion: (request: WorkPreviewRequest) =>
    invoke<{preview: WorkPreview}>("previewStudyPortion", request).then(({preview}) => preview),
  reviseStudyPortion: (request: WorkRange & {proposalId: string; windowStart?: number}) =>
    invoke<{preview: WorkPreview}>("reviseStudyPortion", request).then(({preview}) => preview),
  requestBoundaryRecommendation: (request: WorkPreviewRequest & {proposalId: string}) =>
    invoke<BoundaryRecommendation>("requestStudyBoundaryRecommendation", request),
  releaseBoundaryRecommendation: (proposalId: string) => invoke<void>("releaseStudyBoundaryRecommendation", {proposalId}),
  sentenceTranslations: (source: SentenceSource, reference: string, indexes: number[], retry = false) =>
    invoke<SentenceTranslation[]>("sentenceTranslations", {source, reference, indexes, ...(retry ? {retry} : {})}),
  requestPortionPreviewTranslations: (request: WorkAddress & {
    viewId: string; parseId: string; reference: string;
    visible: {index: number; selected: boolean}[];
  }) => invoke<PortionTranslations>("requestPortionPreviewTranslations", request),
  releasePortionPreviewTranslations: (viewId: string) =>
    invoke<void>("releasePortionPreviewTranslations", {viewId}),
  preparePassageAnalysis: (selection: Selection, references: string[], position: number) =>
    invoke<{next: number | null; cursor?: SentenceCursor}>("preparePassageAnalysis", {selection, references, position}),
  estimateStudyTime: (language: string, quantity: number, unit: StudyUnit, inputProfile: InputProfile) =>
    invoke<StudyEstimate>("estimateStudyTime", {language, quantity, unit, inputProfile}),
  setDailyStudyTarget: (language: string, target: DailyTarget) =>
    invoke<DailyTarget>("setDailyStudyTarget", {language, ...target}),
  getStudyPreferences: (language: string) =>
    invoke<StudyPreferences>("getStudyPreferences", {language}),
  updateStudyPreferences: (scope: string, expectedVersion: number, changes: object) =>
    invoke<StudyPreferences>("updateStudyPreferences", {scope, expectedVersion, changes}),
  migrateStudyPreferences: (study: StoredPreferences) =>
    invoke<StudyPreferences>("migrateStudyPreferences", study),
  migrateDailyStudyTargets: (targets: Record<string, DailyTarget>) =>
    invoke<Record<string, DailyTarget>>("migrateDailyStudyTargets", targets),
  beginWorkPortion: (request: WorkAddress & WorkRange & {rangeToken?: string; proposalId?: string}) =>
    invoke<Selection>("beginWorkPortion", request),
  overviewAnalysis: (selection: Selection, references: string[], retry: boolean, retryTranslation?: SummaryTranslationRetry) =>
    invoke<OverviewAnalysis>("overviewAnalysis", {selection, references, retry, retryTranslation}),
  waitForOverview: (cursor: OverviewCursor) =>
    invoke<{sequence: number; changed: boolean; reset: boolean}>("waitForOverview", cursor),
  practiceMutation: (operation: PracticeOperation, payload: PracticeMutation, current: () => boolean) =>
    sendPractice<InputResult>(operation, payload, current),
  savePracticeProgress: (payload: PracticeBatchRequest, current: () => boolean) =>
    sendPractice<InputResult>("savePracticeProgress", payload, current),
  savePracticeStatus: ({checkpoint, ...payload}: PracticeStatusRequest, current: () => boolean) => {
    const {sessionId, sequence, sentence, unit, typed, complete} = checkpoint;
    if (!sessionId) throw new Error("Missing practice session ID");
    return sendPractice<InputResult>("savePracticeProgress", {
      ...payload, sessionId, expectedVersion: sequence, checkpoint: {sentence, unit, typed, complete},
      completed: [], tailMistakes: 0, acceptedDelta: 0, errorDelta: 0, lastRejected: false,
    }, current);
  },
  lookup: (address: Address) => invoke<Sense[]>("lookup", address),
  lookupKanji: (address: Address & {unit: number}) => invoke<KanjiLookupResult>("lookupKanji", address),
  contextualSentence: (request: ContextualRequest, {retry = false, prepare = false} = {}) =>
    invoke<ContextualSentence[]>("contextualSentenceCards", {
      ...request, lookahead: request.schedule ? 1 : 0, retry, ...(prepare ? {prepare} : {}),
    }),
  reviewGrammarNotes: (selection: Selection, reference: string, sentences: number[]) =>
    invoke<ReviewGrammarNotes[]>("reviewGrammarNotes", {selection, reference, sentences}),
  reviewVocabulary: (selection: Selection) => invoke<ReviewWord[]>("reviewVocabulary", selection),
  passageContext: (selection: Selection, sentence: number, units: [number, number]) =>
    invoke<SourceContextLine[]>("getPassageContext", {selection, sentence, units}),
  generateMistakeDrill: (trackId: string, selection?: Selection) =>
    invoke<MistakeDrillWord[]>("generateMistakeDrill", {trackId, selection}),
  mistakeSource: ({selection, sentence, unit}: MistakeSource) =>
    invoke<SourceContextLine[] | null>("getMistakeSource", {selection, sentence, unit}),
  checkMistakeWord: (word: MistakeDrillWord, input: string) => {
    const {selection, sentence, unit} = word.sources[0];
    return invoke<MistakeAnswer>("checkMistakeWord", {selection, sentence, unit, inputProfile: word.inputProfile, input});
  },
  setReviewUnfamiliar: (selection: Selection, id: string, unfamiliar: boolean) =>
    invoke<void>("setReviewUnfamiliar", {selection, id, unfamiliar}),
  speak: (address: Address) => invoke<string>("speak", address),
  speakOverview: (selection: Selection, part: "passage" | "summary", summaryDigest?: string) =>
    invoke<string>("speakOverview", {selection, part, summaryDigest}),
  examples: (address: Address) => invoke<Example[]>("examples", address),
  analyze: (address: Address) => invoke<string>("analyze", address),
  listRemoteProviderProfiles: () => invoke<RemoteProviderProfile[]>("listRemoteProviderProfiles", {}),
  saveRemoteProviderProfile: (profile: RemoteProviderProfileInput, apiKey?: string) =>
    invoke<RemoteProviderProfile>("saveRemoteProviderProfile", apiKey === undefined ? {profile} : {profile, apiKey}),
  deleteRemoteProviderProfile: (profileId: string) =>
    invoke<{deleted: boolean; clearedRoutes: string[]}>("deleteRemoteProviderProfile", {profileId}),
  testRemoteProviderProfile: (profileId: string, model?: string) =>
    invoke<RemoteProviderProbe>("testRemoteProviderProfile", model ? {profileId, model} : {profileId}),
  fetchRemoteProviderModels: (profileId: string) =>
    invoke<{models: string[]}>("fetchRemoteProviderModels", {profileId}),
  startProviderSubscriptionAuth: (profileId: string) =>
    invoke<ProviderAuthStart>("startProviderSubscriptionAuth", {profileId}),
  pollProviderSubscriptionAuth: (authSessionId: string) =>
    invoke<ProviderAuthPoll>("pollProviderSubscriptionAuth", {authSessionId}),
  signOutProviderSubscription: (profileId: string) =>
    invoke<RemoteProviderProfile>("signOutProviderSubscription", {profileId}),
  getTaskModelRoutes: () => invoke<TaskModelRoutingConfig>("getTaskModelRoutes", {}),
  saveTaskModelRoutes: (config: TaskModelRoutingConfig) =>
    invoke<TaskModelRoutingConfig>("saveTaskModelRoutes", config),
  resolveWordSpelling: (request: WordSpellingRequest) =>
    invoke<WordSpellingResult>("resolveWordSpelling", request),
  listModelHubCatalog: () => invoke<ModelHubCatalog>("listModelHubCatalog", {}),
  startModelDownload: (request: {modelId: string; source: ModelHubSource; customUrl?: string}) =>
    invoke<ModelDownloadStatus>("startModelDownload", request),
  getModelDownloadStatus: () => invoke<ModelDownloadStatus | null>("getModelDownloadStatus", {}),
  cancelModelDownload: () => invoke<ModelDownloadStatus | null>("cancelModelDownload", {}),
};
import type {StoredPreferences, StudyPreferences} from "./preferences";

export interface PortablePreferences {locale: string; study: StoredPreferences}
export interface RestoredPreferences {generation: number; preferences: PortablePreferences}
export interface BackupPreview {token: string; filename: string; packId: string; packRevision: number}
export type StudyExport = {kind: "backup"; preferences: PortablePreferences} | {kind: "mistakes"};
interface EncodedExport {filename: string; extension: string; base64: string}

export type RemoteProtocol = "openai_compatible" | "anthropic" | "gemini";
export type RemoteAuthMode = "api_key" | "subscription_oauth";
export type ReasoningControl = "off" | "minimal" | "low" | "medium" | "high";
export type CredentialStatus = "configured" | "signed_in" | "expired" | "missing";

export interface ProviderOAuthConfig {
  clientId: string;
  authorizeUrl?: string | null;
  tokenUrl: string;
  deviceCodeUrl?: string | null;
  mode?: string | null;
  scopes: string[];
}

export interface RemoteProviderProfile {
  id: string;
  name: string;
  protocol: RemoteProtocol;
  authMode: RemoteAuthMode;
  baseUrl: string;
  defaultModel: string;
  models: string[];
  reasoningControl: ReasoningControl;
  timeoutMs: number;
  maxOutputTokens: number;
  enabled: boolean;
  oauthConfig?: ProviderOAuthConfig | null;
  credentialStatus: CredentialStatus;
  credentialHint?: string | null;
}

export interface RemoteProviderProfileInput {
  id?: string;
  name: string;
  protocol: RemoteProtocol;
  authMode: RemoteAuthMode;
  baseUrl: string;
  defaultModel: string;
  models: string[];
  reasoningControl: ReasoningControl;
  timeoutMs: number;
  maxOutputTokens: number;
  enabled: boolean;
  oauthConfig?: ProviderOAuthConfig | null;
}

export interface RemoteProviderProbe {
  ok: boolean;
  latencyMs: number;
  structuredOutputVerified: boolean;
  modelUsed: string;
  error?: string;
}

export interface ProviderAuthStart {
  authSessionId: string;
  mode: "pkce_loopback" | "device_code";
  authorizeUrl: string;
  userCode?: string;
  expiresAt: number;
}

export interface ProviderAuthPoll {
  status: "pending" | "completed" | "expired" | "failed";
  profile?: RemoteProviderProfile;
  error?: string;
}

export type TaskRouteKey =
  | "sentenceTranslation"
  | "articleSummary"
  | "contextualAnalysis"
  | "segmentationTokenization"
  | "wordSpelling";

export type TaskRouteSource =
  | {kind: "local"; localMode: string}
  | {kind: "remote"; profileId: string; model?: string; reasoningControl?: ReasoningControl};

export interface TaskModelRoutingConfig {
  fallbackToLocal: boolean;
  localAgentWebLookup?: boolean;
  routes: Record<TaskRouteKey, TaskRouteSource>;
}

export interface WordSpellingRequest {
  language: string;
  surface: string;
  contextSentence?: string;
  readingHint?: string;
  referenceLanguage?: string;
}

export interface WordSpellingResult {
  reading: string | null;
  romaji: string | null;
  pronunciation: string | null;
  keys: string[];
  gloss: string | null;
  source: string;
}
