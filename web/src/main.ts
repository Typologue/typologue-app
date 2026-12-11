import type {ModelHubCatalog, ModelHubSource, ModelKind} from "./bridge";
import en from "../../shared/i18n/en.json";
import {appearance, appearances, applyAppearance} from "./appearance";
import zh from "../../shared/i18n/zh-CN.json";
import kanjiComponents from "../../shared/kanji/kanjivg-components.json";
import {engine, isPracticeTransportFailure, waitForSentenceResult, type Address, type ArticleEdit, type ArticleSource, type CompletedPortion, type DailyTarget, type Example, type Grammar, type Library, type OverviewAnalysis, type PracticeSession, type ReviewWord, type Selection, type Sense, type Study, type StudyEstimate, type Unit, type Work, type WorkAddress, type WorkPreview, type WorkPreviewRequest, type WorkRange} from "./bridge";
import {applyStudyPreferences, dailyTarget, inputProfile, languages, loadPreferences, normalizeLanguageProfiles, savePreferences, references, validDailyTarget, type Preferences, type StudyPreferences} from "./preferences";
import {bindingError, bindingLabel, chord, defaultBindings, shortcutActions, shortcuts, type Shortcut} from "./shortcuts";
import {installPortionDrag, type Boundary} from "./portion-drag";
import {installPortionScrolling, nearReadingEdge, type ReadingDirection} from "./portion-scroll";
import {forgetPortionActivation, rememberPortionActivation, takePortionActivation, type PortionActivation, type PortionReadingAnchor} from "./portion-activation";
import {dialogueSpeaker, groupTrailingPunctuation, movePassageCaret, observeReadings, passageCaret, readingGroup, typingCaret} from "./reading";
import "./style.css";
import {cleanupDialog, releaseRemovalDialog, storageView, storageOpener, type CacheCleanup, type CacheRebuild, type ReleaseRemoval, type ReleaseStatus, type StorageRoute} from "./storage";
import {BackupPage} from "./backup";
import {MistakeDrill} from "./mistakes";
import {lexicalChoice, renderLexicalRelations, type LexicalRelation, type LexicalRelationNeighborhood, type LexicalRelationSeed} from "./lexical-relations";
import {loadLexicalRelations, PersonalScreen, personalMutationId, personalRequest, relatedWordTarget, renderWordForm, wordClassificationLabels, type PersonalEntry, type PersonalItem, type PersonalTarget} from "./personal";
import {canCancelResourceBuild, renderResourceTransfer, updateResourceProgress, type ResourceTransfer} from "./resource-transfer";
import {clearResourceImport, readPendingResourceImport, recoverResourceImport, rememberResourceImport, type PendingResourceImport} from "./resource-recovery";
import {hasLocalVoice, onVoiceChange, sentenceSpeech, speakLocally, stopLocalSpeech, wordSpeech} from "./speech";
import {installSpeakerTooltips, volumePath} from "./speaker";
import type {Checkpoint, CleanupTier, ContextualRequest, ContextualSentence, DiscoverDetails, DiscoverPreview, DiscoverPreviewRequest, FeedArticle, FeedInput, FeedSelection, FeedSource, InputMode, Lesson, LessonMetadata, LessonSummary, PracticeCollection, PublicUrls, RestoredPreferences, ResumablePortion, SentenceTranslation, StorageOverview} from "./bridge";
import type {RemovedArticleCopy} from "./bridge";
import type {KanjiLookupResult, LevelAssignment, RemoteProviderProfile, SourceContextLine, SummaryTranslationRetry, TaskModelRoutingConfig, WordSpellingResult} from "./bridge";
import {RemoteLlmController, defaultRoutingConfig, isCustomRouting, type RemoteLlmScreen} from "./remote-llm";
import {levelCitation, levelKey, levelLabel, levelSchemes, type LevelScheme} from "./levels";

const app = document.querySelector<HTMLDivElement>("#app")!;
const input = document.querySelector<HTMLInputElement>("#typing-input")!;
installSpeakerTooltips(app);
const componentsByKanji: Readonly<Record<string, readonly string[] | undefined>> = kanjiComponents.characters;
const locales: Record<string, Record<string, string>> = {en, "zh-CN": zh};
const numberFormats: Record<string, Intl.NumberFormat> = {
  en: new Intl.NumberFormat("en"), "zh-CN": new Intl.NumberFormat("zh-CN"),
};
let locale = localStorage.getItem("locale") === "en" ? "en" : "zh-CN";
let preferences = loadPreferences();
let studyPreferenceVersion = 0;
let savingStudyPreferences = false;
let pendingStudyControl = Promise.resolve();
let referenceEditBase: {preferences: Preferences; version: number} | undefined;
let backupPage: BackupPage | undefined;
let remoteLlm: RemoteLlmController | undefined;
let remoteProfilesSummary: RemoteProviderProfile[] = [];
let taskRoutingSummary: TaskModelRoutingConfig = defaultRoutingConfig();
let remoteLlmReturn: SettingsReturn | undefined;
let remoteLlmReturnFocus = "analysis-model-routing";
const wordSpellingLookups = new Map<string, {pending?: boolean; result?: WordSpellingResult; error?: string}>();
let mistakeDrill: MistakeDrill | undefined;
let editPreferences: Preferences | undefined;
type SettingsPage = "settings" | "analysis-settings";
type SettingsReturn = {page: SettingsPage; scroll: number; keyboard: boolean};
let analysisReturn: SettingsReturn | undefined;
let referenceReturn: SettingsReturn | undefined;
let settingsResourceReturn: SettingsReturn | undefined;
let referenceTarget: string;
type DailyDraft = {
  language: string; target: DailyTarget; sliderLimit: number; quantityText: string;
  invalidQuantity?: boolean; estimate?: StudyEstimate; estimateFailed?: boolean;
};
let dailyDraft: DailyDraft | undefined;
const dailyDrafts = new Map<string, DailyDraft>();
let dailyForecastTimer: number | undefined;
let dailyForecastRequest = 0;
let dailyReturn: SettingsReturn | undefined;
let dailySaving = false;
let typingStatisticsSettingsScroll = 0;
interface EpubBook {
  title: string;
  author: string;
  chapters: {path: string; label: string; publishedTitle?: string}[];
  chapter(index: number): Promise<string>;
}
type TypingCursor = Pick<Checkpoint, "sentence" | "unit" | "typed" | "complete"> & {rejected: boolean};
type PracticeRecovery = {selection: Selection; previous: Checkpoint; elapsedMs?: number; retainAfterPause?: boolean};
declare global {
  interface Window {
    typologueEpub: {open(file: File): Promise<EpubBook>; maxArchiveBytes: number};
    typologueSetStudyKeyboardCapture(enabled: boolean): void;
    typologueSetIosStudyKeyboardCapture(enabled: boolean): void;
    typologueAllowIosStudyKeyboard(): void;
    typologueInputPreview?: {
      project(checkpoint: Checkpoint, keys: string[], target: string, mode: InputMode | undefined,
        sentences: Lesson["sentences"], plans?: Study["inputKeys"], romajiRules?: Study["romajiRules"]): TypingCursor;
      collect?(checkpoint: Checkpoint, keys: string[], target: string, mode: InputMode | undefined,
        sentences: Lesson["sentences"], plans?: Study["inputKeys"], romajiRules?: Study["romajiRules"]): PracticeCollection;
      hint?(unit: Unit, keys: string[], typed: string, romajiRules?: Study["romajiRules"]): string | undefined;
      slidingWindow?(entries: Array<{keys: string[]}>, activeUnit: number, typed: string, activeHint: string, maxChars: number): {
        items: Array<{ch: string; role: "done" | "next" | "upcoming"; wordEnd: boolean; opacity: number}>;
        start: number;
        end: number;
        total: number;
        cursor: number;
        clippedLeft: boolean;
        clippedRight: boolean;
        maxChars: number;
      };
    };
  }
}
interface ArticleImportCaller {
  page: string;
  scroll: number;
  source: LibraryArticleSource;
  keyboard: boolean;
}

interface ArticleImportDraft {
  requestId: string; mode: "text" | "file" | "url"; language: string; title: string; text: string; url: string; file?: File;
  feed?: FeedSelection;
  edit?: ArticleEdit;
  caller: ArticleImportCaller;
  epub?: EpubBook;
  chapter?: number;
  loading: boolean; error?: string;
}
let importDraft: ArticleImportDraft | undefined;
let discoverQuery = "";
let discoverSource = "";
let discoverSourcePicker: {dialog: HTMLDialogElement; update: () => void} | undefined;
let discovery: {language: string; sources: FeedSource[]; articles: FeedArticle[]; details: Map<string, DiscoverDetails>; refreshing: boolean; failed: number} | undefined;
let discoveryRequest = 0;
let feedSnapshotVersion = 0;
type DiscoverEntry = {kind: "lesson"; item: LessonSummary} | {kind: "work"; item: Work} | {kind: "feed"; item: FeedArticle};
type DiscoverPane = DiscoverEntry & {request?: DiscoverPreviewRequest; data?: DiscoverPreview; failed?: boolean};
let discoverPane: DiscoverPane | undefined;
type OfflineRemoval = {item: LessonSummary; state: "checking" | "ready" | "protected" | "removing" | "failed"; keyboard: boolean};
let offlineRemoval: OfflineRemoval | undefined;
const offlineDownloads = new Map<string, string | null>();
const discoverWide = matchMedia("(min-width: 768px)");
let feedSettings: {
  returnPage: string; scroll: number; sourceListScroll?: number; feeds: FeedSource[]; loading: boolean;
} | undefined;
let feedDraft: (FeedInput & {scroll: number; saving: boolean; failed: boolean}) | undefined;
let storageSnapshot: StorageOverview | undefined;
let storageLoadFailed = false;
let storageRefresh: number | undefined;
let storageRequest = 0;
let resourceTransfer: ResourceTransfer | undefined;
let resourceRecoveryRequest = 0;
let releaseRemoval: ReleaseRemoval | undefined;
let releaseStatus: ReleaseStatus | undefined;
const storageRoutes: (StorageRoute & {scroll: number; keyboard: boolean})[] = [];
let cacheCleanup: CacheCleanup | undefined;
let cacheRebuild: CacheRebuild | undefined;
let rebuildTimer: number | undefined;
let settingsTarget = preferences.target;
let referenceOverride: string | undefined;
let overview = false;
let overviewFromStudy = false;
let overviewNeedsPractice = false;
let origin = "practice";
let libraryScroll = 0;
type LibraryArticleSource = {selector: string; previewScroll?: number; fallbackSelector?: string};
let libraryOverviewSource: LibraryArticleSource | undefined;
let overviewSourceAction: string | undefined;
let clock = 0;
let creditedClock = 0;
let audioRequest = 0;
let lastTick = performance.now();
let lastActivity = lastTick;
let foreground = false;
let library: Library | undefined;
let savingCrossArticleReview = false;
let study: Study | undefined;
let selection: Selection | undefined;
type ArchivedPracticeList = {
  language: string;
  sessions: PracticeSession[];
  nextCursor?: string;
  loading: boolean;
  opening?: string;
  failure?: "list" | "open";
};
let archiveList: ArchivedPracticeList | undefined;
let archivedPractice: PracticeSession | undefined;
let activeWork: {address: WorkAddress; characters: number; chapter?: string | null} | undefined;
type PortionPreview = {address: WorkAddress; from: string; returnScroll: number; data?: WorkPreview; loading: boolean;
  returnSource?: LibraryArticleSource;
  discoverAfterActivation?: {kind: "work" | "lesson"; preview: boolean};
  nextUnread?: boolean; browsing?: boolean; bilingual?: string; versions?: Map<string, Map<number, SentenceTranslation>>;
  proposal?: PortionProposal; progressRefreshed?: boolean};
type PortionProposal = {id: string; deterministic: WorkRange; edited: boolean; range?: WorkRange; timer?: number};
let portion: PortionPreview | undefined;
let portionSetup: {preview: PortionPreview; scroll: number;
  position?: PortionReadingAnchor; keyboard: boolean} | undefined;
let activatingResource = false;
let portionLanguagePicker = false;
let portionTranslationTimer: number | undefined;
let portionTranslationRequest = 0;
let portionTranslationView: {
  id: string; owner: PortionPreview; reference: string; parseId: string;
  sending?: ReturnType<typeof engine.requestPortionPreviewTranslations>;
} | undefined;
let currentStudyTranslation: {key: string; result?: SentenceTranslation; timer?: number; requested: boolean} | undefined;
type ContextualView = {request: ContextualRequest; key: string; result?: ContextualSentence; timer?: number};
let contextualView: ContextualView | undefined;
type ReviewNotes = {
  selection: Selection; reference: string; sentences: number[];
  checked: Set<number>; notes: Map<string, string>; loading: boolean;
};
let reviewNotes: ReviewNotes | undefined;
let passageAnalysis: {selection: Selection; referenceKey: string; timer?: number} | undefined;
let overviewResult: OverviewAnalysis | undefined;
let overviewRequest = 0;
let focus = false;
let peek = false;
let lookupReturnFocus: string | undefined;
let translation = true;
let tab = "grammar";
let page = "practice";
let senses: Sense[] = [];
let wordIndex: number | undefined;
let moreDefinitions = false;
const kanjiLookups = new Map<string, {result?: KanjiLookupResult}>();
let error = "";
let analysis = "";
let analyzing = false;
let corpus: Example[] | undefined;
let audio: HTMLAudioElement | undefined;
let speakingSummary = false;
type PracticeEdit = {key: string} | "retrySentence" | "skipWord" | "restart" | "pause";
interface PendingInput {edit: PracticeEdit; timestamp: number}
const pendingInputs: PendingInput[] = [];
let latestTypingInput: PendingInput | undefined;
let typingRejection: Pick<TypingCursor, "sentence" | "unit"> & {
  selection: Selection; sessionId: string | undefined; timer: number;
} | undefined;
let practiceTimer: number | undefined;
let practiceDrain: {selection: Selection; completion: Promise<void>} | undefined;
let practiceRecovery: PracticeRecovery | undefined;
let practiceStarted = false;
let practiceFrozen = false;
let practiceLeaving: Selection | undefined;
let startingPractice: Selection | undefined;
let libraryNavigation = 0;
type ReviewTab = "article" | "word" | "grammar";
type ReviewFilter = "all" | "unfamiliar" | "mistyped";
const classificationAxes = ["partOfSpeech", "entity", "lexical", "publisherGrade"] as const;
const publisherGrades = ["beginner", "intermediate", "advanced", "ungraded"];
type ClassificationAxis = typeof classificationAxes[number];
type ReviewAnchor = {sentence: number; units: [number, number]};
type GrammarOccurrence = {item: Grammar; anchor: ReviewAnchor; point: number};
type StudyGrammarPosition = {address: string; point?: string; offset: number};
let studyGrammarPosition: StudyGrammarPosition | undefined;
let portionReviewCaller: {scroll: number} | {row: string} | undefined;
let reviewTab: ReviewTab = "article";
let reviewTabScroll: Partial<Record<ReviewTab, {offset: number; pinned: boolean}>> = {};
let reviewWords: ReviewWord[] | undefined;
let reviewWordsFailed = false;
let reviewFilter: ReviewFilter = "all";
let reviewClassifications: Partial<Record<ClassificationAxis, string>> = {};
let reviewWordLevels: Partial<Record<LevelScheme, string>> = {};
let reviewGrammarLevels: Partial<Record<LevelScheme, string>> = {};
let reviewSentenceFilter: number | undefined;
let reviewGrammarPosition: {sentence: number; point: number} | undefined;
let reviewWordId: string | undefined;
let occurrence: ReviewAnchor | undefined;
let occurrenceLines: SourceContextLine[] | undefined;
let wordDetail: ReviewWord | undefined;
let detailLexicalRelations: LexicalRelationNeighborhood | undefined;
let personal: PersonalScreen | undefined;
interface LinkedOverview {
  selection: Selection;
  article: Awaited<ReturnType<typeof engine.previewArticleOverview>>;
  result?: OverviewAnalysis;
  request: number;
  canStart?: boolean;
  returnScroll: number;
  returnToSource(keyboard: boolean, scroll: number): void;
}
let linkedOverview: LinkedOverview | undefined;
let nextCourseOverviewRequest: symbol | undefined;
let detailFavorite: PersonalItem | undefined;
let savingFavorite = false;
let reviewReturnScroll = 0;
let wordDetailReturnFocus: string | undefined;
let occurrenceReturnScroll = 0;
let occurrenceReturnFocus: {key?: string; compactKey?: string; keyboard: boolean; width: number} | undefined;
let overviewReturnScroll = 0;
let savingUnfamiliar = false;
let shortcutSettingsScroll = 0;
let modelHubCatalog: ModelHubCatalog | undefined;
let modelHubSource: ModelHubSource = "huggingface";
let modelHubPollTimer = 0;

const paths: Record<string, string> = {
  bookmark: "M17 3H7a2 2 0 0 0-2 2v16l7-3 7 3V5a2 2 0 0 0-2-2zm0 15-5-2.18L7 18V5h10z",
  volume: volumePath,
  keyboard: "M20 5H4a2 2 0 0 0-2 2v10a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2V7a2 2 0 0 0-2-2ZM4 7h16v10H4Zm1 1v2h2V8Zm3 0v2h2V8Zm3 0v2h2V8Zm3 0v2h2V8Zm3 0v2h2V8ZM5 11v2h2v-2Zm3 0v2h2v-2Zm3 0v2h2v-2Zm3 0v2h2v-2Zm3 0v2h2v-2ZM7 14v2h10v-2Z",
  discover: "M6 2h8l6 6v14H6V2zm7 1v6h6M8 13h10v-2H8zm0 4h10v-2H8z",
  folder: "M10 4H4c-1.1 0-2 .9-2 2v12c0 1.1.9 2 2 2h16c1.1 0 2-.9 2-2V8c0-1.1-.9-2-2-2h-8l-2-2z",
  settings: "M19.43 12.98a7.8 7.8 0 0 0 .07-.98 7.8 7.8 0 0 0-.07-.98l2.11-1.65-2-3.46-2.49 1a7.5 7.5 0 0 0-1.69-.98L15 3h-4l-.36 2.93c-.61.24-1.17.57-1.69.98l-2.49-1-2 3.46 2.11 1.65a7.8 7.8 0 0 0 0 1.96l-2.11 1.65 2 3.46 2.49-1c.52.41 1.08.74 1.69.98L11 21h4l.36-2.93c.61-.24 1.17-.57 1.69-.98l2.49 1 2-3.46-2.11-1.65zM13 15.5a3.5 3.5 0 1 1 0-7 3.5 3.5 0 0 1 0 7z",
  back: "M20 11H7.83l5.59-5.59L12 4l-8 8 8 8 1.42-1.41L7.83 13H20v-2z",
  close: "M19 6.41 17.59 5 12 10.59 6.41 5 5 6.41 10.59 12 5 17.59 6.41 19 12 13.41 17.59 19 19 17.59 13.41 12z",
  expandLess: "M7.41 15.41 12 10.83l4.59 4.58L18 14l-6-6-6 6z",
  expandMore: "M7.41 8.59 12 13.17l4.59-4.58L18 10l-6 6-6-6z",
  add: "M19 13h-6v6h-2v-6H5v-2h6V5h2v6h6z",
  remove: "M19 13H5v-2h14z",
  check: "M9 16.17 4.83 12l-1.42 1.41L9 19 21 7l-1.41-1.41z",
  chevron: "M8.59 16.59 13.17 12 8.59 7.41 10 6l6 6-6 6z",
  search: "M15.5 14h-.79l-.28-.27A6.47 6.47 0 0 0 16 9.5 6.5 6.5 0 1 0 9.5 16c1.61 0 3.09-.59 4.23-1.57l.27.28v.79l5 4.99L20.49 19l-4.99-5zm-6 0a4.5 4.5 0 1 1 0-9 4.5 4.5 0 0 1 0 9z",
  drag: "M20 9H4v2h16V9zm0 4H4v2h16v-2z",
};

function t(key: string, values: Record<string, string | number> = {}) {
  const numbers = numberFormats[locale];
  return (locales[locale][key] || en[key as keyof typeof en] || key)
    .replace(/\{(\w+), plural, one \{([^{}]*)\} other \{([^{}]*)\}\}/g, (match, name, one, other) => {
      const value = values[name];
      return typeof value === "number" ? (value === 1 ? one : other).replace(/#/g, numbers.format(value)) : match;
    })
    .replace(/\{(\w+), number\}/g, (match, name) =>
      typeof values[name] === "number" ? numbers.format(values[name]) : match)
    .replace(/\{(\w+)\}/g, (match, name) => values[name] === undefined ? match : String(values[name]));
}

function estimateText(estimate: StudyEstimate) {
  const {minMinutes: min, maxMinutes: max} = estimate;
  return min === max ? t("settings.daily.estimated_minutes", {minutes: min})
    : t("settings.daily.estimated_minute_range", {min, max});
}

function countText(target: Pick<DailyTarget, "unit" | "quantity">) {
  return t(`settings.daily.${target.unit === "words" ? "word" : "character"}_amount`, {count: target.quantity});
}

function savedDailyTarget(target: string) {
  return dailyTarget(library?.dailyStudyTargets, library!.dailyStudy, target);
}

function planOptions(data: WorkPreview) {
  return {targetQuantity: data.targetQuantity, targetUnit: data.targetUnit, preferOver: data.preferOver};
}

function openDaily(language: string, keyboard = false) {
  if (page === "settings") {
    dailyReturn = {page: "settings", scroll: window.scrollY, keyboard};
    dailyDrafts.clear();
  }
  dailyDraft = dailyDrafts.get(language);
  if (!dailyDraft) {
    const target = {...savedDailyTarget(language)};
    dailyDraft = {
      language, target, quantityText: String(target.quantity),
      sliderLimit: Math.max(target.quantity, target.unit === "words" ? 200 : 400),
    };
    dailyDrafts.set(language, dailyDraft);
  }
  const entering = page === "settings";
  page = "daily";
  requestDailyEstimate();
  render();
  if (entering) {
    window.scrollTo(0, 0);
    if (keyboard) focusStudyControl("daily-back");
  }
}

function resetDailyEditor() {
  dailyDraft = undefined;
  dailyDrafts.clear();
  dailyReturn = undefined;
  clearTimeout(dailyForecastTimer);
  dailyForecastRequest++;
}

function closeDaily() {
  const origin = dailyReturn;
  if (!origin || dailySaving) return;
  resetDailyEditor();
  restoreSettings(origin, "daily-entry", {preventScroll: false});
}

async function saveDaily() {
  const draft = dailyDraft;
  if (!draft || dailySaving || draft.invalidQuantity) return;
  dailySaving = true;
  error = "";
  render();
  let saved = false;
  try {
    const target = await engine.setDailyStudyTarget(draft.language, draft.target);
    library!.dailyStudyTargets = {...library!.dailyStudyTargets, [draft.language]: target};
    saved = true;
  } catch (failure) {
    console.error(failure);
    if (page === "daily" && dailyDraft === draft) error = t("draft.error");
  } finally {
    dailySaving = false;
    if (page === "daily" && dailyDraft === draft && saved) closeDaily();
    else if (page === "daily" || page === "settings") {
      render();
      if (page === "daily") {
        if (dailyDraft === draft) focusStudyControl("daily-save");
        else if (dailyReturn?.keyboard) focusStudyControl("daily-back");
      }
    }
  }
}

function dailyForecastText(draft: DailyDraft) {
  return draft.estimateFailed ? t("settings.daily.estimate_unavailable")
    : draft.estimate ? estimateText(draft.estimate) : "";
}

function updateDailyForecast(draft: DailyDraft) {
  const output = app.querySelector("#daily-estimate");
  const heading = app.querySelector("#daily-estimate-label");
  if (heading) heading.textContent =
    t(draft.estimate?.personalized ? "settings.daily.personalized_time" : "settings.daily.estimated_time");
  if (output) output.textContent = dailyForecastText(draft);
}

function requestDailyEstimate() {
  clearTimeout(dailyForecastTimer);
  const request = ++dailyForecastRequest;
  const draft = dailyDraft;
  if (!draft) return;
  draft.estimate = undefined;
  draft.estimateFailed = false;
  updateDailyForecast(draft);
  if (draft.invalidQuantity) return;
  const {language, target: {quantity, unit}} = draft;
  const current = () => page === "daily" && draft === dailyDraft && request === dailyForecastRequest;
  dailyForecastTimer = window.setTimeout(async () => {
    try {
      const estimate = await engine.estimateStudyTime(language, quantity, unit, inputProfile(preferences, language));
      if (!current()) return;
      draft.estimate = estimate;
      updateDailyForecast(draft);
    } catch (failure) {
      if (!current()) return;
      console.error(failure);
      draft.estimateFailed = true;
      updateDailyForecast(draft);
    }
  }, 100);
}

function escape(value: string | number) {
  return String(value).replace(/[&<>"']/g, (letter) =>
    ({"&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;"}[letter]!));
}

function icon(name: string) {
  const size = name === "volume" ? 24 : 22;
  return `<svg aria-hidden="true" viewBox="0 0 24 24" width="${size}" height="${size}" fill="currentColor"><path d="${paths[name]}"></path></svg>`;
}

function button(action: string, text: string, additional = "") {
  return `<button type="button" data-action="${action}" ${additional}>${escape(text)}</button>`;
}

function iconAction(action: string, glyph: string, label: string, additional: string) {
  return `<button type="button" data-action="${action}" aria-label="${escape(label)}" ${additional}>${icon(glyph)}</button>`;
}

function speaker(action: string, name: string, shortcut?: string, focusKey = action) {
  const tooltip = shortcut ? `${name} (${shortcut})` : name;
  return `<button class="icon-button speaker" type="button" data-action="${action}" aria-label="${escape(name)}"
    data-study-focus="${escape(focusKey)}" data-tooltip="${escape(tooltip)}">${icon("volume")}</button>`;
}

function passageSpeaker(article: Study) {
  return hasPassageAudio(article)
    ? speaker("speak-passage", t(article.lesson.workId ? "a11y.read_portion" : "a11y.read_article")) : "";
}

function shortcutLabel(action: Shortcut) {
  return bindingLabel(preferences.shortcuts[action], t);
}

function language(tag: string) { return t(`language.name.${tag === "zh-CN" ? "zh" : tag}`); }
function supported(target: string) {
  return library?.tracks.filter((item) => item.target === target).map((item) => item.reference) ?? [];
}

function learningLanguages() {
  return [...new Set(library?.tracks.map((track) => track.target))];
}

function activeReferences(target = study?.lesson.target ?? preferences.target) {
  return references(preferences, target, supported(target));
}

function activeReference() {
  const available = activeReferences();
  return referenceOverride && available.includes(referenceOverride) ? referenceOverride : available[0];
}

function backButton(action = "back", key = "common.back", focusKey?: string, disabled = false) {
  return `<button type="button" class="icon-button" data-action="${action}" aria-label="${escape(t(key))}" title="${escape(t(key))}"${focusKey ? ` data-study-focus="${escape(focusKey)}"` : ""}${disabled ? " disabled" : ""}>${icon("back")}</button>`;
}

function languagePicker(id: string, label: string, value: string, choices: string[], {empty, disabled, add}: {
  empty?: string; disabled?: boolean; add?: boolean;
} = {}) {
  const name = value ? language(value) : t(empty ?? label);
  const trigger = `<button type="button" id="${id}" class="language-picker-trigger${add ? " add-language" : ""}"
    data-action="language-picker" data-study-focus="${id}" data-languages="${escape(choices.join(","))}"
    aria-haspopup="dialog" aria-label="${escape(add ? name : `${t(label)}, ${name}`)}" value="${escape(value)}"
    ${disabled || !choices.length && !empty ? "disabled" : ""}>
    ${escape(name)}${add ? "" : icon("chevron")}</button>`;
  return add ? trigger : `<div class="select-control"><span aria-hidden="true">${escape(t(label))}</span>${trigger}</div>`;
}

async function pickLanguage(trigger: HTMLButtonElement) {
  const {id, value} = trigger;
  const from = page;
  const context = importDraft ?? feedDraft ?? dailyDraft ?? editPreferences;
  const studySelection = selection;
  const studyReference = id === "sentence-reference";
  const editedTarget = referenceTarget;
  const adding = id === "reference-add";
  const slot = id.startsWith("reference-slot-");
  const title = t(adding ? "settings.reference.add_reference" :
    slot || studyReference ? "settings.reference.choose" : "language.choose_learning_language");
  const tags = (trigger.dataset.languages ?? "").split(",").filter(Boolean);
  if (slot) tags.push("");
  const options = tags.map((tag) => ({
    tag, label: tag ? language(tag) : t("settings.reference.none"),
    detail: adding ? t(`language.native.${tag === "zh-CN" ? "zh" : tag}`) : "",
  }));
  const result = await openChoicePicker(title, options, value, adding);
  if (page !== from || context !== (importDraft ?? feedDraft ?? dailyDraft ?? editPreferences)
      || (slot && referenceTarget !== editedTarget) || (studyReference && selection !== studySelection)) return;
  if (result !== undefined && result !== value) applyLanguageChoice(id, result);
  if (!focusStudyControl(id, {keyboard: false}) && adding) focusStudyControl("references-back", {keyboard: false});
}

function openChoicePicker(title: string, options: {tag: string; label: string; detail?: string}[],
                          value: string, adding = false) {
  const dialog = document.createElement("dialog");
  dialog.className = "choice-picker";
  dialog.setAttribute("aria-labelledby", "choice-picker-title");
  dialog.innerHTML = `<h2 id="choice-picker-title">${escape(title)}</h2>
    ${adding ? `<label class="language-search">${icon("search")}
      <input type="search" aria-label="${escape(t("language.search"))}" placeholder="${escape(t("language.search"))}"></label>` : ""}
    <div class="choice-picker-options"></div>
    <div class="choice-picker-actions">
      <button type="button" class="surface-button" data-cancel>${escape(t("common.cancel"))}</button>
      ${adding ? `<button type="button" class="primary" data-add disabled>${escape(t("common.add"))}</button>` : ""}
    </div>`;
  const list = dialog.querySelector(".choice-picker-options")!;
  const search = dialog.querySelector<HTMLInputElement>("input");
  const cancel = dialog.querySelector<HTMLButtonElement>("[data-cancel]")!;
  const add = dialog.querySelector<HTMLButtonElement>("[data-add]");
  let selected = adding ? undefined : value;
  let result: string | undefined;
  const renderOptions = () => {
    const query = search?.value.trim().toLowerCase() ?? "";
    const visible = options.filter(({tag, label, detail}) =>
      [tag, label, detail ?? ""].some((part) => part.toLowerCase().includes(query)));
    if (adding && !visible.some(({tag}) => tag === selected)) selected = undefined;
    if (add) add.disabled = selected === undefined;
    list.innerHTML = visible.length ? visible.map(({tag, label, detail}) =>
      `<button type="button" data-choice-option="${escape(tag)}" aria-pressed="${tag === selected}"
        ${tag === selected && !adding ? "autofocus" : ""}>
        <span>${escape(label)}${detail && detail !== label ? `<small>${escape(detail)}</small>` : ""}</span>
        <span class="choice-picker-check">${icon("check")}</span>
      </button>`).join("") : `<p role="status">${escape(t("language.no_matches"))}</p>`;
  };
  renderOptions();
  search?.addEventListener("input", renderOptions);
  list.addEventListener("click", (event) => {
    const option = (event.target as Element).closest<HTMLButtonElement>("[data-choice-option]");
    if (!option) return;
    selected = option.dataset.choiceOption!;
    if (!adding) {
      result = selected;
      dialog.close();
    } else {
      for (const row of list.querySelectorAll("button")) row.setAttribute("aria-pressed", String(row === option));
      add!.disabled = false;
    }
  });
  add?.addEventListener("click", () => {
    if (selected === undefined) return;
    result = selected;
    dialog.close();
  });
  cancel.onclick = () => dialog.close();
  return new Promise<string | undefined>((resolve) => {
    dialog.addEventListener("close", () => {
      dialog.remove();
      resolve(result);
    }, {once: true});
    document.body.append(dialog);
    if (search && matchMedia("(pointer: fine)").matches) search.autofocus = true;
    else if (adding) cancel.autofocus = true;
    dialog.showModal();
  });
}

function applyLanguageChoice(id: string, value: string) {
  switch (id) {
    case "learning-select":
      if (page === "discover") stopSpeech();
      preferences.target = value;
      archiveList = undefined;
      referenceOverride = undefined;
      discoverSource = "";
      discoverPane = undefined;
      savePreferences(preferences);
      if (page === "discover") void loadDiscovery().catch(report);
      break;
    case "settings-target":
      settingsTarget = value;
      break;
    case "sentence-reference":
      referenceOverride = value;
      moreDefinitions = false;
      analysis = "";
      analyzing = false;
      corpus = undefined;
      void refreshWord().catch(report);
      break;
    case "reference-target":
      referenceTarget = value;
      break;
    case "daily-language":
      if (!dailySaving) openDaily(value);
      return;
    case "feed-language":
      if (!feedDraft || feedDraft.saving) return;
      feedDraft.language = value;
      break;
    case "import-language":
      if (!importDraft || importDraft.loading || importDraft.edit) return;
      importDraft.language = value;
      importDraft.feed = undefined;
      importDraft.requestId = nextRequestId();
      break;
    case "reference-add":
      if (!editPreferences || editPreferences.order.includes(value)) return;
      editPreferences.order.push(value);
      break;
    case "reference-slot-0":
    case "reference-slot-1": {
      const profile = editPreferences?.profiles[referenceTarget];
      if (!profile) return;
      const index = id === "reference-slot-0" ? 0 : 1;
      while (profile.length <= index) profile.push("");
      profile[index] = value;
      break;
    }
    default:
      return;
  }
  render();
}

function toggle(id: string, key: string, value: boolean, disabled = false, kind: "checkbox" | "switch" = "checkbox") {
  return `<label class="setting-toggle"><span>${escape(t(key))}</span><input type="checkbox" id="${id}" ${value ? "checked" : ""} ${disabled ? "disabled" : ""}
    ${kind === "switch" ? `role="switch" data-study-focus="${id}"` : ""}></label>`;
}

function source(key: string, caption?: string, external?: string, useRegistry = true) {
  const labels: Record<string, string> = {"local-text": "import.article.paste_text", "local-file": "import.article.local_file", "local-url": "import.article.url", "local-feed": "settings.news_sources"};
  const imported = labels[key];
  const item = useRegistry ? library?.sources[key] : undefined;
  const name = caption ?? (imported ? t(imported) : item?.name);
  if (!name) return "";
  const url = external?.startsWith("https://") ? external : item?.url;
  return url?.startsWith("https://")
    ? `<a rel="noopener noreferrer" target="_blank" href="${escape(url)}">${escape(name)}</a>`
    : escape(name);
}

function articleAttribution(article: Pick<Lesson, "source" | "sourceUrl" | "feed">) {
  return source(article.source, article.feed?.sourceName, article.sourceUrl);
}

function navigation() {
  const items = [["practice", "keyboard"], ["discover", "discover"], ["favorites", "bookmark"], ["resources", "folder"], ["settings", "settings"]];
  const current = page === "import" ? importDraft?.caller.page : page;
  return `<aside class="rail"><div class="brand"><span>T</span>Typologue</div><nav>${items.map(([id, glyph]) =>
    `<button type="button" data-action="nav-${id}" ${(current === id || (["references", "analysis-settings", "api-profiles", "api-profile-editor", "model-routing", "shortcuts", "daily", "backup", "typing-statistics", "feed-settings", "feed-editor"].includes(page) && id === "settings")) ? 'aria-current="page"' : ""}>${icon(glyph)}${escape(t(`nav.${id}`))}</button>`
  ).join("")}</nav></aside>`;
}

function renderLibrary() {
  const discover = page === "discover";
  const sourceName = discoverSource ? nameOfDiscoverSource(discoverSource) : t("discover.all_sources");
  const language = languagePicker("learning-select", "language.learning_language", preferences.target, learningLanguages());
  return `<header class="page-header library-header"><h1>${escape(t(discover ? "practice.discover_articles" : "practice.library_title"))}</h1>
    ${discover ? "" : language}
    </header>${discover ? `<div class="discover-toolbar">
      <form id="discover-search"><button class="icon-button" type="submit" aria-label="${escape(t("discover.search_articles"))}" title="${escape(t("discover.search_articles"))}">${icon("search")}</button>
        <input id="discover-query" type="search" data-study-focus="discover-query" value="${escape(discoverQuery)}"
        aria-label="${escape(t("discover.search_or_url"))}" placeholder="${escape(t("discover.search_or_url"))}">
      </form>
      <div class="discover-actions">
        ${language}
        ${button("discover-filter", sourceName, 'class="surface-button discover-source-pill" aria-haspopup="dialog"')}
        ${button("open-import", t("import.article.import_text"), 'class="primary" data-study-focus="discover-import"')}
        ${library!.canImportUrl && preferredFeeds().length ? button("refresh-discover",
          t(discovery?.refreshing ? "discover.refreshing" : "discover.refresh"), `class="surface-button" ${discovery?.refreshing ? "disabled" : ""}`) : ""}
      </div>
      ${discovery?.failed ? `<p role="status">${escape(t("discover.refresh_failed", {count: discovery.failed}))}</p>` : ""}
    </div>` :
    button("mistakes-open", t("mistakes.title"), 'class="surface-button mistake-entry" data-study-focus="practice-mistakes"')}
    <div id="library-results">${renderLibraryGroups(discover)}</div>`;
}

function discoverLocalSourceKey(id: string) {
  const group = library?.sources[id]?.discoverGroup;
  if (group) return group;
  if (id === "voa-lesson-2" || id === "voa-lesson-3") return "voa-lesson-1";
  return id === "aozora" || id === "aozora-miyazawa" ? "pack:aozora" : id;
}

const customImportsSource = "local:imports";

function discoverFilterKey(source: string) {
  return ["local-text", "local-file", "local-url"].includes(source) ? customImportsSource : source;
}

function nameOfDiscoverSource(id: string) {
  if (id === "pack:aozora") return t("discover.source.aozora");
  if (id === customImportsSource) return t("discover.source.custom_imports");
  return discovery?.sources.find((item) => item.id === id)?.name ?? library?.sources[id]?.name
    ?? library?.lessons.find((item) => item.feed?.sourceId === id && item.feed.sourceName)?.feed?.sourceName
    ?? library?.removedArticleCopies?.find((item) => item.feed?.sourceId === id && item.feed.sourceName)?.feed?.sourceName
    ?? t(({"local-text": "import.article.paste_text", "local-file": "import.article.local_file", "local-url": "import.article.url", "local-feed": "settings.news_sources"} as Record<string, string>)[id] ?? "discover.all_sources");
}

function discoverUrl(value: string) {
  if (!/^https:\/\//i.test(value.trim())) return undefined;
  try {
    const url = new URL(value.trim());
    url.hash = "";
    return url.href;
  } catch {
    return undefined;
  }
}

function articleAccessMessage(code?: string) {
  if (code === "article_access_required") return "import.article.access_required";
  if (code === "public_access_denied") return "import.article.access_denied";
  return undefined;
}

function offersPublisherLink(message?: string | null) {
  return message === "import.article.access_required" || message === "import.article.access_denied";
}

function matchesPublicUrl(url: string, addresses?: PublicUrls | string) {
  return typeof addresses === "string" ? url === addresses : url === addresses?.requested || url === addresses?.resolved;
}

function matchesDiscover(title: string, byline: string, source: string, sourceName = nameOfDiscoverSource(source), urls?: PublicUrls | string) {
  if (discoverSource && discoverSource !== discoverFilterKey(source)) return false;
  const address = discoverUrl(discoverQuery);
  if (address) return matchesPublicUrl(address, urls);
  const query = discoverQuery.trim().toLocaleLowerCase(locale);
  return [title, byline, sourceName].some((value) => value.toLocaleLowerCase(locale).includes(query));
}

function matchesDiscoverLesson(lesson: LessonMetadata) {
  return matchesDiscover(lesson.title, lesson.author, lesson.feed?.sourceId ?? discoverLocalSourceKey(lesson.source),
    lesson.feed?.sourceName, lesson.sourceUrls);
}

function discoverMetadata(details: string[], level?: string, publishedAt?: number | null) {
  const published = publishedAt == null ? undefined : new Date(publishedAt);
  const timestamp = published && Number.isFinite(published.getTime()) ? published.toISOString() : undefined;
  return `<div class="discover-meta">${level ? `<span class="discover-level">${escape(level)}</span>` : ""}
    ${details.filter(Boolean).map((detail) => `<span>${escape(detail)}</span>`).join("")}
    ${timestamp ? `<time datetime="${escape(timestamp)}">${escape(timestamp.split("T")[0])}</time>` : ""}</div>`;
}

function discoverRevisionKey(kind: DiscoverDetails["kind"], id: string, revision: number) {
  return `${kind}:${id}@${revision}`;
}

function discoverIdentity(entry: DiscoverEntry) {
  return entry.kind === "feed" ? `feed:${entry.item.itemId}` : discoverRevisionKey(entry.kind, entry.item.id, entry.item.revision);
}

function discoverDetailsFor(kind: DiscoverDetails["kind"], item: LessonSummary | Work) {
  return discovery?.language === item.target
    ? discovery.details.get(discoverRevisionKey(kind, item.id, item.revision)) : undefined;
}

function discoverLength(kind: DiscoverDetails["kind"], item: LessonSummary | Work, characters?: number) {
  const details = discoverDetailsFor(kind, item);
  const count = details?.characters ?? characters;
  const estimate = details?.estimate;
  const labels = count === undefined ? [] : [t("portion.character_count", {count})];
  if (estimate) {
    const min = Math.floor(estimate.minMinutes / 60);
    const max = Math.ceil(estimate.maxMinutes / 60);
    labels.push(min === 0 ? estimateText(estimate) : min === max ? t("discover.estimated_hours", {hours: min})
      : t("discover.estimated_hour_range", {min, max}));
  }
  return labels;
}

function matchesDiscoverEntry(entry: DiscoverEntry) {
  return entry.kind === "feed"
    ? entry.item.language === preferences.target && matchesDiscover(entry.item.title, "", entry.item.sourceId,
      undefined, entry.item.url)
    : !entry.item.historical && entry.item.target === preferences.target && (entry.kind === "lesson" ? matchesDiscoverLesson(entry.item)
      : matchesDiscover(entry.item.title, entry.item.author, discoverLocalSourceKey(entry.item.source)));
}

function currentWorks() {
  return (library?.works ?? []).filter((work) => !work.historical);
}

function validateDiscoverPane() {
  const pane = discoverPane;
  if (!pane) return;
  const present = pane.kind === "feed" ? discovery?.articles.some((item) => item.itemId === pane.item.itemId)
      && !savedFeedItems().has(pane.item.itemId)
    : pane.kind === "lesson" ? library?.lessons.some((item) => !item.historical && item.id === pane.item.id && item.revision === pane.item.revision)
      : currentWorks().some((item) => item.id === pane.item.id && item.revision === pane.item.revision);
  if (!present || !matchesDiscoverEntry(pane)) {
    if (page === "discover") stopSpeech();
    discoverPane = undefined;
  }
}

function renderDiscoverCard(entry: DiscoverEntry) {
  const {item, kind} = entry;
  const selected = discoverPane !== undefined && discoverIdentity(discoverPane) === discoverIdentity(entry);
  const id = kind === "feed" ? item.itemId : item.id;
  const language = kind === "feed" ? item.language : item.target;
  const revision = kind === "feed" ? "" : `data-revision="${item.revision}"`;
  const preview = t("discover.preview_article", {title: item.title});
  const open = t("discover.open_article_named", {title: item.title});
  const direct = kind === "feed" ? `data-action="open-feed-article" data-feed-item="${escape(id)}" ${library!.canImportUrl ? "" : "disabled"}`
    : kind === "work" ? `data-action="work" data-work="${escape(id)}"` : `data-action="lesson" data-lesson="${escape(id)}"`;
  const feed = kind === "lesson" ? item.feed : undefined;
  const source = kind === "feed" ? nameOfDiscoverSource(item.sourceId)
    : feed?.sourceName ?? nameOfDiscoverSource(feed?.sourceId ?? discoverLocalSourceKey(item.source));
  const authorPrefix = kind === "feed" || !item.author ? "" : `${item.author}, `;
  const bylineSource = !feed && authorPrefix && source.startsWith(authorPrefix) ? source.slice(authorPrefix.length) : source;
  const meta = kind === "feed" ? discoverMetadata([source],
    discovery?.sources.find((source) => source.id === item.sourceId)?.difficulty, item.publishedAt)
    : discoverMetadata([item.author, bylineSource,
      t("portion.total_sentences", {count: item.sentenceCount}), ...discoverLength(kind, item)],
      kind === "lesson" ? feed?.difficulty ?? item.level : undefined, feed?.publishedAt);
  const opening = kind === "feed" ? undefined : discoverDetailsFor(kind, item)?.opening;
  const editable = kind === "lesson" && ["local-text", "local-file"].includes(item.source);
  const manageable = kind === "lesson" && library?.removedArticleCopies && ["local-url", "local-feed"].includes(item.source);
  return `<article class="card discover-card" data-selected="${selected}">
    <h2 lang="${escape(language)}">${escape(item.title)}</h2>${meta}
    ${opening ? `<p class="discover-card-opening" lang="${escape(language)}">${escape(opening)}</p>` : ""}
    <button type="button" class="discover-card-action discover-wide-action" data-action="discover-preview" aria-label="${escape(preview)}"
      aria-pressed="${selected}" data-preview-kind="${kind}" data-preview-id="${escape(id)}" ${revision}>${icon("chevron")}</button>
    <button type="button" class="discover-card-action discover-compact-action" ${direct} ${revision} aria-label="${escape(open)}">${icon("chevron")}</button>
    ${editable ? button("edit-local-article", t("import.article.edit"), `class="discover-card-edit" data-edit-lesson="${escape(id)}" ${revision}`) : ""}
    ${manageable ? button("offline-remove", t("discover.offline.manage"), `class="discover-card-edit" data-article="${escape(id)}" ${revision}
      data-study-focus="offline-manage:${escape(id)}" aria-haspopup="dialog" aria-label="${escape(t("discover.offline.manage_named", {title: item.title}))}"`) : ""}
  </article>`;
}

function renderRemovedCopy(item: RemovedArticleCopy) {
  const state = offlineDownloads.get(item.articleId);
  const pending = state === null;
  const source = item.feed?.sourceName ?? nameOfDiscoverSource(item.feed?.sourceId ?? item.source);
  return `<article class="card discover-card discover-removed-copy">
    <h2 lang="${escape(item.target)}">${escape(item.title)}</h2>
    ${discoverMetadata([item.author, source], item.feed?.difficulty, item.feed?.publishedAt)}
    <p role="status">${escape(t(pending ? "discover.offline.downloading" : "discover.offline.removed"))}</p>
    ${state ? `<p role="alert">${escape(t(state))}</p>` : ""}
    ${offersPublisherLink(state) ? `<a href="${escape(item.sourceUrl)}" target="_blank" rel="noreferrer">${escape(t("import.article.open_publisher"))}</a>` : ""}
    ${button("offline-download", t("discover.offline.download"), `class="discover-card-edit" data-article="${escape(item.articleId)}" data-revision="${item.revision}"
      data-study-focus="offline-download:${escape(item.articleId)}" aria-label="${escape(t("discover.offline.download_named", {title: item.title}))}" ${pending || !library!.canImportUrl ? "disabled" : ""}`)}
  </article>`;
}

function renderOfflineRemoval() {
  const current = offlineRemoval!;
  const {item, state} = current;
  const message = {checking: "draft.loading", ready: "discover.offline.confirm_body", protected: "discover.offline.protected",
    removing: "discover.offline.removing", failed: "discover.offline.remove_failed"}[state];
  return `<dialog class="cache-dialog" data-offline-confirm aria-labelledby="offline-heading">
    <h2 id="offline-heading">${escape(t("discover.offline.remove"))}</h2>
    <strong lang="${escape(item.target)}">${escape(item.title)}</strong>
    <p role="${state === "failed" ? "alert" : "status"}">${escape(t(message))}</p>
    <div class="settings-actions">
      ${button("offline-cancel", t(state === "protected" || state === "failed" ? "common.done" : "common.cancel"), `class="surface-button" autofocus ${state === "removing" ? "disabled" : ""}`)}
      ${state === "ready" || state === "removing" ? button("offline-confirm", t("discover.offline.remove"), `class="surface-button cache-danger" ${state === "removing" ? "disabled" : ""}`) : ""}
    </div></dialog>`;
}

async function openOfflineRemoval(id: string, revision: number, keyboard: boolean) {
  const item = library?.lessons.find((row) => row.id === id && row.revision === revision && !row.historical);
  if (!item || offlineRemoval) return;
  const current: OfflineRemoval = {item, state: "checking", keyboard};
  offlineRemoval = current;
  render();
  try {
    const status = await engine.offlineArticleCopyStatus({articleId: id, revision});
    current.state = status.removable ? "ready" : status.available ? "protected" : "failed";
  } catch (failure) {
    console.error(failure);
    current.state = "failed";
  }
  if (offlineRemoval === current && page === "discover") render();
}

function closeOfflineRemoval() {
  const current = offlineRemoval;
  if (!current || current.state === "removing") return;
  offlineRemoval = undefined;
  render();
  if (current.keyboard) focusStudyControl(`offline-manage:${current.item.id}`);
}

function revealOfflineControl(key: string) {
  if (focusStudyControl(key)) document.activeElement?.scrollIntoView({block: "nearest"});
}

async function confirmOfflineRemoval() {
  const current = offlineRemoval;
  if (current?.state !== "ready") return;
  current.state = "removing";
  render();
  const {id, revision} = current.item;
  try {
    await engine.removeOfflineArticleCopy({articleId: id, revision});
    const next = await engine.library();
    if (offlineRemoval !== current || page !== "discover") return;
    applyLibrary(next);
    offlineRemoval = undefined;
    validateDiscoverPane();
    render();
    if (current.keyboard) revealOfflineControl(`offline-download:${id}`);
  } catch (failure) {
    console.error(failure);
    current.state = (failure as {code?: string})?.code === "article_copy_retained" ? "protected" : "failed";
    if (offlineRemoval === current && page === "discover") render();
  }
}

async function downloadOfflineCopy(id: string, revision: number, keyboard: boolean) {
  if (offlineDownloads.get(id) === null) return;
  offlineDownloads.set(id, null);
  render();
  let recovered = false;
  try {
    await engine.recoverOfflineArticleCopy({articleId: id, revision});
    const next = await engine.library();
    offlineDownloads.delete(id);
    if (page !== "discover") return;
    applyLibrary(next);
    recovered = true;
    await loadDiscovery();
  } catch (failure) {
    console.error(failure);
    const code = (failure as {code?: string})?.code;
    if (!recovered) offlineDownloads.set(id, articleAccessMessage(code) ?? "discover.offline.download_failed");
  }
  if (page !== "discover") return;
  render();
  if (keyboard && (document.activeElement === document.body || document.activeElement === document.documentElement)) {
    revealOfflineControl(`${recovered ? "offline-manage" : "offline-download"}:${id}`);
  }
}

function renderDiscoverPane(pane: DiscoverPane) {
  const item = pane.item;
  const language = pane.kind === "feed" ? pane.item.language : pane.item.target;
  const title = `<h2 lang="${escape(language)}">${escape(item.title)}</h2>`;
  const openControl = 'class="primary" data-study-focus="discover-preview-open"';
  if (pane.kind === "feed") {
    const source = discovery?.sources.find((feed) => feed.id === pane.item.sourceId);
    return title + discoverMetadata([nameOfDiscoverSource(pane.item.sourceId)], source?.difficulty, pane.item.publishedAt)
      + button("open-feed-article", t("discover.open_article"),
        `${openControl} data-feed-item="${escape(pane.item.itemId)}" ${library!.canImportUrl ? "" : "disabled"}`);
  }
  const local = pane.item;
  const data = pane.data;
  const feed = pane.kind === "lesson" ? pane.item.feed : undefined;
  const details = [local.author, feed?.sourceName ?? nameOfDiscoverSource(feed?.sourceId ?? discoverLocalSourceKey(local.source)),
    t("portion.total_sentences", {count: data?.sentenceCount ?? local.sentenceCount})];
  details.push(...discoverLength(pane.kind, local, data?.characters));
  const summary = preferences.summary ? data?.summary : undefined;
  const readSummary = summary?.text.trim() && (data?.summaryAudio || hasLocalVoice(local.target));
  const chosen = references(preferences, local.target, supported(local.target));
  const resume = resumablePortionFor(local) !== undefined;
  return `${title}${discoverMetadata(details, pane.kind === "lesson" ? feed?.difficulty ?? pane.item.level : undefined, feed?.publishedAt)}
    ${data?.opening.length ? `<p class="discover-excerpt" lang="${escape(local.target)}">${escape(data.opening.join(local.target === "ja" ? "" : " "))}</p>` : ""}
    ${summary ? `<div class="discover-summary"><header class="panel-header"><h3>${escape(t("practice.summary.label"))}</h3>
      ${readSummary ? speaker("discover-speak-summary", t("a11y.read_summary")) : ""}</header>
      <p lang="${escape(local.target)}">${escape(summary.text)}</p>${chosen.map((tag) => summary.translations[tag]
      ? `<p lang="${escape(tag)}">${escape(summary.translations[tag])}</p>` : "").join("")}</div>` : ""}
    ${data ? "" : `<p role="status">${escape(t(pane.failed ? "discover.preview_unavailable" : "draft.loading"))}</p>`}
    ${pane.kind === "work" ? button("work", t(resume ? "practice.continue_practice" : "portion.choose"), `${openControl} data-work="${escape(local.id)}" data-revision="${local.revision}"`)
      : button("lesson", t(resume ? "practice.continue_practice" : "practice.begin"), `${openControl} data-lesson="${escape(local.id)}" data-revision="${local.revision}"`)}`;
}

async function selectDiscoverPreview(kind: string, id: string, revision?: number) {
  let next: DiscoverPane | undefined;
  if (kind === "feed") {
    const item = discovery?.articles.find((entry) => entry.itemId === id);
    if (item) next = {kind, item};
  } else if (kind === "lesson") {
    const item = library?.lessons.find((entry) => entry.id === id && entry.revision === revision);
    if (item && !item.historical) next = {kind, item};
  } else if (kind === "work") {
    const item = currentWorks().find((entry) => entry.id === id && entry.revision === revision);
    if (item) next = {kind, item};
  }
  if (!next || !matchesDiscoverEntry(next)) return;
  stopSpeech();
  discoverPane = discoverPane && discoverIdentity(discoverPane) === discoverIdentity(next) ? undefined : next;
  const results = app.querySelector("#library-results")!;
  results.innerHTML = renderDiscoverResults();
  const exact = next.kind === "feed" ? "" : `[data-revision="${next.item.revision}"]`;
  const control = results.querySelector<HTMLButtonElement>(`[data-preview-kind="${next.kind}"][data-preview-id="${CSS.escape(id)}"]${exact}`);
  control?.focus({preventScroll: true});
  control?.scrollIntoView({block: "nearest"});
  if (!discoverPane || next.kind === "feed") return;
  const pane = next;
  const {item} = pane;
  const track = library?.tracks.find((entry) => entry.target === item.target);
  if (!track) return;
  const refresh = () => {
    if (discoverPane !== pane || page !== "discover") return;
    const content = app.querySelector("#discover-preview-pane");
    if (!content) return;
    const focused = studyControlFocus();
    content.innerHTML = renderDiscoverPane(pane);
    restoreStudyControlFocus(focused);
  };
  try {
    pane.request = {trackId: track.id, articleId: item.id, revision: item.revision, kind: pane.kind};
    pane.data = await engine.discoverPreview(pane.request);
    refresh();
  } catch (failure) {
    console.error(failure);
    pane.failed = true;
    refresh();
  }
}

function preferredFeeds() {
  const sources = discovery?.language === preferences.target ? discovery.sources : [];
  return sources.filter((item) => item.enabled && (!discoverSource || discoverSource === item.id));
}

function savedFeedItems() {
  return new Set([...(library?.lessons ?? []), ...(library?.removedArticleCopies ?? [])]
    .flatMap(({feed}) => feed ? [feed.itemId] : []));
}

async function loadDiscovery() {
  const language = preferences.target;
  const request = ++discoveryRequest;
  const snapshot = feedSnapshotVersion;
  const {unit} = savedDailyTarget(language);
  const current = () => request === discoveryRequest && page === "discover" && language === preferences.target;
  const results = await Promise.all([engine.listFeeds(language),
    engine.listFeedArticles(language).then((articles) => ({articles}), (failure: unknown) => ({failure})),
    engine.listDiscoverDetails(language, unit, inputProfile(preferences, language)).catch((failure) => {
      console.error(failure);
      return [];
    }),
  ]).catch((failure: unknown) => {
    if (current()) throw failure;
    return undefined;
  });
  if (!results || !current()) return;
  const [sources, cache, details] = results;
  const state = discovery?.language === language ? discovery : undefined;
  const useCache = !state || (!state.refreshing && snapshot === feedSnapshotVersion);
  if (useCache && "failure" in cache) throw cache.failure;
  const detailMap = new Map(details.map((item) => [discoverRevisionKey(item.kind, item.articleId, item.revision), item]));
  if (state) {
    state.sources = sources;
    state.details = detailMap;
    if (useCache && "articles" in cache) state.articles = cache.articles;
  } else if ("articles" in cache) {
    discovery = {language, sources, articles: cache.articles, details: detailMap, refreshing: false, failed: 0};
  }
  if (!discoverSourceChoices().has(discoverSource)) discoverSource = "";
  validateDiscoverPane();
  render();
}

async function refreshDiscovery() {
  const state = discovery;
  if (!state || state.language !== preferences.target || state.refreshing || !library!.canImportUrl) return;
  const sources = preferredFeeds();
  state.failed = 0;
  state.refreshing = true;
  feedSnapshotVersion++;
  render();
  const current = () => discovery === state && page === "discover" && preferences.target === state.language;
  try {
    for (let i = 0; i < sources.length; i += 4) {
      const result = await engine.refreshFeeds(sources.slice(i, i + 4).map((item) => item.id));
      state.failed += result.statuses.filter((item) => item.error).length;
      if (!current()) return;
    }
    const articles = await engine.listFeedArticles(state.language);
    if (!current()) return;
    feedSnapshotVersion++;
    state.articles = articles;
    validateDiscoverPane();
  } catch (failure) {
    if (current()) throw failure;
  } finally {
    state.refreshing = false;
    if (current()) render();
  }
}

function discoverSourceChoices() {
  const available = new Set<string>([""]);
  for (const item of library!.lessons) if (item.target === preferences.target && !item.historical) {
    available.add(discoverFilterKey(item.feed?.sourceId ?? discoverLocalSourceKey(item.source)));
  }
  for (const work of currentWorks()) if (work.target === preferences.target) {
    available.add(discoverFilterKey(discoverLocalSourceKey(work.source)));
  }
  for (const item of library!.removedArticleCopies ?? []) if (item.target === preferences.target) {
    available.add(discoverFilterKey(item.feed?.sourceId ?? item.source));
  }
  for (const item of discovery?.sources ?? []) if (item.enabled && item.lang === preferences.target) available.add(item.id);
  return available;
}

function chooseDiscoverSource(sourceListScroll?: number) {
  if (discoverSourcePicker) return;
  const target = preferences.target;
  const dialog = document.createElement("dialog");
  dialog.className = "discover-filter-dialog";
  dialog.setAttribute("aria-labelledby", "discover-filter-heading");
  dialog.innerHTML = `<form method="dialog"><h2 id="discover-filter-heading">${escape(t("discover.filter_sources"))}</h2>
    <div class="discover-source-choices"></div>
    <div class="settings-actions">
      <button class="surface-button" value="cancel">${escape(t("common.cancel"))}</button>
      <button class="surface-button discover-manage-sources" value="manage"
        ${sourceListScroll === undefined ? "" : "autofocus"}>${escape(t("discover.manage_sources"))}</button>
    </div></form>`;
  const list = dialog.querySelector<HTMLElement>(".discover-source-choices")!;
  let renderedOptions = "";
  const picker = {dialog, update: () => {
    if (page !== "discover" || preferences.target !== target) {
      dialog.close();
      return;
    }
    const available = discoverSourceChoices();
    const current = available.has(discoverSource) ? discoverSource : "";
    const options = [...available].map((id) => `<button value="source:${escape(id)}" aria-pressed="${id === current}"
      ${!dialog.open && sourceListScroll === undefined && id === current ? "autofocus" : ""}>
      ${escape(nameOfDiscoverSource(id))}${id === current ? icon("check") : ""}</button>`).join("");
    if (renderedOptions === options) return;
    const active = document.activeElement;
    const focusedValue = active instanceof HTMLButtonElement && list.contains(active) ? active.value : undefined;
    const scroll = list.scrollTop;
    renderedOptions = options;
    list.innerHTML = options;
    list.scrollTop = scroll;
    if (focusedValue !== undefined) {
      const buttons = [...list.querySelectorAll("button")];
      (buttons.find((button) => button.value === focusedValue) ??
        list.querySelector<HTMLButtonElement>('[aria-pressed="true"]'))?.focus({preventScroll: true});
    }
  }};
  let savedScroll = sourceListScroll ?? 0;
  dialog.querySelector("form")!.addEventListener("submit", () => { savedScroll = list.scrollTop; });
  dialog.onclose = () => {
    discoverSourcePicker = undefined;
    dialog.remove();
    if (page !== "discover" || preferences.target !== target) return;
    if (dialog.returnValue === "manage") {
      void openFeedSettings(savedScroll).catch(report);
      return;
    }
    if (dialog.returnValue.startsWith("source:")) {
      discoverSource = dialog.returnValue.slice("source:".length);
      validateDiscoverPane();
      render();
    }
    app.querySelector<HTMLButtonElement>('[data-action="discover-filter"]')?.focus({preventScroll: true});
  };
  discoverSourcePicker = picker;
  picker.update();
  document.body.append(dialog);
  dialog.showModal();
  if (sourceListScroll !== undefined) list.scrollTop = sourceListScroll;
}

async function openFeedSettings(sourceListScroll?: number) {
  if (page === "discover") stopSpeech();
  const session = {returnPage: page, scroll: window.scrollY, sourceListScroll, feeds: [] as FeedSource[], loading: true};
  feedSettings = session;
  page = "feed-settings";
  window.scrollTo(0, 0);
  render();
  try {
    session.feeds = await engine.listFeeds();
  } finally {
    session.loading = false;
    if (feedSettings === session && page === "feed-settings") render();
  }
}

async function closeFeedSettings() {
  const previous = feedSettings;
  if (!previous) return;
  feedSettings = undefined;
  page = previous.returnPage;
  render();
  window.scrollTo(0, previous.scroll);
  if (previous.returnPage === "settings") {
    focusStudyControl("feed-settings");
  } else if (previous.returnPage === "discover") {
    const target = preferences.target;
    try {
      await loadDiscovery();
    } catch (failure) {
      report(failure);
    }
    if (page === "discover" && preferences.target === target) {
      chooseDiscoverSource(previous.sourceListScroll);
    }
  }
}

function openFeedEditor(id?: string) {
  const settings = feedSettings;
  if (!settings || settings.loading) return;
  const existing = settings.feeds.find((feed) => feed.id === id);
  if (id !== undefined && !existing) return;
  feedDraft = {
    id: existing?.id, name: existing?.name ?? "", url: existing?.url ?? "",
    language: existing?.lang ?? (settings.returnPage === "settings" ? settingsTarget : preferences.target),
    enabled: existing?.enabled ?? true, scroll: window.scrollY, saving: false, failed: false,
  };
  page = "feed-editor";
  render();
  window.scrollTo(0, 0);
  focusStudyControl("feed-name", {keyboard: false});
}

function closeFeedEditor() {
  const draft = feedDraft;
  if (!draft) return;
  feedDraft = undefined;
  page = "feed-settings";
  render();
  window.scrollTo(0, draft.scroll);
  if (focusStudyControl(draft.id ? `feed-edit:${draft.id}` : "feed-add") && !draft.id) {
    document.activeElement?.scrollIntoView({block: "nearest"});
  }
}

function renderFeeds() {
  const settings = feedSettings!;
  const back = backButton(feedDraft ? "feed-edit-back" : "feed-settings-back");
  if (feedDraft) {
    const {name, url, language, enabled, saving, failed} = feedDraft;
    return `<header class="page-header"><div class="title-line">${back}<h1>${escape(t("settings.feeds.edit"))}</h1></div></header>
      <form class="import-editor feed-editor" id="feed-editor" aria-busy="${saving}">
        <fieldset ${saving ? "disabled" : ""}>
          <label class="feed-field">${escape(t("settings.feeds.name"))}
            <input id="feed-name" data-study-focus="feed-name" maxlength="100" required value="${escape(name)}"></label>
          <label class="feed-field">${escape(t("settings.feeds.url"))}
            <input id="feed-url" type="url" maxlength="2048" required value="${escape(url)}"></label>
          ${languagePicker("feed-language", "language.learning_language", language, ["ja", "en", "ko"])}
          <label class="card setting-toggle"><span>${escape(t("settings.feeds.enabled"))}</span>
            <input type="checkbox" role="switch" id="feed-enabled" ${enabled ? "checked" : ""}></label>
        </fieldset>
        ${failed ? `<p role="alert">${escape(t("settings.feeds.invalid"))}</p>` : ""}
        <div class="settings-actions">
          ${button("feed-edit-back", t("common.cancel"), 'class="surface-button"')}
          <button type="submit" class="primary" data-study-focus="feed-save" ${saving ? "disabled" : ""}>${escape(t("common.save"))}</button>
        </div>
      </form>`;
  }
  return `<header class="page-header"><div class="title-line">${back}<h1>${escape(t("settings.news_sources"))}</h1></div></header>
    <div class="feed-manager">
      <div class="card feed-list" aria-busy="${settings.loading}">${settings.feeds.map((feed) =>
        `<button type="button" class="feed-row" data-action="feed-edit" data-feed-id="${escape(feed.id)}"
          data-study-focus="feed-edit:${escape(feed.id)}" aria-label="${escape(t("settings.feeds.edit_named", {name: feed.name}))}"
          aria-describedby="feed-state-${escape(feed.id)}">
          <strong>${escape(feed.name)}</strong><span id="feed-state-${escape(feed.id)}">
            ${escape(language(feed.lang))}${feed.enabled ? "" : ` · ${escape(t("settings.feeds.disabled"))}`}</span>${icon("chevron")}
        </button>`).join("")}</div>
      ${button("feed-edit", t("settings.feeds.add"), `class="surface-button feed-add" data-study-focus="feed-add" ${settings.loading ? "disabled" : ""}`)}
    </div>`;
}

async function saveFeed() {
  const draft = feedDraft;
  const settings = feedSettings;
  if (!draft || !settings || draft.saving) return;
  draft.saving = true;
  draft.failed = false;
  render();
  try {
    const {id, language, name, url, enabled} = draft;
    const saved = await engine.saveFeed({id, language, name: name.trim(), url: url.trim(), enabled});
    if (feedDraft !== draft) return;
    const index = settings.feeds.findIndex((feed) => feed.id === saved.id);
    if (index < 0) settings.feeds.push(saved);
    else settings.feeds[index] = saved;
    closeFeedEditor();
  } catch (failure) {
    console.error(failure);
    if (feedDraft === draft) {
      draft.failed = true;
      draft.saving = false;
      render();
      focusStudyControl("feed-save");
    }
  }
}

function completionDate(lessonId: string, revision: number) {
  return library?.completionDates?.find((record) => record.lessonId === lessonId && record.revision === revision)?.day;
}

function renderRecentPractice() {
  const days = library!.recentPractice?.filter((day) => day.language === preferences.target) ?? [];
  if (!days.length) return "";
  return `<section class="library-group" id="recent-practice"><h2>${escape(t("history.title"))}</h2>
    <div class="card lesson-list">${days.map((day) => `<div class="lesson-row">
      <div><strong><time datetime="${escape(day.day)}">${escape(day.day)}</time></strong>
      <span>${escape(t("history.practiced", {count: day.passages}))} · ${escape(t("history.completed", {count: day.completed}))}</span></div>
    </div>`).join("")}</div></section>`;
}

function archivedScope(session: PracticeSession) {
  const revision = t("history.archive.revision", {revision: session.revision});
  const range = session.range && portionRangeLabel(session.range);
  return range ? [revision, range].join(" \u00b7 ") : revision;
}

function archivedTitle(session: PracticeSession) {
  return session.title || findLibraryRevision(session.articleId, session.revision)?.title;
}

function archiveStatus(session: PracticeSession) {
  return t(session.status === "completed" ? "draft.complete" : "history.archive.unfinished");
}

function archiveDate(session: PracticeSession) {
  if (session.archivedAt === undefined) return;
  const date = new Date(session.archivedAt);
  if (!Number.isNaN(date.getTime())) return date.toISOString();
}

function archiveTime(date: string) {
  return date.slice(0, -5).replace("T", " ") + " UTC";
}

function renderArchivedPractice() {
  if (!library?.canReviewArchivedPractice) return "";
  const list = archiveList?.language === preferences.target ? archiveList : undefined;
  const toggle = button("archive-toggle", t(list ? "history.archive.hide" : "history.archive.show"),
    `class="surface-button" aria-expanded="${!!list}" aria-controls="archived-practice-list"`);
  return `<section class="library-group" id="archived-practice" aria-labelledby="archived-practice-title">
    <div class="section-header"><h2 id="archived-practice-title">${escape(t("history.archive.title"))}</h2>${toggle}</div>
    <div class="archive-content" id="archived-practice-list" ${list ? "" : "hidden"}>${list ? `
      ${list.sessions.length ? `<div class="card lesson-list">${list.sessions.map((session) => {
        const date = archiveDate(session);
        const title = archivedTitle(session) ?? t("history.archive.unavailable");
        const detailId = `archive-detail-${escape(session.id)}`;
        return `<div class="lesson-row"><div><strong lang="${escape(list.language)}">${escape(title)}</strong>
          <span id="${detailId}">${escape(archivedScope(session))} \u00b7 ${escape(archiveStatus(session))}
            ${date ? `<br><time datetime="${date}">${archiveTime(date)}</time>` : ""}</span></div>
          ${button("archive-open", t("review.open"), `data-session="${escape(session.id)}" data-study-focus="archive:${escape(session.id)}"
            aria-label="${escape(t("history.archive.action", {title}))}" aria-describedby="${detailId}" ${list.opening ? "disabled" : ""}`)}
          </div>`;
      }).join("")}</div>` : ""}
      ${list.loading || list.opening ? `<p role="status">${escape(t("draft.loading"))}</p>` : ""}
      ${list.failure ? `<p role="alert">${escape(t(list.failure === "open" ? "history.archive.unavailable" : "history.archive.failed"))}</p>` : ""}
      ${list.failure === "list" ? button("archive-more", t("draft.reload"), 'class="surface-button"') :
        list.nextCursor && !list.loading ? button("archive-more", t("history.archive.load_more"), 'class="surface-button"') : ""}
      ${!list.sessions.length && !list.loading && !list.nextCursor && !list.failure ? `<p>${escape(t("history.archive.empty"))}</p>` : ""}
    ` : ""}</div></section>`;
}

async function loadArchivedPractice(list: ArchivedPracticeList) {
  if (list.loading || list.opening) return;
  const paging = document.activeElement?.getAttribute("data-action") === "archive-more";
  const previousCount = list.sessions.length;
  list.loading = true;
  list.failure = undefined;
  render();
  try {
    const {sessions, nextCursor} = await engine.listPracticeSessions({
      language: list.language, current: false, limit: 20, cursor: list.nextCursor,
    });
    const saved = new Set(list.sessions.map((session) => session.id));
    list.sessions.push(...sessions.filter((session) => archivedTitle(session) && !saved.has(session.id)));
    list.nextCursor = nextCursor;
  } catch (failure) {
    console.error(failure);
    list.failure = "list";
  } finally {
    list.loading = false;
    if (archiveList === list && page === "practice" && !selection) {
      const canRestoreFocus = document.activeElement === document.body || document.activeElement?.closest("#archived-practice");
      render();
      if (canRestoreFocus) {
        const next = list.sessions[previousCount];
        const control = paging && next ? `[data-session="${CSS.escape(next.id)}"]`
          : paging && (list.failure || list.nextCursor) ? '[data-action="archive-more"]' : '[data-action="archive-toggle"]';
        app.querySelector<HTMLButtonElement>(control)?.focus({preventScroll: true});
      }
    }
  }
}

function renderDiscoverResults() {
  const lessons = library!.lessons.map((item) => ({kind: "lesson" as const, item})).filter(matchesDiscoverEntry);
  const works: DiscoverEntry[] = currentWorks().map((item) => ({kind: "work", item}));
  const savedItems = savedFeedItems();
  const feeds: DiscoverEntry[] = discovery?.language === preferences.target
    ? discovery.articles.filter((item) => !savedItems.has(item.itemId)).map((item) => ({kind: "feed", item})) : [];
  const removed = (library!.removedArticleCopies ?? []).filter((item) => item.target === preferences.target &&
    matchesDiscover(item.title, item.author, item.feed?.sourceId ?? item.source, item.feed?.sourceName,
      item.sourceUrls ?? item.sourceUrl));
  const saved = [...lessons, ...removed.filter((item) => item.importOrder !== undefined).map((item) =>
    ({kind: "removed" as const, item}))];
  // Bundled lessons precede local imports. A removed copy retains its import order.
  const order = (item: LessonSummary | RemovedArticleCopy) => item.importOrder ?? Number.MAX_SAFE_INTEGER;
  saved.sort((first, second) => order(second.item) - order(first.item));
  const passages = [
    ...saved.map((entry) => entry.kind === "removed" ? renderRemovedCopy(entry.item) : renderDiscoverCard(entry)),
    ...feeds.filter(matchesDiscoverEntry).map(renderDiscoverCard),
    ...removed.filter((item) => item.importOrder === undefined).map(renderRemovedCopy),
  ];
  const longWorks = works.filter(matchesDiscoverEntry);
  const cards = (entries: DiscoverEntry[]) => `<div class="discover-card-grid">${entries.map(renderDiscoverCard).join("")}</div>`;
  const preview = discoverPane ? `<aside class="card discover-preview-pane" id="discover-preview-pane"
    aria-label="${escape(t("discover.preview"))}">${renderDiscoverPane(discoverPane)}</aside>` : "";
  return `<div class="discover-workspace${preview ? " has-preview" : ""}"><div class="discover-results">
    ${passages.length ? `<div class="discover-card-grid">${passages.join("")}</div>` : ""}
    ${longWorks.length ? `<section class="library-group"><h2>${escape(t("portion.long_works"))}</h2>${cards(longWorks)}</section>` : ""}
    ${passages.length || longWorks.length ? "" : `<p>${escape(t("discover.empty"))}</p>`}
  </div>${preview}</div>${offlineRemoval ? renderOfflineRemoval() : ""}`;
}

function hasStartedPractice(checkpoint: Checkpoint) {
  return checkpoint.sequence > 0 || Boolean(checkpoint.sessionId);
}

function renderLibraryGroups(discover: boolean) {
  if (discover) return renderDiscoverResults();
  const lessons = library!.lessons.filter((lesson) => lesson.target === preferences.target);
  const works = currentWorks().filter((work) => work.target === preferences.target);
  const history = (library!.completedPortions ?? []).flatMap((item) => {
    const work = findPortionWork(item);
    return work?.target === preferences.target ? [{item, work}] : [];
  });
  const resumed = (library!.resumablePortions ?? []).flatMap((item) => {
    const work = findPortionWork(item);
    return work?.target === preferences.target ? [{item, work}] : [];
  });
  const groups = [
    ["practice.continue_study", lessons.filter((lesson) => hasStartedPractice(lesson.checkpoint) && !lesson.checkpoint.complete)],
    ["practice.studied_articles", lessons.filter((lesson) => lesson.checkpoint.complete)],
    ["draft.available_passages", lessons.filter((lesson) => !hasStartedPractice(lesson.checkpoint) && !lesson.checkpoint.complete && !resumablePortionFor(lesson))],
  ] as const;
  return `<div class="library-groups">${groups.filter(([label, items]) =>
    items.length > 0 || label === "practice.continue_study" && resumed.length > 0).map(([label, items]) =>
      `<section class="library-group">${label ? `<h2>${escape(t(label))}</h2>` : ""}<div class="card lesson-list">${items.map((lesson) => {
        const resume = hasStartedPractice(lesson.checkpoint) && !lesson.checkpoint.complete;
        const key = resume ? "practice.continue_practice" :
          lesson.checkpoint.complete ? "review.open" :
          lesson.hasPortions ? "portion.choose" : "review.open_article_overview";
        const date = label === "practice.studied_articles" ? completionDate(lesson.id, lesson.revision) : undefined;
        const detail = resume ? t("draft.sentence_counter", {current: lesson.checkpoint.sentence + 1, total: lesson.sentenceCount}) : lesson.author;
        const revision = lesson.historical ? t("import.article.earlier_revision", {revision: lesson.revision}) : "";
        const actionLabel = t(key);
        const accessibleLabel = [actionLabel, lesson.title, revision].filter(Boolean).join(", ");
        const address = `data-lesson="${escape(lesson.id)}" data-revision="${lesson.revision}"`;
        const reviewFocus = lesson.checkpoint.complete ? `data-study-focus="${escape(lessonReviewFocusKey(lesson.id, lesson.revision))}"` : "";
        const editable = !lesson.historical && ["local-text", "local-file"].includes(lesson.source);
        return `<div class="lesson-row"><div><strong lang="${escape(lesson.target)}">${escape(lesson.title)}</strong>
        <span>${escape([detail, date, revision].filter(Boolean).join(" · "))}</span></div>
        <div class="study-library-actions">
          ${editable ? button("edit-local-article", t("import.article.edit"), address.replace("data-lesson", "data-edit-lesson")) : ""}
          ${button("lesson", actionLabel, `${address} ${reviewFocus} class="${resume ? "primary" : ""}" aria-label="${escape(accessibleLabel)}"`)}
        </div></div>`;
      }).join("")}${label === "practice.continue_study" ? resumed.map(({item, work}) => {
        const range = portionRangeLabel(item.range);
        const count = item.range.end - item.range.start;
        const progress = count > 1 ? t("draft.sentence_counter", {current: item.checkpoint.sentence + 1, total: count}) : "";
        const earlier = work.historical ? t("import.article.earlier_revision", {revision: work.revision}) : "";
        return `<div class="lesson-row"><div><strong lang="${escape(work.target)}">${escape(work.title)}</strong>
          <span>${escape([item.chapter, range, progress, earlier].filter(Boolean).join(" \u00b7 "))}</span></div>
          ${button("resume-portion", t("practice.continue_practice"), `class="primary" data-portion="${escape(item.lessonId)}"
            data-revision="${item.revision}" aria-label="${escape(t("portion.resume_range", {title: work.title, range}))}"`)}</div>`;
      }).join("") : ""}</div></section>`).join("")}
    ${history.length ? `<section class="library-group"><h2>${escape(t("review.completed_portions"))}</h2>
      <div class="card lesson-list">${history.map(({item, work}) => {
        const earlier = work.historical ? t("import.article.earlier_revision", {revision: work.revision}) : "";
        return `<div class="lesson-row"><div>
        <strong lang="${escape(work.target)}">${escape(work.title)}</strong>
        <span>${escape([portionRangeLabel(item.range), completionDate(item.lessonId, item.revision), earlier].filter(Boolean).join(" \u00b7 "))}</span></div>
        ${button("review-completed-portion", t("review.open"), `data-portion="${escape(item.lessonId)}" data-revision="${item.revision}"
          aria-label="${escape(t("portion.review_range", {title: work.title, range: portionRangeLabel(item.range)}))}"
          data-study-focus="${escape(completedPortionFocusKey(item))}"`)}
      </div>`;
      }).join("")}</div></section>` : ""}
    ${renderRecentPractice() + renderArchivedPractice()}
    ${works.length ? `<section class="library-group"><h2>${escape(t("portion.long_works"))}</h2>
      <div class="card lesson-list">${works.map((work) => {
      const resume = resumablePortionFor(work) !== undefined;
      return `<div class="lesson-row"><div>
      <strong lang="${escape(work.target)}">${escape(work.title)}</strong><span>${escape(work.author)} · ${escape(t("portion.total_sentences", {count: work.sentenceCount}))}</span></div>
      ${button("work", t(resume ? "practice.continue_practice" : "portion.choose"), `data-work="${escape(work.id)}" data-revision="${work.revision}"
        aria-label="${escape(t(resume ? "portion.resume_work" : "portion.open_work", {title: work.title}))}"`)}</div>`;
    }).join("")}</div></section>` : ""}
    ${button("nav-discover", t("practice.discover_articles"), 'class="surface-button"')}</div>`;
}

function renderImport() {
  const draft = importDraft!;
  const publisherUrl = offersPublisherLink(draft.error) ? discoverUrl(draft.url) : undefined;
  const language = draft.edit ? "" : languagePicker("import-language", "language.learning_language", draft.language, learningLanguages());
  const modes = [["text", "import.article.paste_text"], ["file", "import.article.local_file"]];
  if (library!.canImportUrl) modes.push(["url", "import.article.url"]);
  return `<header class="page-header"><div class="title-line">${backButton("cancel-import", "common.back", "article-import-back", draft.loading)}<h1>${escape(t(draft.edit ? "import.article.edit" : "import.article.title"))}</h1></div></header>
    <form class="import-editor" id="article-import" aria-busy="${draft.loading}">
      ${draft.edit ? `<p>${escape(t("import.article.edit_help"))}</p>` : `<div class="import-modes">
        ${modes.map(([mode, label]) =>
          button(`import-${mode}`, t(label), `aria-pressed="${draft.mode === mode}" data-study-focus="article-import-${mode}" ${draft.loading ? "disabled" : ""}`)).join("")}
      </div>`}
      <fieldset ${draft.loading ? "disabled" : ""}>
        ${draft.mode === "text" ? `<div class="import-field"><label for="import-title">${escape(t("import.article.article_title"))}</label>
          <input id="import-title" type="text" maxlength="160" value="${escape(draft.title)}">
          </div><div class="import-field"><label for="import-text">${escape(t("import.article.original"))}</label>
          <textarea id="import-text" rows="7" required>${escape(draft.text)}</textarea></div>${language}`
          : draft.mode === "url" ? `<div class="import-field"><label for="import-url">${escape(t("import.article.url"))}</label>
            <input id="import-url" type="url" value="${escape(draft.url)}" maxlength="2048" required>
          </div>${language}` : `${language}<div class="card article-import-file">
            <strong>${escape(t("import.article.local_file"))}</strong>
            <p id="import-filename">${escape(draft.file?.name ?? t("import.article.allowed_file_types"))}</p>
            ${button("choose-import-file", t("import.article.choose_article_file"), 'class="surface-button" data-study-focus="article-import-file-chooser"')}
            <input id="import-file" type="file" hidden accept=".txt,.md,.markdown,.epub,text/plain,text/markdown,application/epub+zip">
            ${draft.epub ? `${draft.epub.title ? `<p>${escape(draft.epub.title)}</p>` : ""}
              <div class="import-field"><label for="import-chapter">${escape(t("import.article.epub_chapter"))}</label>
              <select id="import-chapter" data-study-focus="article-import-chapter" required>
                <option value="" disabled ${draft.chapter === undefined ? "selected" : ""}>${escape(t("import.article.choose_chapter"))}</option>
                ${draft.epub.chapters.map(({label}, index) => `<option value="${index}" ${index === draft.chapter ? "selected" : ""}>${escape(label)}</option>`).join("")}
              </select></div>` : ""}
          </div>`}
      </fieldset>
      <p id="import-error" ${draft.error ? "" : "hidden"} role="alert">${draft.error ? escape(t(draft.error)) : ""}</p>
      ${publisherUrl ? `<a id="import-publisher" href="${escape(publisherUrl)}" target="_blank" rel="noreferrer">${escape(t("import.article.open_publisher"))}</a>` : ""}
      <div class="settings-actions">
        ${button("cancel-import", t("common.cancel"), `class="surface-button" ${draft.loading ? "disabled" : ""}`)}
        <button type="submit" class="primary" data-study-focus="article-import-submit" ${draft.loading || !articleImportReady(draft) ? "disabled" : ""}>
          ${escape(t(draft.loading ? "draft.loading" : draft.edit ? "import.article.save_revision" : draft.mode === "url" ? "import.article.fetch" : "import.article.title"))}</button>
      </div>
    </form>`;
}

function articleImportReady(draft: ArticleImportDraft) {
  if (draft.mode === "file") return !!draft.file && (!draft.epub || draft.chapter !== undefined);
  return (draft.mode === "text" ? draft.text : draft.url).trim().length > 0;
}

function refreshArticleImportControls(draft: ArticleImportDraft) {
  app.querySelector<HTMLElement>("#import-error")!.hidden = !draft.error;
  app.querySelector("#import-publisher")?.remove();
  app.querySelector<HTMLButtonElement>("#article-import button[type=submit]")!.disabled =
    draft.loading || !articleImportReady(draft);
}

function nextRequestId() {
  // The standalone shell can use an origin without SubtleCrypto.
  return [...crypto.getRandomValues(new Uint32Array(4))].map((value) => value.toString(16).padStart(8, "0")).join("");
}

function openImport(mode: "text" | "url", source: LibraryArticleSource, keyboard: boolean, url = "", feed?: FeedSelection) {
  stopSpeech();
  const caller = {page, scroll: window.scrollY, source, keyboard};
  importDraft = {requestId: nextRequestId(), mode, language: preferences.target, title: "", text: "", url, feed, caller, loading: false};
  page = "import";
  window.scrollTo(0, 0);
  render();
  if (keyboard) focusStudyControl("article-import-back");
}

async function editLocalArticle(id: string, revision: number, keyboard: boolean) {
  const returnPage = page;
  const currentLibrary = library;
  const navigation = libraryNavigation;
  const caller = {page: returnPage, scroll: window.scrollY, keyboard,
    source: {selector: articleEditSelector(id, revision), fallbackSelector: returnPage === "discover" ? "#discover-query" : "#learning-select"}};
  const loaded = await engine.loadArticle(id, revision);
  if (page !== returnPage || library !== currentLibrary || libraryNavigation !== navigation) return;
  if (page === "discover") stopSpeech();
  importDraft = {
    requestId: nextRequestId(), mode: "text", language: loaded.lesson.target,
    title: loaded.lesson.title, text: loaded.body, url: "", loading: false,
    edit: {articleId: id, expectedRevision: revision}, caller,
  };
  page = "import";
  window.scrollTo(0, 0);
  render();
  if (keyboard) focusStudyControl("article-import-back");
}

function articleEditSelector(id: string, revision: number) {
  return `[data-edit-lesson="${CSS.escape(id)}"][data-revision="${revision}"]`;
}

function cancelArticleImport(keyboard: boolean) {
  const draft = importDraft;
  if (!draft || draft.loading) return;
  importDraft = undefined;
  page = draft.caller.page;
  render();
  window.scrollTo(0, draft.caller.scroll);
  restoreLibraryArticleSource(draft.caller.source, keyboard || draft.caller.keyboard);
}

async function prepareImportFile(file: File) {
  const draft = importDraft;
  if (!draft || draft.loading || draft.mode !== "file") return;
  draft.error = undefined;
  let epub: EpubBook | undefined;
  if (/\.epub$/i.test(file.name)) {
    draft.loading = true;
    render();
    try {
      if (file.size > window.typologueEpub.maxArchiveBytes) {
        draft.error = "import.article.epub_too_large";
      } else {
        epub = await window.typologueEpub.open(file);
      }
    } catch (failure) {
      console.error(failure);
      draft.error = "import.article.epub_unreadable";
    } finally {
      draft.loading = false;
    }
  } else if (!/\.(txt|md|markdown)$/i.test(file.name)) {
    draft.error = "import.article.invalid_file";
  } else if (file.size > 16 * 1024) {
    draft.error = "import.article.too_large";
  }
  if (importDraft !== draft || page !== "import") return;
  if (!draft.error) {
    draft.file = file;
    draft.epub = epub;
    draft.chapter = undefined;
    draft.requestId = nextRequestId();
  }
  render();
  focusStudyControl(epub ? "article-import-chapter" : "article-import-file-chooser", {keyboard: false});
}

async function submitImport(keyboard: boolean) {
  const draft = importDraft;
  if (!draft || draft.loading || !articleImportReady(draft)) return;
  draft.error = undefined;
  const contentLimit = 16 * 1024;
  if (draft.mode === "text" && new TextEncoder().encode(draft.text).length > contentLimit) {
    draft.error = "import.article.too_large";
    render();
    focusStudyControl("article-import-submit", {keyboard});
    return;
  }
  draft.loading = true;
  render();
  try {
    let source: ArticleSource = {kind: "text", text: draft.text};
    if (draft.mode === "url") {
      source = draft.feed ? {kind: "feed", ...draft.feed} : {kind: "url", url: draft.url.trim()};
    }
    if (draft.mode === "file" && draft.file) {
      if (draft.epub && draft.chapter !== undefined) {
        const {path, publishedTitle} = draft.epub.chapters[draft.chapter];
        source = {kind: "epub", name: draft.file.name, chapter: path, xhtml: await draft.epub.chapter(draft.chapter),
          chapterTitle: publishedTitle, publicationAuthor: draft.epub.author || undefined};
      } else {
        const bytes = new Uint8Array(await draft.file.arrayBuffer());
        source = {kind: "file", name: draft.file.name, base64: btoa(String.fromCharCode(...bytes))};
      }
    }
    if (importDraft !== draft) return;
    const imported = await engine.importArticle({
      requestId: draft.requestId, language: draft.language, title: draft.mode === "text" ? draft.title : undefined, source, edit: draft.edit,
    });
    if (importDraft !== draft) return;
    const refreshed = await engine.library();
    if (importDraft !== draft) return;
    leaveStudy();
    importDraft = undefined;
    preferences.target = draft.language;
    applyLibrary(refreshed);
    savePreferences(preferences);
    page = origin = draft.caller.page;
    libraryScroll = draft.caller.scroll;
    libraryOverviewSource = draft.caller.source;
    const saved = refreshed.lessons.find(({id, revision}) => id === imported.selection.lessonId && revision === imported.revision);
    const queryUrl = discoverUrl(discoverQuery);
    if (page === "discover" && queryUrl && saved && matchesPublicUrl(queryUrl, saved.sourceUrls)) {
      const sourceId = discoverFilterKey(saved.feed?.sourceId ?? saved.source);
      if (discoverSource && discoverSource !== sourceId) discoverSource = "";
      libraryOverviewSource = {selector: "#discover-query"};
    }
    if (saved && draft.edit) {
      libraryOverviewSource = {...draft.caller.source, selector: articleEditSelector(saved.id, saved.revision)};
    } else if (saved && draft.feed && page === "discover") {
      libraryOverviewSource = {...libraryArticleSource(undefined, "lesson", saved.id, saved.revision), fallbackSelector: "#discover-query"};
    }
    validateDiscoverPane();
    window.scrollTo(0, 0);
    await openLesson(imported.selection.lessonId, imported.revision, keyboard || draft.caller.keyboard);
  } catch (failure) {
    console.error(failure);
    if (importDraft === draft) {
      const code = (failure as {code?: string})?.code;
      draft.error = code === "revision_changed" ? "import.article.revision_conflict"
        : code === "article_offline_copy_removed" ? "discover.offline.removed"
          : articleAccessMessage(code) ?? (draft.mode === "url" ? "import.article.url_error" : "import.article.invalid");
      draft.loading = false;
      render();
      focusStudyControl("article-import-submit", {keyboard});
    } else if (page === "discover" && !selection) report(failure);
  }
}

function portionWindowState(data: WorkPreview) {
  const {sentences, range, work} = data;
  const first = sentences[0]?.index ?? 0;
  const after = (sentences[sentences.length - 1]?.index ?? first - 1) + 1;
  const chapters = data.chapters?.filter((chapter) => chapter.title) ?? [];
  return {first, after, previous: Math.max(0, first - sentences.length), chapters,
    visibleChapter: chapters.filter((chapter) => chapter.start <= first).slice(-1)[0]?.start,
    canSelectWindow: sentences.length > 0 && (range.start === range.end || first >= range.end || after <= range.start),
    canGoBack: first > 0, canGoForward: after < work.sentenceCount};
}

function renderPortionSentences(data: WorkPreview, current: PortionPreview) {
  const {work, range, sentences} = data;
  const reference = current.bilingual;
  const versions = reference ? current.versions?.get(reference) : undefined;
  const valid = range.start < range.end;
  const handle = (edge: Boundary) => `<div class="portion-handle portion-handle-${edge}" data-portion-handle="${edge}"
    role="slider" tabindex="${current.loading ? -1 : 0}" aria-label="${escape(t(`portion.drag_${edge}`))}" aria-orientation="vertical"
    aria-valuenow="${edge === "start" ? range.start + 1 : range.end}" aria-valuemin="${edge === "start" ? 1 : range.start + 1}"
    aria-valuemax="${edge === "start" ? range.end : work.sentenceCount}"><span>${escape(t(`portion.${edge}`))}</span></div>`;
  const disposition = {typed: "", skipped: "portion.sentence_skipped", automatic: "portion.sentence_automatic",
    unknown: "portion.sentence_coverage_unknown"};
  return sentences.map((sentence, index) => {
    const selected = sentence.index >= range.start && sentence.index < range.end;
    const status = sentence.coverage ? sentenceCoverage(disposition[sentence.coverage]) : "";
    const select = sentence.coverage === "skipped" && !selected
      ? button("portion-select-sentence", t("portion.select_sentence"),
        `class="surface-button" data-index="${sentence.index}" aria-label="${escape(t("portion.select_sentence_number", {number: sentence.index + 1}))}" ${current.loading ? "disabled" : ""}`) : "";
    return `${sentence.chapter && sentence.chapter !== sentences[index - 1]?.chapter ? `<h3 lang="${escape(work.target)}">${escape(sentence.chapter)}</h3>` : ""}
    <div class="portion-sentence ${selected ? "selected" : ""} ${valid && sentence.index === range.start ? "range-first" : ""} ${valid && sentence.index + 1 === range.end ? "range-last" : ""} ${sentence.paragraphEnd ? "paragraph-end" : ""}" data-sentence="${sentence.index}">
      ${valid && sentence.index === range.start ? handle("start") : ""}
      <div><p lang="${escape(work.target)}">${escape(sentence.text)}</p>
        ${select ? `<div class="portion-skipped-action">${status}${select}</div>` : status}</div>
      ${reference ? `<div class="portion-language-text" data-portion-translation="${sentence.index}">${translationText(reference, versions?.get(sentence.index), false)}</div>` : ""}
      ${valid && sentence.index + 1 === range.end ? handle("end") : ""}</div>`;
  }).join("");
}

function sentenceCoverage(key: string) {
  return key ? `<span class="sentence-coverage">${escape(t(key))}</span>` : "";
}

function portionProgress(data: WorkPreview) {
  const {coveredSentences: covered, typedSentences: typed, unknownCoveredSentences: unknown = 0} = data;
  const total = data.work.sentenceCount;
  const label = typed === undefined || typed === covered
    ? t("portion.covered_sentences", {count: covered, total})
    : t("portion.coverage_detail", {typed, covered, total});
  return {label, unknown: unknown ? t("portion.coverage_unknown", {count: unknown}) : ""};
}

function renderPortion() {
  const header = `<header class="page-header"><div class="title-line">${backButton("portion-back", "common.back", "portion-back")}<h1>${escape(t("portion.choose"))}</h1></div></header>`;
  const current = portion;
  const data = current?.data;
  if (!data) return header + (current?.loading ? `<p role="status">${escape(t("draft.loading"))}</p>` : "");
  const {work, range, targetQuantity, targetUnit, preferOver, finished} = data;
  const languages = previewLanguages();
  const reference = current.bilingual;
  const valid = range.start < range.end;
  const unavailable = current.loading ? "disabled" : "";
  const progress = portionProgress(data);
  const {first, after, previous, chapters, visibleChapter, canSelectWindow, canGoBack, canGoForward} = portionWindowState(data);
  const boundary = (edge: keyof WorkRange, step: number, enabled: boolean) => {
    const name = t(`portion.${edge}_${step < 0 ? "earlier" : "later"}`);
    return iconAction("portion-adjust", step < 0 ? "remove" : "add", name,
      `title="${escape(name)}" data-edge="${edge}" data-step="${step}" ${enabled ? unavailable : "disabled"}`);
  };
  const boundaryGroup = (edge: keyof WorkRange, earlier: boolean, later: boolean) =>
    `<div class="portion-boundary"><strong>${escape(t(`portion.${edge}`))}</strong>${boundary(edge, -1, earlier)}${boundary(edge, 1, later)}</div>`;
  return `${header}<div class="portion-preview" data-work="${escape(work.id)}" data-start="${range.start}" data-end="${range.end}" data-resume="${data.resume}" aria-busy="${current.loading}">
    <div class="portion-intro"><div class="overview-title"><h2 lang="${escape(work.target)}">${escape(work.title)}</h2>
      <p>${[escape(work.author), articleAttribution(work)].filter(Boolean).join(" · ")}</p></div>
    ${languages.length ? `<div class="portion-language-controls">
      <div class="portion-language-modes">
        ${button("portion-monolingual", t("portion.single_language"), `aria-pressed="${!reference}" ${unavailable}`)}
        ${button("portion-bilingual", t("portion.bilingual"), `data-study-focus="portion-bilingual" aria-pressed="${!!reference}" ${unavailable}`)}
      </div>
      ${reference ? `<button type="button" class="surface-button portion-reference-picker" data-action="portion-language"
        data-study-focus="portion-language" aria-label="${escape(t("portion.choose_translation_language"))}" aria-haspopup="dialog" ${unavailable}>
        ${escape(language(reference))}${icon("expandMore")}</button>` : ""}
      ${reference ? button("portion-resources", t("portion.translation_resources"), `class="surface-button" ${hasUnavailablePortionTranslation(current) ? "" : "hidden"}`) : ""}
    </div>` : `<div class="portion-language-controls">${button("portion-references", t("portion.configure_references"), `data-study-focus="portion-references" class="surface-button" ${unavailable}`)}</div>`}
    </div>
    <div class="portion-settings">
      <label class="select-control" for="portion-target"><span>${escape(t(`portion.target_${targetUnit}`))}</span>
        <input type="number" id="portion-target" data-study-focus="portion-target" min="1" max="10000" value="${targetQuantity}" ${unavailable}></label>
      ${toggle("portion-prefer-over", "settings.daily.prefer_over_target", preferOver, current.loading, "switch")}
      ${chapters.length > 1 ? `<label class="select-control" for="portion-chapter"><span>${escape(t("portion.chapter"))}</span>
        <select id="portion-chapter" data-study-focus="portion-chapter" ${unavailable}>${chapters.map((chapter) => `<option value="${chapter.start}" ${chapter.start === visibleChapter ? "selected" : ""}>${escape(chapter.title!)}</option>`).join("")}</select></label>` : ""}
    </div>
    ${reference ? `<div class="portion-column-languages" aria-hidden="true"><span>${escape(language(work.target))}</span><span>${escape(language(reference))}</span></div>` : ""}
    <section class="card portion-sheet${reference ? " bilingual" : ""}" tabindex="0" data-study-focus="portion-sheet"
      aria-label="${escape(t("portion.preview_navigation"))}">${renderPortionSentences(data, current)}</section>
    <div class="portion-boundaries">
      ${valid ? boundaryGroup("start", range.start > 0, range.start + 1 < range.end) : ""}
      ${valid ? boundaryGroup("end", range.end > range.start + 1, range.end < work.sentenceCount) : ""}
      ${button("portion-use-window", t("portion.select_window_start"), `class="surface-button" data-window="${first}" ${canSelectWindow ? "" : "hidden"} ${unavailable}`)}
    </div>
    <div class="card portion-footer"><div class="portion-range-status" role="status">
      ${valid ? `<strong>${escape(portionRangeLabel(range))}</strong>
        <span>${escape(countText({unit: targetUnit, quantity: data[targetUnit]}))}</span>
        ${data.estimate ? `<span>${escape(estimateText(data.estimate))}</span>` : ""}`
        : `<strong>${escape(t("portion.work_complete"))}</strong>`}
      <span data-portion-covered>${escape(progress.label)}</span>
      <span data-portion-unknown ${progress.unknown ? "" : "hidden"}>${escape(progress.unknown)}</span>
      ${current.progressRefreshed ? `<span class="portion-progress-refresh">${escape(t("portion.progress_refreshed"))}</span>` : ""}
    </div><div class="portion-footer-actions">
      ${button("portion-restore", t("portion.restore_suggestion"), `class="surface-button" ${valid ? unavailable : "disabled"}`)}
      ${button("portion-begin", t(data.resume ? "practice.continue_practice" : "portion.begin_study"), `class="primary" data-study-focus="portion-begin" ${!valid || finished ? "disabled" : unavailable}`)}
    </div></div><div class="portion-window" aria-label="${escape(t("portion.preview_navigation"))}">
      ${button("portion-window", t("portion.previous_sentences"), `class="surface-button" data-study-focus="portion-earlier" data-earlier data-window="${previous}" ${canGoBack ? unavailable : "disabled"}`)}
      ${button("portion-window", t("portion.next_sentences"), `class="surface-button" data-study-focus="portion-later" data-later data-window="${after}" ${canGoForward ? unavailable : "disabled"}`)}
    </div></div>${portionLanguagePicker ? `<dialog class="shortcut-dialog portion-language-dialog" aria-labelledby="portion-language-title">
      <h2 id="portion-language-title">${escape(t("portion.choose_translation_language"))}</h2>
      ${languages.map((tag) => button("portion-language-choice", language(tag), `data-reference="${escape(tag)}" aria-pressed="${tag === reference}" ${tag === reference ? "autofocus" : ""}`)).join("")}
      ${button("portion-language-cancel", t("common.cancel"))}
    </dialog>` : ""}`;
}

function previewLanguages() {
  const target = portion?.data?.work.target;
  return target ? references(preferences, target, supported(target)) : [];
}

function hasUnavailablePortionTranslation(preview: PortionPreview) {
  const versions = preview.bilingual && preview.versions?.get(preview.bilingual);
  return !!versions && !!preview.data?.sentences.some(({index}) => versions.get(index)?.state === "unavailable");
}

function updatePortionTranslationAction(preview: PortionPreview) {
  const action = app.querySelector<HTMLButtonElement>('[data-action="portion-resources"]');
  if (action) action.hidden = !hasUnavailablePortionTranslation(preview);
}

function translationText(reference: string, value: SentenceTranslation | undefined, studyStatus: boolean) {
  if (value?.state === "ready" && value.text) {
    const source = value.provenance;
    const attribution = source?.kind === "corpus"
      ? `<small><a href="https://tatoeba.org/en/sentences/show/${source.referenceId}" target="_blank" rel="noreferrer">Tatoeba · ${escape(source.contributor)}</a></small>`
      : source?.kind === "localModel" ? `<small>${escape(t("portion.translation_local_model"))}</small>`
      : source?.kind === "dedicatedModel" ? `<small>${escape(t("portion.translation_dedicated_model"))}</small>` : "";
    return `<p lang="${escape(reference)}">${escape(value.text)}</p>${attribution}`;
  }
  const message = !value || value.state === "pending" ? "portion.translation_pending" : "portion.translation_unavailable";
  return `<p class="translation-status"${studyStatus ? ' role="status"' : ""}>${escape(t(message))}</p>`;
}

function changePortionLanguage(reference?: string) {
  if (!portion || (reference && !previewLanguages().includes(reference))) return;
  const position = portionPosition();
  const openedPicker = portionLanguagePicker;
  portionLanguagePicker = false;
  portion.bilingual = reference;
  render();
  restorePortionPosition(position);
  const action = openedPicker ? "portion-language" : reference ? "portion-bilingual" : "portion-monolingual";
  app.querySelector<HTMLButtonElement>(`[data-action="${action}"]`)?.focus({preventScroll: true});
}

function releasePortionTranslations() {
  const view = portionTranslationView;
  if (!view) return;
  portionTranslationView = undefined;
  const release = () => engine.releasePortionPreviewTranslations(view.id);
  void (view.sending ? view.sending.then(release, release) : release()).catch(console.error);
}

function schedulePreviewTranslations(delay = 100) {
  clearTimeout(portionTranslationTimer);
  const request = ++portionTranslationRequest;
  const current = page === "portion" ? portion : undefined;
  if (portionTranslationView && (portionTranslationView.owner !== current ||
      portionTranslationView.reference !== current?.bilingual || portionTranslationView.parseId !== current?.data?.parseId)) {
    releasePortionTranslations();
  }
  if (!current?.bilingual) return;
  portionTranslationTimer = window.setTimeout(() => void requestPreviewTranslations(request), delay);
}

async function requestPreviewTranslations(request: number) {
  const current = page === "portion" ? portion : undefined;
  const reference = current?.bilingual;
  const sheet = app.querySelector<HTMLElement>(".portion-sheet");
  if (!current?.data || !reference || !sheet || request !== portionTranslationRequest) return;
  const active = () => request === portionTranslationRequest && page === "portion" &&
    portion === current && current.bilingual === reference;
  if (current.loading || portionTranslationView?.sending || portionDragging()) {
    schedulePreviewTranslations();
    return;
  }
  const bounds = sheet.getBoundingClientRect();
  const indexes = [...sheet.querySelectorAll<HTMLElement>("[data-sentence]")].filter((row) => {
    const box = row.getBoundingClientRect();
    return box.bottom > Math.max(bounds.top, 0) && box.top < Math.min(bounds.bottom, innerHeight);
  }).map((row) => Number(row.dataset.sentence));
  const {start, end} = current.data.range;
  const selected = (index: number) => index >= start && index < end;
  indexes.sort((first, second) => Number(selected(second)) - Number(selected(first)));
  const available = (current.versions ??= new Map()).get(reference) ?? new Map<number, SentenceTranslation>();
  const missing = indexes.filter((index) => !available.has(index) || available.get(index)?.state === "pending").slice(0, 8);
  if (!missing.length) {
    releasePortionTranslations();
    return;
  }
  current.versions.set(reference, available);
  const parseId = current.data.parseId;
  const view = portionTranslationView ??= {id: nextRequestId(), owner: current, reference, parseId};
  try {
    let values: SentenceTranslation[];
    try {
      view.sending = engine.requestPortionPreviewTranslations({
        ...current.address, viewId: view.id, parseId, reference,
        visible: missing.map((index) => ({index, selected: selected(index)})),
      });
      const answer = await view.sending;
      if (answer.viewId !== view.id || answer.articleId !== current.address.workId ||
          answer.revision !== current.address.revision || answer.parseId !== parseId || answer.reference !== reference) return;
      values = answer.translations;
    } catch (failure) {
      console.error(failure);
      values = missing.map((index) => ({index, state: "unavailable", text: null, provenance: null}));
    }
    if (!active() || portionTranslationView !== view) return;
    if (portionDragging()) {
      schedulePreviewTranslations();
      return;
    }
    const position = portionPosition();
    let changed = false;
    for (const value of values) {
      const previous = available.get(value.index);
      available.set(value.index, value);
      const row = app.querySelector<HTMLElement>(`[data-portion-translation="${value.index}"]`);
      if (row && value.state !== "pending" && previous?.state !== value.state) {
        row.innerHTML = translationText(reference, value, false);
        changed = true;
      }
    }
    if (changed) {
      updatePortionTranslationAction(current);
      restorePortionPosition(position);
    }
    const pending = values.find((value) => value.state === "pending");
    if (pending) {
      void waitForSentenceResult(pending.cursor).then(() => {
        if (active()) schedulePreviewTranslations(0);
      });
    }
    else if (indexes.some((index) => !available.has(index))) schedulePreviewTranslations();
  } finally {
    view.sending = undefined;
  }
}

function studyTranslationKey(reference: string) {
  return `${selection?.lessonId}:${selection?.revision}:${study?.checkpoint.sentence}:${reference}`;
}

function studyTranslationResult(reference: string, result?: SentenceTranslation) {
  return result?.state === "failed"
    ? `<p class="translation-status" role="status">${escape(t("practice.translation_failed"))}</p>
      ${button("retry-study-translation", t("practice.translation_retry"), 'data-study-focus="study-translation-result"')}`
    : `<div data-study-focus="study-translation-result" tabindex="-1">${translationText(reference, result, true)}</div>`;
}

function paintStudyTranslation(reference: string, result: SentenceTranslation) {
  const region = app.querySelector<HTMLElement>("[data-study-translation]");
  if (!region) return;
  const keyboard = region.contains(document.activeElement) && studyControlFocus()?.keyboard;
  region.innerHTML = studyTranslationResult(reference, result);
  if (keyboard) focusStudyControl("study-translation-result");
}

function scheduleStudyTranslation(trigger?: "refresh" | "retry") {
  const address = currentAddress();
  const reference = activeReference();
  if (page !== "practice" || overview || focus || !translation || !address || !reference || !app.querySelector("[data-study-translation]")) {
    clearTimeout(currentStudyTranslation?.timer);
    currentStudyTranslation = undefined;
    return;
  }
  const key = studyTranslationKey(reference);
  if (currentStudyTranslation?.key !== key) {
    clearTimeout(currentStudyTranslation?.timer);
    currentStudyTranslation = {key, requested: false};
  }
  const current = currentStudyTranslation;
  const retry = trigger === "retry";
  if (current.requested || (retry && current.result?.state !== "failed") || current.result?.state === "ready" ||
      (!trigger && current.result && current.result.state !== "pending")) return;
  current.requested = true;
  if (retry) {
    current.result = {index: address.sentence, state: "pending", provenance: null, text: null};
    paintStudyTranslation(reference, current.result);
  }
  const active = () => currentStudyTranslation === current && activeReference() === reference &&
    studyTranslationKey(reference) === key && Boolean(app.querySelector("[data-study-translation]"));
  const update = async () => {
    let retryRequest = retry;
    while (active()) {
      let result: SentenceTranslation;
      try {
        [result] = await engine.sentenceTranslations({kind: "study", selection: address.selection}, reference, [address.sentence], retryRequest);
      } catch (failure) {
        console.error(failure);
        result = {index: address.sentence, state: "failed", provenance: null, text: null};
      }
      retryRequest = false;
      if (!active()) break;
      current.result = result;
      if (result.state !== "pending") {
        paintStudyTranslation(reference, result);
        break;
      }
      await waitForSentenceResult(result.cursor);
    }
    current.requested = false;
  };
  current.timer = window.setTimeout(update, 60);
}

function contextualRequest(): ContextualRequest | undefined {
  const reference = activeReference();
  if (!library?.canAnalyze || !selection || !study || !reference || page !== "practice" ||
      overview || personal || linkedOverview || mistakeDrill || occurrence) return;
  if (wordDetail) return {selection, reference, sentence: wordAnchor(wordDetail).sentence, schedule: false};
  if (study.checkpoint.complete || archivedPractice) {
    if (reviewTab !== "grammar" || (!archivedPractice && activeWork && !portionReviewCaller)) return;
    const selected = app.querySelector<HTMLElement>("[data-contextual-review]")?.dataset.contextualReview;
    if (selected !== undefined) return {selection, reference, sentence: Number(selected), schedule: false};
    return undefined;
  }
  if (focus ? !peek : !preferences.showStudyWords && !preferences.showStudyGrammar) return;
  return {selection, reference, sentence: study.checkpoint.sentence, schedule: true};
}

function currentContextualSentence(request = contextualRequest()) {
  const view = contextualView;
  if (!request || !view) return;
  const previous = view.request;
  return request.selection.trackId === previous.selection.trackId &&
    request.selection.lessonId === previous.selection.lessonId &&
    request.selection.revision === previous.selection.revision &&
    request.reference === previous.reference && request.sentence === previous.sentence
    ? view.result : undefined;
}

function contextualWord(sentence: ContextualSentence | undefined, unit: number) {
  const item = sentence?.words.find((word) => word.unit === unit);
  const sense = item?.senses.find(({source, entry}) => source === item.selected?.source && entry === item.selected?.entry);
  return sense && {sense, note: item?.note};
}

function scheduleReviewNotes() {
  const grid = app.querySelector("[data-review-grammar]");
  const reference = activeReference();
  if (!grid || !selection || !reference || !library?.canAnalyze) {
    if (reviewNotes) reviewNotes.sentences = [];
    return;
  }
  if (reviewNotes?.selection !== selection || reviewNotes.reference !== reference) {
    reviewNotes = {selection, reference, sentences: [], checked: new Set(), notes: new Map(), loading: false};
  }
  const view = reviewNotes;
  view.sentences = [...new Set([...grid.querySelectorAll<HTMLElement>("[data-contextual-grammar]")]
    .map((slot) => Number(slot.dataset.contextualGrammar!.split(":")[0])))].sort((a, b) => a - b);
  if (view.loading) return;
  const nextBatch = () => view.sentences.filter((index) => !view.checked.has(index)).slice(0, 24);
  if (!nextBatch().length) return;
  view.loading = true;
  const load = async () => {
    let retrying = false;
    try {
      for (let batch = nextBatch(); reviewNotes === view && batch.length; batch = nextBatch()) {
        for (const index of batch) view.checked.add(index);
        let rows;
        try {
          rows = await engine.reviewGrammarNotes(view.selection, view.reference, batch);
        } catch (failure) {
          for (const index of batch) view.checked.delete(index);
          if (reviewNotes !== view || !view.sentences.length) return;
          if (retrying || !isPracticeTransportFailure(failure)) throw failure;
          retrying = true;
          await new Promise<void>((resolve) => window.setTimeout(resolve, 250));
          continue;
        }
        retrying = false;
        if (reviewNotes !== view) return;
        for (const row of rows) {
          for (const {point, note} of row.notes) view.notes.set(`${row.index}:${point}`, note);
        }
        if (view.sentences.length && rows.length) updateContextualNotes();
      }
    } catch (failure) {
      console.error(failure);
    } finally {
      view.loading = false;
    }
  };
  void load();
}

function scheduleContextualSentence(mode: "sync" | "retry" | "read-cache" = "sync") {
  const request = contextualRequest();
  const key = JSON.stringify(request);
  const sameRequest = contextualView?.key === key;
  const prior = currentContextualSentence(request);
  const retry = mode === "retry";
  const readCache = mode === "read-cache";
  if (mode === "sync" && sameRequest) return;
  if (readCache && prior?.state !== "unavailable" && prior?.state !== "failed") return;
  clearTimeout(contextualView?.timer);
  contextualView = undefined;
  if (!request) return;
  const prepare = retry && !request.schedule;
  const view: ContextualView = {request, key};
  if (readCache || prior?.state === "ready") view.result = prior;
  if (prepare && prior) view.result = {...prior, state: "pending"};
  contextualView = view;

  const reviewScope = reviewNotes?.selection === request.selection && reviewNotes.reference === request.reference
    ? reviewNotes : undefined;
  const watching = () => contextualView === view || (prepare && !!reviewScope && reviewNotes === reviewScope);
  async function refresh(requestRetry: boolean) {
    try {
      while (watching()) {
        const [result] = await engine.contextualSentence(readCache ? {...view.request, schedule: false} : view.request,
          {retry: requestRetry, prepare});
        requestRetry = false;
        if (!watching() || result?.index !== view.request.sentence) return;
        let notesChanged = false;
        if (result.state === "ready" && reviewScope && reviewNotes === reviewScope) {
          for (const {point, note} of result.grammar) {
            if (!note) continue;
            const key = `${result.index}:${point}`;
            notesChanged ||= reviewScope.notes.get(key) !== note;
            reviewScope.notes.set(key, note);
          }
        }
        if (contextualView === view && (result.state !== "pending" || view.result?.state !== "pending")) {
          view.result = result;
          updateContextualNotes();
        } else if (notesChanged && reviewScope?.sentences.length) updateContextualNotes();
        if (result.state !== "pending") return;
        await waitForSentenceResult(result.cursor);
      }
    } catch (failure) {
      console.error(failure);
      if (prepare && contextualView === view && view.result) {
        view.result = {...view.result, state: "failed"};
        updateContextualNotes();
      }
    }
  }
  if (retry) {
    updateContextualNotes();
    void refresh(true);
  } else {
    view.timer = window.setTimeout(() => void refresh(false), 60);
  }
}

function passageAnalysisSelection() {
  if (!library?.canPreparePassageAnalysis || !study || !selection || document.hidden || page !== "practice" ||
      focus || overview || personal || linkedOverview || mistakeDrill || occurrence || practiceLeaving === selection) return;
  if (inActiveStudy() || archivedPractice || (study.checkpoint.complete && (!activeWork || portionReviewCaller))) return selection;
}

function stopPassageAnalysis() {
  clearTimeout(passageAnalysis?.timer);
  passageAnalysis = undefined;
}

function refreshPassageAnalysisViews(references: string[], start: number, end: number) {
  const reference = activeReference();
  if (!reference || !study) return;
  const referenceIndex = references.indexOf(reference);
  if (referenceIndex < 0) return;
  const unit = (sentence: number) => 2 * (sentence * references.length + referenceIndex);
  const translationIndex = unit(study.checkpoint.sentence);
  if (translationIndex >= start && translationIndex < end) scheduleStudyTranslation("refresh");
  const request = contextualRequest();
  const contextIndex = request && unit(request.sentence) + 1;
  if (contextIndex !== undefined && contextIndex >= start && contextIndex < end) scheduleContextualSentence("read-cache");
  const notes = reviewNotes;
  if (notes && notes.selection === selection && notes.reference === reference) {
    for (const sentence of notes.sentences) {
      const position = unit(sentence) + 1;
      if (position >= start && position < end) notes.checked.delete(sentence);
    }
    scheduleReviewNotes();
  }
}

function schedulePassageAnalysis() {
  const selected = passageAnalysisSelection();
  const references = selected ? activeReferences() : [];
  if (!selected || !references.length) {
    stopPassageAnalysis();
    return;
  }
  const referenceKey = JSON.stringify(references);
  if (passageAnalysis?.selection === selected && passageAnalysis.referenceKey === referenceKey) return;
  stopPassageAnalysis();
  const current: NonNullable<typeof passageAnalysis> = {selection: selected, referenceKey};
  passageAnalysis = current;
  const active = () => passageAnalysis === current && passageAnalysisSelection() === selected;

  current.timer = window.setTimeout(async () => {
    let position = 0;
    while (active()) {
      let result;
      try {
        result = await engine.preparePassageAnalysis(selected, references, position);
      } catch (failure) {
        if (!active()) return;
        console.error(failure);
        if (!isPracticeTransportFailure(failure)) return;
        await waitForSentenceResult();
        continue;
      }
      if (!active()) return;
      const next = result.next;
      const end = next ?? (study!.lesson.sentences.length * references.length * 2);
      if (end > position) refreshPassageAnalysisViews(references, position, end);
      if (next === null || (next === position && !result.cursor)) return;
      position = next;
      if (result.cursor) await waitForSentenceResult(result.cursor);
    }
  }, 200);
}

function modelNote(note?: string, definition?: Sense) {
  const language = escape(activeReference() ?? locale);
  const classifications = definition && classificationLabels(definition);
  return `<div class="contextual-note"><small>${escape(t(definition ? "analysis.local_sense" : "analysis.local_context"))}</small>
    ${definition ? `<p lang="${language}">${escape(definition.gloss)} <small>${source(definition.source)}</small></p>` : ""}
    ${classifications ? `<small>${escape(classifications)}</small>` : ""}
    ${note ? `<p lang="${language}">${escape(note)}</p>` : ""}</div>`;
}

function updateContextualNotes(position = readStudyGrammarPosition()) {
  updateContextualSlots();
  restoreStudyGrammarPosition(position);
}

function updateContextualSlots() {
  const sentence = currentContextualSentence();
  const reviewed = reviewNotes?.selection === selection && reviewNotes?.reference === activeReference() &&
    reviewNotes?.sentences.length && app.querySelector("[data-review-grammar]") ? reviewNotes.notes : undefined;
  for (const slot of app.querySelectorAll<HTMLElement>("[data-contextual-grammar]")) {
    const key = slot.dataset.contextualGrammar!;
    const note = reviewed?.get(key) ?? sentence?.grammar.find((point) => key === `${sentence.index}:${point.point}`)?.note;
    if ((slot.dataset.contextualNote ?? "") === (note ?? "")) continue;
    slot.dataset.contextualNote = note ?? "";
    slot.innerHTML = note ? modelNote(note) : "";
  }
  const word = app.querySelector<HTMLElement>("[data-contextual-word]");
  if (word) {
    const detail = wordDetail?.sense;
    const context = contextualWord(sentence, Number(word.dataset.contextualWord));
    const chosen = context?.sense;
    const matchingDetail = !detail || (chosen?.source === detail.source && chosen?.entry === detail.entry);
    if (context && matchingDetail) {
      word.innerHTML = detail && !context.note ? `<small>${escape(t("analysis.local_sense"))}</small>` :
        modelNote(context.note, detail ? undefined : chosen);
    } else {
      word.innerHTML = "";
    }
    const list = word.nextElementSibling;
    if (list?.classList.contains("sense-list")) {
      const entries = [...list.querySelectorAll<HTMLElement>("li")];
      for (const entry of entries) {
        entry.hidden = Boolean(chosen && entry.dataset.source === chosen.source && entry.dataset.entry === chosen.entry);
      }
      (list as HTMLElement).hidden = entries.every((entry) => entry.hidden);
    }
  }
  const retry = app.querySelector<HTMLElement>("[data-contextual-retry]");
  if (retry) {
    const grammar = retry.closest("section.grammar");
    const review = retry.hasAttribute("data-contextual-review");
    const pending = sentence?.state === "pending" && (grammar !== null || review);
    const empty = grammar?.querySelector<HTMLElement>("[data-contextual-empty]");
    if (empty) empty.hidden = pending;
    const action = sentence?.state === "failed" ? "analysis.retry_context" :
      sentence?.state === "unavailable" && sentence.canGenerate ? "analysis.generate_context" : undefined;
    const pendingLabel = review ? "analysis.preparing_context" :
      empty ? "practice.grammar.preparing_title" : "practice.grammar.preparing_more";
    const label = pending ? pendingLabel : action ?? "";
    if (retry.dataset.contextualLabel === label) return;
    const hadFocus = retry.contains(document.activeElement);
    retry.dataset.contextualLabel = label;
    retry.innerHTML = pending ? `<p class="translation-status" role="status">${escape(t(label))}</p>` :
      action ? button("retry-contextual", t(action), 'class="surface-button"') : "";
    if (review && hadFocus) {
      const replacement = retry.querySelector("button") ??
        (pending ? retry : retry.parentElement?.querySelector<HTMLElement>("[data-contextual-focus]"));
      replacement?.focus({preventScroll: true});
    }
  }
}

function renderReferences() {
  const data = editPreferences!;
  const profile = data.profiles[referenceTarget];
  const effective = references(data, referenceTarget, supported(referenceTarget));
  const choices = data.order.filter((tag) => tag !== referenceTarget && supported(referenceTarget).includes(tag));
  const remaining = languages.filter((tag) => !data.order.includes(tag));
  return `<header class="page-header"><div class="title-line">${backButton("cancel-references", "common.back", "references-back")}<h1>${escape(t("settings.reference_languages"))}</h1></div></header>
    <div class="settings-grid">
      <section><div class="section-header"><h2>${escape(t("settings.reference.global_order"))}</h2>
      ${remaining.length ? languagePicker("reference-add", "settings.reference.add_language", "", remaining, {add: true}) : ""}</div>
      <div class="card settings-rows" data-reference-order>${data.order.map((tag, position) =>
        `<div class="setting-row" data-reference-row="${escape(tag)}"><div class="reference-name">
          <span class="reference-drag" data-reference-handle aria-hidden="true" title="${escape(t("settings.reference.reorder_language", {language: language(tag)}))}">${icon("drag")}</span>
          <strong>${escape(language(tag))}</strong></div><div class="reference-actions">
          ${iconAction("reference-up", "expandLess", t("draft.priority_up", {language: language(tag)}), `data-tag="${tag}" ${position === 0 ? "disabled" : ""}`)}
          ${iconAction("reference-down", "expandMore", t("draft.priority_down", {language: language(tag)}), `data-tag="${tag}" ${position === data.order.length - 1 ? "disabled" : ""}`)}
          ${iconAction("reference-remove", "close", t("settings.reference.remove_language", {language: language(tag)}), `data-tag="${tag}"`)}
        </div></div>`).join("")}</div></section>
      <section><div class="section-header"><h2>${escape(t("settings.reference.by_learning_language"))}</h2></div>
        <div class="card settings-rows">
        ${languagePicker("reference-target", "language.learning_language", referenceTarget, learningLanguages())}
        ${toggle("reference-inherit", "settings.reference.inherit_order", !profile, false, "switch")}
        ${[0, 1].map((index) => languagePicker(`reference-slot-${index}`, `settings.reference.${index ? "second" : "first"}`,
          profile?.[index] ?? effective[index] ?? "", choices.filter((tag) => tag !== profile?.[1 - index]),
          {empty: "settings.reference.none", disabled: !profile})).join("")}
        </div>
      </section>
    </div><div class="settings-actions">${button("cancel-references", t("common.cancel"), 'class="surface-button"')}
      ${button("save-references", t("common.save"), 'class="primary"')}</div>`;
}

function moveReference(order: string[], tag: string, position: number) {
  const from = order.indexOf(tag);
  if (from < 0 || from === position || position < 0 || position >= order.length) return;
  order.splice(from, 1);
  order.splice(position, 0, tag);
}

app.addEventListener("pointerdown", (event) => {
  const handle = event.target instanceof Element ? event.target.closest<HTMLElement>("[data-reference-handle]") : null;
  const row = handle?.closest<HTMLElement>("[data-reference-row]");
  const list = row?.parentElement;
  const draft = editPreferences;
  const tag = row?.dataset.referenceRow;
  if (!handle || !row || !list || !draft || !tag || event.button !== 0 || !event.isPrimary) return;
  event.preventDefault();
  handle.setPointerCapture(event.pointerId);
  row.classList.add("reference-dragging");
  const listeners = new AbortController();
  const options = {signal: listeners.signal};
  const rows = [...list.querySelectorAll<HTMLElement>("[data-reference-row]")];
  const from = rows.indexOf(row);
  let marked: HTMLElement | undefined;

  function dropTarget(pointer: PointerEvent) {
    return rows.find((candidate) => {
      const box = candidate.getBoundingClientRect();
      return pointer.clientX >= box.left && pointer.clientX <= box.right && pointer.clientY >= box.top && pointer.clientY < box.bottom;
    });
  }

  function stop() {
    listeners.abort();
    row?.classList.remove("reference-dragging");
    marked?.removeAttribute("data-reference-drop");
  }

  handle.addEventListener("pointermove", (pointer) => {
    if (pointer.pointerId !== event.pointerId) return;
    marked?.removeAttribute("data-reference-drop");
    marked = dropTarget(pointer);
    if (marked && marked !== row) marked.dataset.referenceDrop = rows.indexOf(marked) < from ? "before" : "after";
  }, options);
  handle.addEventListener("pointerup", (pointer) => {
    if (pointer.pointerId !== event.pointerId) return;
    const drop = dropTarget(pointer);
    stop();
    if (drop && drop !== row && editPreferences === draft && row.isConnected) {
      moveReference(draft.order, tag, rows.indexOf(drop));
      render();
    }
  }, options);
  handle.addEventListener("pointercancel", stop, options);
  handle.addEventListener("lostpointercapture", stop, options);
});

function renderDaily() {
  const draft = dailyDraft!;
  const {language: targetLanguage, target, sliderLimit, estimate, invalidQuantity, quantityText} = draft;
  const saving = dailySaving;
  const available = [...new Set(library!.tracks.map((item) => item.target))];
  const placement = target.preferOverTarget ? "slightly_above" : "slightly_below";
  return `<div class="daily-workspace" ${saving ? 'aria-busy="true"' : ""}>
    <header class="page-header"><div class="title-line">${backButton("cancel-daily", "common.back", "daily-back", saving)}<h1>${escape(t("settings.daily.title"))}</h1></div></header>
    <section class="card daily-editor" ${saving ? "inert" : ""}>
      ${languagePicker("daily-language", "language.learning_language", targetLanguage, available, {disabled: saving})}
      <div class="daily-unit-row"><span id="daily-unit-label">${escape(t("settings.daily.unit"))}</span>
        <div class="daily-units" role="radiogroup" aria-labelledby="daily-unit-label">
          ${(["characters", "words"] as const).map((unit) => `<label><input type="radio" name="daily-unit" value="${unit}" ${target.unit === unit ? "checked" : ""}>
            <span>${escape(t(`settings.daily.${unit}`))}</span></label>`).join("")}
        </div>
      </div>
      <div class="daily-amount"><label for="daily-number">${escape(t("settings.daily.target"))}</label>
        <div class="daily-number">
          <input type="text" inputmode="numeric" id="daily-number" required
            value="${escape(quantityText)}" aria-invalid="${!!invalidQuantity}"
            aria-describedby="daily-number-unit${invalidQuantity ? " daily-number-error" : ""}" data-study-focus="daily-number">
          <span id="daily-number-unit">${escape(t(`settings.daily.${target.unit === "words" ? "word" : "character"}_suffix`))}</span>
        </div>
        <p class="daily-number-error" id="daily-number-error" role="status" ${invalidQuantity ? "" : "hidden"}>${escape(t("settings.daily.invalid_target"))}</p>
        <input type="range" id="daily-slider" min="1" max="${sliderLimit}" value="${target.quantity}" aria-label="${escape(t("settings.daily.target"))}">
        <div class="daily-range"><span>1</span><span id="daily-slider-limit">${sliderLimit}</span></div>
      </div>
      <label class="daily-placement"><span id="daily-prefer-label">${escape(t("settings.daily.prefer_over_target"))}</span>
        <span class="daily-switch"><span id="daily-placement-label">${escape(t(`settings.daily.${placement}`))}</span>
          <input type="checkbox" role="switch" id="daily-prefer-over" aria-labelledby="daily-prefer-label" aria-describedby="daily-placement-label" ${target.preferOverTarget ? "checked" : ""}>
        </span>
      </label>
      <div class="daily-estimate"><span id="daily-estimate-label">${escape(t(estimate?.personalized ? "settings.daily.personalized_time" : "settings.daily.estimated_time"))}</span>
        <output id="daily-estimate" aria-labelledby="daily-estimate-label" aria-live="polite">${escape(dailyForecastText(draft))}</output>
      </div>
    </section>
      <div class="settings-actions daily-actions">
        ${button("cancel-daily", t("common.cancel"), `class="surface-button" ${saving ? "disabled" : ""}`)}
        ${button("save-daily", t("common.save"), `class="primary" data-study-focus="daily-save" ${saving || invalidQuantity ? "disabled" : ""}`)}
      </div>
    </div>`;
}

function renderAuxiliary() {
  if (resourceTransfer) {
    return renderResourceTransfer(resourceTransfer, {t, escape, button, icon,
      back: (action = "resource-cancel") => backButton(action, "common.back", "resource-transfer-back"), locale});
  }
  if (storageRoutes.length) return renderStorage();
  if (page === "backup") return '<div id="backup-page"></div>';
  if (page === "api-profiles" || page === "api-profile-editor" || page === "model-routing") return '<div id="remote-llm-page"></div>';
  if (page === "typing-statistics") return renderTypingStatistics();
  if (page === "analysis-settings") return renderAnalysisSettings();
  if (page === "feed-settings" || page === "feed-editor") return renderFeeds();
  if (page === "daily") return renderDaily();
  if (page === "shortcuts") return renderShortcuts();
  if (page === "references") return renderReferences();
  if (page === "settings") {
    const {ja, en: english} = preferences.languageProfiles;
    const localeOptions = `<label class="select-control"><span>${escape(t("draft.locale"))}</span><select id="locale-select">
      <option value="zh-CN" ${locale === "zh-CN" ? "selected" : ""}>${escape(zh["language.name.zh"])}</option>
      <option value="en" ${locale === "en" ? "selected" : ""}>${escape(en["language.name.en"])}</option></select></label>`;
    const appearanceOptions = `<label class="select-control"><span>${escape(t("settings.appearance.title"))}</span><select id="appearance-select">
      ${appearances.map((mode) => `<option value="${mode}" ${appearance(preferences.appearance) === mode ? "selected" : ""}>${escape(t(`settings.appearance.${mode}`))}</option>`).join("")}</select></label>`;
    const dataLink = (action: string, focusKey: string, label: string, secondary = false) =>
      `<button type="button" class="setting-link settings-data-link${secondary ? " settings-data-secondary" : ""}"
        data-action="${action}" data-study-focus="${focusKey}"><strong>${escape(t(label))}</strong>${icon("chevron")}</button>`;
    return `<header class="page-header"><h1>${escape(t("nav.settings"))}</h1></header>
      <div class="settings-top">
        <div class="card">${languagePicker("settings-target", "language.learning_language", settingsTarget, learningLanguages())}</div>
        <button type="button" class="card setting-link daily-link" data-action="daily" data-study-focus="daily-entry"><strong>${escape(t("settings.daily.title"))}</strong>
          <span>${escape(countText(savedDailyTarget(settingsTarget)))}</span>${icon("chevron")}</button>
        <button type="button" class="card setting-link" data-action="references" data-study-focus="references-entry"><strong>${escape(t("settings.reference_languages"))}</strong>
        <span>${escape(references(preferences, settingsTarget, supported(settingsTarget)).map(language).join(locale === "en" ? ", " : "、") || t("settings.reference.none"))}</span>${icon("chevron")}</button>
        <div class="card interface-preferences">${localeOptions}${appearanceOptions}</div>
      </div>
      <div class="settings-grid${settingsTarget === "ko" ? " settings-shared" : ""}">
        ${settingsTarget === "ko" ? "" : `<section><div class="section-header"><h2>${escape(t(settingsTarget === "ja" ? "settings.typing.japanese_options" : "settings.typing.english_options"))}</h2></div><div class="card settings-rows">
          ${settingsTarget === "ja" ? toggle("pref-kana", "settings.typing.kana_readings", ja.display.showFurigana, false, "switch") +
          toggle("pref-romaji", "settings.typing.romaji_hints", ja.display.showRomajiOnKana, false, "switch") +
          `<button type="button" class="setting-link" data-action="japanese-input" data-study-focus="japanese-input"
            aria-haspopup="dialog"><strong>${escape(t("settings.typing.input_mode"))}</strong>
            <span>${escape(t(ja.typing.inputMode === "japaneseIme" ? "settings.typing.japanese_ime" : "settings.typing.direct_romaji"))}</span></button>` +
          toggle("pref-lenient-romaji", "settings.typing.lenient_matching", ja.typing.lenientRomajiMatching, ja.typing.inputMode === "japaneseIme", "switch")
          : toggle("pref-ipa", "settings.typing.ipa", english.display.showIPA, false, "switch")}</div></section>`}
        <section><div class="section-header">
          <h2>${escape(t("settings.typing.general"))}</h2>
          <button type="button" class="settings-heading-action" data-action="typing-statistics" data-study-focus="typing-statistics"
            aria-label="${escape(t("a11y.open_typing_statistics"))}">${escape(t("settings.typing.statistics"))}${icon("chevron")}</button>
        </div><div class="card settings-rows">
          ${toggle("pref-punctuation", "settings.typing.auto_skip_punctuation", preferences.autoSkipPunctuation, false, "switch")}
          ${toggle("pref-haptic", "settings.typing.haptic_feedback", preferences.hapticFeedback, false, "switch")}
          <button type="button" class="setting-link shortcut-settings-link" data-action="shortcuts"><strong>${escape(t("settings.shortcuts.title"))}</strong></button>
          ${toggle("hide-soft-keyboard", "settings.typing.hide_soft_keyboard", preferences.hideSoftKeyboard, false, "switch")}
        </div></section>
        <div class="settings-management">
          <section class="settings-analysis-section">
            <button type="button" class="setting-link daily-link settings-analysis-entry" data-action="analysis-settings" data-study-focus="analysis-settings"><strong>${escape(t("settings.analysis"))}</strong>${icon("chevron")}</button>
            <div class="card settings-rows settings-analysis-preview">${renderAnalysisSwitches()}</div>
          </section>
          <section class="settings-data"><h2>${escape(t("settings.data_and_content"))}</h2>
            <div class="card settings-rows">${dataLink("backup", "backup-entry", "settings.backup_restore")}
              ${dataLink("storage-overview", "storage-overview", "storage.title")}
              ${dataLink("feed-settings", "feed-settings", "settings.news_sources", true)}
              ${dataLink("settings-resources", "settings-resources", "settings.packs_and_models", true)}
            </div></section>
        </div>
      </div>`;
  }
  return renderStorage();
}

function renderAnalysisSwitches() {
  return toggle("pref-summary", "settings.analysis_summary", preferences.summary, false, "switch") +
    toggle("pref-study-grammar", "practice.grammar_tab", preferences.showStudyGrammar, false, "switch") +
    toggle("pref-study-words", "practice.word_tab", preferences.showStudyWords, false, "switch");
}

function renderAnalysisSettings() {
  const selected = references(preferences, settingsTarget, supported(settingsTarget)).map(language).join(locale === "en" ? ", " : "\u3001");
  const routingLabel = isCustomRouting(taskRoutingSummary) ? t("llm.routing.custom") : t("llm.routing.local_default");
  const profilesLabel = t("llm.profiles.count", {count: remoteProfilesSummary.length});
  return `<header class="page-header"><div class="title-line">${backButton("analysis-settings-back", "common.back", "analysis-settings-back")}<h1>${escape(t("settings.analysis"))}</h1></div></header>
    <div class="card settings-rows analysis-settings">
      ${renderAnalysisSwitches()}
      ${library?.canReviewAcrossArticles === undefined ? "" :
        toggle("pref-cross-article-review", "settings.cross_article_review", library.canReviewAcrossArticles, savingCrossArticleReview, "switch")}
      <button type="button" class="setting-link" data-action="references" data-study-focus="references-entry"><strong>${escape(t("settings.reference_languages"))}</strong>
        <span>${escape(selected || t("settings.reference.none"))}</span>${icon("chevron")}</button>
      <button type="button" class="setting-link" data-action="settings-resources" data-study-focus="settings-resources"><strong>${escape(t("settings.packs_and_models"))}</strong>${icon("chevron")}</button>
      <button type="button" class="setting-link" data-action="open-model-routing" data-study-focus="analysis-model-routing"><strong>${escape(t("llm.routing.title"))}</strong>
        <span>${escape(routingLabel)}</span>${icon("chevron")}</button>
      <button type="button" class="setting-link" data-action="open-api-profiles" data-study-focus="analysis-api-profiles"><strong>${escape(t("llm.profiles.title"))}</strong>
        <span>${escape(profilesLabel)}</span>${icon("chevron")}</button>
    </div>`;
}

async function pickJapaneseInputMode() {
  const current = preferences.languageProfiles.ja.typing.inputMode;
  const mode = await openChoicePicker(t("settings.typing.japanese_input_mode"), [
    {tag: "direct", label: t("settings.typing.direct_romaji")},
    {tag: "japaneseIme", label: t("settings.typing.japanese_ime")},
  ], current);
  if (page !== "settings" || settingsTarget !== "ja") return;
  if (mode !== undefined && mode !== current) {
    queueStudyControl("ja", {typing: {inputMode: mode}});
  }
  focusStudyControl("japanese-input", {keyboard: false});
}

function renderTypingStatistics() {
  return `<header class="page-header"><div class="title-line">
    ${backButton("typing-statistics-back", "common.back", "typing-statistics-back")}
    <h1>${escape(t("settings.typing.statistics"))}</h1></div></header>
    <div class="card settings-rows typing-statistics">
      <label class="setting-toggle"><span>${escape(t("settings.typing.show_statistics"))}</span>
        <input type="checkbox" role="switch" id="pref-stats" data-study-focus="typing-statistics-switch"
          ${preferences.stats ? "checked" : ""}></label>
      <div class="setting-row"><span id="typing-pace-label">${escape(t("settings.typing.pace_unit"))}</span>
        <div class="daily-units typing-pace" role="radiogroup" aria-labelledby="typing-pace-label">
          ${["cpm", "wpm"].map((unit) => `<label><input type="radio" name="typing-pace" value="${unit}"
            data-study-focus="typing-pace-${unit}" ${preferences.pace === unit ? "checked" : ""}>
            <span>${escape(t(`settings.typing.${unit}`))}</span></label>`).join("")}
        </div>
      </div>
    </div>`;
}

function renderStorage() {
  const route = storageRoutes[storageRoutes.length - 1];
  const list = Object.entries(library!.sources).filter(([id]) => id !== "editorial");
  const attributions = `<div class="card source-list storage-attributions">${list.map(([id, item]) =>
    `<div>${source(id)} <span>${escape(item.license)}</span></div>`).join("")}</div>`;
  const returningToPortion = !route && page === "resources" && !!portionSetup;
  const returningToSettings = !route && page === "resources" && !!settingsResourceReturn;
  const tools = {t, escape, button, icon, compact: !discoverWide.matches, backOnResources: returningToPortion || returningToSettings,
    back: () => returningToPortion ? backButton("portion-setup-back", "common.back", "portion-resources-back")
      : returningToSettings ? backButton("settings-resources-back", "common.back", "settings-resources-back")
      : backButton("storage-back", "common.back", "storage-back"), locale, portionRangeLabel};
  const entry = storageSnapshot?.entries.find((item) => item.id === route?.entry);
  const pack = entry?.release;
  const detail = entry?.details;
  const variant = detail?.kind === "dedicatedTranslation" ? detail.direction
    : detail?.kind === "neuralSpeech" ? detail.language : undefined;
  const modelKind = detail?.kind === "languageModel" ? "languageModel" : detail?.kind === "neuralSpeech" ? "speechModel"
    : variant ? "translationModel" : undefined;
  const canManageModel = modelKind === "speechModel" ? library!.canImportSpeechModels === true
    : modelKind === "translationModel" ? library!.canImportTranslationModels === true : library!.canImportModels === true;
  const changingRelease = !!route?.entry && releaseStatus?.id === route.entry && releaseStatus.busy;
  const resourceAction = (library!.canImportResources && (!route || pack)) || (modelKind && canManageModel)
    ? button("resource-choose", t(route ? "resource_import.update" : "resource_import.title"),
      `class="${route ? "surface-button" : "primary"}" data-study-focus="resource-choose" ${changingRelease ? "disabled" : ""} ${pack ? `data-pack="${escape(pack.packId)}"`
        : modelKind ? `data-model="${modelKind}"${variant ? ` data-variant="${escape(variant)}"` : ""}` : ""}`) : "";
  const canRebuild = library!.canRebuildAnalysis ?? library!.canAnalyze;
  return storageView(storageSnapshot, route, tools, attributions, canRebuild, cacheRebuild, resourceAction, releaseStatus, canManageModel, storageLoadFailed, modelHubCatalog, modelHubSource) +
    (cacheCleanup ? cleanupDialog(cacheCleanup, tools) : "") +
    (releaseRemoval ? releaseRemovalDialog(releaseRemoval, tools) : "");
}

function scheduleModelHubPoll() {
  window.clearTimeout(modelHubPollTimer);
  modelHubPollTimer = window.setTimeout(async () => {
    try {
      const status = await engine.getModelDownloadStatus();
      if (modelHubCatalog) {
        modelHubCatalog = {...modelHubCatalog, activeDownload: status};
      }
      if (status?.stage === "downloading" || status?.stage === "verifying") {
        render();
        scheduleModelHubPoll();
      } else {
        if (status?.stage === "completed") await loadStorage(true);
        else render();
      }
    } catch (failure) {
      console.warn("Could not poll model download status", failure);
    }
  }, 500);
}

async function startModelHubDownload(modelId: string) {
  try {
    const status = await engine.startModelDownload({modelId, source: modelHubSource});
    if (modelHubCatalog) modelHubCatalog = {...modelHubCatalog, activeDownload: status};
    render();
    scheduleModelHubPoll();
  } catch (failure) {
    report(failure);
  }
}

async function cancelModelHubDownload() {
  window.clearTimeout(modelHubPollTimer);
  try {
    const status = await engine.cancelModelDownload();
    if (modelHubCatalog) modelHubCatalog = {...modelHubCatalog, activeDownload: status};
    render();
  } catch (failure) {
    report(failure);
  }
}

function scheduleStorageRefresh() {
  clearTimeout(storageRefresh);
  if (document.hidden || !storageSnapshot?.compactionPending ||
      (page !== "resources" && !storageRoutes.length)) return;
  storageRefresh = window.setTimeout(() => {
    if (document.hidden || (page !== "resources" && !storageRoutes.length)) return;
    if (cacheCleanup || resourceTransfer || releaseRemoval) {
      scheduleStorageRefresh();
      return;
    }
    void loadStorage();
  }, 5000);
}

async function loadStorage(renderUpdate = true) {
  clearTimeout(storageRefresh);
  const request = ++storageRequest;
  const current = () => request === storageRequest && (page === "resources" || storageRoutes.length > 0);
  let changed: boolean;
  try {
    const [snapshot, hub] = await Promise.all([
      engine.storageOverview(),
      engine.listModelHubCatalog().catch(() => undefined),
    ]);
    if (!current()) return;
    changed = storageLoadFailed || snapshot.generation !== storageSnapshot?.generation
      || JSON.stringify(hub) !== JSON.stringify(modelHubCatalog);
    storageLoadFailed = false;
    storageSnapshot = snapshot;
    if (hub) {
      modelHubCatalog = hub;
      if (hub.activeDownload?.stage === "downloading" || hub.activeDownload?.stage === "verifying") {
        scheduleModelHubPoll();
      }
    }
  } catch (failure) {
    console.warn("Could not refresh the storage inventory", failure);
    if (!current()) return;
    changed = !storageLoadFailed && !resourceTransfer;
    storageLoadFailed = true;
  }
  scheduleStorageRefresh();
  if (!changed || !renderUpdate) return;
  const active = document.activeElement;
  const focus = active instanceof HTMLButtonElement && active.dataset.action && app.contains(active)
    ? Object.entries(active.dataset).filter(([key]) => key !== "studyKeyboardFocus") : [];
  const keyboard = active?.matches(":focus-visible, [data-study-keyboard-focus]") ?? false;
  render();
  if (focus.length && document.activeElement === document.body) {
    const control = [...app.querySelectorAll<HTMLButtonElement>("button:not(:disabled)")].find(
      (button) => focus.every(([key, value]) => button.dataset[key] === value),
    );
    if (control) control.focus({preventScroll: true});
    else if (keyboard) focusStorageCaller();
  }
}

async function chooseResource(keyboard: boolean, focusKey: string | undefined, expectedPackId?: string, modelKind?: ModelKind, variant?: string) {
  resourceRecoveryRequest++;
  stopResourcePreview();
  const origin = {scroll: window.scrollY, keyboard, focusKey};
  const transfer: ResourceTransfer = {origin, busy: false, failed: false, deleteOriginal: false, modelKind,
    picker: {expectedPackId, variant}};
  resourceTransfer = transfer;
  await pickResource(transfer, keyboard);
}

async function pickResource(transfer: ResourceTransfer, keyboard: boolean) {
  if (!transfer.picker || transfer.preview || transfer.busy || transfer.canceling) return;
  transfer.busy = true;
  transfer.failed = false;
  error = "";
  render();
  window.scrollTo(0, 0);
  try {
    const preview = await engine.chooseResource({
      title: t("resource_import.choose_file"), open: t("common.select"), cancel: t("common.cancel"),
    }, transfer.picker.expectedPackId, transfer.modelKind, transfer.picker.variant);
    if (resourceTransfer !== transfer) {
      if (preview) await engine.cancelResource(preview.token);
      return;
    }
    if (preview) transfer.preview = preview;
    else returnFromResourceTransfer(transfer);
  } catch (failure) {
    console.error(failure);
    transfer.failed = true;
  } finally {
    transfer.busy = false;
    if (resourceTransfer === transfer) {
      render();
      if (keyboard) focusStudyControl("resource-transfer-back");
    }
  }
}

async function restoreResourceImport(destination: string) {
  if (!library?.canImportResources && !library?.canImportModels && !library?.canImportTranslationModels
      && !library?.canImportSpeechModels) return;
  const request = ++resourceRecoveryRequest;
  const current = () => request === resourceRecoveryRequest && page === destination &&
    !resourceTransfer && !selection && !personal && !mistakeDrill && !storageRoutes.length;
  const pending = readPendingResourceImport();
  if (!pending || !current()) return;
  const installed = await recoverResourceImport(pending, current, true);
  if (!installed || !current()) return;
  const snapshot = await engine.storageOverview().catch(failure => {console.error(failure); return undefined;});
  if (!current() || readPendingResourceImport()?.token !== pending.token) return;
  if (snapshot) storageSnapshot = snapshot;
  const alreadyRunning = snapshot?.entries.some(entry => "releaseId" in installed
    ? entry.id === installed.releaseId && entry.modelRelease?.running
    : entry.release?.origin === "installed" && entry.release.running &&
      entry.release.packId === installed.packId && entry.release.revision === installed.revision);
  resourceTransfer = {pending, installed, alreadyRunning, busy: false, failed: false, deleteOriginal: pending.deleteOriginal};
  error = "";
  page = "resources";
  render();
}

function findRelease(id: string | undefined) {
  return storageSnapshot?.entries.find((entry) => entry.id === id && (entry.release || entry.modelRelease));
}

async function selectResourceRelease(id: string | undefined, deactivate = false) {
  const entry = findRelease(id);
  const release = entry?.release ?? entry?.modelRelease;
  if (!entry || !release?.canSelect || releaseStatus?.busy || (deactivate && !entry.modelRelease?.selected)) return;
  const current: ReleaseStatus = {id: entry.id, busy: true};
  releaseStatus = current;
  render();
  try {
    if (entry.modelRelease) await engine.selectInferenceRelease(entry.id, release.fingerprint, deactivate);
    else await engine.selectResourceRelease(entry.id, release.fingerprint);
    await loadStorage();
  } catch (failure) {
    console.error(failure);
    current.error = "resources.release_select_failed";
  } finally {
    current.busy = false;
    if (releaseStatus === current) render();
  }
}

function openReleaseRemoval(id: string | undefined, keyboard: boolean) {
  const entry = findRelease(id);
  if (!entry || !(entry.release ?? entry.modelRelease)?.canRemove) return;
  releaseRemoval = {entry, keyboard, busy: false};
  render();
}

function closeReleaseRemoval() {
  if (releaseRemoval?.busy) return;
  releaseRemoval = undefined;
  render();
  app.querySelector<HTMLButtonElement>('[data-action="resource-remove"]')?.focus({preventScroll: true});
}

async function confirmReleaseRemoval() {
  const current = releaseRemoval;
  const release = current?.entry.release ?? current?.entry.modelRelease;
  if (!current || !release || current.busy) return;
  current.busy = true;
  current.error = undefined;
  render();
  try {
    const result = current.entry.modelRelease
      ? await engine.removeInferenceRelease(current.entry.id, release.fingerprint)
      : await engine.removeResourceRelease(current.entry.id, release.fingerprint);
    if (releaseRemoval !== current) return;
    if (!result.removed) {
      current.error = result.blocked ? `resources.release_remove_${result.blocked}` : "resources.release_remove_failed";
      return;
    }
    stopResourcePreview();
    await loadStorage(false);
    if (releaseRemoval !== current) return;
    releaseRemoval = undefined;
    if (!result.storageReclaimed) error = t("resources.release_space_pending");
    const pack = current.entry.release?.packId;
    const recommendation = pack && storageSnapshot?.recommendedPacks?.some(item => item.packId === pack)
      ? `resource-choose:${pack}` : undefined;
    closeStorage(recommendation, current.keyboard);
  } catch (failure) {
    console.error(failure);
    current.error = "resources.release_remove_failed";
  } finally {
    current.busy = false;
    if (releaseRemoval === current) render();
  }
}

async function watchResourceProgress(transfer: ResourceTransfer, pending: PendingResourceImport) {
  const watching = () => resourceTransfer === transfer && transfer.pending === pending && transfer.busy && !transfer.installed;
  const pollInterval = 250;
  let delay = pollInterval;
  while (watching()) {
    try {
      const progress = await engine.resourceImportProgress(pending.token);
      if (!watching()) return;
      delay = pollInterval;
      if (progress) {
        transfer.progress = progress;
        updateResourceProgress(app, transfer, t, locale);
      }
    } catch (failure) {
      if (!watching()) return;
      if (delay === pollInterval) console.warn("Could not refresh resource import progress", failure);
      delay = 1000;
    }
    await new Promise(resolve => setTimeout(resolve, delay));
  }
}

async function commitResource(keyboard: boolean) {
  const transfer = resourceTransfer;
  if (!transfer?.preview || transfer.busy || transfer.canceling) return;
  const {token, filename, sourceBytes} = transfer.preview;
  const pending = {token, filename, sourceBytes, deleteOriginal: transfer.deleteOriginal};
  transfer.pending = pending;
  transfer.progress = undefined;
  transfer.busy = true;
  transfer.failed = false;
  rememberResourceImport(pending);
  render();
  if (keyboard) focusStudyControl("resource-transfer-back");
  try {
    try {
      const install = engine.installResource(token, pending.deleteOriginal);
      void watchResourceProgress(transfer, pending);
      transfer.installed = await install;
    } catch (failure) {
      if (!transfer.canceling && resourceTransfer === transfer) console.error(failure);
      transfer.installed = await recoverResourceImport(pending, () => resourceTransfer === transfer, true);
      transfer.failed = !transfer.installed;
    }
    if (transfer.installed && resourceTransfer === transfer) await loadStorage();
  } catch (failure) {
    console.error(failure);
  } finally {
    transfer.busy = false;
    if (resourceTransfer === transfer) {
      render();
      if (keyboard && document.activeElement === document.body) focusStudyControl("resource-transfer-back");
    }
  }
}

async function cancelResourceBuild() {
  const transfer = resourceTransfer;
  if (!transfer?.preview || transfer.canceling || !canCancelResourceBuild(transfer)) return;
  transfer.canceling = true;
  render();
  try {
    const token = transfer.preview.token;
    if (await engine.cancelResource(token)) {
      clearResourceImport(token);
      returnFromResourceTransfer(transfer);
    }
  } finally {
    transfer.canceling = false;
    if (resourceTransfer === transfer) render();
  }
}

function returnFromResourceTransfer(transfer: ResourceTransfer) {
  if (resourceTransfer !== transfer) return;
  resourceTransfer = undefined;
  render();
  if (transfer.origin) {
    window.scrollTo(0, transfer.origin.scroll);
    if (transfer.origin.keyboard) {
      const installed = transfer.installed;
      const entry = transfer.origin.focusKey?.startsWith("resource-choose:") && installed && "packId" in installed
        ? storageSnapshot?.entries.find(item => item.release?.packId === installed.packId && item.release.revision === installed.revision)
        : undefined;
      if (focusStudyControl(transfer.origin.focusKey) ||
          (entry && focusStudyControl(storageOpener({page: "detail", entry: entry.id}))) ||
          focusStudyControl("resource-choose")) {
        const control = document.activeElement!;
        const bounds = control.getBoundingClientRect();
        if (bounds.bottom <= 0 || bounds.top >= window.innerHeight) {
          control.scrollIntoView({block: "nearest"});
        }
      } else focusStorageCaller();
    }
  }
  scheduleStorageRefresh();
}

async function closeResource(acknowledge = true) {
  const transfer = resourceTransfer;
  if (!transfer || (acknowledge && (transfer.busy || transfer.canceling))) return;
  if (acknowledge) returnFromResourceTransfer(transfer);
  else resourceTransfer = undefined;
  if (acknowledge && transfer.installed && transfer.pending) {
    clearResourceImport(transfer.pending.token);
  }
  if (transfer.preview && !transfer.installed && !transfer.canceling && !transfer.busy) {
    const token = transfer.preview.token;
    if (await engine.cancelResource(token)) clearResourceImport(token);
  }
}

function openStorage(route: StorageRoute, keyboard: boolean) {
  stopResourcePreview();
  storageRoutes.push({...route, scroll: window.scrollY, keyboard});
  render();
  window.scrollTo(0, 0);
  if (keyboard) focusStudyControl("storage-back");
  if (!storageSnapshot || route.page === "overview" || findRelease(route.entry)) void loadStorage();
}

function closeStorage(returnFocus?: string, keyboard = false) {
  stopResourcePreview();
  const route = storageRoutes.pop();
  if (route?.page === "rebuild") {
    stopCacheRebuild();
    void loadStorage();
  }
  render();
  if (!route) return;
  window.scrollTo(0, route.scroll);
  if ((route.keyboard || keyboard) &&
      !focusStudyControl(returnFocus ?? storageOpener(route), {preventScroll: false})) {
    focusStorageCaller();
  }
}

function focusStorageCaller() {
  focusStudyControl(storageRoutes.length ? "storage-back" : "storage-overview", {preventScroll: false});
}

function stopResourcePreview() {
  const route = storageRoutes[storageRoutes.length - 1];
  const kind = storageSnapshot?.entries.find((entry) => entry.id === route?.entry)?.details?.kind;
  if (kind !== "recordings" && kind !== "systemSpeech" && kind !== "neuralSpeech") return;
  audio?.pause();
  audioRequest++;
}

async function previewResourceVoice(language: string) {
  const route = storageRoutes[storageRoutes.length - 1];
  const entry = storageSnapshot?.entries.find((entry) => entry.id === route?.entry);
  const detail = entry?.details;
  const current = () => route === storageRoutes[storageRoutes.length - 1];
  if (detail?.kind === "recordings" && detail.languages.some((item) => item.tag === language && item.canPreview)) {
    await playSpeech("", language, () => engine.previewResourceRecording(detail.releaseEntry, detail.fingerprint, language), current);
  } else if (detail?.kind === "systemSpeech" && detail.languages.includes(language)) {
    await playSpeech("", language, () => engine.previewSystemVoice(language), current);
  } else if (detail?.kind === "neuralSpeech" && detail.language === language && detail.runnerConfigured && entry?.modelRelease) {
    const {id, modelRelease: {fingerprint}} = entry;
    await playSpeech("", language, () => engine.previewNeuralVoice(id, fingerprint, language), current);
  }
}

async function openCacheCleanup(tier: CleanupTier, articleId?: string) {
  const article = storageSnapshot?.entries.find((entry) => entry.id === `article:${articleId}`);
  const title = article?.title ?? t("storage.cache.all_articles");
  const current: CacheCleanup = {tier, articleId, title, mutation: nextRequestId()};
  cacheCleanup = current;
  render();
  await estimateCacheCleanup(current);
}

async function estimateCacheCleanup(current: CacheCleanup) {
  try {
    current.estimate = await engine.estimateCleanup({articleId: current.articleId, tier: current.tier});
  } catch (failure) {
    console.error(failure);
    current.error = "storage.cache.cleanup_failed";
  }
  if (cacheCleanup === current) render();
}

function closeCacheCleanup() {
  if (cacheCleanup?.busy) return;
  const tier = cacheCleanup?.tier;
  cacheCleanup = undefined;
  render();
  app.querySelector<HTMLButtonElement>(`[data-action="cache-${tier}"]`)?.focus({preventScroll: true});
}

async function confirmCacheCleanup() {
  const current = cacheCleanup;
  if (!current?.estimate || current.busy) return;
  current.busy = true;
  current.error = undefined;
  render();
  try {
    await engine.cleanupAnalysis({articleId: current.articleId, tier: current.tier}, current.estimate.generation, current.mutation);
    current.busy = false;
    if (cacheCleanup === current) {
      closeCacheCleanup();
      await loadStorage();
    }
  } catch (failure) {
    console.error(failure);
    current.busy = false;
    if (failure && typeof failure === "object" && "code" in failure && failure.code === "version_conflict") {
      current.error = "storage.cache.cleanup_changed";
      current.estimate = undefined;
      current.mutation = nextRequestId();
      await estimateCacheCleanup(current);
    } else {
      current.error = "storage.cache.cleanup_failed";
    }
    if (cacheCleanup === current) render();
  }
}

async function openCacheRebuild(articleId: string, keyboard: boolean) {
  const current: CacheRebuild = {articleId, selected: 0, overviewTotal: 1};
  cacheRebuild = current;
  openStorage({page: "rebuild", entry: `article:${articleId}`}, keyboard);
  try {
    current.targets = await engine.rebuildTargets(articleId);
  } catch (failure) {
    console.error(failure);
    current.error = "storage.cache.rebuild_failed";
  }
  if (cacheRebuild === current) render();
}

function stopCacheRebuild() {
  window.clearTimeout(rebuildTimer);
  const id = cacheRebuild?.progress?.taskId;
  cacheRebuild = undefined;
  if (id != null) void engine.cancelRebuild(id).catch(console.error);
}

async function startCacheRebuild(pollId?: number) {
  const current = cacheRebuild;
  const target = current?.targets?.[current.selected];
  if (!current || !target) return;
  const requested = references(preferences, target.language, supported(target.language));
  if (pollId === undefined) {
    current.overviewTotal = 1 + requested.length;
    current.progress = undefined;
    current.error = undefined;
    current.busy = true;
    render();
  }
  try {
    const status = pollId === undefined ? await engine.startRebuild(target.selection, requested) : await engine.pollRebuild(pollId);
    if (cacheRebuild !== current) {
      if (status.taskId != null) void engine.cancelRebuild(status.taskId).catch(console.error);
      return;
    }
    current.progress = status;
    current.error = status.state === "failed" ? "storage.cache.rebuild_failed" : undefined;
    if (status.state === "pending" && status.taskId != null) {
      const id = status.taskId;
      rebuildTimer = window.setTimeout(() => void startCacheRebuild(id), 450);
    }
  } catch (failure) {
    console.error(failure);
    try {
      if (pollId != null) await engine.cancelRebuild(pollId);
      current.progress = undefined;
    } catch (cancellationFailure) {
      console.error(cancellationFailure);
    }
    current.error = "storage.cache.rebuild_failed";
  } finally {
    current.busy = false;
    if (cacheRebuild === current) render();
  }
}

function renderShortcuts() {
  return `<header class="page-header shortcut-header">${backButton("shortcuts-back")}
      <h1>${escape(t("settings.shortcuts.title"))}</h1></header>
    <div class="card shortcut-list">${shortcuts.map((action) => `<button type="button" data-action="edit-shortcut" data-shortcut="${action}">
      <strong>${escape(t(`settings.shortcuts.${shortcutActions[action]}`))}</strong><kbd>${escape(shortcutLabel(action))}</kbd></button>`).join("")}</div>
    <div class="settings-actions">${button("shortcuts-reset", t("settings.shortcuts.reset"), 'class="surface-button"')}</div>`;
}

function editShortcut(action: Shortcut) {
  if (!shortcuts.includes(action)) return;
  const offset = window.scrollY;
  let expectedVersion = studyPreferenceVersion;
  let pending: string | undefined;
  let failure: string | undefined;
  let saving = false;
  const dialog = document.createElement("dialog");
  dialog.className = "shortcut-dialog";
  dialog.setAttribute("aria-labelledby", "shortcut-command");
  dialog.innerHTML = `<section><h2 id="shortcut-command">${escape(t(`settings.shortcuts.${shortcutActions[action]}`))}</h2>
    <label for="shortcut-chord">${escape(t("settings.shortcuts.new_shortcut"))}</label>
    <input id="shortcut-chord" autofocus readonly inputmode="none" placeholder="${escape(t("settings.shortcuts.press_combination"))}" aria-describedby="shortcut-error shortcut-save-error">
    <p id="shortcut-error" role="status" hidden></p>
    <p id="shortcut-save-error" role="status" hidden></p>
    <div class="settings-actions">${button("shortcut-cancel", t("common.cancel"), 'class="surface-button"')}
      ${button("shortcut-save", t("common.save"), 'class="primary" disabled')}</div></section>`;
  const field = dialog.querySelector<HTMLInputElement>("#shortcut-chord")!;
  const validation = dialog.querySelector<HTMLElement>("#shortcut-error")!;
  const status = dialog.querySelector<HTMLElement>("#shortcut-save-error")!;
  const save = dialog.querySelector<HTMLButtonElement>('[data-action="shortcut-save"]')!;
  const cancel = dialog.querySelector<HTMLButtonElement>('[data-action="shortcut-cancel"]')!;
  const validate = () => pending ? bindingError(action, pending, preferences.shortcuts) : undefined;
  const sync = () => {
    const error = validate();
    validation.textContent = error ? t(error) : "";
    validation.hidden = !error;
    status.textContent = failure ? t(failure) : "";
    status.hidden = !failure;
    field.value = pending ? bindingLabel(pending, t) : "";
    field.setAttribute("aria-invalid", String(!!error));
    field.disabled = cancel.disabled = saving;
    save.disabled = saving || !pending || !!error;
    dialog.setAttribute("aria-busy", String(saving));
  };

  field.onkeydown = (event) => {
    const candidate = chord(event);
    if (!candidate || candidate === "Escape" || candidate === "Shift+Tab") return;
    if (candidate === "Tab" && pending && !event.repeat) return;
    event.preventDefault();
    if (event.repeat || saving) return;
    pending = candidate;
    failure = undefined;
    sync();
  };
  dialog.oncancel = (event) => {
    event.preventDefault();
    if (!saving) dialog.close();
  };
  cancel.onclick = () => dialog.close();
  save.onclick = async () => {
    if (!pending || saving || validate()) return;
    saving = true;
    failure = undefined;
    sync();
    const ok = await updateStudySettings("shared", {shortcuts: {...preferences.shortcuts, [action]: pending}},
      expectedVersion, (reason, message) => {
        console.error(reason);
        failure = message;
      });
    saving = false;
    if (ok) {
      if (page === "shortcuts") render();
      dialog.close();
    } else {
      expectedVersion = studyPreferenceVersion;
      failure ??= "draft.error";
      if (page === "shortcuts") render();
      sync();
      field.focus({preventScroll: true});
    }
  };
  dialog.onclose = () => {
    dialog.remove();
    if (page !== "shortcuts") return;
    window.scrollTo(0, offset);
    app.querySelector<HTMLButtonElement>(`[data-shortcut="${action}"]`)?.focus({preventScroll: true});
  };
  document.body.append(dialog);
  dialog.showModal();
}

function summarySources(lesson: Study["lesson"], summary: NonNullable<OverviewAnalysis["summary"]>) {
  const cites = summary.evidence?.filter((index) => Number.isInteger(index) && lesson.sentences[index]);
  if (!cites?.length) return "";
  const scope = JSON.stringify([lesson.id, lesson.revision, summary.digest, cites]);
  const previous = app.querySelector<HTMLDetailsElement>("details[data-summary-sources]");
  const expanded = previous?.open === true && previous.dataset.summarySources === scope;
  return `<details class="summary-sources" data-summary-sources="${escape(scope)}"${expanded ? " open" : ""}>
    <summary data-study-focus="summary-sources">${escape(t("practice.summary.sources"))}${icon("chevron")}</summary>
    <div lang="${escape(lesson.target)}">${cites.map((index) => {
      const line = lesson.sentences[index];
      return `<p data-summary-source="${index}">${dialogueSpeaker(line.speaker, escape)}${readOnlySentenceText(line, lesson.target)}</p>`;
    }).join("")}</div></details>`;
}

function summaryPanel(reading?: LinkedOverview) {
  const article = reading?.article ?? study!;
  const {lesson} = article;
  const result = reading ? reading.result : overviewResult;
  const generated = result?.summary;
  const summary = generated ?? lesson.summary;
  const heading = generated ? "practice.summary.local" : summary ? "practice.summary.pack" : "practice.summary.label";
  const state = result?.state;
  const translationStates = generated?.digest ? result?.translationStates : undefined;
  const status = state === "pending" ? generated ? "practice.summary.preparing_translations" : "practice.summary.preparing"
    : state === "failed" ? "practice.summary.failed" : summary ? "" : "practice.summary.unavailable";
  const translations = summary ? activeReferences(lesson.target).map((tag) => {
    const reference = `data-summary-reference="${escape(tag)}" data-study-focus="summary-reference:${escape(tag)}"`;
    const text = summary.translations[tag];
    if (text) return `<p lang="${escape(tag)}" tabindex="-1" ${reference}>${escape(text)}</p>`;
    const languageName = {language: language(tag)};
    const translationState = translationStates?.[tag];
    if (translationState === "pending") {
      return `<p role="status" tabindex="-1" ${reference}>${escape(t("practice.summary.translation_preparing", languageName))}</p>`;
    }
    if (translationState === "failed" || translationState === "unavailable") {
      const label = translationState === "failed" ? "practice.summary.translation_retry" : "practice.summary.translation_prepare";
      return button("retry-overview-translation", t(label, languageName), `class="surface-button" ${reference}`);
    }
    return "";
  }).join("") : "";
  return `<section class="card summary-panel">
    <div class="panel-header"><h2 tabindex="-1" data-study-focus="summary-heading">${escape(t(heading))}</h2>
    ${summary && (canSpeakSummary(generated, article) || hasLocalVoice(lesson.target))
      ? speaker("speak-summary", t("a11y.read_summary")) : ""}</div>
    ${summary ? `<strong lang="${escape(lesson.target)}">${escape(summary.text)}</strong>${translations}` : ""}
    ${generated ? summarySources(lesson, generated) : ""}
    ${status && !translationStates ? `<p role="status">${escape(t(status))}</p>` : ""}
    ${state === "failed" && !translationStates ? button("retry-overview", t("practice.summary.retry"),
      'class="surface-button" data-study-focus="summary-retry"') : ""}</section>`;
}

function renderOverview(reading?: LinkedOverview) {
  const article = reading?.article ?? study!;
  const {lesson} = article;
  const attribution = articleAttribution(lesson);
  const canStart = !article.checkpoint.complete &&
    (reading ? reading.canStart : !archivedPractice && !occurrence);
  return `<div${canStart ? ' class="overview-with-start"' : ""}><header class="page-header"><div class="title-line">${backButton("overview-back", "common.back", reading ? "personal-overview-back" : "overview-back")}<h1>${escape(t("article.overview"))}</h1></div></header>
    <div class="overview-title"><h2 lang="${escape(lesson.target)}">${escape(lesson.title)}</h2><p>${[escape(lesson.author), attribution].filter(Boolean).join(" · ")}</p></div>
    <div class="overview-grid"><section class="card passage overview-passage">
      <div class="passage-action">${passageSpeaker(article)}</div>
      <div lang="${escape(lesson.target)}">${lesson.sentences.map((line, index) => {
        const name = dialogueSpeaker(line.speaker, escape, lesson.sentences[index - 1]?.speaker);
        return `<p>${name}${readOnlySentenceText(line, lesson.target)}</p>`;
      }).join("")}</div>
    </section>${preferences.summary ? summaryPanel(reading) : ""}</div>
    ${canStart ? `<div class="overview-actions">${button("start", t("practice.begin"),
      'class="primary overview-start" data-study-focus="overview-start"')}</div>` : ""}</div>`;
}

function romanization(unit: Unit) {
  const spelling = unit.romaji ?? (unit.reading ? unit.keys[0] : null);
  return spelling && unit.pronunciation ? `${spelling} (${unit.pronunciation})` : spelling;
}

function inputKeys(keys: string[], line: number, position: number) {
  return study?.inputKeys?.[line]?.[position] ?? keys;
}

function inputHint(unit: Unit, keys: string[], typed: string) {
  return window.typologueInputPreview?.hint?.(unit, keys, typed, study?.romajiRules)
    ?? keys.find((key) => key.startsWith(typed))
    ?? keys[0];
}

function usingIme() {
  return study?.checkpoint.inputProfile?.mode === "japaneseIme";
}

function typingCursor(): TypingCursor {
  const {lesson, checkpoint, inputKeys, romajiRules} = study!;
  const keys: string[] = [];
  if (practiceRecovery?.selection !== selection) {
    for (const pending of pendingInputs) {
      if (typeof pending.edit === "string") break;
      keys.push(pending.edit.key);
    }
  }
  if (keys.length && window.typologueInputPreview) {
    return window.typologueInputPreview.project(checkpoint, keys, lesson.target, checkpoint.inputProfile?.mode,
      lesson.sentences, inputKeys, romajiRules);
  }
  const {sentence, unit, typed, complete} = checkpoint;
  return {sentence, unit, typed, complete, rejected: false};
}

function clearTypingRejection() {
  if (!typingRejection) return;
  window.clearTimeout(typingRejection.timer);
  typingRejection = undefined;
  for (const unit of app.querySelectorAll("[data-typing-lines] .unit.rejected, [data-focus-typing-strip].rejected")) {
    unit.classList.remove("rejected");
  }
}

function flashTypingRejection({sentence, unit, complete}: TypingCursor) {
  if (complete || !selection || !study || !inActiveStudy() || practiceLeaving === selection || document.hidden) return;
  clearTypingRejection();
  typingRejection = {
    selection, sessionId: study.checkpoint.sessionId, sentence, unit,
    timer: window.setTimeout(clearTypingRejection, 280),
  };
}

function previewTypingFeedback() {
  const pending = pendingInputs.at(-1);
  if (!pending || pending !== latestTypingInput || !window.typologueInputPreview ||
      practiceRecovery || pendingInputs.some(({edit}) => typeof edit === "string")) return;
  const cursor = typingCursor();
  latestTypingInput = undefined;
  if (cursor.rejected) flashTypingRejection(cursor);
  else clearTypingRejection();
}

function finishTypingFeedback(pending: PendingInput, rejected: boolean) {
  if (pending === latestTypingInput) {
    latestTypingInput = undefined;
    if (rejected) flashTypingRejection(typingCursor());
  }
  previewTypingFeedback();
}

function typingUnit(unit: Unit, line: number, position: number, state: TypingCursor) {
  const checkpoint = study!.checkpoint;
  const active = line === state.sentence && position === state.unit;
  const reachedByPreview = line > checkpoint.sentence || (line === checkpoint.sentence && position >= checkpoint.unit);
  const skipped = !reachedByPreview && checkpoint.skipped?.some(([sentence, unit]) => sentence === line && unit === position);
  const done = !skipped && (line < state.sentence || (line === state.sentence && position < state.unit));
  const rejected = typingRejection && typingRejection.selection === selection &&
    typingRejection.sessionId === checkpoint.sessionId && typingRejection.sentence === line &&
    typingRejection.unit === position;
  const cls = active ? (rejected ? "active rejected" : "active") : done ? "done" : "pending";
  const target = study!.lesson.target;
  const partialLatin = active && target === "en" && state.typed.length > 0;
  const {showFurigana, showRomajiOnKana} = preferences.languageProfiles.ja.display;
  const reading = target === "ja" && showFurigana ? unit.reading : null;
  const romaji = target === "ja" && showRomajiOnKana ? romanization(unit) : null;
  const kanaLine = reading ? escape(reading) : showFurigana && unit.pronunciation ? "&nbsp;" : "";
  const pronunciationClass = unit.pronunciation ? ' class="contextual-pronunciation"' : "";
  const visible = reading || romaji
    ? `<ruby>${escape(unit.text)}<rt>${romaji ? `<span${pronunciationClass}>${escape(romaji)}</span>` : ""}${kanaLine && romaji ? "<br>" : ""}${kanaLine}</rt></ruby>`
    : partialLatin
      ? `<span class="ink-prefix">${escape(unit.text.slice(0, state.typed.length))}</span><span class="ink-next">${escape(unit.text.slice(state.typed.length))}</span>`
      : escape(unit.text);
  const keys = inputKeys(unit.keys, line, position);
  if (target === "ja" && (unit.reading || unit.romaji)) {
    return readingGroup(unit, {
      reading, romaji, escape,
      typing: {state: cls, hint: "", typed: active ? state.typed : "", line, position,
        button: keys.length > 0 && !!unit.text.trim(), currentLine: line === checkpoint.sentence},
    });
  }
  const caret = active ? typingCaret(line, position) : "";
  if (!keys.length || !unit.text.trim()) return `<span class="unit ${cls}">${visible}${caret}</span>`;
  return `<span class="unit ${cls}"><button type="button" data-action="word" data-word="${position}"
    ${line === checkpoint.sentence ? `data-study-focus="word:${line}:${position}"` : "disabled"}>${visible}</button>${caret}</span>`;
}

const compactTypingMedia = window.matchMedia("(max-width: 767px)");
compactTypingMedia.addEventListener("change", () => {
  if (inActiveStudy()) paintPendingInput(false);
});

function focusTypingStripHtml() {
  if (!study) return "";
  const {lesson, checkpoint} = study;
  const state = typingCursor();
  const sentenceIndex = Math.min(state.sentence, lesson.sentences.length - 1);
  const sentence = lesson.sentences[sentenceIndex];
  if (!sentence) return "";
  const maxChars = compactTypingMedia.matches ? 6 : 12;
  const entries = sentence.units.map((unit, position) => ({keys: inputKeys(unit.keys, sentenceIndex, position)}));
  const activeUnit = state.complete ? sentence.units.length : state.unit;
  const activeUnitObj = sentence.units[activeUnit];
  const activeKeys = activeUnitObj ? entries[activeUnit]?.keys ?? [] : [];
  const activeHint = activeUnitObj && !state.complete ? (inputHint(activeUnitObj, activeKeys, state.typed) ?? "") : "";
  const rejected = !!(typingRejection && typingRejection.selection === selection &&
    typingRejection.sessionId === checkpoint.sessionId && typingRejection.sentence === sentenceIndex &&
    typingRejection.unit === activeUnit);
  const win = window.typologueInputPreview?.slidingWindow?.(entries, activeUnit, state.typed, activeHint, maxChars);
  if (!win || !win.items.length) {
    return `<div class="focus-typing-strip is-empty" data-focus-typing-strip data-window-max="${maxChars}" dir="ltr" aria-hidden="true"></div>`;
  }
  const glyphs = win.items.map((item) => {
    const isSpace = item.ch === " ";
    const classes = `focus-key ${item.role}${item.wordEnd ? " word-end" : ""}${isSpace ? " space-key" : ""}`;
    const baseOpacity = item.role === "next" ? 1
      : item.role === "done" ? (isSpace ? 0.55 : 1)
      : (isSpace ? 0.22 : 0.36);
    const effectiveOpacity = Math.max(0.12, Math.min(1, item.opacity * baseOpacity));
    const style = effectiveOpacity < 0.999 ? ` style="opacity:${effectiveOpacity.toFixed(2)}"` : "";
    const text = isSpace ? "\u00b7" : escape(item.ch);
    return `<span class="${classes}"${style}>${text}</span>`;
  }).join("");
  return `<div class="focus-typing-strip${rejected ? " rejected" : ""}" data-focus-typing-strip
    data-window-max="${maxChars}" data-clipped-left="${win.clippedLeft}" data-clipped-right="${win.clippedRight}"
    dir="ltr" aria-live="off">${glyphs}</div>`;
}

function typingLines() {
  const {lesson} = study!;
  const state = typingCursor();
  const current = Math.min(state.sentence, lesson.sentences.length - 1);
  const first = activeWork ? Math.max(0, current - 2) : 0;
  const visible = activeWork ? lesson.sentences.slice(first, current + 7) : lesson.sentences;
  return visible.map((line, index) => {
    const number = first + index;
    const relation = number === current ? "current" : number < current ? "previous" : "upcoming";
    const name = dialogueSpeaker(line.speaker, escape, visible[index - 1]?.speaker);
    const renderedUnits = line.units.map((unit, position) => ({text: unit.text, html: typingUnit(unit, number, position, state)}));
    const joinedUnits = lesson.target === "ja" || activeWork
      ? groupTrailingPunctuation(renderedUnits)
      : renderedUnits.map((item) => item.html).join("");
    return `<p class="line ${lesson.target === "ja" ? "reading-line" : ""} ${relation}">${name}${joinedUnits}</p>`;
  }).join("");
}

function paintPendingInput(advanceCaret = false) {
  const lines = app.querySelector<HTMLElement>("[data-typing-lines]");
  if (!lines || !study) return;
  const focused = studyControlFocus();
  const caret = passageCaret(app);
  const stripSlot = app.querySelector<HTMLElement>("[data-focus-typing-slot]");
  if (stripSlot) stripSlot.innerHTML = focusTypingStripHtml();
  lines.innerHTML = typingLines();
  observeReadings(app);
  movePassageCaret(app, caret, advanceCaret);
  restoreStudyControlFocus(focused);
}

let typingRevealFrame = 0;

function syncFocusStripStickyOffset() {
  const row = app.querySelector<HTMLElement>(".passage-top-row");
  if (!row) return;
  const toolbar = app.querySelector<HTMLElement>(".focus-toolbar");
  const top = toolbar ? Math.max(0, Math.ceil(toolbar.getBoundingClientRect().height) - 1) : 0;
  row.style.setProperty("--focus-strip-top", `${top}px`);
}

function revealTypingTarget() {
  if (!inActiveStudy()) return;
  const selected = selection;
  window.cancelAnimationFrame(typingRevealFrame);
  typingRevealFrame = window.requestAnimationFrame(() => {
    if (!inActiveStudy() || selection !== selected || practiceLeaving === selected || document.hidden) return;
    syncFocusStripStickyOffset();
    const units = [...app.querySelectorAll<HTMLElement>("[data-typing-lines] .unit.active")]
      .filter((unit) => unit.getClientRects().length && getComputedStyle(unit).visibility === "visible");
    if (!units.length) return;
    const first = units[0].getBoundingClientRect();
    const last = units.at(-1)!.getBoundingClientRect();
    const hint = units[0].querySelector(".hint")?.getBoundingClientRect();
    const viewport = window.visualViewport;
    const toolbarBottom = app.querySelector(".focus-toolbar")?.getBoundingClientRect().bottom;
    const stripBottom = app.querySelector(".passage-top-row")?.getBoundingClientRect().bottom;
    const top = Math.max(viewport?.offsetTop ?? 0, toolbarBottom ?? 0, stripBottom ?? 0) + 12;
    const rail = matchMedia("(max-width: 767px)").matches ? app.querySelector(".rail") : null;
    const bottom = Math.min(
      (viewport?.offsetTop ?? 0) + (viewport?.height ?? window.innerHeight),
      rail?.getBoundingClientRect().top ?? Infinity,
      usingIme() && !input.hidden ? input.getBoundingClientRect().top : Infinity,
    ) - 12;
    if (bottom <= top) return;
    let end = Math.max(last.bottom, hint?.bottom ?? first.bottom);
    if (end - first.top > bottom - top) end = first.bottom;
    const delta = first.top < top ? first.top - top : Math.max(0, end - bottom);
    if (Math.abs(delta) >= 1) window.scrollBy(0, delta);
  });
}

function studyControlFocus() {
  const active = document.activeElement;
  if (!(active instanceof HTMLElement) || !app.contains(active) || !active.dataset.studyFocus) return;
  const search = active instanceof HTMLInputElement && active.type === "search" ? active : undefined;
  const selection = search && search.selectionStart !== null && search.selectionEnd !== null
    ? [search.selectionStart, search.selectionEnd, search.selectionDirection ?? "none"] as const : undefined;
  return {key: active.dataset.studyFocus, keyboard: active.matches(":focus-visible, [data-study-keyboard-focus]"), selection};
}

function focusStudyControl(key?: string, {preventScroll = true, keyboard = true} = {}) {
  if (!key) return false;
  const control = [...app.querySelectorAll<HTMLElement>(`[data-study-focus="${CSS.escape(key)}"]`)]
    .find((item) => !item.matches(":disabled") && item.getClientRects().length && getComputedStyle(item).visibility === "visible");
  control?.focus({preventScroll});
  if (control === document.activeElement && keyboard) control.setAttribute("data-study-keyboard-focus", "");
  return !!control;
}

function restoreStudyControlFocus(focused: ReturnType<typeof studyControlFocus>) {
  if (!focused || document.activeElement !== document.body || !focusStudyControl(focused.key, {keyboard: focused.keyboard})) return;
  const control = document.activeElement;
  if (focused.selection && control instanceof HTMLInputElement && control.type === "search") {
    control.setSelectionRange(...focused.selection);
  }
}

function switchFocusMode(restoreControl: boolean) {
  focus = !focus;
  peek = false;
  lookupReturnFocus = undefined;
  render();
  if (restoreControl) focusStudyControl("mode");
  if (restoreControl && !focus) {
    window.cancelAnimationFrame(typingRevealFrame);
    app.querySelector('[data-study-focus="mode"]')?.scrollIntoView({block: "nearest"});
  } else revealTypingTarget();
}

function openFocusLookup(opener: HTMLButtonElement, keyboard: boolean) {
  lookupReturnFocus = opener.dataset.studyFocus ?? "lookup";
  peek = true;
  render();
  if (keyboard) focusStudyControl("close-lookup", {preventScroll: false});
}

function dismissLookup(restoreControl: boolean, keyboard = true) {
  const opener = lookupReturnFocus;
  lookupReturnFocus = undefined;
  peek = false;
  render();
  if (focus && restoreControl && !focusStudyControl(opener, {keyboard})) focusStudyControl("lookup", {keyboard});
}

function showWordReading(language: string) {
  return language !== "en" || preferences.languageProfiles.en.display.showIPA;
}

function studyKanjiComponents(written: string) {
  const rows = [];
  for (const character of new Set(written)) {
    const components = componentsByKanji[character];
    if (components) rows.push(`<li>${escape(character)} = ${escape(components.join(" + "))}</li>`);
  }
  if (!rows.length) return "";
  return `<section class="kanji-components">
    <header>
      <h3>${escape(t("practice.kanji_components"))}</h3>
      <small>${escape(kanjiComponents.source)}</small>
    </header>
    <ul lang="ja">${rows.join("")}</ul>
  </section>`;
}

function studyKanjiReference({entries, source: evidence}: KanjiLookupResult) {
  if (!entries.length) return "";
  const field = (key: string, values: string[], lang: string) => values.length
    ? `<dt>${escape(t(key))}</dt><dd lang="${lang}">${escape(values.join(locale === "en" ? ", " : "\u3001"))}</dd>`
    : "";
  const citation = evidence && source("kanjidic2", `${evidence.name} ${evidence.edition}`, evidence.url, false);
  return `<section class="kanji-components kanji-reference" aria-labelledby="study-kanji-reference-title" data-kanji-reference>
    <header><h3 id="study-kanji-reference-title">${escape(t("practice.kanji_reference"))}</h3>${citation ? `<small>${citation}</small>` : ""}</header>
    <ul>${entries.map((entry) => `<li data-kanji-character="${escape(entry.character)}">
      <div class="kanji-reference-character"><strong lang="ja">${escape(entry.character)}</strong>
        <span>${escape(t("practice.kanji_strokes", {count: entry.strokeCount}))}</span></div>
      <dl>${field("practice.kanji_on", entry.onReadings, "ja")}${field("practice.kanji_kun", entry.kunReadings, "ja")}
        ${field("practice.kanji_names", entry.nameReadings, "ja")}${field("practice.kanji_english_meanings", entry.meanings, "en")}</dl>
    </li>`).join("")}</ul></section>`;
}

function updateKanjiReference() {
  const slot = app.querySelector<HTMLElement>("[data-kanji-reference-slot]");
  const address = slot && currentAddress(true);
  if (!slot || !address || address.unit === undefined) return;
  const key = JSON.stringify(address);
  const existing = kanjiLookups.get(key);
  if (existing) {
    if (existing.result) slot.innerHTML = studyKanjiReference(existing.result);
    return;
  }
  if (kanjiLookups.size >= 32) {
    const oldest = kanjiLookups.keys().next();
    if (!oldest.done) kanjiLookups.delete(oldest.value);
  }
  const pending: {result?: KanjiLookupResult} = {};
  kanjiLookups.set(key, pending);
  void engine.lookupKanji({...address, unit: address.unit}).then((result) => {
    if (kanjiLookups.get(key) !== pending) return;
    pending.result = result;
    if (JSON.stringify(currentAddress(true)) === key) {
      const currentSlot = app.querySelector<HTMLElement>("[data-kanji-reference-slot]");
      if (currentSlot) currentSlot.innerHTML = studyKanjiReference(result);
    }
  }).catch((failure) => {
    if (kanjiLookups.get(key) !== pending) return;
    kanjiLookups.delete(key);
    if (JSON.stringify(currentAddress(true)) === key) console.error(failure);
  });
}

function wordPanel() {
  const checkpoint = study!.checkpoint;
  const target = study!.lesson.target;
  const position = wordIndex ?? checkpoint.unit;
  const unit = study!.lesson.sentences[checkpoint.sentence]?.units[position];
  const closeLookup = escape(t("practice.focus.close_lookup"));
  const close = focus ? `<button type="button" class="icon-button" data-action="close-peek" data-study-focus="close-lookup"
    aria-label="${closeLookup}" title="${closeLookup}">${icon("close")}</button>` : "";
  if (!unit || !unit.text.trim()) return `${close}<p>${escape(t("draft.no_definition"))}</p>`;
  const contextSense = senses.find((sense) => sense.source === "editorial");
  const dictionary = senses.filter((sense) =>
    sense.source !== "editorial" && (sense.gloss !== contextSense?.gloss || sense.levelAssignments?.length));
  const displayed = contextSense ? [contextSense, ...(moreDefinitions ? dictionary : [])] : dictionary;
  const reading = showWordReading(target) ? unit.reading || romanization(unit) || senses.find((sense) => sense.reading)?.reading : undefined;
  const {showFurigana, showRomajiOnKana} = preferences.languageProfiles.ja.display;
  const input = target === "ja" && (!showFurigana || !showRomajiOnKana)
    ? inputHint(unit, inputKeys(unit.keys, checkpoint.sentence, position), position === checkpoint.unit ? checkpoint.typed : "")
    : undefined;
  return `<header class="panel-header"><div><h2 lang="${escape(target)}">${escape(unit.text)}</h2>
    ${reading ? `<div class="reading">${escape(reading)}</div>` : ""}
    ${input ? `<div class="reading" data-word-input>${escape(t("practice.typing_hint", {input}))}</div>` : ""}</div>
    <div class="word-panel-actions">${hasReviewAudio(checkpoint.sentence, position) ? speaker("speak-word", t("a11y.read_current_word"), shortcutLabel("speakWord"), "word-audio") : ""}${close}</div></header>
    <div data-contextual-word="${wordIndex ?? checkpoint.unit}"></div>
    ${displayed.length ? `<ul class="sense-list">${displayed.map((sense) => {
      const labels = classificationLabels(sense);
      return `<li data-source="${escape(sense.source)}" data-entry="${escape(sense.entry)}">${escape(sense.gloss)}
        ${labels ? `<small>${escape(labels)}</small>` : ""}
        ${sense.source !== "editorial" ? `<small>${source(sense.source)}</small>` : ""}</li>`;
    }).join("")}</ul>` :
      `<p>${escape(t("draft.no_definition"))}</p>`}
    ${contextSense && dictionary.length ? button("definitions", t("draft.more_definitions"), `aria-expanded="${moreDefinitions}" class="definitions-toggle"`) : ""}
    ${!focus && target === "ja" ? studyKanjiComponents(unit.text) : ""}
    ${!focus && target === "ja" && library?.sources.kanjidic2 && /\p{Script=Han}/u.test(unit.text)
      ? '<div data-kanji-reference-slot></div>' : ""}
    ${!focus ? renderWordSpellingBlock(target, unit.text, checkpoint.sentence) : ""}
    ${!focus && !preferences.showStudyGrammar ? "<div data-contextual-retry></div>" : ""}
    ${focus ? "" : button("review-current-word", t("practice.view_word"), 'class="surface-button" data-study-focus="study-word-detail"')}`;
}

function grammarPanel() {
  const {lesson, checkpoint} = study!;
  const sentence = lesson.sentences[checkpoint.sentence];
  const reference = activeReference();
  const points = reference ? sentence.grammar : [];
  const address = JSON.stringify([selection?.lessonId, selection?.revision, checkpoint.sessionId, checkpoint.sentence]);
  return `<h2 id="study-grammar-title">${escape(t("practice.grammar.current_sentence"))}</h2>${points.length ?
    `<div class="study-grammar-list" data-study-grammar="${escape(address)}" role="group" aria-labelledby="study-grammar-title" tabindex="0">${points.map((item, point) =>
    `<article class="grammar-point" data-grammar-point="${point}"><div><strong>${escape(item.form)}</strong><p>${escape(item.explanation[reference!] ?? "")}</p></div>
      ${item.levelAssignments?.length ? `<small>${escape(levelLabels(item.levelAssignments))}</small>` : ""}
      <div data-contextual-grammar="${checkpoint.sentence}:${point}"></div>
      <small lang="${escape(lesson.target)}">${escape(sentence.text)}</small>
      ${button("review-occurrence", t("practice.locate_source_sentence"), `class="surface-button" data-study-focus="study-grammar-source:${checkpoint.sentence}:${point}" ${anchorData({sentence: checkpoint.sentence, units: item.anchor})}`)}
      ${button("personal-grammar", t("favorites.view_grammar"), `class="surface-button" data-sentence="${checkpoint.sentence}" data-point="${point}"`)}</article>`
  ).join("")}</div>` : `<p data-contextual-empty>${escape(t("draft.no_grammar"))}</p>`}<div data-contextual-retry></div>`;
}

function readStudyGrammarPosition(): StudyGrammarPosition | undefined {
  const list = app.querySelector<HTMLElement>("[data-study-grammar]");
  if (!list?.clientHeight) return undefined;
  const address = list.dataset.studyGrammar!;
  const top = list.getBoundingClientRect().top;
  if (list.scrollTop > 0) {
    for (const card of list.querySelectorAll<HTMLElement>("[data-grammar-point]")) {
      const rect = card.getBoundingClientRect();
      if (rect.bottom > top) return {address, point: card.dataset.grammarPoint, offset: rect.top - top};
    }
  }
  return {address, offset: 0};
}

function restoreStudyGrammarPosition(position?: StudyGrammarPosition) {
  if (!position) return;
  const list = app.querySelector<HTMLElement>("[data-study-grammar]");
  if (!list?.clientHeight || list.dataset.studyGrammar !== position.address) return;
  const card = [...list.querySelectorAll<HTMLElement>("[data-grammar-point]")]
    .find((item) => item.dataset.grammarPoint === position.point);
  if (card) list.scrollTop += card.getBoundingClientRect().top - list.getBoundingClientRect().top - position.offset;
  else list.scrollTop = 0;
}

function reviewHeader(key: string, action: string, backLabel = "common.back", focusKey?: string) {
  return `<header class="page-header"><div class="title-line">${backButton(action, backLabel, focusKey)}<h1>${escape(t(key))}</h1></div></header>`;
}

function reviewPassage() {
  return `<section class="card passage overview-passage review-reading"><div class="passage-action">
      ${passageSpeaker(study!)}
    </div><div>${reviewSentences()}</div></section>`;
}

function reviewSentences() {
  const {lesson, checkpoint} = study!;
  const skipped = new Map<number, Set<number>>();
  for (const [sentence, unit] of checkpoint.skipped ?? []) {
    const marked = skipped.get(sentence) ?? new Set<number>();
    marked.add(unit);
    skipped.set(sentence, marked);
  }
  return lesson.sentences.map((line, index) => {
    const marked = skipped.get(index);
    const text = readOnlySentenceText(line, lesson.target, marked);
    const name = dialogueSpeaker(line.speaker, escape, lesson.sentences[index - 1]?.speaker);
    return `<p>${name}<span lang="${escape(lesson.target)}">${text}</span>${marked ? sentenceCoverage("review.sentence_skipped") : ""}</p>`;
  }).join("");
}

function renderPortionCompletion() {
  const article = study!;
  const {lesson} = article;
  const work = activeWork!;
  const amount = t("portion.character_count", {count: work.characters});
  const details = work.chapter ? t("review.portion_chapter_amount", {chapter: work.chapter, amount}) : amount;
  const audio = passageSpeaker(article);
  return `${reviewHeader("review.portion_complete", "review-library", "draft.back_to_library")}
    <div class="portion-completion"><section class="card passage"><h2 lang="${escape(lesson.target)}">${escape(lesson.title)}</h2>
    <div class="reading">${escape(details)}</div>
    <div class="portion-excerpt">${reviewSentences()}</div>${audio ? `<div class="passage-action">${audio}</div>` : ""}</section>
    <div class="portion-review-actions">${button("review-open", t("review.open"), 'class="surface-button" data-study-focus="portion-review"')}
      ${button("portion-next", t("review.choose_next_portion"), 'class="primary" data-study-focus="portion-next"')}</div>
    ${button("personal-elements", t("review.language_elements"), 'class="surface-button" data-study-focus="review-elements"')}
    ${passageMistakesButton()}
    ${button("restart", t("draft.restart"), 'class="surface-button"')}</div>`;
}

function passageMistakesButton() {
  return button("mistakes-open", t("mistakes.title"), 'class="surface-button mistake-entry" data-current="true" data-study-focus="review-mistakes"');
}

function nextCourseLesson() {
  if (!study?.checkpoint.complete || activeWork || archivedPractice || !library?.canPreviewArticleOverview) return;
  const {id, revision, target} = study.lesson;
  const current = library.lessons.find((item) => item.id === id && item.revision === revision);
  return library.lessons.find((item) => item.id === current?.nextLessonId && item.target === target && !item.historical);
}

function renderReview() {
  const {lesson, checkpoint, metrics} = study!;
  const countLabel = (key: string) => archivedPractice && !checkpoint.complete ? `${t("review.article_tab")} \u00b7 ${t(key)}` : t(key);
  const archiveWhen = archivedPractice && archiveDate(archivedPractice);
  const score = accuracy();
  const unavailable = t("practice.metrics.unavailable");
  const values = [
    [duration(checkpoint.elapsedMs), t("review.metric.study_time")],
    [paceText(checkpoint.elapsedMs, "practice.metrics.unavailable"), t("review.metric.pace")],
    [score === undefined ? unavailable : `${score}%`, t("review.metric.accuracy"), t("draft.total_errors", {count: checkpoint.errors})],
    [metrics?.characters ?? unavailable, countLabel("common.units.characters")],
    [metrics?.words ?? unavailable, countLabel("common.units.words")],
    [`${Math.min(checkpoint.sentence, lesson.sentences.length)} / ${lesson.sentences.length}`, t("common.units.sentences")],
  ] as const;
  const tabs = {article: "review.article_tab", word: "practice.word_tab", grammar: "practice.grammar_tab"} as const;
  const content = reviewTab === "article"
    ? `<div class="overview-grid">${reviewPassage()}${preferences.summary ? summaryPanel() : ""}</div>`
    : reviewTab === "word" ? renderReviewWords() : renderReviewGrammar();
  const fromCompletion = portionReviewCaller && "scroll" in portionReviewCaller;
  const next = nextCourseLesson();
  return `${reviewHeader("review.title", "review-back", fromCompletion ? "common.back" : "draft.back_to_library",
    archivedPractice ? "archive-back" : portionReviewCaller ? "portion-review-back" : "lesson-review-back")}
    <div class="review-title" ${archivedPractice ? `data-archived-session="${escape(archivedPractice.id)}"` : ""}><div class="review-identity">
      <h2 lang="${escape(lesson.target)}">${escape(lesson.title)}</h2>
      <strong class="${checkpoint.complete ? "" : "review-unfinished"}">${escape(archivedPractice ? archiveStatus(archivedPractice) : t("draft.complete"))}</strong>
      ${archivedPractice ? `<span class="review-archive-scope">${escape(archivedScope(archivedPractice))}
        ${archiveWhen ? ` \u00b7 <time datetime="${archiveWhen}">${archiveTime(archiveWhen)}</time>` : ""}</span>` : ""}
    </div><div class="review-heading-actions">
      ${next ? button("review-next-lesson", t("review.next_lesson"), `class="primary review-next-lesson" data-study-focus="review-next-lesson" aria-label="${escape(t("review.next_lesson_named", {title: next.title}))}"`) : ""}
      ${button("personal-elements", t("review.language_elements"), 'class="surface-button review-elements" data-study-focus="review-elements"')}
    </div></div>
    <section class="card completion completion-metrics" data-review-tab="${reviewTab}">${values.map(([value, label, detail]) =>
      `<p><strong>${escape(value)}</strong><span>${escape(label)}</span>${detail ? `<span>${escape(detail)}</span>` : ""}</p>`).join("")}</section>
    <div data-review-tabs-start></div>
    <div class="tabs review-tabs" role="group" aria-label="${escape(t("review.title"))}">${Object.entries(tabs).map(([key, label]) =>
      button("review-tab", t(label), `data-tab="${key}" data-study-focus="review-tab:${key}" aria-pressed="${reviewTab === key}"`)).join("")}</div>
    ${content}
    ${reviewTab === "article" && checkpoint.complete && !archivedPractice ? passageMistakesButton() : ""}
    ${reviewTab === "article" && !activeWork && !archivedPractice ? button("restart", t("draft.restart"), 'class="surface-button review-restart"') : ""}`;
}

function anchorData(anchor: ReviewAnchor) {
  return `data-sentence="${anchor.sentence}" data-start="${anchor.units[0]}" data-end="${anchor.units[1]}"`;
}

function mistypedUnits() {
  return new Set(study?.checkpoint.mistyped?.map(([line, unit]) => `${line}:${unit}`));
}

function wordAnchor(word: ReviewWord): ReviewAnchor {
  const mistakes = word.id && reviewFilter === "mistyped" ? mistypedUnits() : undefined;
  const observed = mistakes && word.occurrences.find(([line, position]) => mistakes.has(`${line}:${position}`));
  const [sentence, unit] = observed ?? word.occurrences[0];
  return {sentence, units: [unit, unit + 1]};
}

function reviewSourcePane(anchor: ReviewAnchor, compactKey: string) {
  const {lesson} = study!;
  return `<aside class="card review-source-pane"><h2>${escape(t("review.original_sentence"))}</h2>
    ${dialogueSpeaker(lesson.sentences[anchor.sentence].speaker, escape)}
    <p lang="${escape(lesson.target)}">${reviewExcerpt(anchor)}</p>
    ${button("review-occurrence", t("review.view_article"), `class="surface-button" data-study-focus="review-pane-source"
      data-compact-focus="${escape(compactKey)}" ${anchorData(anchor)}`)}</aside>`;
}

function levelLabels(assignments: LevelAssignment[] = []) {
  return [...new Set(assignments.map((assignment) => levelLabel(assignment, locale, t)))].join(" · ");
}

function classificationLabels(sense: Sense) {
  const tags = wordClassificationLabels(sense.classifications, t);
  tags.push(levelLabels(sense.levelAssignments));
  return [...new Set(tags.filter(Boolean))].join(" · ");
}

function reviewLevelFilters(assignments: LevelAssignment[], target: "word" | "grammar") {
  const selected = target === "word" ? reviewWordLevels : reviewGrammarLevels;
  const required = new Map<LevelScheme, string>();
  const controls = levelSchemes.map((scheme) => {
    const options = new Map(assignments.filter((assignment) => assignment.scheme === scheme)
      .map((assignment) => [levelKey(assignment), assignment]));
    if (!options.size) return "";
    const multipleSources = new Set([...options.values()].map(({source, revision}) => `${source}:${revision}`)).size > 1;
    const current = selected[scheme];
    const selection = current ? options.get(current) : undefined;
    if (current && options.has(current)) required.set(scheme, current);
    return `<label class="select-control level-filter"><span>${escape(t(`review.classification.${scheme}`))}</span>
      <select id="review-level-${target}-${scheme}"${selection ? ` title="${escape(`${selection.sourceName} · ${selection.edition}`)}"` : ""}>
        <option value="">${escape(t("common.all"))}</option>
        ${[...options].map(([value, assignment]) => {
          const label = levelLabel(assignment, locale, t);
          return [value, multipleSources ? `${label} · ${assignment.sourceName} · ${assignment.edition}` : label];
        }).sort((a, b) => a[1].localeCompare(b[1], locale)).map(([value, label]) =>
          `<option value="${escape(value)}" ${value === current ? "selected" : ""}>${escape(label)}</option>`).join("")}
      </select></label>`;
  }).join("");
  return {
    controls,
    matches: (levels: LevelAssignment[] = []) => [...required].every(([scheme, key]) =>
      levels.some((assignment) => assignment.scheme === scheme && levelKey(assignment) === key)),
  };
}

function renderReviewWords() {
  if (!activeReference()) return `<p>${escape(t("review.reference_required"))}</p>`;
  if (reviewWordsFailed) return `<p role="status">${escape(t("review.vocabulary_failed"))}</p>${button("review-reload-words", t("draft.reload"), 'class="surface-button"')}`;
  const available = reviewWords;
  if (!available) return `<p role="status">${escape(t("draft.loading"))}</p>`;
  const labels = {all: "common.all", unfamiliar: "review.unfamiliar_words", mistyped: "review.mistyped_words"} as const;
  const mistakes = mistypedUnits();
  const options = classificationAxes.map((axis) => ({
    axis,
    values: [...new Set(available.flatMap((word) => (word.sense.classifications?.tags ?? [])
      .filter((tag) => tag.axis === axis).map((tag) => tag.value)))],
  })).filter(({values}) => values.length);
  const hasNouns = options.some(({axis, values}) => axis === "partOfSpeech" && values.includes("noun"));
  const nounsOnly = hasNouns && reviewClassifications.partOfSpeech === "noun";
  const levels = reviewLevelFilters(available.flatMap(({sense}) => sense.levelAssignments ?? []), "word");
  const filters = options.flatMap(({axis, values}) => {
    const value = reviewClassifications[axis];
    return value && values.includes(value) ? [{axis, value}] : [];
  });
  const words = available.filter((word) => (reviewFilter === "all"
    || (reviewFilter === "unfamiliar" && word.unfamiliar)
    || (reviewFilter === "mistyped" && word.occurrences.some(([line, unit]) => mistakes.has(`${line}:${unit}`))))
    && filters.every(({axis, value}) => word.sense.classifications?.tags.some((tag) => tag.axis === axis && tag.value === value))
    && levels.matches(word.sense.levelAssignments));
  const selected = words.find((word) => word.id === reviewWordId) ?? words[0];
  return `<div class="review-filters" role="group" aria-label="${escape(t("review.word_filter"))}">${Object.entries(labels).map(([key, label]) =>
    button("review-word-filter", t(label), `data-filter="${key}" data-study-focus="review-word-filter:${key}"
      aria-pressed="${reviewFilter === key && (key !== "all" || !nounsOnly)}"`) + (key === "all" && hasNouns
        ? button("review-noun-filter", t("review.classification.noun"), `data-study-focus="review-noun-filter" aria-pressed="${nounsOnly}"`) : "")).join("")}</div>
    ${options.length || levels.controls ? `<div class="review-filters">${options.map(({axis, values}) =>
      `<label class="select-control"><span>${escape(t(`review.classification.${axis}`))}</span><select id="review-classification-${axis}">
        <option value="">${escape(t("common.all"))}</option>
        ${values.map((value) => ({value, label: t(`review.classification.${value}`)}))
          .sort((a, b) => axis === "publisherGrade" ? publisherGrades.indexOf(a.value) - publisherGrades.indexOf(b.value)
            : a.label.localeCompare(b.label, locale))
          .map(({value, label}) => `<option value="${escape(value)}" ${value === reviewClassifications[axis] ? "selected" : ""}>${escape(label)}</option>`).join("")}
      </select></label>`).join("")}${levels.controls}</div>` : ""}
    ${words.length ? `<div class="review-grid"><div class="review-result-list">${words.map((word) => {
      const classifications = classificationLabels(word.sense);
      const view = escape(t("a11y.view_item", {item: word.sense.headword}));
      return `<article class="card review-word-row">
        <button type="button" class="review-context-selector" data-action="review-select-word" data-word-id="${escape(word.id)}" data-study-focus="review-word:${escape(word.id)}"
          aria-pressed="${selected === word}">
          <span lang="${escape(study!.lesson.target)}"><strong>${escape(word.sense.headword)}</strong>${word.sense.reading && showWordReading(study!.lesson.target) ? ` <small>${escape(word.sense.reading)}</small>` : ""}</span>
          <span>${escape(word.sense.source ? word.sense.gloss : t("review.no_definition"))}</span>
          ${classifications ? `<small>${escape(classifications)}</small>` : ""}
        </button>
        <button type="button" class="icon-button" data-action="review-word-detail" data-word-id="${escape(word.id)}"
          data-study-focus="review-word-detail:${escape(word.id)}" aria-label="${view}" title="${view}">${icon("chevron")}</button>
      </article>`;
    }).join("")}</div>${reviewSourcePane(wordAnchor(selected), `review-word-detail:${selected.id}`)}</div>` : `<p>${escape(t("review.no_words"))}</p>`}`;
}

function renderReviewGrammar() {
  const {lesson} = study!;
  const levels = reviewLevelFilters(lesson.sentences.flatMap(({grammar}) =>
    grammar.flatMap((point) => point.levelAssignments ?? [])), "grammar");
  const groups = new Map<string, GrammarOccurrence[]>();
  const eligibleLines: number[] = [];
  let selected: GrammarOccurrence | undefined;
  for (const [sentence, line] of lesson.sentences.entries()) {
    if (line.grammar.length) eligibleLines.push(sentence);
    if (reviewSentenceFilter !== undefined && reviewSentenceFilter !== sentence) continue;
    for (const [point, item] of line.grammar.entries()) {
      if (!levels.matches(item.levelAssignments)) continue;
      const key = JSON.stringify([item.source, item.constructionId ?? item.form]);
      const entry = {item, point, anchor: {sentence, units: item.anchor}};
      if (reviewGrammarPosition?.sentence === sentence && reviewGrammarPosition.point === point) selected = entry;
      const group = groups.get(key);
      if (group) group.push(entry);
      else groups.set(key, [entry]);
    }
  }
  if (!eligibleLines.length) return `<p>${escape(t("review.no_grammar"))}</p>`;
  const reference = activeReference();
  selected ??= groups.values().next().value?.[0];
  const quick = eligibleLines.length <= 2;
  const sentenceFilter = quick
    ? `<div class="review-sentence-filters" role="group" aria-label="${escape(t("review.grammar_filter"))}">${[undefined, ...eligibleLines].map((index) => {
      const value = index ?? "all";
      const label = index === undefined ? t("common.all") : t(["review.first_sentence", "review.second_sentence"][index] ?? "review.sentence_number", {number: index + 1});
      return button("review-sentence-filter", label, `data-sentence="${value}" data-study-focus="review-sentence-filter:${value}" aria-pressed="${reviewSentenceFilter === index}"`);
    }).join("")}</div>`
    : `<label class="select-control"><span>${escape(t("review.grammar_filter"))}</span><select id="review-grammar-filter">
      <option value="">${escape(t("common.all"))}</option>
      ${eligibleLines.map((index) => `<option value="${index}" ${index === reviewSentenceFilter ? "selected" : ""}>${escape(t("review.sentence_number", {number: 1 + index}))}</option>`).join("")}</select></label>`;
  return `<div class="review-filters review-grammar-filters${quick ? " review-grammar-quick" : ""}">${sentenceFilter}${levels.controls}</div>
    ${selected ? `<div class="review-grid" data-review-grammar><div class="review-result-list">${[...groups.values()].map((group) => {
      const item = group[0].item;
      const name = library?.sources[item.source]?.name;
      const citation = name && [name, item.evidence?.edition, item.evidence?.locator].filter(Boolean).join(" · ");
      return `<article class="card review-grammar-row"><h2 lang="${escape(lesson.target)}">${escape(item.form)}</h2>
        ${item.levelAssignments?.length ? `<small>${escape(levelLabels(item.levelAssignments))}</small>` : ""}
        ${group.map((entry) => {
          const {item, point, anchor} = entry;
          const sentence = lesson.sentences[anchor.sentence].text;
          const name = t("review.grammar_source", {form: item.form, sentence});
          const locate = t("review.grammar_locate_source", {form: item.form, sentence});
          return `<div class="review-grammar-occurrence">${reference && item.explanation[reference] ? `<p lang="${escape(reference)}">${escape(item.explanation[reference])}</p>` : ""}
            <div data-contextual-grammar="${anchor.sentence}:${point}"></div>
            <div class="review-grammar-example">
              <button type="button" data-action="review-select-context" class="review-grammar-anchor" lang="${escape(lesson.target)}"
                aria-label="${escape(name)}" data-point="${point}" aria-current="${selected === entry}"
                data-study-focus="review-grammar-source:${anchor.sentence}:${point}" ${anchorData(anchor)} data-contextual-focus>${reviewExcerpt(anchor)}</button>
              <button type="button" class="icon-button" data-action="review-locate-context" aria-label="${escape(locate)}"
                title="${escape(t("practice.locate_source_sentence"))}" data-point="${point}"
                data-study-focus="review-grammar-locate:${anchor.sentence}:${point}" ${anchorData(anchor)}>${icon("chevron")}</button>
            </div>
            ${button("personal-grammar", t("favorites.view_grammar"), `class="surface-button" data-sentence="${anchor.sentence}" data-point="${point}"`)}
            ${selected === entry ? contextualReviewAction(anchor.sentence) : ""}
          </div>`;
        }).join("")}${source(item.source, citation)}</article>`;
    }).join("")}</div>${reviewSourcePane(selected.anchor, `review-grammar-source:${selected.anchor.sentence}:${selected.point}`)}</div>`
    : `<p>${escape(t("review.no_matching_grammar"))}</p>`}`;
}

function contextualReviewAction(sentence: number) {
  return `<div data-contextual-retry data-contextual-review="${sentence}" tabindex="-1"></div>`;
}

function reviewSourceSpan(line: Lesson["sentences"][number], start: number, end: number): SourceContextLine["span"] {
  const join = (from: number, to?: number) => line.units.slice(from, to).map((unit) => unit.text).join("");
  const span: [string, string, string] = [join(0, start), join(start, end), join(end)];
  if (span.join("") === line.text) return span;
}

function reviewExcerpt({sentence, units: [start, end]}: ReviewAnchor) {
  const line = study!.lesson.sentences[sentence];
  const span = reviewSourceSpan(line, start, end);
  return span ? `${escape(span[0])}<mark>${escape(span[1])}</mark>${escape(span[2])}` : escape(line.text);
}

function renderWordDetailOccurrences(word: ReviewWord) {
  const {lesson} = study!;
  const first = wordAnchor(word);
  const occurrences: ReviewWord["occurrences"] = [
    [first.sentence, first.units[0]],
    ...word.occurrences.filter(([sentence, position]) => sentence !== first.sentence || position !== first.units[0]),
  ];
  if (!word.id && lesson.sentences[first.sentence].units[first.units[0]].japaneseLexical && selection) {
    for (const anchor of detailFavorite?.anchors ?? []) {
      const [position] = anchor.units;
      if (anchor.available !== false && anchor.selection.lessonId === selection.lessonId &&
          anchor.selection.revision === selection.revision &&
          lesson.sentences[anchor.sentence]?.units[position] &&
          !occurrences.some(([sentence, unit]) => sentence === anchor.sentence && unit === position)) {
        occurrences.push([anchor.sentence, position]);
      }
    }
  }
  return occurrences.map(([sentence, position]) => {
    const anchor: ReviewAnchor = {sentence, units: [position, position + 1]};
    return `<button type="button" data-action="review-occurrence" data-study-focus="review-word-source:${sentence}:${position}"
      ${anchorData(anchor)}>
      <span lang="${escape(lesson.target)}"><strong class="review-occurrence-title">${escape(lesson.title)}</strong>
      <span class="review-occurrence-text">${reviewExcerpt(anchor)}</span></span>
      ${icon("chevron")}</button>`;
  }).join("");
}

function renderWordDetailEvidence(word: ReviewWord) {
  const {lesson} = study!;
  const {sense} = word;
  const first = wordAnchor(word);
  const unit = lesson.sentences[first.sentence].units[first.units[0]];
  const savedClasses = detailFavorite?.snapshot?.classifications;
  const classifications = wordClassificationLabels(sense.classifications ?? savedClasses, t).join(" · ");
  const classesEdition = sense.classifications?.edition ?? (savedClasses?.source === sense.source ? savedClasses.edition : undefined);
  const linkedClasses = classifications && !sense.classifications && savedClasses && savedClasses.source !== sense.source ? savedClasses : undefined;
  const linkedPublisher = linkedClasses && (linkedClasses.sourceName ?? library?.sources[linkedClasses.source]?.name ?? linkedClasses.source);
  const form = detailFavorite?.wordOccurrence ?? {form: unit.text, reading: unit.reading};
  return `${renderWordForm(form, {form: sense.headword, reading: sense.reading}, lesson.target, {t, escape}, showWordReading(lesson.target))}
    ${classifications ? `<p data-personal-word-classifications>${escape(classifications)}</p>` : ""}
    ${sense.source && sense.source !== "editorial" ? `<div>${source(sense.source)}${classesEdition ? ` · ${escape(classesEdition)}` : ""}</div>` : ""}
    ${linkedClasses && linkedPublisher ? `<small class="level-evidence">${source(linkedClasses.source, linkedPublisher) || escape(linkedPublisher)} · ${escape(linkedClasses.edition)}</small>` : ""}`;
}

function wordDetailFavoriteState(word: ReviewWord) {
  const favorite = detailFavorite?.favorite ?? false;
  return {
    favorite,
    label: t(favorite ? "favorites.remove" : "favorites.save"),
    accessibleLabel: t(favorite ? "a11y.unfavorite_word" : "a11y.favorite_word", {word: word.sense.headword}),
    disabled: !detailFavorite || savingFavorite,
  };
}

function refreshWordDetailFavoriteControl(word: ReviewWord) {
  const control = app.querySelector<HTMLButtonElement>('[data-action="personal-word-favorite"]');
  if (!control) return;
  const {favorite, label, accessibleLabel, disabled} = wordDetailFavoriteState(word);
  control.textContent = label;
  control.setAttribute("aria-label", accessibleLabel);
  control.setAttribute("aria-pressed", String(favorite));
  control.disabled = disabled;
}

function renderWordDetail() {
  const {lesson} = study!;
  const word = wordDetail!;
  const {sense} = word;
  const first = wordAnchor(word);
  const unit = lesson.sentences[first.sentence].units[first.units[0]];
  const sourceForm = !unit.japaneseLexical || sense.headword === unit.text;
  const pronunciation = lesson.target === "ja" && sourceForm ? romanization(unit) : null;
  const favorite = wordDetailFavoriteState(word);
  return `${reviewHeader("review.word_detail_title", "review-word-back", "common.back", "word-detail-back")}
    <div class="review-detail review-word-detail"><section class="card">
      <div class="panel-header"><div class="review-word-form"><h2 lang="${escape(lesson.target)}" data-contextual-focus tabindex="-1">${escape(sense.headword)}</h2>${sense.reading && showWordReading(lesson.target) ? `<span class="reading" lang="${escape(lesson.target)}">${escape(sense.reading)}</span>` : ""}</div>
      ${hasReviewAudio(first.sentence, first.units[0]) ? speaker("review-word-audio", t("a11y.read_word", {word: unit.text})) : ""}</div>
      ${!sense.source || sense.gloss ? `<p>${escape(sense.source ? sense.gloss : t("review.no_definition"))}</p>` : ""}
      ${pronunciation ? `<p class="review-pronunciation">${escape(pronunciation)}</p>` : ""}
      <div data-detail-evidence>${renderWordDetailEvidence(word)}</div>
      ${sense.locator ? `<small>${escape(t("review.source_locator", {locator: sense.locator}))}</small>` : ""}
      ${(sense.levelAssignments ?? []).map((assignment) => `<small class="level-evidence">${escape(levelCitation(assignment, locale, t))}</small>`).join("")}
      <div data-contextual-word="${first.units[0]}"></div>
      ${contextualReviewAction(first.sentence)}
    </section>
    <div class="review-word-actions">
      ${button("personal-word-favorite", favorite.label,
        `class="surface-button review-word-favorite" aria-pressed="${favorite.favorite}"
        aria-label="${escape(favorite.accessibleLabel)}" ${favorite.disabled ? "disabled" : ""}`)}
      ${button("personal-word-note", t("favorites.edit_note"), 'class="surface-button" data-study-focus="review-note"')}
    </div>
    ${word.id ? button("review-unfamiliar", t(word.unfamiliar ? "review.remove_unfamiliar" : "review.mark_unfamiliar"), `class="surface-button" aria-pressed="${word.unfamiliar}" ${savingUnfamiliar ? "disabled" : ""}`) : ""}
    <div data-detail-lexical>${lexicalRelationsHtml()}</div>
    <section><h2>${escape(t("review.source_articles"))}</h2>
      <div class="card review-occurrences">${renderWordDetailOccurrences(word)}</div>
    </section></div>`;
}

function hasRecording(article = study) {
  return article?.hasAudio ?? (!!article && !activeWork && !article.lesson.source.startsWith("local-"));
}

function hasNativeSpeech(sentence: number, unit?: number) {
  const capability = study?.nativeSpeech;
  return (unit === undefined ? capability?.sentences[sentence] : capability?.words[sentence]?.[unit]) === true;
}

function canEngineSpeak(sentence: number, unit?: number) {
  return hasRecording() || hasNativeSpeech(sentence, unit);
}

function canSpeakSummary(generated: OverviewAnalysis["summary"] | undefined, article = study) {
  return generated ? !!generated.speechDigest : article?.overviewSpeech?.summary ?? hasRecording(article);
}

function hasPassageClip(article = study) {
  return article?.overviewSpeech?.passageClip ?? hasRecording(article);
}

function hasPassageAudio(article = study) {
  return hasPassageClip(article) || !!article?.overviewSpeech?.sentenceClips?.length || (!!article && hasLocalVoice(article.lesson.target));
}

function hasReviewAudio(sentence: number, unit?: number) {
  if (unit !== undefined) {
    const item = study?.lesson.sentences[sentence]?.units[unit];
    if (!item?.text.trim() || (!item.keys.length && !hasNativeSpeech(sentence, unit))) return false;
  }
  return canEngineSpeak(sentence, unit) || (!!study && hasLocalVoice(study.lesson.target));
}

function renderOccurrence() {
  const {lesson} = study!;
  const {sentence, units: [start, end]} = occurrence!;
  const first = Math.max(0, sentence - 5);
  const lines = occurrenceLines ?? lesson.sentences.slice(first, sentence + 6).map((line, index): SourceContextLine => {
    const highlighted = first + index === sentence;
    const context = {text: line.text, speaker: line.speaker, highlighted, sentence: first + index};
    if (!highlighted) return context;
    return {...context, span: reviewSourceSpan(line, start, end)};
  });
  const byline = [escape(lesson.author), articleAttribution(lesson)].filter(Boolean).join(" · ");
  return `${reviewHeader("review.article_source_sentence", "review-occurrence-back")}
    <div class="review-detail source-detail"><div><h2 lang="${escape(lesson.target)}">${escape(lesson.title)}</h2>
    ${byline ? `<p class="reading">${byline}</p>` : ""}</div>
    <section class="card passage review-context">
      ${lines.map((line, index) => {
        const name = dialogueSpeaker(line.speaker, escape, line.highlighted ? undefined : lines[index - 1]?.speaker);
        if (!line.highlighted) return `${name}<p lang="${escape(lesson.target)}">${escape(line.text)}</p>`;
        return `${name}<div class="review-active-sentence"><p tabindex="-1" data-study-focus="source-sentence" lang="${escape(lesson.target)}">
          ${line.span ? `${escape(line.span[0])}<strong>${escape(line.span[1])}</strong>${escape(line.span[2])}` : escape(line.text)}</p>
          ${hasReviewAudio(sentence) ? speaker("review-occurrence-audio", t("a11y.read_original_sentence")) : ""}</div>`;
      }).join("")}</section>
      <div class="personal-controls">
        ${button("review-open-overview", t("review.open_article_overview"), 'class="surface-button" data-study-focus="source-overview"')}
        ${button("personal-sentence", t("favorites.edit_note"), `class="surface-button" data-study-focus="review-note" data-sentence="${sentence}"`)}
      </div></div>`;
}

function studyTranslation(sentence: Lesson["sentences"][number], reference: string) {
  return `<div class="translation"><div class="translation-actions">
    ${button("translation", t("draft.translation"), `aria-expanded="${translation}" data-study-focus="study-translation"`)}
    ${activeReferences().length > 1 ? languagePicker("sentence-reference", "settings.reference_languages", reference, activeReferences()) : ""}</div>
    ${translation ? (sentence.translations[reference] ? `<p lang="${escape(reference)}">${escape(sentence.translations[reference])}</p>`
      : `<div data-study-translation>${studyTranslationResult(reference, currentStudyTranslation?.key === studyTranslationKey(reference) ? currentStudyTranslation?.result : undefined)}</div>`) + `
      ${library!.hasExamples ? button("examples", t("draft.examples")) : ""}
      ${corpus ? `<ul class="sense-list">${corpus.length ? corpus.map((item) =>
        `<li>${escape(item.text)}<small><a href="https://tatoeba.org/en/sentences/show/${item.referenceId}" target="_blank" rel="noreferrer">Tatoeba #${item.referenceId} ${escape(item.referenceContributor)}</a></small></li>`
      ).join("") : `<li>${escape(t("draft.no_examples"))}</li>`}</ul>` : ""}
    ` : ""}</div>`;
}

function readOnlySentenceText(sentence: Lesson["sentences"][number], target: string, marked?: ReadonlySet<number>) {
  const {showFurigana, showRomajiOnKana} = preferences.languageProfiles.ja.display;
  const readings = target === "ja" && (showFurigana || showRomajiOnKana)
    ? sentence.units.map((unit) => ({
      reading: showFurigana ? unit.reading : null,
      romaji: showRomajiOnKana ? romanization(unit) : null,
    })) : [];
  const annotated = readings.some(({reading, romaji}) => reading || romaji);
  if (!annotated && !marked?.size) return escape(sentence.text);

  const rendered = sentence.units.map((unit, index) => {
    const reading = readings[index];
    const skipped = marked?.has(index);
    if (reading && (reading.reading || reading.romaji)) {
      return {text: unit.text, html: readingGroup(unit, {...reading, skipped, escape})};
    }
    const text = escape(unit.text);
    const html = skipped
      ? `<mark class="${annotated ? "sentence-reading-plain " : ""}review-skipped-unit">${text}</mark>`
      : annotated ? `<span class="sentence-reading-plain">${text}</span>` : text;
    return {text: unit.text, html};
  });
  const content = annotated
    ? groupTrailingPunctuation(rendered)
    : rendered.map((item) => item.html).join("");
  return annotated
    ? `<span class="sentence-readings reading-line" data-kana="${showFurigana}" data-romaji="${showRomajiOnKana}">${content}</span>`
    : content;
}

function renderStudy() {
  const {lesson, checkpoint} = study!;
  if (archivedPractice) return renderReview();
  if (checkpoint.complete) return activeWork && !portionReviewCaller ? renderPortionCompletion() : renderReview();
  const sentence = lesson.sentences[checkpoint.sentence];
  const progress = 100 * (checkpoint.sentence + checkpoint.unit / sentence.units.length) / lesson.sentences.length;
  const reference = activeReference();
  const words = !!reference && (preferences.showStudyWords || peek);
  const grammar = !!reference && preferences.showStudyGrammar;
  const tabs = ["sentence", ...(words ? ["word"] : []), ...(grammar ? ["grammar"] : [])];
  const visibleTab = tabs.includes(tab) ? tab : tabs.at(-1)!;
  const showSentence = visibleTab === "sentence";
  const translationPanel = !focus && reference ? studyTranslation(sentence, reference) : "";
  const sentenceSpeaker = (focusKey: string) => hasReviewAudio(checkpoint.sentence)
    ? speaker("speak-sentence", t("a11y.read_current_sentence"), shortcutLabel("speakSentence"), focusKey) : "";
  const passageAudio = sentenceSpeaker("passage-audio");
  const passage = `<section class="card passage${activeWork ? " work-passage" : ""}">
      <div class="passage-top-row"><div class="focus-typing-slot" data-focus-typing-slot>${focusTypingStripHtml()}</div>${passageAudio ? `<div class="passage-action">${passageAudio}</div>` : ""}</div>
      <div class="lines" data-typing-lines lang="${escape(lesson.target)}">${typingLines()}</div>
      ${focus && peek ? `<aside class="card peek" id="focus-lookup">${wordPanel()}</aside>` : ""}
      <div class="typing-actions">${button("type", t("draft.type"), 'class="type-action" data-study-focus="type"')}
      ${focus ? button("retry-sentence", t("practice.retry_sentence"), 'data-study-focus="retry"') +
        button("peek", t("practice.lookup_word"), `data-study-focus="lookup" aria-expanded="${peek}"${peek ? ' aria-controls="focus-lookup"' : ""}`) : ""}</div>
      ${showSentence ? "" : translationPanel}
      ${!focus && tabs.length > 1 ? button("study-sentence", t("practice.current_sentence"), `class="study-sentence-toggle" aria-pressed="${showSentence}"`) : ""}</section>`;
  const modeButton = focus ? `<button type="button" data-action="focus" class="accent" data-study-focus="mode">
    <span class="focus-exit-compact">${escape(t("practice.focus.exit"))}</span>
    <span class="focus-exit-wide">${escape(t("practice.focus.exit_with_shortcut", {shortcut: "Esc"}))}</span></button>`
    : button("focus", t("practice.focus.title"), 'class="accent" data-study-focus="mode"');
  const header = `<header class="page-header">
      <div class="title-line">${focus ? "" : backButton("back", "draft.back_to_library")}
      <h1 lang="${escape(lesson.target)}">${escape(lesson.title)}</h1></div>
      ${modeButton}</header>`;
  const showStats = !focus && preferences.stats;
  const score = accuracy();
  const bar = `<div class="progress-layout${showStats ? " with-typing-stats" : ""}"><div class="progress-row">${focus ? "" : `<span id="study-time">${duration(elapsed())}</span>
    <span class="study-sentence-progress">${escape(t("draft.sentence_counter", {current: checkpoint.sentence + 1, total: lesson.sentences.length}))}</span>`}
    <progress value="${progress}" max="100" aria-label="${escape(t("nav.practice"))}"></progress></div>
    ${showStats ? `<div class="typing-stats" role="group" aria-label="${escape(t("settings.typing.statistics"))}">
      <span id="study-pace">${escape(paceText(elapsed()))}</span>
      <span id="study-accuracy">${escape(score === undefined ? t("practice.metrics.accuracy_unavailable") : t("draft.accuracy", {percent: score}))}</span>
      <span id="study-errors">${escape(t("practice.metrics.errors_compact", {count: checkpoint.errors}))}</span></div>` : ""}</div>`;
  if (focus) return `<div class="focus-toolbar">${header}${bar}</div>${passage}`;
  return `${header}${bar}
    <div class="study-grid" data-tab="${visibleTab}">
      <button type="button" data-action="overview-compact" class="study-overview-compact" aria-label="${escape(t("practice.summary.view_article"))}">
        ${icon("discover")}<strong>${escape(t("practice.summary.article"))}</strong><span>${escape(t("common.view"))}</span>${icon("chevron")}</button>
      ${passage}
      ${tabs.length > 1 ? `<div class="tabs study-tabs" role="group" aria-label="${escape(t("practice.title"))}">${tabs.map((item) =>
        button(`tab-${item}`, t(`practice.${item}_tab`), `aria-pressed="${visibleTab === item}"`)).join("")}</div>` : ""}
      <div class="inspection">
        ${showSentence ? `<section class="card study-sentence" aria-labelledby="study-sentence-title">
          <header class="panel-header"><h2 id="study-sentence-title">${escape(t("practice.current_sentence"))}</h2>${sentenceSpeaker("sentence-audio")}</header>
          ${dialogueSpeaker(sentence.speaker, escape)}
          <p class="study-sentence-text" lang="${escape(lesson.target)}">${readOnlySentenceText(sentence, lesson.target)}</p>
          ${translationPanel}
          ${button("review-occurrence", t("practice.locate_source_sentence"), `class="surface-button" data-study-focus="study-sentence-source:${checkpoint.sentence}" ${anchorData({sentence: checkpoint.sentence, units: [0, sentence.units.length]})}`)}</section>` : `
        ${words ? `<section class="card words">${peek && !preferences.showStudyWords ? button("close-peek", t("practice.focus.close_lookup")) : ""}${wordPanel()}</section>` : ""}
        ${grammar ? `<section class="card grammar">${grammarPanel()}</section>` : ""}`}
      </div>
      <div class="study-extras">
        ${preferences.summary ? summaryPanel() : ""}
        ${button("overview", t("practice.summary.view_article"), 'class="surface-button overview-link"')}
        ${library!.canAnalyze && reference && sentence.translations[reference] ? `<section class="card model">
        ${button("analyze", t(analyzing ? "draft.analyzing" : "draft.analyze"), analyzing ? "disabled" : "")}
        ${analysis ? `<h2>${escape(t("draft.analysis"))}</h2><p>${escape(analysis)}</p>` : ""}</section>` : ""}</div>
    </div><footer>${articleAttribution(lesson)}</footer>`;
}

function render(advanceCaret = false) {
  if (nextCourseOverviewRequest && !showingCourseReview()) nextCourseOverviewRequest = undefined;
  document.documentElement.lang = locale;
  applyAppearance(preferences.appearance);
  input.setAttribute("aria-label", t("draft.type"));
  const ime = usingIme();
  input.tabIndex = ime ? 0 : -1;
  input.classList.toggle("ime-input", ime);
  if (ime) input.lang = "ja";
  else input.removeAttribute("lang");
  input.hidden = !study || !!archivedPractice || overview || !!personal || !!mistakeDrill || occurrence !== undefined || wordDetail !== undefined || study.checkpoint.complete || page !== "practice";
  if (!inActiveStudy()) {
    latestTypingInput = undefined;
    clearTypingRejection();
  }
  document.body.classList.toggle("native-touch", library?.platform === "android" || library?.platform === "ios");
  document.body.classList.toggle("ime-open", !input.hidden && ime);
  syncStudyKeyboardCapture();
  const scroll = window.scrollY;
  const focused = studyControlFocus();
  const caret = passageCaret(app);
  studyGrammarPosition = readStudyGrammarPosition() ?? studyGrammarPosition;
  const content = linkedOverview ? renderOverview(linkedOverview) : personal ? '<div id="personal-page"></div>' : mistakeDrill ? '<div id="mistake-drill"></div>' :
    !library ? `<p>${escape(t("draft.loading"))}</p>` : page === "import" ? renderImport() :
    page === "portion" ? renderPortion() : overview && study ? renderOverview() : occurrence ? renderOccurrence() :
    wordDetail ? renderWordDetail() : page === "practice" && study ? renderStudy() :
    page === "practice" || page === "discover" ? renderLibrary() : renderAuxiliary();
  app.innerHTML = `<div class="shell ${focus ? "focus" : ""}">${focus ? "" : navigation()}<main>${error ? `<p role="alert" class="error">${escape(error)}</p>` : ""}${content}</main></div>`;
  document.documentElement.classList.toggle("standard-study", app.querySelector(".study-grid") !== null);
  syncFocusStripStickyOffset();
  if (resourceTransfer) updateResourceProgress(app, resourceTransfer, t, locale);
  observeReadings(app);
  movePassageCaret(app, caret, advanceCaret);
  const backup = app.querySelector<HTMLElement>("#backup-page");
  if (backup) backupPage?.mount(backup);
  const remoteLlmPage = app.querySelector<HTMLElement>("#remote-llm-page");
  if (remoteLlmPage) remoteLlm?.mount(remoteLlmPage);
  const personalPage = app.querySelector<HTMLElement>("#personal-page");
  if (personalPage) personal?.mount(personalPage);
  const mistakePage = app.querySelector<HTMLElement>("#mistake-drill");
  if (mistakePage) mistakeDrill?.mount(mistakePage);
  const cacheDialog = app.querySelector<HTMLDialogElement>("[data-cache-confirm]");
  if (cacheDialog) {
    cacheDialog.oncancel = (event) => { event.preventDefault(); closeCacheCleanup(); };
    cacheDialog.showModal();
  }
  const resourceDialog = app.querySelector<HTMLDialogElement>("[data-resource-remove-confirm]");
  if (resourceDialog) {
    resourceDialog.oncancel = (event) => { event.preventDefault(); closeReleaseRemoval(); };
    resourceDialog.showModal();
  }
  const offlineDialog = app.querySelector<HTMLDialogElement>("[data-offline-confirm]");
  if (offlineDialog) {
    offlineDialog.oncancel = (event) => { event.preventDefault(); closeOfflineRemoval(); };
    offlineDialog.showModal();
  }
  const languageDialog = app.querySelector<HTMLDialogElement>(".portion-language-dialog");
  if (languageDialog) {
    languageDialog.oncancel = (event) => { event.preventDefault(); changePortionLanguage(portion?.bilingual); };
    languageDialog.showModal();
  }
  window.scrollTo(0, scroll);
  discoverSourcePicker?.update();
  schedulePreviewTranslations();
  scheduleStudyTranslation();
  scheduleReviewNotes();
  scheduleContextualSentence();
  schedulePassageAnalysis();
  updateContextualNotes(studyGrammarPosition);
  updateKanjiReference();
  restoreStudyControlFocus(focused);
}

function currentAddress(word = false): Address | undefined {
  if (!selection || !study || archivedPractice || study.checkpoint.complete) return;
  const {sentence, unit} = study.checkpoint;
  const track = library!.tracks.find((item) => item.target === study!.lesson.target && item.reference === activeReference());
  return {selection: track ? {...selection, trackId: track.id} : selection, sentence, ...(word ? {unit: wordIndex ?? unit} : {})};
}

function addressIsCurrent(address: Address, word = false) {
  const current = currentAddress(word);
  return current?.selection.lessonId === address.selection.lessonId && current.selection.trackId === address.selection.trackId &&
    current.selection.revision === address.selection.revision &&
    current.sentence === address.sentence && current.unit === address.unit;
}

function elapsed() { return (study?.checkpoint.elapsedMs ?? 0) + Math.round(clock); }

function duration(ms: number) {
  const seconds = Math.floor(ms / 1000);
  return [Math.floor(seconds / 60), seconds % 60].map((value) => String(value).padStart(2, "0")).join(":");
}

function paceText(ms: number, unavailable = "practice.metrics.pace_unavailable") {
  const unit = t(`settings.typing.${preferences.pace}`);
  const metrics = study?.metrics;
  const count = preferences.pace === "wpm" ? metrics?.typedWords : metrics?.typedCharacters;
  return count && ms >= 1000 ? t("practice.metrics.pace", {value: Math.round(count * 60_000 / ms), unit})
    : t(unavailable, {unit});
}

function accuracy() {
  const {accepted, errors} = study!.checkpoint;
  return accepted + errors ? Math.round(100 * accepted / (accepted + errors)) : undefined;
}

function inActiveStudy() {
  return practiceStarted && page === "practice" && study !== undefined && !overview && !personal &&
    !mistakeDrill && !occurrence && !wordDetail && !study.checkpoint.complete;
}

function tickPracticeClock(active: boolean) {
  const now = performance.now();
  if (active && !foreground) lastActivity = now;
  if (active && foreground && now - lastTick <= 1000 && now - lastActivity <= 120_000) clock += now - lastTick;
  foreground = active;
  lastTick = now;
}

function startPracticeClock() {
  practiceFrozen = false;
  foreground = false;
  tickPracticeClock(inActiveStudy() && document.hasFocus() && !document.hidden);
}

setInterval(() => {
  tickPracticeClock(inActiveStudy() && !practiceFrozen && document.hasFocus() && !document.hidden);
  const timer = document.querySelector("#study-time");
  const paceNode = document.querySelector("#study-pace");
  if (timer) timer.textContent = duration(elapsed());
  if (paceNode) paceNode.textContent = paceText(elapsed());
}, 250);

for (const event of ["keydown", "pointerdown", "input"]) {
  document.addEventListener(event, () => {
    if (study && !overview && page === "practice" && !study.checkpoint.complete) lastActivity = performance.now();
  }, {capture: true, passive: true});
}

function report(failure: unknown, message = "draft.error") {
  console.error(failure);
  error = t(message);
  render();
}

async function refreshWord() {
  const address = currentAddress(true);
  senses = [];
  if (!address || !activeReference()) return;
  try {
    const rows = await engine.lookup(address);
    if (addressIsCurrent(address, true)) {
      senses = rows;
      render();
    }
  } catch (failure) {
    if (addressIsCurrent(address, true)) throw failure;
  }
}

function leaveStudy() {
  resetDailyEditor();
  stopPassageAnalysis();
  reviewNotes = undefined;
  releasePortionProposal(portion);
  mistakeDrill?.dispose();
  mistakeDrill = undefined;
  personal?.dispose();
  personal = undefined;
  linkedOverview = undefined;
  nextCourseOverviewRequest = undefined;
  detailFavorite = undefined;
  backupPage?.dispose();
  backupPage = undefined;
  remoteLlm?.unmount();
  overviewRequest++;
  overviewResult = undefined;
  stopSpeech();
  selection = undefined;
  study = undefined;
  archivedPractice = undefined;
  clearTimeout(practiceTimer);
  practiceTimer = undefined;
  practiceDrain = undefined;
  pendingInputs.length = 0;
  latestTypingInput = undefined;
  clearTypingRejection();
  practiceRecovery = undefined;
  practiceStarted = false;
  practiceFrozen = false;
  practiceLeaving = undefined;
  startingPractice = undefined;
  foreground = false;
  activeWork = undefined;
  analysisReturn = undefined;
  referenceReturn = undefined;
  editPreferences = undefined;
  referenceEditBase = undefined;
  settingsResourceReturn = undefined;
  portionSetup = undefined;
  portion = undefined;
  overview = false;
  overviewFromStudy = false;
  overviewNeedsPractice = false;
  libraryOverviewSource = undefined;
  overviewSourceAction = undefined;
  resetReview();
  referenceOverride = undefined;
  clock = 0;
  creditedClock = 0;
  focus = false;
  peek = false;
  lookupReturnFocus = undefined;
  analysis = "";
  analyzing = false;
  corpus = undefined;
  wordIndex = undefined;
  moreDefinitions = false;
  kanjiLookups.clear();
  error = "";
  window.scrollTo(0, 0);
}

function focusInput(reopenKeyboard = false) {
  if (!input.hidden) {
    if (library?.platform === "ios") {
      if (reopenKeyboard) window.typologueAllowIosStudyKeyboard();
    } else {
      input.removeAttribute("inputmode");
    }
    input.focus({preventScroll: true});
    if (reopenKeyboard) revealTypingTarget();
  }
}

window.visualViewport?.addEventListener("resize", () => {
  if (document.activeElement === input) revealTypingTarget();
});

function syncStudyKeyboardCapture(active = !document.hidden && document.hasFocus()) {
  const enabled = active && preferences.hideSoftKeyboard && !input.hidden && document.activeElement === input;
  if (library?.platform === "android") {
    window.typologueSetStudyKeyboardCapture(enabled);
  } else if (library?.platform === "ios") {
    window.typologueSetIosStudyKeyboardCapture(enabled);
  }
}

function showOverviewResult(result: OverviewAnalysis, reading?: LinkedOverview) {
  const previous = reading ? reading.result : overviewResult;
  if (reading) reading.result = result;
  else overviewResult = result;
  if (reading !== linkedOverview) return;
  if (previous?.state === result.state && JSON.stringify(previous.summary) === JSON.stringify(result.summary) &&
      JSON.stringify(previous.translationStates) === JSON.stringify(result.translationStates)) return;
  const article = reading?.article ?? study;
  if (speakingSummary && summaryText(result, article) !== summaryText(previous, article)) stopSpeech();
  const panel = app.querySelector<HTMLElement>(".summary-panel");
  if (!panel) return;
  const focused = panel.contains(document.activeElement) ? studyControlFocus() : undefined;
  const scroll = window.scrollY;
  panel.outerHTML = summaryPanel(reading);
  if (focused) {
    const options = {keyboard: focused.keyboard};
    if (!focusStudyControl(focused.key, options)) focusStudyControl("summary-heading", options);
  }
  window.scrollTo(0, scroll);
}

async function refreshOverview(selected: Selection, requested: string[], retry = false,
  retryTranslation?: SummaryTranslationRetry, reading?: LinkedOverview) {
  const request = reading ? ++reading.request : ++overviewRequest;
  const active = () => reading ? linkedOverview === reading && reading.request === request :
    selection === selected && overviewRequest === request;
  let result: OverviewAnalysis;
  try {
    result = await engine.overviewAnalysis(selected, requested, retry, retryTranslation);
  } catch (failure) {
    if (!active()) return;
    if (retryTranslation && (failure as {code?: string})?.code === "revision_changed") {
      void refreshOverview(selected, requested, false, undefined, reading);
      return;
    }
    console.error(failure);
    const previous = reading ? reading.result : overviewResult;
    result = {state: "failed", summary: previous?.summary ?? null};
    if (retryTranslation && previous?.translationStates) {
      result.translationStates = {...previous.translationStates, [retryTranslation.reference]: "failed"};
    }
  }
  if (!active()) return;
  showOverviewResult(result, reading);
  if (result.state !== "pending") return;
  let waited = false;
  if (result.cursor) {
    try {
      await engine.waitForOverview(result.cursor);
      waited = true;
    } catch (failure) {
      if (active()) console.error(failure);
    }
  }
  if (!waited && active()) {
    await new Promise<void>((resolve) => window.setTimeout(resolve, 750));
  }
  if (active()) void refreshOverview(selected, requested, false, retryTranslation, reading);
}

function retryOverview() {
  const reading = linkedOverview;
  const current = reading ? reading.result : overviewResult;
  const selected = reading?.selection ?? selection;
  if (!selected || current?.state !== "failed") return;
  showOverviewResult({...current, state: "pending"}, reading);
  void refreshOverview(selected, activeReferences(reading?.article.lesson.target), true, undefined, reading);
}

function retryOverviewTranslation(reference: string | undefined) {
  const reading = linkedOverview;
  const current = reading ? reading.result : overviewResult;
  const selected = reading?.selection ?? selection;
  const digest = current?.summary?.digest;
  const requested = activeReferences(reading?.article.lesson.target);
  if (!selected || !reference || !digest || !current?.translationStates || !requested.includes(reference)) return;
  const state = current.translationStates[reference];
  if (state !== "failed" && state !== "unavailable") return;
  showOverviewResult({...current, state: "pending", translationStates: {...current.translationStates, [reference]: "pending"}}, reading);
  void refreshOverview(selected, requested, true, {reference, digest}, reading);
}

async function openLesson(id: string, revision?: number, keyboard = false) {
  const item = library!.lessons.find((lesson) => lesson.id === id && (revision === undefined || lesson.revision === revision));
  if (!item) return;
  origin = page;
  const track = library!.tracks.find((row) => row.target === item.target && row.reference === activeReference()) ??
    library!.tracks.find((row) => row.target === item.target);
  if (!track) return;
  const next = {trackId: track.id, lessonId: id, revision: item.revision};
  const started = hasStartedPractice(item.checkpoint);
  const savedRange = resumablePortionFor(item);
  if (savedRange && (origin === "discover" || !started)) {
    await openSavedPortion(savedRange);
    return;
  }
  if (item.source.startsWith("local-") && !started) {
    selection = next;
    const address = {trackId: track.id, workId: id, revision: item.revision};
    const preview = await previewWork(address);
    if (selection !== next) return;
    if (preview.resumablePortion) {
      await openSavedPortion(preview.resumablePortion);
      return;
    }
    if (preview.exceedsTarget || preview.resume || preview.coveredSentences > 0) {
      const from = page;
      const returnSource = libraryOverviewSource;
      leaveStudy();
      portion = {address, from, returnScroll: libraryScroll, returnSource, data: preview, loading: false};
      page = "portion";
      render();
      window.scrollTo(0, 0);
      app.querySelector<HTMLElement>(`[data-sentence="${preview.range.start}"]`)?.scrollIntoView({block: "nearest"});
      restorePortionPosition(undefined);
      if (keyboard) focusStudyControl("portion-back");
      setPortionProposal(portion, preview);
      return;
    }
  }
  await openSelection(next, {sessionId: item.checkpoint.sessionId,
    preview: origin === "discover" || !started});
  if (selection === next && !overview && study?.checkpoint.complete && keyboard) {
    window.scrollTo(0, 0);
    focusStudyControl("lesson-review-back");
  }
}

function submitDiscoverSearch(keyboard: boolean) {
  const input = discoverQuery.trim();
  if (!/^https:\/\//i.test(input) || !library) return;
  const url = discoverUrl(input) ?? input;
  const exact = library.lessons.filter((item) => item.target === preferences.target
    && !item.historical && matchesPublicUrl(url, item.sourceUrls));
  const saved = exact.find(matchesDiscoverLesson) ?? exact[0];
  if (saved) {
    libraryScroll = window.scrollY;
    leaveStudy();
    if (!matchesDiscoverLesson(saved)) discoverSource = "";
    libraryOverviewSource = {selector: "#discover-query"};
    void openLesson(saved.id, saved.revision).catch(report);
    return;
  }
  const removed = library.removedArticleCopies?.find((item) => item.target === preferences.target &&
    matchesPublicUrl(url, item.sourceUrls ?? item.sourceUrl));
  if (removed) {
    const sourceId = discoverFilterKey(removed.feed?.sourceId ?? removed.source);
    if (discoverSource && discoverSource !== sourceId) {
      discoverSource = "";
      render();
    }
    revealOfflineControl(`offline-download:${removed.articleId}`);
    return;
  }
  if (library.canImportUrl) openImport("url", {selector: "#discover-query"}, keyboard, input);
}

function resumablePortionFor(work: {id: string; revision: number}) {
  return library?.resumablePortions?.find((item) => item.workId === work.id && item.revision === work.revision);
}

function findLibraryRevision(id: string, revision: number) {
  const matches = (entry: {id: string; revision: number}) => entry.id === id && entry.revision === revision;
  return library?.works?.find(matches) ?? library?.lessons.find(matches);
}

function findPortionWork(item: CompletedPortion) {
  return findLibraryRevision(item.workId, item.revision);
}

function portionRangeLabel(range: WorkRange) {
  const start = range.start + 1;
  return start === range.end ? t("portion.sentence_number", {number: start}) :
    t("portion.sentence_range", {start, end: range.end});
}

function completedPortionFocusKey(item: CompletedPortion) {
  return `review-portion:${item.lessonId}:${item.revision}`;
}

function lessonReviewFocusKey(id: string, revision: number) {
  return `review-lesson:${id}:${revision}`;
}

async function openSavedPortion(item: CompletedPortion | ResumablePortion, keyboard = false) {
  const work = findPortionWork(item);
  if (!work) return;
  const tracks = library!.tracks.filter((track) => track.target === work.target);
  const track = tracks.find((entry) => entry.reference === activeReference()) ?? tracks[0];
  if (!track) return;
  leaveStudy();
  origin = "practice";
  activeWork = {address: {trackId: track.id, workId: work.id, revision: work.revision}, characters: item.characters, chapter: item.chapter};
  const next = {trackId: track.id, lessonId: item.lessonId, revision: item.revision};
  const sessionId = "checkpoint" in item ? item.checkpoint.sessionId : undefined;
  if (!("checkpoint" in item)) portionReviewCaller = {row: completedPortionFocusKey(item)};
  await openSelection(next, {articleId: item.workId, sessionId});
  if (selection === next && portionReviewCaller && study?.checkpoint.complete) {
    window.scrollTo(0, 0);
    if (keyboard) focusStudyControl("portion-review-back");
  }
}

async function openArchivedPractice(list: ArchivedPracticeList, session: PracticeSession) {
  if (list.opening) return;
  const navigation = libraryNavigation;
  const current = () => archiveList === list && !selection && page === "practice" &&
    preferences.target === list.language && navigation === libraryNavigation;
  list.opening = session.id;
  list.failure = undefined;
  libraryScroll = window.scrollY;
  render();
  try {
    const track = library!.tracks.find((item) => item.target === list.language && item.reference === activeReference());
    const saved = await engine.resumePractice(session.id, track?.id);
    if (!current()) return;
    if (saved.session?.id !== session.id || saved.session.current || saved.checkpoint.sessionId !== session.id ||
        saved.planId !== session.planId) {
      throw new Error("Archived practice changed");
    }
    leaveStudy();
    origin = "practice";
    archivedPractice = session;
    selection = saved.session.selection;
    study = saved;
    if (preferences.summary && library!.canAnalyze) {
      overviewResult = {state: "pending", summary: null};
      void refreshOverview(selection, activeReferences());
    }
    render();
    window.scrollTo(0, 0);
    app.querySelector<HTMLButtonElement>('[data-action="review-back"]')?.focus({preventScroll: true});
  } catch (failure) {
    console.error(failure);
    list.failure = "open";
  } finally {
    list.opening = undefined;
    if (archiveList === list && page === "practice" && !selection) {
      render();
      if (current()) app.querySelector<HTMLButtonElement>(`[data-session="${CSS.escape(session.id)}"]`)?.focus({preventScroll: true});
    }
  }
}

async function activatePractice(next: Selection, known: {sessionId?: string; articleId?: string}, current: () => boolean) {
  const target = library!.tracks.find((track) => track.id === next.trackId)!.target;
  const profile = inputProfile(preferences, target);
  let result: Study | undefined;
  if (library!.canManagePracticeSessions) {
    try {
      let {sessionId, articleId} = known;
      if (!sessionId && articleId) {
        let cursor: string | undefined;
        do {
          const page = await engine.listPracticeSessions({articleId, limit: 50, cursor});
          if (!current()) return;
          sessionId = page.sessions.find((item) => item.current &&
            item.selection.lessonId === next.lessonId && item.selection.revision === next.revision)?.id;
          cursor = page.nextCursor;
        } while (!sessionId && cursor);
      }
      result = sessionId ? await engine.resumePractice(sessionId, next.trackId)
        : await engine.beginPractice(next, nextRequestId(), profile, current);
      if (result.session?.current === false) result = undefined;
    } catch (failure) {
      if (!current()) return;
      const code = failure && typeof failure === "object" && "code" in failure && failure.code;
      if (code !== "version_conflict" && code !== "not_found" && code !== "resource_unavailable") throw failure;
    }
  }
  if (!current()) return;
  return result ?? engine.configurePractice(next, profile);
}

async function openSelection(next: Selection, known: {sessionId?: string; articleId?: string; preview?: boolean; prepared?: Study} = {}) {
  selection = next;
  const current = () => selection === next;
  const preview = known.preview && library!.canPreviewArticleOverview;
  let result: Study | undefined = known.prepared ??
    (preview ? await engine.previewArticleOverview(next) : await activatePractice(next, known, current));
  if (!current() || !result) return;
  const showOverview = preview === true || (!activeWork && !library!.canPreviewArticleOverview &&
    (origin === "discover" || !hasStartedPractice(result.checkpoint)));
  if (!showOverview) result = await resumePausedStudy(next, result, current);
  if (!current()) return;
  study = result;
  overview = showOverview;
  overviewNeedsPractice = preview === true;
  if (!overview) page = "practice";
  practiceStarted = !overview && !study.checkpoint.complete;
  startPracticeClock();
  if (preferences.summary && library!.canAnalyze) {
    overviewResult = {state: "pending", summary: null};
    void refreshOverview(next, activeReferences());
  }
  render();
  if (overview) {
    window.scrollTo(0, 0);
    app.querySelector<HTMLButtonElement>('[data-action="overview-back"]')?.focus({preventScroll: true});
  } else {
    if (usingIme()) focusInput();
    revealTypingTarget();
    await refreshWord();
  }
}

function portionPosition(): PortionReadingAnchor | undefined {
  const sheet = app.querySelector<HTMLElement>(".portion-sheet");
  if (!sheet) return;
  const top = sheet.getBoundingClientRect().top;
  const row = [...sheet.querySelectorAll<HTMLElement>("[data-sentence]")].find((item) => item.getBoundingClientRect().bottom > top);
  if (row) return {index: Number(row.dataset.sentence), offset: row.getBoundingClientRect().top - top};
}

function restorePortionPosition(position: PortionReadingAnchor | undefined) {
  const sheet = app.querySelector<HTMLElement>(".portion-sheet");
  if (!sheet) return;
  const row = position ? sheet.querySelector<HTMLElement>(`[data-sentence="${position.index}"]`) : null;
  if (row && position) sheet.scrollTop += row.getBoundingClientRect().top - sheet.getBoundingClientRect().top - position.offset;
  rememberPortionScroll(sheet);
}

function restoreSettings(origin: SettingsReturn, focus: string, {preventScroll = true} = {}) {
  page = origin.page;
  render();
  window.scrollTo(0, origin.scroll);
  if (origin.keyboard) focusStudyControl(focus, {preventScroll});
}

function ensureRemoteLlm(): RemoteLlmController {
  if (!remoteLlm) {
    remoteLlm = new RemoteLlmController({
      t,
      escape,
      icon,
      backButton,
      onNavigate: (screen, profileId) => {
        page = screen;
        remoteLlm!.open(screen, profileId);
        render();
        window.scrollTo(0, 0);
      },
      onBack: () => {
        remoteLlm?.unmount();
        if (remoteLlmReturn) {
          const origin = remoteLlmReturn;
          remoteLlmReturn = undefined;
          restoreSettings(origin, remoteLlmReturnFocus);
        } else {
          page = "analysis-settings";
          render();
        }
      },
      onChanged: (profiles, routing) => {
        remoteProfilesSummary = profiles;
        taskRoutingSummary = routing;
        if (page === "analysis-settings") render();
      },
      report,
    });
  }
  return remoteLlm;
}

function openRemoteLlm(screen: RemoteLlmScreen, keyboard: boolean) {
  remoteLlmReturn = page === "settings" || page === "analysis-settings"
    ? {page, scroll: window.scrollY, keyboard}
    : undefined;
  remoteLlmReturnFocus = screen === "model-routing" ? "analysis-model-routing" : "analysis-api-profiles";
  const ctrl = ensureRemoteLlm();
  page = screen;
  ctrl.open(screen);
  render();
  window.scrollTo(0, 0);
}

function wordSpellingKey(target: string, surface: string, sentenceIndex: number): string {
  return `${target}:${sentenceIndex}:${surface.trim()}`;
}

function renderWordSpellingBlock(target: string, surface: string, sentenceIndex: number): string {
  const trimmed = surface.trim();
  if (!trimmed) return "";
  const entry = wordSpellingLookups.get(wordSpellingKey(target, trimmed, sentenceIndex));
  const routedRemote = taskRoutingSummary.routes.wordSpelling?.kind === "remote";
  const webLookup = Boolean(taskRoutingSummary.localAgentWebLookup);
  const missingInfo = senses.length === 0;
  if (!entry && !routedRemote && !webLookup && !missingInfo) return "";
  if (entry?.pending) {
    return `<div class="llm-word-spelling"><small>${escape(t("llm.word_spelling.resolving"))}</small></div>`;
  }
  if (entry?.result) {
    const res = entry.result;
    const parts = [res.reading, res.romaji, res.pronunciation].filter((v): v is string => !!v);
    const sourceBadge = res.source && !["local", "remote", "cache"].includes(res.source)
      ? `<small class="llm-source-badge">${escape(t("llm.local_agent.source_badge", {source: res.source}))}</small>`
      : "";
    return `<div class="llm-word-spelling">
      ${parts.length ? `<div class="reading">${escape(parts.join(" \u00b7 "))}</div>` : ""}
      ${res.keys.length ? `<small class="llm-spelling-keys">${escape(res.keys.join(" / "))}</small>` : ""}
      ${res.gloss ? `<p>${escape(res.gloss)}</p>` : ""}
      ${sourceBadge}
    </div>`;
  }
  return `<div class="llm-word-spelling">
    ${entry?.error ? `<p class="error">${escape(entry.error)}</p>` : ""}
    <button type="button" class="surface-button" data-action="resolve-word-spelling" data-surface="${escape(trimmed)}">${escape(t("llm.word_spelling.resolve"))}</button>
  </div>`;
}

async function resolveCurrentWordSpelling(surface: string) {
  if (!study) return;
  const target = study.lesson.target;
  const sentenceIndex = study.checkpoint.sentence;
  const sentence = study.lesson.sentences[sentenceIndex];
  const key = wordSpellingKey(target, surface, sentenceIndex);
  wordSpellingLookups.set(key, {pending: true});
  render();
  try {
    const refs = references(preferences, target, supported(target));
    const result = await engine.resolveWordSpelling({
      language: target,
      surface,
      contextSentence: sentence?.text,
      referenceLanguage: refs[0],
    });
    wordSpellingLookups.set(key, {result});
  } catch (failure) {
    const msg = failure instanceof Error ? failure.message
      : failure && typeof failure === "object" && "detail" in failure && typeof failure.detail === "string" ? failure.detail
      : String(failure);
    wordSpellingLookups.set(key, {error: msg});
  }
  if (page === "practice" && study) render();
}

function openAnalysisSettings(keyboard: boolean) {
  analysisReturn = {page: "settings", scroll: window.scrollY, keyboard};
  page = "analysis-settings";
  void ensureRemoteLlm().refresh().catch(() => {});
  render();
  window.scrollTo(0, 0);
  if (keyboard) focusStudyControl("analysis-settings-back");
}

function openReferenceSettings(keyboard: boolean, target = settingsTarget) {
  referenceReturn = page === "settings" || page === "analysis-settings" ? {page, scroll: window.scrollY, keyboard} : undefined;
  referenceTarget = target;
  referenceEditBase = {preferences, version: studyPreferenceVersion};
  editPreferences = {...preferences, order: [...preferences.order],
    profiles: Object.fromEntries(Object.entries(preferences.profiles).map(([language, slots]) => [language, [...slots]]))};
  page = "references";
  render();
  window.scrollTo(0, 0);
  if (keyboard) focusStudyControl("references-back");
}

async function closeReferenceSettings(save: boolean) {
  const draft = editPreferences;
  const base = referenceEditBase;
  if (!draft || !base || savingStudyPreferences) return;
  if (save) {
    const changes: {referenceLanguages?: string[]; profileReferences?: Record<string, string[] | null>} = {};
    if (JSON.stringify(draft.order) !== JSON.stringify(base.preferences.order)) {
      changes.referenceLanguages = draft.order;
    }
    const changed: Record<string, string[] | null> = {};
    for (const language of new Set([...Object.keys(draft.profiles), ...Object.keys(base.preferences.profiles)])) {
      const previous = base.preferences.profiles[language]?.filter(Boolean) ?? null;
      const next = draft.profiles[language]?.filter(Boolean) ?? null;
      if (JSON.stringify(previous) !== JSON.stringify(next)) changed[language] = next;
    }
    if (Object.keys(changed).length) changes.profileReferences = changed;
    if (Object.keys(changes).length && !await updateStudySettings("shared", changes, base.version)) {
      base.version = studyPreferenceVersion;
      return;
    }
  }
  if (editPreferences !== draft || page !== "references") return;
  editPreferences = undefined;
  referenceEditBase = undefined;
  if (portionSetup) returnFromPortionSetup();
  else if (referenceReturn) restoreSettings(referenceReturn, "references-entry");
  referenceReturn = undefined;
}

function openPortionSetup(destination: "references" | "resources", keyboard: boolean) {
  if (!portion?.data || portion.loading) return;
  portionSetup = {preview: portion, scroll: window.scrollY,
    position: portionPosition(), keyboard};
  if (destination === "references") {
    openReferenceSettings(keyboard, portion.data.work.target);
    return;
  } else {
    page = "resources";
    render();
    void loadStorage();
  }
  if (keyboard) focusStudyControl("portion-resources-back");
  window.scrollTo(0, 0);
}

function returnFromPortionSetup() {
  const saved = portionSetup;
  if (!saved || portion !== saved.preview) return;
  if (page === "resources") {
    for (const values of portion.versions?.values() ?? []) {
      for (const [index, value] of values) if (value.state === "unavailable") values.delete(index);
    }
  }
  portionSetup = undefined;
  page = "portion";
  render();
  restorePortionPosition(saved.position);
  if (saved.keyboard) focusStudyControl(portion.bilingual ? "portion-language" : previewLanguages().length ? "portion-bilingual" : "portion-references");
  window.scrollTo(0, saved.scroll);
}

async function activateResource(receipt?: PendingResourceImport) {
  if (activatingResource) return;
  activatingResource = true;
  let stored = false;
  try {
    const setup = portionSetup;
    const draft = setup?.preview;
    const data = draft?.data;
    if (setup && draft === portion && data && draft.bilingual && page === "resources" &&
        (draft.from === "discover" || draft.from === "practice")) {
      const completion = draft.nextUnread && activeWork && study?.checkpoint.complete && study.checkpoint.sessionId
        ? {sessionId: study.checkpoint.sessionId, characters: activeWork.characters, chapter: activeWork.chapter, libraryScroll}
        : undefined;
      const discover = draft.from === "discover"
        ? {query: discoverQuery, source: discoverSource, previewScroll: draft.returnSource?.previewScroll}
        : undefined;
      rememberPortionActivation({
        address: draft.address, parseId: data.parseId, range: data.range,
        windowStart: data.sentences[0].index, anchor: setup.position, reference: draft.bilingual,
        nextUnread: !!draft.nextUnread, origin: draft.from, returnScroll: draft.returnScroll,
        scroll: setup.scroll, keyboard: setup.keyboard, ...planOptions(data),
        progressVersion: data.progressVersion, completion, discover,
      });
      stored = true;
    }
    if (receipt) clearResourceImport(receipt.token);
    await engine.activateResource();
  } catch (failure) {
    if (stored) forgetPortionActivation();
    throw failure;
  } finally {
    activatingResource = false;
  }
}

async function restorePortionActivation(saved: PortionActivation) {
  const navigation = libraryNavigation;
  const {address, range, windowStart, nextUnread, reference} = saved;
  if (!library?.tracks.some((item) => item.id === address.trackId)) return false;
  const {targetQuantity, targetUnit, preferOver} = saved;
  try {
    const data = await previewWork(address, {
      ...(range.start < range.end ? range : {}), parseId: saved.parseId,
      windowStart, nextUnread, targetQuantity, targetUnit, preferOver,
    });
    if (data.parseId !== saved.parseId || data.range.start !== range.start || data.range.end !== range.end) return false;
    const completed = saved.completion;
    const previous = completed
      ? await engine.resumePractice(completed.sessionId, address.trackId).catch((failure) => { console.error(failure); })
      : undefined;
    if (navigation !== libraryNavigation || page !== "practice" || selection) return false;

    const kind = library?.works?.some((work) => work.id === address.workId && work.revision === address.revision)
      ? "work" : "lesson";
    const returnSource = libraryArticleSource(undefined, kind, address.workId, address.revision);
    returnSource.previewScroll = saved.discover?.previewScroll;
    returnSource.fallbackSelector = saved.origin === "discover" ? "#discover-query" : "#learning-select";
    if (saved.discover) {
      discoverQuery = saved.discover.query;
      discoverSource = saved.discover.source;
    }
    if (completed && previous?.checkpoint.complete && previous.session?.articleId === address.workId &&
        previous.session.id === completed.sessionId && previous.checkpoint.sessionId === completed.sessionId &&
        previous.session.revision === address.revision) {
      study = previous;
      selection = previous.session.selection;
      activeWork = {address, characters: completed.characters, chapter: completed.chapter};
      libraryScroll = completed.libraryScroll;
    }
    portion = {
      address, from: saved.origin, returnScroll: saved.returnScroll, returnSource, data, nextUnread,
      discoverAfterActivation: saved.origin === "discover" ? {kind, preview: returnSource.previewScroll !== undefined} : undefined,
      progressRefreshed: saved.progressVersion !== undefined && saved.progressVersion !== data.progressVersion,
      bilingual: languages.includes(reference) ? reference : undefined,
      loading: false,
    };
    page = "portion";
    render();
    restorePortionPosition(saved.anchor);
    if (saved.keyboard) focusStudyControl(portion.bilingual ? "portion-language"
      : previewLanguages().length ? "portion-bilingual" : "portion-references");
    window.scrollTo(0, saved.scroll);
    return true;
  } catch (failure) {
    console.error(failure);
    return false;
  }
}

async function backFromPortion(keyboard: boolean) {
  const current = portion;
  if (!current) return;
  const {from, returnScroll, returnSource, nextUnread, discoverAfterActivation, address} = current;
  releasePortionProposal(current);
  page = from;
  portion = undefined;
  error = "";
  render();
  const restore = () => {
    window.scrollTo(0, returnScroll);
    if (returnSource) restoreLibraryArticleSource(returnSource, keyboard);
  };
  restore();
  if (nextUnread && keyboard) focusStudyControl("portion-next");
  if (discoverAfterActivation) {
    const navigation = libraryNavigation;
    const stillReturning = () => navigation === libraryNavigation && page === "discover" && !selection;
    await loadDiscovery();
    if (!stillReturning()) return;
    if (discoverAfterActivation.preview) {
      await selectDiscoverPreview(discoverAfterActivation.kind, address.workId, address.revision);
    }
    if (stillReturning()) restore();
  }
}

function previewWork(address: WorkAddress, options: Omit<WorkPreviewRequest, keyof WorkAddress> = {}) {
  const target = library!.tracks.find((item) => item.id === address.trackId)!.target;
  const request = {
    ...address, inputProfile: inputProfile(preferences, target), ...options,
  };
  return options.start === undefined && options.end === undefined && options.suggestionId === undefined
    ? engine.previewStudyPortion(request) : engine.workPreview(request);
}

function releasePortionProposal(current: PortionPreview | undefined) {
  const proposal = current?.proposal;
  if (!current || !proposal) return;
  current.proposal = undefined;
  clearTimeout(proposal.timer);
  void engine.releaseBoundaryRecommendation(proposal.id).catch(console.error);
}

function markPortionEdited() {
  if (portion?.proposal) portion.proposal.edited = true;
}

function setPortionProposal(current: PortionPreview, preview: WorkPreview) {
  if (current.proposal?.id === preview.proposalId && current.proposal) {
    current.proposal.edited = false;
    applySuggestedBoundary(current, current.proposal);
    return;
  }
  releasePortionProposal(current);
  if (!preview.proposalId || !library?.canAnalyze) return;
  const proposal: PortionProposal = {id: preview.proposalId, deterministic: preview.range, edited: false};
  current.proposal = proposal;
  const request = {...current.address, ...planOptions(preview), nextUnread: current.nextUnread,
    inputProfile: inputProfile(preferences, preview.work.target), proposalId: proposal.id};
  const poll = async () => {
    if (portion !== current || current.proposal !== proposal || page !== "portion") return;
    try {
      const answer = await engine.requestBoundaryRecommendation(request);
      if (portion !== current || current.proposal !== proposal || page !== "portion") return;
      if (answer.state === "pending") proposal.timer = window.setTimeout(poll, 280);
      if (answer.state === "ready") {
        proposal.range = answer.range;
        applySuggestedBoundary(current, proposal);
      }
    } catch (failure) {
      console.error(failure);
    }
  };
  proposal.timer = window.setTimeout(poll, 0);
}

function applySuggestedBoundary(current: PortionPreview, proposal: PortionProposal) {
  const data = current.data;
  const range = proposal.range;
  if (portion !== current || current.proposal !== proposal || proposal.edited || page !== "portion"
      || !data || !range || (range.start === data.range.start && range.end === data.range.end)) return;
  if (current.loading || portionDragging() || portionLanguagePicker) {
    proposal.timer = window.setTimeout(() => applySuggestedBoundary(current, proposal), 100);
    return;
  }
  void previewSuggestedBoundary(current, proposal).catch(console.error);
}

async function restoreSuggestedBoundary() {
  const current = portion;
  const data = current?.data;
  if (!current || !data) return;
  const proposal = current.proposal;
  if (!proposal) return refreshPortion(planOptions(data));
  proposal.edited = true;
  try {
    await refreshPortion({...planOptions(data), ...(proposal.range ?? proposal.deterministic),
      suggestionId: proposal.id});
  } catch (failure) {
    if (!versionChanged(failure)) throw failure;
    if (portion !== current || current.proposal !== proposal || page !== "portion") return;
    releasePortionProposal(current);
    await refreshPortion(planOptions(data));
  }
}

async function previewSuggestedBoundary(current: PortionPreview, proposal: PortionProposal) {
  const data = current.data;
  const range = proposal.range;
  if (!data || !range) return;
  const eligible = () => portion === current && page === "portion" && current.proposal === proposal &&
    current.data === data && !proposal.edited && !current.loading && !portionLanguagePicker;
  const options = {nextUnread: current.nextUnread, ...planOptions(data), windowStart: data.sentences[0]?.index};
  let next: WorkPreview | undefined;
  let refreshed = false;
  try {
    next = await previewWork(current.address, {...options, ...range, suggestionId: proposal.id});
  } catch (failure) {
    if (!versionChanged(failure)) throw failure;
    if (eligible()) {
      next = await previewWork(current.address, {...options, ...data.range});
      refreshed = true;
    }
  }
  if (!next || !eligible()) {
    applySuggestedBoundary(current, proposal);
    return;
  }
  const position = portionPosition();
  const target = document.activeElement;
  const pendingTarget = target instanceof HTMLInputElement && target.id === "portion-target" ? target.value : undefined;
  if (refreshed) releasePortionProposal(current);
  if (data.parseId !== next.parseId) current.versions?.clear();
  current.data = next;
  if (refreshed) current.progressRefreshed = true;
  render();
  if (pendingTarget !== undefined) app.querySelector<HTMLInputElement>("#portion-target")!.value = pendingTarget;
  restorePortionPosition(position);
}

async function refreshPortion(options: Omit<WorkPreviewRequest, keyof WorkAddress> = {},
    {preserveWindow = false, resumeExisting = false, manual = false, windowOnly = false, returnFocus = ""} = {}) {
  const current = portion;
  if (!current || current.loading) return;
  const previous = current.data;
  const previousFirst = previous?.sentences[0]?.index;
  const replan = options.start === undefined && options.end === undefined && options.windowStart === undefined;
  const position = portionPosition();
  const focused = document.activeElement;
  const handle = !preserveWindow && focused instanceof HTMLElement ? focused.dataset.portionHandle : undefined;
  const selecting = focused instanceof HTMLButtonElement &&
    ["portion-use-window", "portion-select-sentence"].includes(focused.dataset.action ?? "");
  const boundary = focused instanceof HTMLButtonElement && focused.dataset.action === "portion-adjust"
    && (!CSS.supports("selector(:focus-visible)") || focused.matches(":focus-visible"))
    ? {edge: focused.dataset.edge, step: focused.dataset.step} : undefined;
  current.loading = true;
  error = "";
  render();
  restorePortionPosition(position);
  try {
    const {start, end, windowStart} = options;
    const proposalId = current.data?.draftId;
    const read = () => previewWork(current.address, {nextUnread: current.nextUnread, ...options});
    let next: WorkPreview;
    if (manual && proposalId && start !== undefined && end !== undefined) {
      try {
        next = await engine.reviseStudyPortion({proposalId, start, end, windowStart});
      } catch (failure) {
        if (!versionChanged(failure)) throw failure;
        if (portion !== current || page !== "portion") return;
        releasePortionProposal(current);
        next = await read();
        current.progressRefreshed = true;
      }
    } else {
      next = await read();
    }
    if (portion === current) {
      if (windowOnly && previous) {
        if (next.parseId === previous.parseId && next.sentences[0]?.index === windowStart) {
          current.data = withPortionWindow(current, previous, next);
        }
        return;
      }
      if (resumeExisting && next.resumablePortion) {
        await openSavedPortion(next.resumablePortion);
        return;
      }
      if (current.data?.parseId !== next.parseId) current.versions?.clear();
      current.data = next;
      if (replan) setPortionProposal(current, next);
    }
  } finally {
    if (portion === current) {
      current.loading = false;
      render();
      if (preserveWindow || current.data === previous || !windowOnly && current.data?.sentences[0]?.index === previousFirst) {
        restorePortionPosition(position);
      } else if (options.windowStart === undefined && current.data && !current.data.finished) {
        const firstSelected = current.data.range.start;
        app.querySelector<HTMLElement>(`[data-sentence="${firstSelected}"]`)?.scrollIntoView({block: "nearest"});
      }
      if (handle) {
        const replacement = app.querySelector<HTMLElement>(`[data-portion-handle="${handle}"]`);
        replacement?.focus({preventScroll: true});
        replacement?.scrollIntoView({block: "nearest"});
      }
      if (selecting) app.querySelector<HTMLElement>('[data-portion-handle="start"]')?.focus({preventScroll: true});
      if (boundary) {
        [...app.querySelectorAll<HTMLButtonElement>('[data-action="portion-adjust"]:enabled')]
          .find((button) => button.dataset.edge === boundary.edge && button.dataset.step === boundary.step)
          ?.focus({preventScroll: true});
      }
      if (returnFocus && document.activeElement === document.body && !focusStudyControl(returnFocus) &&
          (returnFocus === "portion-earlier" || returnFocus === "portion-later")) {
        focusStudyControl(returnFocus === "portion-earlier" ? "portion-later" : "portion-earlier");
      }
      const sheet = app.querySelector<HTMLElement>(".portion-sheet");
      if (sheet) rememberPortionScroll(sheet);
    }
  }
}

async function openWork(work: Work, returnSource: LibraryArticleSource, keyboard: boolean) {
  const saved = resumablePortionFor(work);
  if (saved) {
    await openSavedPortion(saved);
    return;
  }
  const from = page;
  leaveStudy();
  const tracks = library!.tracks.filter((track) => track.target === work.target);
  const track = tracks.find((item) => item.reference === activeReference()) ?? tracks[0];
  if (!track) return;
  portion = {address: {trackId: track.id, workId: work.id, revision: work.revision}, from, returnScroll: libraryScroll,
    returnSource, loading: false};
  page = "portion";
  const opening = refreshPortion({}, {resumeExisting: true});
  window.scrollTo(0, 0);
  if (keyboard) focusStudyControl("portion-back");
  await opening;
}

async function beginPortion(keyboard: boolean) {
  const current = portion;
  const data = current?.data;
  if (!current || !data || current.loading || data.range.start >= data.range.end) return;
  current.loading = true;
  const active = () => portion === current && page === "portion";
  let refreshed = false;
  error = "";
  const position = portionPosition();
  render();
  restorePortionPosition(position);
  try {
    const next = await engine.beginWorkPortion({...current.address, ...data.range,
      rangeToken: data.rangeToken, proposalId: data.draftId});
    if (!active()) return;
    const loaded = await activatePractice(next, {articleId: current.address.workId}, active);
    if (!active() || !loaded) return;
    const saved = loaded.checkpoint;
    const prepared = library?.canManagePracticeSessions && saved.complete && saved.sessionId &&
      (saved.accepted > 0 || saved.skipped?.length)
      ? await engine.beginPractice(next, nextRequestId(), inputProfile(preferences, loaded.lesson.target), active,
        {parseId: loaded.session?.parseId, replace: {sessionId: saved.sessionId, expectedVersion: saved.sequence}}) : loaded;
    if (!active()) return;
    if (prepared.session?.current === false) throw new Error("Unavailable active practice session");
    if (prepared !== loaded) archiveList = undefined;
    leaveStudy();
    origin = "practice";
    page = "practice";
    const chapter = data.chapters?.filter((item) => item.start <= data.range.start).slice(-1)[0]?.title;
    activeWork = {address: current.address, characters: data.characters, chapter};
    await openSelection(next, {prepared});
  } catch (failure) {
    if (!versionChanged(failure)) throw failure;
    if (!active()) return;
    releasePortionProposal(current);
    current.loading = false;
    await refreshPortion({...planOptions(data), ...data.range, windowStart: data.sentences[0]?.index}, {preserveWindow: true});
    if (active()) {
      current.progressRefreshed = true;
      refreshed = true;
    }
  } finally {
    if (portion === current) {
      const latestPosition = portionPosition();
      current.loading = false;
      render();
      restorePortionPosition(latestPosition);
      if (refreshed) {
        if (keyboard) focusStudyControl("portion-begin");
        app.querySelector(".portion-footer")?.scrollIntoView({block: "nearest"});
      }
    }
  }
}

function adjustPortion(edge: keyof WorkRange, step: number) {
  markPortionEdited();
  const data = portion?.data;
  if (!data) return;
  const range = {...data.range, [edge]: data.range[edge] + step};
  if (range.start < 0 || range.start >= range.end || range.end > data.work.sentenceCount) return;
  const index = edge === "start" ? range.start : range.end - 1;
  const windowStart = data.sentences.some((sentence) => sentence.index === index)
    ? data.sentences[0]?.index : Math.max(0, index - 5);
  return refreshPortion({...range, windowStart, ...planOptions(data)}, {manual: true});
}

function changePortionWindow(windowStart: number, returnFocus?: string) {
  const data = portion?.data;
  if (!data) return;
  return refreshPortion({...(data.range.start < data.range.end ? data.range : {}), windowStart,
    ...planOptions(data)}, {windowOnly: true, returnFocus});
}

function selectPortionSentence(index: number) {
  const data = portion?.data;
  if (!data?.sentences.some((row) => row.index === index)) return;
  markPortionEdited();
  return refreshPortion({start: index, end: index + 1, windowStart: data.sentences[0].index, ...planOptions(data)},
    {preserveWindow: true, manual: true});
}

const portionDragging = installPortionDrag(app, () => page === "portion" ? portion : undefined, async (range, windowStart) => {
  if (!portion?.data) return;
  try {
    await refreshPortion({...range, windowStart, ...planOptions(portion.data)}, {preserveWindow: true, manual: true});
  } catch (failure) {
    report(failure);
    throw failure;
  }
}, markPortionEdited);

function withPortionWindow(current: PortionPreview, data: WorkPreview, next: WorkPreview): WorkPreview {
  const {sentences, coveredSentences, typedSentences, unknownCoveredSentences} = next;
  const first = sentences[0].index;
  const last = sentences[sentences.length - 1].index;
  for (const translations of current.versions?.values() ?? []) {
    for (const index of translations.keys()) {
      if (index < first || index > last) translations.delete(index);
    }
  }
  return {...data, sentences, coveredSentences, typedSentences, unknownCoveredSentences};
}

async function browsePortionWindow(sheet: HTMLElement, direction: ReadingDirection) {
  const current = portion;
  const data = current?.data;
  if (!current || !data?.sentences.length || page !== "portion" || current.browsing || current.loading ||
      portionDragging() || portionLanguagePicker) return;
  const {first, canGoBack, canGoForward} = portionWindowState(data);
  if (direction < 0 ? !canGoBack : !canGoForward) return;

  const size = data.sentences.length;
  const shift = Math.max(1, Math.floor(size / 2));
  const windowStart = direction < 0 ? Math.max(0, first - shift) : Math.min(data.work.sentenceCount - size, first + shift);
  const {range} = data;
  current.browsing = true;
  try {
    const next = await previewWork(current.address, {
      nextUnread: current.nextUnread,
      ...planOptions(data), ...(range.start < range.end ? range : {}), windowStart,
    });
    if (portion !== current || page !== "portion" || current.data !== data || current.loading || next.parseId !== data.parseId ||
        !sheet.isConnected || portionDragging() || portionLanguagePicker || !nearReadingEdge(sheet, direction)) return;
    const position = portionPosition();
    if (!position || !next.sentences.some((row) => row.index === position.index)) return;

    const focused = document.activeElement;
    const focusedRow = focused instanceof HTMLElement && sheet.contains(focused) && focused !== sheet;
    const handle = focusedRow ? focused.dataset.portionHandle : undefined;
    const index = focusedRow && focused.dataset.action === "portion-select-sentence" ? focused.dataset.index : undefined;
    const updated = withPortionWindow(current, data, next);
    const state = portionWindowState(updated);
    current.data = updated;
    sheet.innerHTML = renderPortionSentences(updated, current);
    updatePortionTranslationAction(current);
    restorePortionPosition(position);
    if (focusedRow) {
      const replacement = handle ? sheet.querySelector<HTMLElement>(`[data-portion-handle="${handle}"]`)
        : index === undefined ? null : sheet.querySelector<HTMLElement>(`[data-action="portion-select-sentence"][data-index="${index}"]`);
      (replacement ?? sheet).focus({preventScroll: true});
    }

    const earlier = app.querySelector<HTMLButtonElement>(".portion-window [data-earlier]")!;
    const later = app.querySelector<HTMLButtonElement>(".portion-window [data-later]")!;
    const use = app.querySelector<HTMLButtonElement>('[data-action="portion-use-window"]')!;
    const chapter = app.querySelector<HTMLSelectElement>("#portion-chapter");
    const covered = app.querySelector<HTMLElement>("[data-portion-covered]")!;
    const unknown = app.querySelector<HTMLElement>("[data-portion-unknown]")!;
    const progress = portionProgress(updated);
    earlier.dataset.window = String(state.previous);
    earlier.disabled = !state.canGoBack;
    later.dataset.window = String(state.after);
    later.disabled = !state.canGoForward;
    use.dataset.window = String(state.first);
    use.hidden = !state.canSelectWindow;
    if (chapter && state.visibleChapter !== undefined) chapter.value = String(state.visibleChapter);
    if (covered.textContent !== progress.label) covered.textContent = progress.label;
    if (unknown.textContent !== progress.unknown) {
      unknown.textContent = progress.unknown;
      unknown.hidden = !progress.unknown;
    }
    schedulePreviewTranslations();
  } catch (failure) {
    if (portion === current && current.data === data && sheet.isConnected) console.error(failure);
  } finally {
    current.browsing = false;
  }
}

const rememberPortionScroll = installPortionScrolling(app, (sheet, direction) => {
  void browsePortionWindow(sheet, direction);
}, schedulePreviewTranslations, () => !portionDragging() && !portionLanguagePicker && !portion?.loading);

window.addEventListener("resize", () => {
  for (const marker of app.querySelectorAll(".passage-caret")) {
    for (const animation of marker.getAnimations()) animation.cancel();
  }
  schedulePreviewTranslations();
});
window.addEventListener("scroll", () => schedulePreviewTranslations());

function creditPracticeClock(amount: number) {
  const credited = Math.min(clock, amount);
  clock -= credited;
  creditedClock += credited;
}

function versionChanged(failure: unknown) {
  return typeof failure === "object" && failure !== null && "code" in failure && failure.code === "version_conflict";
}

async function resumePausedStudy(selected: Selection, latest: Study, current: () => boolean): Promise<Study> {
  const {checkpoint, planId, session} = latest;
  if (!library?.canPausePracticeSessions || !planId || !checkpoint.sessionId || checkpoint.complete || session?.status !== "paused") return latest;
  try {
    const result = await engine.savePracticeStatus({selection: selected, checkpoint, planId,
      requestedStatus: "inProgress", elapsedMs: 0, mutationId: nextRequestId()}, current);
    return {...latest, checkpoint: result.checkpoint, metrics: result.metrics, session: {...session, status: result.status ?? "inProgress"}};
  } catch (failure) {
    if (!current() || (!versionChanged(failure) && !isPracticeTransportFailure(failure))) throw failure;
    const saved = await engine.open(selected);
    if (saved.session?.status === "paused") throw failure;
    return saved;
  }
}

async function startStudy() {
  const reading = linkedOverview;
  if (reading) {
    if (!reading.canStart || reading.article.checkpoint.complete || startingPractice === reading.selection) return;
    const next = reading.selection;
    startingPractice = next;
    const current = () => linkedOverview === reading;
    try {
      const prepared = await activatePractice(next, {sessionId: reading.article.checkpoint.sessionId}, current);
      if (!current() || !prepared) return;
      leaveStudy();
      await openSelection(next, {prepared});
      if (selection === next) window.scrollTo(0, 0);
    } catch (failure) {
      if (current() || selection === next) report(failure);
    } finally {
      if (startingPractice === next) startingPractice = undefined;
    }
    return;
  }
  const selected = selection;
  if (!study || !selected || archivedPractice || startingPractice === selected) return;
  const returning = overviewFromStudy;
  const current = () => selection === selected && startingPractice === selected;
  startingPractice = selected;
  try {
    if (returning && practiceFrozen) await flushPractice();
    if (!current() || !study) return;
    const loaded = overviewNeedsPractice
      ? await activatePractice(selected, {sessionId: study.checkpoint.sessionId}, current) : study;
    if (!loaded || !current()) return;
    const latest = await resumePausedStudy(selected, loaded, current);
    if (!current()) return;
    study = latest;
    if (returning) {
      restoreOverviewCaller();
      startPracticeClock();
      return;
    }
    stopSpeech();
    overview = false;
    overviewFromStudy = false;
    overviewNeedsPractice = false;
    page = "practice";
    practiceStarted = !study.checkpoint.complete;
    startPracticeClock();
    window.scrollTo(0, 0);
    render();
    if (usingIme()) focusInput();
    revealTypingTarget();
    await refreshWord();
  } catch (failure) {
    if (current()) report(failure);
  } finally {
    if (current()) startingPractice = undefined;
  }
}

async function reopenPractice(recovery: PracticeRecovery) {
  const current = () => selection === recovery.selection && practiceRecovery === recovery;
  if (!recovery.retainAfterPause) pendingInputs.length = 0;
  latestTypingInput = undefined;
  clearTypingRejection();
  paintPendingInput();
  let latest: Study;
  try {
    latest = await engine.open(recovery.selection);
  } finally {
    if (current() && !recovery.retainAfterPause) pendingInputs.length = 0;
  }
  if (!current()) return;
  const saved = latest.checkpoint;
  const {previous, elapsedMs} = recovery;
  if (recovery.retainAfterPause && (saved.sessionId !== previous.sessionId || saved.sentence !== previous.sentence ||
      saved.unit !== previous.unit || saved.typed !== previous.typed || saved.complete !== previous.complete ||
      saved.accepted !== previous.accepted || saved.errors !== previous.errors ||
      (saved.sequence !== previous.sequence && !(saved.sequence === previous.sequence + 1 && latest.session?.status === "paused")))) {
    pendingInputs.length = 0;
  }
  const sessionChanged = saved.sessionId && previous.sessionId && saved.sessionId !== previous.sessionId;
  if (sessionChanged) creditPracticeClock(clock);
  else if (elapsedMs !== undefined && saved.sessionId === previous.sessionId) {
    const credited = Math.min(elapsedMs, Math.max(0, saved.elapsedMs - previous.elapsedMs));
    creditPracticeClock(credited);
  }
  if (sessionChanged || saved.sentence !== previous.sentence) {
    analysis = "";
    analyzing = false;
    corpus = undefined;
    peek = false;
  }
  practiceRecovery = undefined;
  study = latest;
  if (latest.session?.status === "paused") practiceFrozen = true;
  if (saved.complete) focus = false;
  wordIndex = undefined;
  moreDefinitions = false;
  senses = [];
  render();
  void refreshWord().catch((failure) => { if (selection === recovery.selection) report(failure); });
}

async function persistPause(selected: Selection, pending: PendingInput, active: Study) {
  const {checkpoint: previous, planId} = active;
  const current = () => selection === selected && pendingInputs[0] === pending;
  if (!planId || !previous.sessionId || active.session?.status === "paused") {
    pendingInputs.shift();
    return;
  }
  const elapsedMs = Math.max(0, pending.timestamp - Math.round(creditedClock));
  try {
    const result = await engine.savePracticeStatus({selection: selected, checkpoint: previous, planId,
      requestedStatus: "paused", elapsedMs, mutationId: nextRequestId()}, current);
    if (!current()) return;
    pendingInputs.shift();
    active.checkpoint = result.checkpoint;
    active.metrics = result.metrics;
    if (active.session) active.session.status = result.status ?? "paused";
    creditPracticeClock(elapsedMs);
  } catch (failure) {
    if (!current()) return;
    pendingInputs.shift();
    const uncertain = isPracticeTransportFailure(failure);
    if (versionChanged(failure) || uncertain) {
      practiceRecovery = {selection: selected, previous, elapsedMs: uncertain ? elapsedMs : undefined, retainAfterPause: uncertain};
      await reopenPractice(practiceRecovery);
    }
    if (selection === selected && practiceLeaving !== selected) report(failure);
  }
}

async function drainPractice(selected: Selection) {
  while (study && selection === selected && pendingInputs.length) {
    if (practiceRecovery?.selection === selected) {
      await reopenPractice(practiceRecovery);
      return;
    }
    const pending = pendingInputs[0];
    const {edit} = pending;
    const current = () => selection === selected && pendingInputs[0] === pending;
    const {checkpoint: previous, lesson, inputKeys, romajiRules, planId} = study;
    if (edit !== "restart" && previous.complete) {
      pendingInputs.shift();
      continue;
    }
    if (edit === "pause") {
      await persistPause(selected, pending, study);
      continue;
    }
    const {sessionId} = previous;
    const operation = typeof edit === "string" ? edit : "input";
    const preview = window.typologueInputPreview;
    const keys: string[] = [];
    if (operation === "input" && planId && sessionId && preview?.collect) {
      for (const next of pendingInputs) {
        if (typeof next.edit === "string" || keys.length === 32) break;
        keys.push(next.edit.key);
      }
    }
    const mode = previous.inputProfile?.mode;
    const collection = keys.length ? preview?.collect?.(previous, keys, lesson.target, mode, lesson.sentences, inputKeys, romajiRules) : undefined;
    const count = collection?.consumed || 1;
    const last = pendingInputs[count - 1];
    const pendingTime = Math.max(0, last.timestamp - Math.round(creditedClock));
    const localRejected = collection && preview?.project(previous, keys.slice(0, count), lesson.target, mode, lesson.sentences, inputKeys, romajiRules).rejected;
    if (collection && !collection.batch) {
      pendingInputs.splice(0, count);
      finishTypingFeedback(last, localRejected === true);
      paintPendingInput();
      continue;
    }
    let result;
    let replacement: Study | undefined;
    try {
      if (operation === "restart" && sessionId && library?.canManagePracticeSessions) {
        replacement = await engine.beginPractice(selected, nextRequestId(), inputProfile(preferences, lesson.target), current, {
          parseId: study.session?.parseId, replace: {sessionId, expectedVersion: previous.sequence},
        });
        result = {checkpoint: replacement.checkpoint, metrics: replacement.metrics, rejected: false};
      } else if (collection?.batch && planId && sessionId) {
        result = await engine.savePracticeProgress({...collection.batch,
          selection: selected, expectedVersion: previous.sequence, elapsedMs: pendingTime, planId, sessionId, mutationId: nextRequestId(),
        }, current);
      } else {
        const base = {selection: selected, sequence: previous.sequence,
          ...(typeof edit === "object" && {key: edit.key}), ...(edit !== "restart" && {elapsedMs: pendingTime})};
        const payload = sessionId ? {...base, sessionId, mutationId: nextRequestId()} : base;
        result = await engine.practiceMutation(operation, payload, current);
      }
    } catch (failure) {
      if (!current()) return;
      pendingInputs.splice(0, count);
      const uncertain = sessionId && isPracticeTransportFailure(failure);
      if (versionChanged(failure) || uncertain || collection) {
        const elapsedMs = uncertain && edit !== "restart" ? pendingTime : undefined;
        practiceRecovery = {selection: selected, previous, elapsedMs};
        await reopenPractice(practiceRecovery);
      }
      if (selected === selection) report(failure);
      continue;
    }
    if (!study || !current()) return;
    if (replacement?.session?.current === false) {
      practiceRecovery = {selection: selected, previous};
      await reopenPractice(practiceRecovery);
      continue;
    }
    const displayed = typingCursor();
    pendingInputs.splice(0, count);
    if (replacement) study = replacement;
    else {
      study.checkpoint = result.checkpoint;
      study.metrics = result.metrics;
    }
    if (study.session && result.status) study.session.status = result.status;
    if (edit === "restart") {
      practiceStarted = !result.checkpoint.complete;
      archiveList = undefined;
    }
    if ((edit === "restart" || practiceFrozen) && study.session?.status !== "paused" &&
        !document.hidden && practiceLeaving !== selected && !pendingInputs.some((input) => input.edit === "pause")) startPracticeClock();
    if (result.checkpoint.complete) focus = false;
    creditPracticeClock(pendingTime);
    const rejected = localRejected ?? result.rejected;
    finishTypingFeedback(last, rejected);
    if (rejected && preferences.hapticFeedback) navigator.vibrate?.(24);
    const resetAttempt = edit === "restart" || edit === "retrySentence";
    if (previous.sentence !== study.checkpoint.sentence || resetAttempt) {
      analysis = "";
      analyzing = false;
      corpus = undefined;
      peek = false;
    }
    const moved = resetAttempt || previous.sentence !== study.checkpoint.sentence || previous.unit !== study.checkpoint.unit;
    if (moved) { wordIndex = undefined; senses = []; moreDefinitions = false; }
    render(operation === "input");
    if (replacement && usingIme()) focusInput();
    const currentCursor = typingCursor();
    if (resetAttempt || currentCursor.sentence !== displayed.sentence || currentCursor.unit !== displayed.unit) {
      revealTypingTarget();
    }
    if (moved) void refreshWord().catch((failure) => { if (selected === selection) report(failure); });
  }
}

function flushPractice(): Promise<void> | undefined {
  clearTimeout(practiceTimer);
  practiceTimer = undefined;
  const selected = selection;
  if (!selected || !study || !pendingInputs.length) return;
  if (practiceDrain?.selection === selected) return practiceDrain.completion;
  const completion = Promise.resolve().then(() => drainPractice(selected))
    .catch((failure) => {
      if (selected !== selection) return;
      if (!practiceRecovery?.retainAfterPause) pendingInputs.length = 0;
      latestTypingInput = undefined;
      clearTypingRejection();
      report(failure);
    })
    .finally(() => {
      if (practiceDrain?.completion !== completion) return;
      practiceDrain = undefined;
      if (selected === selection && pendingInputs.length && !practiceRecovery) void flushPractice();
    });
  practiceDrain = {selection: selected, completion};
  return completion;
}

function mutate(edit: PracticeEdit = "restart") {
  if (!selection || !study || archivedPractice || practiceLeaving === selection || (practiceFrozen && document.hidden)) return;
  const pending = {edit, timestamp: Math.round(clock + creditedClock)};
  pendingInputs.push(pending);
  if (typeof edit === "object") {
    latestTypingInput = pending;
    previewTypingFeedback();
    paintPendingInput(true);
    revealTypingTarget();
  } else {
    latestTypingInput = undefined;
    clearTypingRejection();
  }
  if (typeof edit === "string" || !study.planId || !study.checkpoint.sessionId || !window.typologueInputPreview?.collect ||
      pendingInputs.length >= 32 || typingCursor().sentence !== study.checkpoint.sentence) {
    void flushPractice();
  } else {
    practiceTimer ??= window.setTimeout(flushPractice, 45);
  }
}

function pausePractice() {
  latestTypingInput = undefined;
  clearTypingRejection();
  if (!library?.canPausePracticeSessions || !practiceStarted || !selection || !study?.planId ||
      !study.checkpoint.sessionId || study.checkpoint.complete) return flushPractice();
  if (!practiceFrozen) {
    tickPracticeClock(foreground && inActiveStudy());
    practiceFrozen = true;
    foreground = false;
  }
  if (pendingInputs[pendingInputs.length - 1]?.edit !== "pause" && (pendingInputs.length || study.session?.status !== "paused")) {
    pendingInputs.push({edit: "pause", timestamp: Math.round(clock + creditedClock)});
  }
  return flushPractice();
}

window.addEventListener("blur", () => {
  syncStudyKeyboardCapture(false);
  tickPracticeClock(foreground && inActiveStudy() && !practiceFrozen);
  foreground = false;
  void flushPractice();
});
window.addEventListener("focus", () => { syncStudyKeyboardCapture(); });
window.addEventListener("pagehide", () => {
  stopPassageAnalysis();
  syncStudyKeyboardCapture(false);
  if (page === "discover") stopSpeech();
  void pausePractice();
});
window.addEventListener("pageshow", schedulePassageAnalysis);
document.addEventListener("visibilitychange", () => {
  scheduleStorageRefresh();
  syncStudyKeyboardCapture();
  schedulePassageAnalysis();
  if (document.hidden) {
    if (page === "discover") stopSpeech();
    void pausePractice();
  }
});
discoverWide.addEventListener("change", () => {
  if (page === "discover" && !discoverWide.matches) stopSpeech();
  if (page === "resources" && library && !storageRoutes.length && !resourceTransfer) render();
});

async function speak(word: boolean) {
  const address = currentAddress(word);
  if (!address || !hasReviewAudio(address.sentence, address.unit)) return;
  const source = selection;
  const line = study!.lesson.sentences[address.sentence];
  const unit = word ? line.units[address.unit!] : undefined;
  const language = study!.lesson.target;
  const text = unit ? wordSpeech(unit, language) : sentenceSpeech(line, language);
  await playSpeech(text, language, canEngineSpeak(address.sentence, address.unit) ? () => engine.speak(address) : undefined,
    () => selection === source && !overview && !personal && !mistakeDrill && !occurrence && !wordDetail && addressIsCurrent(address, word));
}

function stopSpeech() {
  audioRequest++;
  speakingSummary = false;
  audio?.pause();
  stopLocalSpeech();
}

async function playWave(player: HTMLAudioElement, waitForEnd: boolean) {
  if (!waitForEnd) {
    await player.play();
    return true;
  }
  const controller = new AbortController();
  const options = {signal: controller.signal};
  const finished = new Promise<boolean>((resolve) => {
    player.addEventListener("ended", () => resolve(true), options);
    player.addEventListener("pause", () => resolve(player.ended), options);
    player.addEventListener("error", () => resolve(false), options);
  });
  try {
    await player.play();
    const ended = await finished;
    if (player.error) throw player.error;
    return ended;
  } finally {
    controller.abort();
  }
}

type Clip = () => Promise<string>;

async function playSpeech(text: string, language: string, source: Clip | Clip[] | undefined, isCurrent: () => boolean, summary = false) {
  stopSpeech();
  speakingSummary = summary;
  const request = audioRequest;
  const current = () => request === audioRequest && isCurrent();
  const failed = (failure: unknown) => { if (current()) report(failure, "draft.sound_error"); };
  if (source) {
    let played = false;
    let player: HTMLAudioElement | undefined;
    try {
      const sequence = Array.isArray(source);
      for (const load of sequence ? source : [source]) {
        if (!current()) return;
        const clip = await load();
        if (!current()) return;
        player = audio = new Audio(clip);
        if (!await playWave(player, sequence)) return;
        played = true;
      }
      return;
    } catch (failure) {
      if (!current()) return;
      if (played || (player?.currentTime ?? 0) > 0 || !speakLocally(text, language, failed)) failed(failure);
      return;
    }
  }
  speakLocally(text, language, failed);
}

async function loadExamples() {
  const address = currentAddress();
  if (!address) return;
  try {
    const examples = await engine.examples(address);
    if (addressIsCurrent(address)) {
      corpus = examples;
      render();
    }
  } catch (failure) {
    if (addressIsCurrent(address)) throw failure;
  }
}

async function runAnalysis() {
  const address = currentAddress();
  if (!address || analyzing) return;
  analyzing = true;
  render();
  try {
    const result = await engine.analyze(address);
    if (addressIsCurrent(address)) analysis = result;
  } catch (failure) {
    if (addressIsCurrent(address)) throw failure;
  } finally {
    if (addressIsCurrent(address)) {
      analyzing = false;
      render();
    }
  }
}

async function updateLibrary(destination: string, fromSettings?: SettingsReturn) {
  const request = ++libraryNavigation;
  const selected = selection;
  if (practiceStarted) practiceLeaving = selected;
  const saving = pausePractice();
  if (saving) {
    await saving;
    if (request !== libraryNavigation || selected !== selection) return;
  }
  resourceRecoveryRequest++;
  offlineRemoval = undefined;
  const analysisOrigin = analysisReturn;
  leaveStudy();
  stopCacheRebuild();
  cacheCleanup = undefined;
  releaseRemoval = undefined;
  releaseStatus = undefined;
  storageRoutes.length = 0;
  storageSnapshot = undefined;
  storageLoadFailed = false;
  storageRequest++;
  scheduleStorageRefresh();
  page = destination;
  settingsResourceReturn = fromSettings;
  if (fromSettings?.page === "analysis-settings") analysisReturn = analysisOrigin;
  if (destination === "favorites") {
    openPersonal({kind: "favorites"});
    return;
  }
  if (library) render();
  if (fromSettings?.keyboard) focusStudyControl("settings-resources-back");
  const refreshed = await engine.library();
  if (request !== libraryNavigation || page !== destination || selection) return;
  if (refreshed.restoredPreferences) applyRestoredPreferences(refreshed.restoredPreferences);
  await migrateDailyTargets(refreshed);
  await migrateStudySettings(refreshed);
  if (request !== libraryNavigation || page !== destination || selection) return;
  applyLibrary(refreshed);
  if (destination === "discover") validateDiscoverPane();
  render();
  if (destination === "resources") {
    void restoreResourceImport(destination).catch(report);
    await loadStorage();
  }
  if (destination === "discover") await loadDiscovery();
}

async function migrateDailyTargets(data: Library) {
  const source = preferences;
  const legacy = source.dailyTargets;
  const targets = Object.fromEntries(Object.keys(legacy ?? {})
    .filter((tag) => data.tracks.some((track) => track.target === tag) && validDailyTarget(legacy[tag]))
    .map((tag) => [tag, dailyTarget(legacy, data.dailyStudy, tag)]));
  if (!Object.keys(targets).length) return;
  data.dailyStudyTargets = await engine.migrateDailyStudyTargets(targets);
  if (preferences !== source || source.dailyTargets !== legacy) return;
  source.dailyTargets = Object.fromEntries(Object.entries(legacy).filter(([tag]) => !Object.hasOwn(targets, tag)));
  savePreferences(source);
}

function applyRestoredPreferences(result: RestoredPreferences) {
  locale = result.preferences.locale;
  preferences = normalizeLanguageProfiles(result.preferences.study);
  archiveList = undefined;
  if (page !== "backup") settingsTarget = preferences.target;
  try {
    savePreferences(preferences);
    localStorage.setItem("locale", locale);
    void engine.acknowledgeRestore(result.generation).catch(console.error);
  } catch (failure) {
    console.error(failure);
  }
}

function applyLibrary(data: Library) {
  if (library?.packId !== data.packId || library.packRevision !== data.packRevision) kanjiLookups.clear();
  library = data;
  if (data.studyPreferences) acceptStudySettings(data.studyPreferences);
  const targets = learningLanguages();
  if (targets[0] && !targets.includes(preferences.target)) preferences.target = targets[0];
  if (!targets.includes(settingsTarget)) settingsTarget = preferences.target;
}

function acceptStudySettings(saved: StudyPreferences) {
  if (saved.version < studyPreferenceVersion) return;
  studyPreferenceVersion = saved.version;
  if (library) library.studyPreferences = saved;
  preferences = applyStudyPreferences(preferences, saved);
  savePreferences(preferences);
}

async function migrateStudySettings(data: Library) {
  if (!data.studyPreferences) data.studyPreferences = await engine.migrateStudyPreferences(preferences);
}

async function updateStudySettings(scope: string, changes: object, expected = studyPreferenceVersion, onFailure = report) {
  if (savingStudyPreferences) return false;
  savingStudyPreferences = true;
  error = "";
  try {
    acceptStudySettings(await engine.updateStudyPreferences(scope, expected, changes));
    return true;
  } catch (failure) {
    if (versionChanged(failure)) {
      try {
        acceptStudySettings(await engine.getStudyPreferences(settingsTarget));
      } catch (readFailure) {
        console.error(readFailure);
      }
      onFailure(failure, "settings.preferences_changed");
    } else {
      onFailure(failure, "draft.error");
    }
    return false;
  } finally {
    savingStudyPreferences = false;
  }
}

function openBackup(keyboard: boolean) {
  const origin: SettingsReturn = {page: "settings", scroll: window.scrollY, keyboard};
  backupPage = new BackupPage({
    translate: t,
    preferences: () => ({locale, study: preferences}),
    nativeSave: () => library?.canSaveStudyExport === true,
    nativeOpen: () => library?.canChooseStudyBackup === true,
    restored: async (result) => {
      applyRestoredPreferences(result);
      discovery = undefined;
      storageSnapshot = undefined;
      const refreshed = await engine.library();
      await migrateDailyTargets(refreshed);
      await migrateStudySettings(refreshed);
      applyLibrary(refreshed);
      render();
    },
    back: () => {
      backupPage?.dispose();
      backupPage = undefined;
      restoreSettings(origin, "backup-entry", {preventScroll: false});
    },
  });
  page = "backup";
  render();
  window.scrollTo(0, 0);
  if (keyboard) focusStudyControl("backup-back");
}

function summaryText(result: OverviewAnalysis | undefined, article = study) {
  return (result?.summary ?? article?.lesson.summary)?.text;
}

async function speakDiscoverSummary() {
  const pane = discoverPane;
  if (page !== "discover" || !discoverWide.matches || !pane || pane.kind === "feed" || !preferences.summary) return;
  const {data, request} = pane;
  if (!data?.summary?.text.trim() || !request) return;
  await playSpeech(data.summary.text, pane.item.target,
    data.summaryAudio ? () => engine.speakDiscoverSummary(request) : undefined,
    () => page === "discover" && discoverWide.matches && discoverPane === pane && !document.hidden);
}

async function speakOverview(part: "passage" | "summary") {
  const reading = linkedOverview;
  const selected = reading?.selection ?? selection;
  const article = reading?.article ?? study;
  if (!selected || !article) return;
  const result = reading ? reading.result : overviewResult;
  const generated = result?.summary;
  const summary = part === "summary";
  const text = summary ? summaryText(result, article)
    : article.lesson.sentences.map((sentence) => sentenceSpeech(sentence, article.lesson.target)).join("\n");
  if (!text) return;
  let source: Clip | Clip[] | undefined;
  if (summary ? canSpeakSummary(generated, article) : hasPassageClip(article)) {
    source = () => engine.speakOverview(selected, part, summary ? generated?.speechDigest : undefined);
  } else if (!summary) {
    source = article.overviewSpeech?.sentenceClips?.map((sentence) => () => engine.speak({selection: selected, sentence}));
  }
  await playSpeech(text, article.lesson.target, source,
    () => linkedOverview === reading && (!!reading || selection === selected) &&
      (!summary || summaryText(reading ? reading.result : overviewResult, article) === text), summary);
}

function resetReview() {
  portionReviewCaller = undefined;
  reviewTab = "article";
  reviewTabScroll = {};
  reviewFilter = "all";
  reviewClassifications = {};
  reviewWordLevels = {};
  reviewGrammarLevels = {};
  reviewSentenceFilter = undefined;
  reviewGrammarPosition = undefined;
  reviewWordId = undefined;
  occurrence = undefined;
  occurrenceLines = undefined;
  occurrenceReturnFocus = undefined;
  wordDetail = undefined;
  wordDetailReturnFocus = undefined;
  reviewWords = undefined;
  reviewWordsFailed = false;
  savingUnfamiliar = false;
}

function setReviewScroll(top = 0) {
  stopSpeech();
  render();
  window.scrollTo(0, top);
}

function reviewTabsStart() {
  const top = app.querySelector("[data-review-tabs-start]")?.getBoundingClientRect().top;
  return top === undefined ? 0 : top + window.scrollY;
}

function switchReviewTab(tab: ReviewTab, keyboard: boolean) {
  if (reviewTab === tab) return;
  nextCourseOverviewRequest = undefined;
  const top = window.scrollY;
  const start = reviewTabsStart();
  const pinned = top >= start;
  reviewTabScroll[reviewTab] = {offset: pinned ? top - start : top, pinned};
  const next = reviewTabScroll[tab] ?? {offset: 0, pinned: false};
  stopSpeech();
  reviewTab = tab;
  render();
  window.scrollTo(0, next.offset + (next.pinned ? reviewTabsStart() : 0));
  if (keyboard) focusStudyControl(`review-tab:${tab}`);
  if (tab === "word" && !reviewWords) void loadReviewWords();
}

function openReviewOverview(source: HTMLButtonElement) {
  overviewReturnScroll = window.scrollY;
  overviewSourceAction = source.dataset.action;
  overviewFromStudy = true;
  overview = true;
  setReviewScroll();
  app.querySelector<HTMLButtonElement>('[data-action="overview-back"]')?.focus({preventScroll: true});
}

function restoreOverviewCaller() {
  overview = false;
  overviewFromStudy = false;
  setReviewScroll(overviewReturnScroll);
  if (!occurrence && usingIme()) focusInput();
  else if (occurrence && overviewSourceAction === "review-open-overview") focusStudyControl("source-overview");
  else if (overviewSourceAction) {
    app.querySelector<HTMLButtonElement>(`[data-action="${CSS.escape(overviewSourceAction)}"]`)?.focus({preventScroll: true});
  }
  overviewSourceAction = undefined;
}

async function exitOverview(keyboard: boolean) {
  if (linkedOverview) {
    const {returnToSource, returnScroll} = linkedOverview;
    linkedOverview = undefined;
    setReviewScroll();
    returnToSource(keyboard, returnScroll);
    return;
  }
  if (overviewFromStudy) {
    if (!occurrence && practiceStarted && practiceFrozen) await startStudy();
    else restoreOverviewCaller();
    return;
  }
  const source = libraryOverviewSource;
  const destination = origin;
  await reviewLibrary();
  if (!selection && page === destination && source) {
    restoreLibraryArticleSource(source, true);
  }
}

function libraryArticleSource(trigger: HTMLElement | undefined, kind: "lesson" | "work", id: string, revision: number): LibraryArticleSource {
  const identity = CSS.escape(id);
  const version = `[data-revision="${revision}"]`;
  const preview = trigger?.closest<HTMLElement>("#discover-preview-pane");
  return {
    selector: `[data-action="${kind}"][data-${kind}="${identity}"]${version}, ` +
      `[data-action="discover-preview"][data-preview-kind="${kind}"][data-preview-id="${identity}"]${version}`,
    previewScroll: preview?.scrollTop,
  };
}

function restoreLibraryArticleSource(source: LibraryArticleSource, keyboard: boolean) {
  const preview = app.querySelector<HTMLElement>("#discover-preview-pane");
  if (preview && source.previewScroll !== undefined) preview.scrollTop = source.previewScroll;
  if (!keyboard) return;
  const visible = (selector: string) => [...app.querySelectorAll<HTMLElement>(selector)]
    .filter((control) => !control.matches(":disabled") && control.getClientRects().length && getComputedStyle(control).visibility === "visible");
  const buttons = visible(source.selector);
  const button = (source.previewScroll !== undefined && buttons.find((item) => preview?.contains(item))) || buttons[0]
    || (source.fallbackSelector ? visible(source.fallbackSelector)[0] : undefined);
  button?.focus({preventScroll: true});
}

async function reviewLibrary(returnFocus?: string) {
  const destination = origin;
  const offset = libraryScroll;
  const archiveId = archivedPractice?.id;
  await updateLibrary(destination);
  if (!selection && page === destination) {
    window.scrollTo(0, offset);
    if (archiveId) app.querySelector<HTMLButtonElement>(`[data-session="${CSS.escape(archiveId)}"]`)?.focus({preventScroll: true});
    else focusStudyControl(returnFocus);
  }
}

function reviewSelection() {
  if (!selection || !study) return;
  const track = library!.tracks.find((entry) => entry.target === study!.lesson.target && entry.reference === activeReference());
  return track ? {...selection, trackId: track.id} : undefined;
}

function detailPersonalTarget(): PersonalTarget | undefined {
  if (!wordDetail) return;
  const transport = reviewSelection() ?? selection;
  if (!transport) return;
  const {sentence, units: [unit]} = wordAnchor(wordDetail);
  const {source, entry} = wordDetail.sense;
  const sessionId = study?.checkpoint.sessionId;
  return {kind: "word", selection: transport, sentence, unit, sessionId, ...(source ? {sense: {source, entry}} : {})};
}

async function refreshDetailFavorite() {
  const original = wordDetail;
  const target = detailPersonalTarget();
  if (!original || !target) return;
  const next = await personalRequest<PersonalItem>("getPersonalItem", target);
  if (wordDetail !== original) return;
  detailFavorite = next;
  const detail = app.querySelector<HTMLElement>(".review-word-detail");
  if (!detail) return;
  const evidence = detail.querySelector<HTMLElement>("[data-detail-evidence]");
  if (evidence) evidence.innerHTML = renderWordDetailEvidence(original);
  refreshWordDetailFavoriteControl(original);
  if (!original.id) {
    const occurrences = detail.querySelector<HTMLElement>(".review-occurrences");
    const focused = studyControlFocus();
    if (occurrences) occurrences.innerHTML = renderWordDetailOccurrences(original);
    restoreStudyControlFocus(focused);
  }
}

async function flipDetailFavorite() {
  const target = detailPersonalTarget();
  const original = wordDetail;
  const saved = detailFavorite;
  if (!target || !original || !saved || savingFavorite) return;
  savingFavorite = true;
  refreshWordDetailFavoriteControl(original);
  try {
    await personalRequest("editPersonalItem", {
      target, expectedVersion: saved.version, mutationId: personalMutationId(),
      action: "setFavorite", favorite: !saved.favorite,
    });
  } finally {
    if (wordDetail === original) {
      savingFavorite = false;
      await refreshDetailFavorite();
    }
  }
}

function openPersonal(entry: PersonalEntry, relation?: {link: LexicalRelation; index: number}) {
  const previous = window.scrollY;
  const returnFocus = entry.kind === "favorites" ? undefined : studyControlFocus();
  stopSpeech();
  personal = new PersonalScreen(entry, {
    t,
    escape,
    focusBackOnEntry: returnFocus?.keyboard,
    crossArticleReview: library?.canReviewAcrossArticles !== false,
    levelCitation: (assignment) => levelCitation(assignment, locale, t),
    sourceAttribution: (credit) => source(credit.source, credit.name, credit.url, false),
    overview: openPersonalOverview,
    back: () => {
      personal?.dispose();
      personal = undefined;
      render();
      window.scrollTo(0, previous);
      if (relation) {
        focusStudyControl(`review-lexical-word:${relation.index}`, {keyboard: returnFocus?.keyboard ?? false});
      } else if (returnFocus?.keyboard) {
        focusStudyControl(returnFocus.key);
      }
    },
    changed: () => { void refreshDetailFavorite().catch(report); },
  }, relation?.link);
  render();
  window.scrollTo(0, 0);
}

async function setCrossArticleReview(control: HTMLInputElement) {
  const focused = document.activeElement === control;
  savingCrossArticleReview = true;
  control.disabled = true;
  try {
    const enabled = await engine.setCrossArticleReview(control.checked);
    if (library) library.canReviewAcrossArticles = enabled;
  } finally {
    savingCrossArticleReview = false;
    render();
    if (focused) app.querySelector<HTMLInputElement>("#pref-cross-article-review")?.focus({preventScroll: true});
  }
}

async function openPersonalOverview(selected: Selection, returnToSource: LinkedOverview["returnToSource"]) {
  const caller = personal;
  if (!caller) return;
  await openLinkedOverview(selected, () => personal === caller, returnToSource);
}

function showingCourseReview() {
  return page === "practice" && study?.checkpoint.complete === true && !activeWork && !archivedPractice &&
    !overview && !linkedOverview && !personal && !mistakeDrill && !wordDetail && !occurrence;
}

async function openNextCourseLesson() {
  const next = nextCourseLesson();
  const caller = selection;
  if (!next || !caller || nextCourseOverviewRequest || !showingCourseReview()) return;
  const trackId = reviewSelection()?.trackId ?? caller.trackId;
  const selected = {trackId, lessonId: next.id, revision: next.revision};
  const request = nextCourseOverviewRequest = Symbol();
  const current = () => nextCourseOverviewRequest === request && selection === caller && showingCourseReview();
  try {
    await openLinkedOverview(selected, current, (keyboard, scroll) => {
      window.scrollTo(0, scroll);
      if (keyboard) focusStudyControl("review-next-lesson");
    }, true);
  } catch (failure) {
    if (current()) throw failure;
  } finally {
    if (nextCourseOverviewRequest === request) nextCourseOverviewRequest = undefined;
  }
}

async function openLinkedOverview(selected: Selection, current: () => boolean,
  returnToSource: LinkedOverview["returnToSource"], canStart = false) {
  if (linkedOverview) return;
  const article = await engine.previewArticleOverview(selected);
  if (!current() || linkedOverview) return;
  const analyze = preferences.summary && library?.canAnalyze;
  const reading: LinkedOverview = {selection: selected, article, request: 0, returnToSource, returnScroll: window.scrollY, canStart,
    result: analyze ? {state: "pending", summary: null} : undefined};
  linkedOverview = reading;
  setReviewScroll();
  focusStudyControl("personal-overview-back");
  if (analyze) void refreshOverview(selected, activeReferences(article.lesson.target), false, undefined, reading);
}

function openMistakes(current: boolean, opener: string | undefined, keyboard: boolean) {
  const selected = current ? reviewSelection() ?? selection : undefined;
  const language = current ? study?.lesson.target ?? preferences.target : preferences.target;
  const tracks = library!.tracks.filter((item) => item.target === language);
  const track = tracks.find((item) => item.id === selected?.trackId || item.reference === activeReference()) ?? tracks[0];
  if (!track) return;
  const previous = window.scrollY;
  stopSpeech();
  mistakeDrill = new MistakeDrill(track.id, language, selected, {
    t, escape, icon, keyboard,
    back: (keyboardExit) => {
      mistakeDrill?.dispose();
      mistakeDrill = undefined;
      render();
      window.scrollTo(0, previous);
      if (keyboard || keyboardExit) focusStudyControl(opener);
    },
  });
  render();
  window.scrollTo(0, 0);
}

function handlePersonalAction(action: string, control: HTMLButtonElement) {
  const transport = reviewSelection() ?? selection;
  if (!transport) return;
  if (action === "personal-elements" && study) {
    openPersonal({kind: "elements", selection: transport, title: study.lesson.title, sessionId: study.checkpoint.sessionId});
  } else if (action === "personal-word-favorite") {
    void flipDetailFavorite().catch(report);
  } else if (action === "personal-word-note") {
    const target = detailPersonalTarget();
    if (target) openPersonal({kind: "note", target});
  } else if (action === "personal-grammar") {
    openPersonal({kind: "item", target: {
      kind: "grammar", selection: transport, sentence: Number(control.dataset.sentence), point: Number(control.dataset.point),
    }});
  } else if (action === "personal-sentence") {
    openPersonal({kind: "note", target: {
      kind: "sentence", selection: transport, sentence: Number(control.dataset.sentence),
    }});
  }
}

async function loadReviewWords() {
  const identity = selection;
  const transport = reviewSelection();
  if (!identity || !transport) return;
  reviewWordsFailed = false;
  render();
  try {
    const words = await engine.reviewVocabulary(transport);
    if (selection === identity && reviewSelection()?.trackId === transport.trackId) {
      reviewWords = words;
      render();
    }
  } catch (failure) {
    if (selection === identity) {
      console.error(failure);
      reviewWordsFailed = true;
      render();
    }
  }
}

function showWordDetail(word: ReviewWord, opener: HTMLButtonElement, keyboard: boolean) {
  reviewReturnScroll = window.scrollY;
  wordDetailReturnFocus = opener.dataset.studyFocus;
  wordDetail = word;
  if (word.id) reviewWordId = word.id;
  detailFavorite = undefined;
  detailLexicalRelations = undefined;
  setReviewScroll();
  if (keyboard) focusStudyControl("word-detail-back");
  void refreshDetailFavorite().then(() => {
    if (wordDetail === word && (!word.sense.source || word.sense.source === "editorial") && detailFavorite?.lexicalSeed) {
      return refreshDetailRelations(word, detailFavorite.lexicalSeed);
    }
  }).catch(report);
  if (word.sense.source && word.sense.source !== "editorial") void refreshDetailRelations(word);
}

function lexicalRelationsHtml() {
  return renderLexicalRelations(detailLexicalRelations, {t, escape, source, targetLanguage: study!.lesson.target});
}

async function refreshDetailRelations(word: ReviewWord, linked?: LexicalRelationSeed) {
  const trackId = reviewSelection()?.trackId;
  if (!trackId || !study || linked && linked.trackId !== trackId) return;
  const {sentence, units: [unit]} = wordAnchor(word);
  const token = study.lesson.sentences[sentence].units[unit];
  const {source, entry, headword} = word.sense;
  const surface = token.japaneseLexical && (source === "jmdict" || source === "tomoshi") ? headword : token.text;
  try {
    const result = await loadLexicalRelations(linked ?? {trackId, sense: {source, entry}, surface});
    if (wordDetail !== word || reviewSelection()?.trackId !== trackId) return;
    detailLexicalRelations = result;
    const slot = app.querySelector<HTMLElement>("[data-detail-lexical]");
    if (slot) slot.innerHTML = lexicalRelationsHtml();
  } catch (failure) {
    console.error(failure);
  }
}

function showCurrentWord(opener: HTMLButtonElement, keyboard: boolean) {
  const address = currentAddress(true);
  if (!address || address.unit === undefined) return;
  const unit = study!.lesson.sentences[address.sentence].units[address.unit];
  const fallback = {headword: unit.text, reading: unit.reading ?? "", gloss: "", source: "", entry: ""};
  const context = currentContextualSentence();
  const selected = context?.index === address.sentence ? contextualWord(context, address.unit)?.sense : undefined;
  showWordDetail({id: "", sense: selected ?? senses[0] ?? fallback, occurrences: [[address.sentence, address.unit]], unfamiliar: false}, opener, keyboard);
}

function showOccurrence(target: HTMLButtonElement, keyboard: boolean) {
  occurrenceReturnScroll = window.scrollY;
  occurrenceReturnFocus = {key: target.dataset.studyFocus, compactKey: target.dataset.compactFocus, keyboard, width: window.innerWidth};
  const anchor = buttonAnchor(target);
  occurrence = anchor;
  occurrenceLines = undefined;
  setReviewScroll();
  app.querySelector(".review-active-sentence")?.scrollIntoView({block: "nearest"});
  if (keyboard) focusStudyControl("source-sentence");
  if (study?.lesson.workId && selection) void loadOccurrenceContext(selection, anchor);
}

async function loadOccurrenceContext(address: Selection, anchor: ReviewAnchor) {
  try {
    const lines = await engine.passageContext(address, anchor.sentence, anchor.units);
    if (selection !== address || occurrence !== anchor) return;
    occurrenceLines = lines;
    const highlighted = () => app.querySelector<HTMLElement>('[data-study-focus="source-sentence"]')?.getBoundingClientRect();
    const previous = highlighted()?.top;
    if (previous === undefined) return;
    render();
    const current = highlighted();
    if (current) window.scrollBy(0, current.top - previous);
  } catch (failure) {
    console.error(failure);
  }
}

function buttonAnchor(target: HTMLButtonElement): ReviewAnchor {
  return {sentence: Number(target.dataset.sentence), units: [Number(target.dataset.start), Number(target.dataset.end)]};
}

const canceledUnfamiliarPresses = new WeakSet<HTMLButtonElement>();

app.addEventListener("pointerdown", (event) => {
  const control = event.target instanceof Element
    ? event.target.closest<HTMLButtonElement>('[data-action="review-unfamiliar"]:enabled')
    : null;
  if (!control || event.button !== 0 || !event.isPrimary) return;
  canceledUnfamiliarPresses.delete(control);
  const pressedBounds = control.getBoundingClientRect();
  const listeners = new AbortController();
  // The personal evidence above the button can change height while the pointer is down.
  control.setPointerCapture(event.pointerId);
  control.addEventListener("pointermove", (pointer) => {
    if (pointer.pointerId !== event.pointerId) return;
    if (pointer.clientX < pressedBounds.left || pointer.clientX > pressedBounds.right ||
        pointer.clientY < pressedBounds.top || pointer.clientY > pressedBounds.bottom) {
      canceledUnfamiliarPresses.add(control);
      if (control.hasPointerCapture(event.pointerId)) control.releasePointerCapture(event.pointerId);
    }
  }, {signal: listeners.signal});
  control.addEventListener("lostpointercapture", () => listeners.abort(), {once: true});
});

async function updateUnfamiliar() {
  const selected = selection;
  const transport = reviewSelection();
  const word = wordDetail;
  if (!transport || !word?.id || savingUnfamiliar) return;
  savingUnfamiliar = true;
  render();
  try {
    const unfamiliar = !word.unfamiliar;
    await engine.setReviewUnfamiliar(transport, word.id, unfamiliar);
    if (selection === selected) word.unfamiliar = unfamiliar;
  } finally {
    if (selection === selected) {
      savingUnfamiliar = false;
      render();
    }
  }
}

async function playReviewAudio(anchor: ReviewAnchor, word = false) {
  const selected = selection;
  const detail = wordDetail;
  const {sentence} = anchor;
  const unit = word ? anchor.units[0] : undefined;
  if (!selected || !study || !hasReviewAudio(sentence, unit)) return;
  const line = study.lesson.sentences[sentence];
  const language = study.lesson.target;
  const text = unit === undefined ? sentenceSpeech(line, language) : wordSpeech(line.units[unit], language);
  await playSpeech(text, language, canEngineSpeak(sentence, unit) ? () => engine.speak({selection: selected, sentence, unit}) : undefined,
    () => selection === selected && !overview && !personal && (word ? wordDetail === detail && !occurrence : occurrence === anchor));
}

function handleReviewAction(action: string, target: HTMLButtonElement, keyboard = false) {
  switch (action) {
    case "review-completed-portion": {
      const item = library?.completedPortions?.find((entry) => entry.lessonId === target.dataset.portion &&
        entry.revision === Number(target.dataset.revision));
      libraryScroll = window.scrollY;
      if (item) void openSavedPortion(item, keyboard).catch(report);
      break;
    }
    case "review-library":
      void reviewLibrary().catch(report);
      break;
    case "review-back": {
      const caller = portionReviewCaller;
      if (caller && "scroll" in caller) {
        portionReviewCaller = undefined;
        setReviewScroll(caller.scroll);
        if (keyboard) focusStudyControl("portion-review");
      } else {
        const lesson = origin === "practice" && !activeWork && !archivedPractice ? study?.lesson : undefined;
        const row = caller?.row ?? (lesson && lessonReviewFocusKey(lesson.id, lesson.revision));
        void reviewLibrary(keyboard ? row : undefined).catch(report);
      }
      break;
    }
    case "review-open":
      portionReviewCaller = {scroll: window.scrollY};
      reviewTab = "article";
      reviewTabScroll = {};
      setReviewScroll();
      if (keyboard) focusStudyControl("portion-review-back");
      break;
    case "review-tab":
      switchReviewTab(target.dataset.tab as ReviewTab, keyboard);
      break;
    case "review-word-filter":
      reviewFilter = target.dataset.filter as ReviewFilter;
      if (reviewFilter === "all" && reviewClassifications.partOfSpeech === "noun") reviewClassifications.partOfSpeech = "";
      render();
      if (keyboard) focusStudyControl(`review-word-filter:${reviewFilter}`);
      break;
    case "review-noun-filter":
      reviewClassifications.partOfSpeech = reviewClassifications.partOfSpeech === "noun" ? "" : "noun";
      render();
      if (keyboard) focusStudyControl("review-noun-filter");
      break;
    case "review-sentence-filter": {
      const value = target.dataset.sentence;
      reviewSentenceFilter = value === "all" ? undefined : Number(value);
      render();
      if (keyboard) focusStudyControl(`review-sentence-filter:${value}`);
      break;
    }
    case "review-reload-words":
      void loadReviewWords();
      break;
    case "review-word-detail": {
      const word = reviewWords?.find((entry) => entry.id === target.dataset.wordId);
      if (word) showWordDetail(word, target, keyboard);
      break;
    }
    case "review-lexical-word": {
      const origin = reviewSelection();
      if (!wordDetail || !origin || detailLexicalRelations?.trackId !== origin.trackId) break;
      const index = Number(target.dataset.index);
      const link = lexicalChoice(detailLexicalRelations, index);
      if (!link?.relatedSense) break;
      openPersonal({kind: "item", target: relatedWordTarget(origin.trackId, link.relatedSense, origin)}, {link, index});
      break;
    }
    case "review-select-word": {
      const word = reviewWords?.find((entry) => entry.id === target.dataset.wordId);
      if (!word) break;
      if (matchMedia("(min-width: 768px)").matches) {
        reviewWordId = word.id;
        render();
      } else showWordDetail(word, target, keyboard);
      break;
    }
    case "review-current-word":
      showCurrentWord(target, keyboard);
      break;
    case "review-word-back": {
      const word = wordDetail;
      wordDetail = undefined;
      setReviewScroll(reviewReturnScroll);
      if (keyboard && !focusStudyControl(wordDetailReturnFocus) && word?.id) {
        focusStudyControl(`review-word-filter:${reviewFilter}`);
      }
      wordDetailReturnFocus = undefined;
      break;
    }
    case "review-select-context":
    case "review-locate-context": {
      const anchor = buttonAnchor(target);
      reviewGrammarPosition = {sentence: anchor.sentence, point: Number(target.dataset.point)};
      if (action === "review-select-context" && matchMedia("(min-width: 768px)").matches) {
        render();
      } else showOccurrence(target, keyboard);
      break;
    }
    case "review-occurrence":
      showOccurrence(target, keyboard);
      break;
    case "review-occurrence-back": {
      const opener = occurrenceReturnFocus;
      occurrence = undefined;
      occurrenceReturnFocus = undefined;
      setReviewScroll(occurrenceReturnScroll);
      if (opener && (keyboard || opener.keyboard)) {
        if (!focusStudyControl(opener.key, {preventScroll: opener.width === window.innerWidth})) {
          focusStudyControl(opener.compactKey, {preventScroll: false});
        }
      }
      break;
    }
    case "review-open-overview":
      openReviewOverview(target);
      break;
    case "review-next-lesson":
      void openNextCourseLesson().catch(report);
      break;
    case "review-unfamiliar":
      if (!keyboard && canceledUnfamiliarPresses.delete(target)) break;
      void updateUnfamiliar().catch(report);
      break;
    case "review-occurrence-audio":
      if (occurrence) void playReviewAudio(occurrence);
      break;
    case "review-word-audio":
      if (wordDetail) void playReviewAudio(wordAnchor(wordDetail), true);
      break;
  }
}

app.addEventListener("focusout", (event) => {
  if (event.target instanceof HTMLElement) event.target.removeAttribute("data-study-keyboard-focus");
});

app.addEventListener("click", (event) => {
  const target = (event.target as HTMLElement).closest<HTMLButtonElement>("button[data-action]");
  if (!target) return;
  const action = target.dataset.action!;
  if (action === "language-picker") void pickLanguage(target).catch(report);
  else if (action.startsWith("personal-")) handlePersonalAction(action, target);
  else if (action === "retry-contextual") scheduleContextualSentence("retry");
  else if (action === "mistakes-open") openMistakes(target.dataset.current === "true", target.dataset.studyFocus, event.detail === 0);
  else if (action.startsWith("review-")) handleReviewAction(action, target, event.detail === 0);
  else if (action === "archive-toggle" && library?.canReviewArchivedPractice) {
    if (archiveList?.language === preferences.target) {
      archiveList = undefined;
      render();
    } else {
      archiveList = {language: preferences.target, sessions: [], loading: false};
      void loadArchivedPractice(archiveList);
    }
    app.querySelector<HTMLButtonElement>('[data-action="archive-toggle"]')?.focus({preventScroll: true});
  }
  else if (action === "archive-more" && archiveList) void loadArchivedPractice(archiveList);
  else if (action === "archive-open" && archiveList) {
    const session = archiveList.sessions.find((item) => item.id === target.dataset.session);
    if (session) void openArchivedPractice(archiveList, session);
  }
  else if (action.startsWith("nav-")) {
    importDraft = undefined;
    feedDraft = undefined;
    feedSettings = undefined;
    if (resourceTransfer) void closeResource(false).catch(report);
    void updateLibrary(action.slice(4)).catch(report);
  }
  else if (action === "storage-overview") openStorage({page: "overview"}, event.detail === 0);
  else if (action === "storage-retry") void loadStorage();
  else if (action === "hub-source-huggingface") { modelHubSource = "huggingface"; render(); }
  else if (action === "hub-source-modelscope") { modelHubSource = "modelscope"; render(); }
  else if (action === "hub-download-start" && target.dataset.modelId) {
    void startModelHubDownload(target.dataset.modelId);
  }
  else if (action === "hub-download-cancel") void cancelModelHubDownload();
  else if (action === "resource-choose") {
    const {model, pack, variant} = target.dataset;
    void chooseResource(event.detail === 0, target.dataset.studyFocus, pack,
      model === "languageModel" || model === "translationModel" || model === "speechModel" ? model : undefined, variant);
  }
  else if (action === "resource-pick-again" && resourceTransfer?.failed) void pickResource(resourceTransfer, event.detail === 0);
  else if (action === "resource-install") void commitResource(event.detail === 0);
  else if (action === "resource-cancel-build") void cancelResourceBuild().catch(report);
  else if (action === "resource-cancel") void closeResource().catch(report);
  else if (action === "resource-activate" && resourceTransfer?.installed) {
    void activateResource(resourceTransfer.pending).catch(report);
  }
  else if (action === "resource-select") void selectResourceRelease(target.dataset.release);
  else if (action === "resource-deactivate") void selectResourceRelease(target.dataset.release, true);
  else if (action === "resource-restart") {
    const entry = findRelease(target.dataset.release);
    const model = entry?.modelRelease;
    if (entry?.release?.selected || (model?.restartRequired)) {
      void activateResource().catch(report);
    }
  }
  else if (action === "resource-remove") openReleaseRemoval(target.dataset.release, event.detail === 0);
  else if (action === "resource-remove-cancel") closeReleaseRemoval();
  else if (action === "resource-remove-confirm") void confirmReleaseRemoval();
  else if (action === "storage-cache") openStorage({page: "cache"}, event.detail === 0);
  else if (action === "storage-detail" && target.dataset.entry) openStorage({page: "detail", entry: target.dataset.entry}, event.detail === 0);
  else if (action === "storage-voice-preview" && target.dataset.language) void previewResourceVoice(target.dataset.language).catch(report);
  else if (action === "settings-resources-back" && settingsResourceReturn) {
    const origin = settingsResourceReturn;
    settingsResourceReturn = undefined;
    resourceRecoveryRequest++;
    storageRequest++;
    restoreSettings(origin, "settings-resources");
    scheduleStorageRefresh();
  }
  else if (action === "storage-back" || action === "cache-leave-rebuild") closeStorage();
  else if (action === "cache-slim" || action === "cache-clear") void openCacheCleanup(action === "cache-slim" ? "slim" : "clear", target.dataset.article);
  else if (action === "cache-cancel") closeCacheCleanup();
  else if (action === "cache-confirm") void confirmCacheCleanup();
  else if (action === "cache-rebuild" && target.dataset.article) void openCacheRebuild(target.dataset.article, event.detail === 0);
  else if (action === "cache-start-rebuild") void startCacheRebuild();
  else if (action === "discover-filter") chooseDiscoverSource();
  else if (action === "discover-speak-summary") void speakDiscoverSummary();
  else if (action === "offline-remove" && target.dataset.article) {
    void openOfflineRemoval(target.dataset.article, Number(target.dataset.revision), event.detail === 0);
  }
  else if (action === "offline-cancel") closeOfflineRemoval();
  else if (action === "offline-confirm") void confirmOfflineRemoval();
  else if (action === "offline-download" && target.dataset.article) {
    void downloadOfflineCopy(target.dataset.article, Number(target.dataset.revision), event.detail === 0);
  }
  else if (action === "discover-preview" && target.dataset.previewKind && target.dataset.previewId) {
    void selectDiscoverPreview(target.dataset.previewKind, target.dataset.previewId, Number(target.dataset.revision));
  }
  else if (action === "feed-settings") void openFeedSettings().catch(report);
  else if (action === "feed-settings-back") void closeFeedSettings().catch(report);
  else if (action === "feed-edit") openFeedEditor(target.dataset.feedId);
  else if (action === "feed-edit-back" && !feedDraft?.saving) closeFeedEditor();
  else if (action === "refresh-discover") void refreshDiscovery().catch(report);
  else if (action === "open-feed-article" && library?.canImportUrl) {
    const item = discovery?.articles.find((article) => article.itemId === target.dataset.feedItem);
    if (item) {
      const keyboard = event.detail === 0;
      const id = CSS.escape(item.itemId);
      openImport("url", {
        selector: `[data-action="open-feed-article"][data-feed-item="${id}"], ` +
          `[data-action="discover-preview"][data-preview-kind="feed"][data-preview-id="${id}"]`,
        previewScroll: target.closest("#discover-preview-pane")?.scrollTop,
        fallbackSelector: "#discover-query",
      }, keyboard, item.url, {sourceId: item.sourceId, itemId: item.itemId});
      void submitImport(keyboard);
    }
  }
  else if (action === "open-import") openImport("text", {selector: '[data-action="open-import"]'}, event.detail === 0);
  else if (action === "edit-local-article") {
    void editLocalArticle(target.dataset.editLesson!, Number(target.dataset.revision), event.detail === 0).catch(report);
  }
  else if (action === "cancel-import") cancelArticleImport(event.detail === 0);
  else if (importDraft && (action === "import-text" || action === "import-file" || action === "import-url")) {
    importDraft.mode = action === "import-text" ? "text" : action === "import-file" ? "file" : "url";
    importDraft.requestId = nextRequestId();
    importDraft.error = undefined;
    render();
    focusStudyControl(`article-${action}`, {keyboard: event.detail === 0});
  }
  else if (action === "choose-import-file") {
    const picker = app.querySelector<HTMLInputElement>("#import-file");
    if (!picker) return;
    picker.value = "";
    const draft = importDraft;
    picker.addEventListener("cancel", () => {
      if (importDraft === draft && page === "import" && draft?.mode === "file") {
        focusStudyControl("article-import-file-chooser", {keyboard: event.detail === 0});
      }
    }, {once: true});
    picker.click();
  }
  else if (action === "lesson") {
    libraryScroll = window.scrollY;
    leaveStudy();
    const id = target.dataset.lesson!;
    const revision = Number(target.dataset.revision);
    libraryOverviewSource = libraryArticleSource(target, "lesson", id, revision);
    void openLesson(id, revision, event.detail === 0).catch(report);
  }
  else if (action === "work") {
    const work = currentWorks().find((item) => item.id === target.dataset.work && item.revision === Number(target.dataset.revision));
    if (work) {
      libraryScroll = window.scrollY;
      const source = libraryArticleSource(target, "work", work.id, work.revision);
      void openWork(work, source, event.detail === 0).catch(report);
    }
  }
  else if (action === "resume-portion") {
    const item = library?.resumablePortions?.find((entry) => entry.lessonId === target.dataset.portion &&
      entry.revision === Number(target.dataset.revision));
    if (item) {
      libraryScroll = window.scrollY;
      void openSavedPortion(item).catch(report);
    }
  }
  else if (action === "portion-back") void backFromPortion(event.detail === 0).catch(report);
  else if (action === "portion-next" && activeWork) {
    stopSpeech();
    portion = {address: activeWork.address, from: "practice", returnScroll: window.scrollY, nextUnread: true, loading: false};
    page = "portion";
    window.scrollTo(0, 0);
    void refreshPortion().catch(report);
    if (event.detail === 0) focusStudyControl("portion-back");
  }
  else if (action === "portion-begin") void beginPortion(event.detail === 0).catch(report);
  else if (action === "portion-references" || action === "portion-resources") {
    openPortionSetup(action === "portion-references" ? "references" : "resources", event.detail === 0);
  }
  else if (action === "portion-setup-back") returnFromPortionSetup();
  else if (action === "portion-monolingual") changePortionLanguage();
  else if (action === "portion-bilingual") changePortionLanguage(portion?.bilingual ?? previewLanguages()[0]);
  else if (action === "portion-language" && portion?.bilingual) {
    const position = portionPosition();
    portionLanguagePicker = true;
    render();
    restorePortionPosition(position);
  }
  else if (action === "portion-language-choice") changePortionLanguage(target.dataset.reference);
  else if (action === "portion-language-cancel") changePortionLanguage(portion?.bilingual);
  else if (action === "portion-restore" && portion?.data) {
    void restoreSuggestedBoundary().catch(report);
  }
  else if (action === "portion-window") {
    void changePortionWindow(Number(target.dataset.window), event.detail === 0 ? target.dataset.studyFocus : undefined)?.catch(report);
  }
  else if (action === "portion-use-window") void selectPortionSentence(Number(target.dataset.window))?.catch(report);
  else if (action === "portion-select-sentence") void selectPortionSentence(Number(target.dataset.index))?.catch(report);
  else if (action === "portion-adjust") {
    const edge = target.dataset.edge;
    if (edge === "start" || edge === "end") void adjustPortion(edge, Number(target.dataset.step))?.catch(report);
  }
  else if (action === "start") void startStudy();
  else if (action === "japanese-input") void pickJapaneseInputMode().catch(report);
  else if (action === "typing-statistics") {
    typingStatisticsSettingsScroll = window.scrollY;
    page = "typing-statistics";
    render();
    window.scrollTo(0, 0);
    focusStudyControl("typing-statistics-back", {keyboard: event.detail === 0});
  }
  else if (action === "typing-statistics-back") {
    page = "settings";
    render();
    window.scrollTo(0, typingStatisticsSettingsScroll);
    focusStudyControl("typing-statistics", {keyboard: event.detail === 0});
  }
  else if (action === "overview" || action === "overview-compact") openReviewOverview(target);
  else if (action === "overview-back") void exitOverview(event.detail === 0).catch(report);
  else if (action === "back") void updateLibrary("practice").catch(report);
  else if (action === "daily") openDaily(settingsTarget, event.detail === 0);
  else if (action === "backup") openBackup(event.detail === 0);
  else if (action === "save-daily") void saveDaily();
  else if (action === "cancel-daily") closeDaily();
  else if (action === "shortcuts") {
    shortcutSettingsScroll = window.scrollY;
    page = "shortcuts";
    render();
    window.scrollTo(0, 0);
    app.querySelector<HTMLButtonElement>('[data-action="shortcuts-back"]')?.focus({preventScroll: true});
  }
  else if (action === "shortcuts-back") {
    page = "settings";
    render();
    window.scrollTo(0, shortcutSettingsScroll);
    app.querySelector<HTMLButtonElement>('[data-action="shortcuts"]')?.focus({preventScroll: true});
  }
  else if (action === "edit-shortcut") editShortcut(target.dataset.shortcut as Shortcut);
  else if (action === "shortcuts-reset") void updateStudySettings("shared", {shortcuts: defaultBindings}).then((saved) => {
    if (saved && page === "shortcuts") {
      render();
      app.querySelector<HTMLButtonElement>('[data-action="shortcuts-reset"]')?.focus({preventScroll: true});
    }
  });
  else if (action === "analysis-settings") openAnalysisSettings(event.detail === 0);
  else if (action === "open-model-routing") openRemoteLlm("model-routing", event.detail === 0);
  else if (action === "open-api-profiles") openRemoteLlm("api-profiles", event.detail === 0);
  else if (action === "resolve-word-spelling" && target.dataset.surface) void resolveCurrentWordSpelling(target.dataset.surface);
  else if (action === "analysis-settings-back" && analysisReturn) {
    restoreSettings(analysisReturn, "analysis-settings");
    analysisReturn = undefined;
  }
  else if (action === "settings-resources" && (page === "settings" || page === "analysis-settings")) {
    void updateLibrary("resources", {page, scroll: window.scrollY, keyboard: event.detail === 0}).catch(report);
  }
  else if (action === "references") openReferenceSettings(event.detail === 0);
  else if (action === "cancel-references" || action === "save-references")
    void closeReferenceSettings(action === "save-references");
  else if (action.startsWith("reference-") && editPreferences) {
    const list = editPreferences.order;
    const index = list.indexOf(target.dataset.tag!);
    if (action === "reference-remove") {
      const [tag] = list.splice(index, 1);
      for (const [language, slots] of Object.entries(editPreferences.profiles)) {
        if (slots.includes(tag)) editPreferences.profiles[language] = slots.filter((slot) => slot !== "" && slot !== tag);
      }
    } else {
      const next = index + (action === "reference-up" ? -1 : 1);
      moveReference(list, target.dataset.tag!, next);
    }
    render();
  }
  else if (action === "focus") switchFocusMode(event.detail === 0);
  else if (action === "type") focusInput(true);
  else if (action === "retry-sentence") mutate("retrySentence");
  else if (action === "restart") { focus = false; mutate(); }
  else if (action === "translation") { translation = !translation; render(); }
  else if (action === "retry-study-translation") scheduleStudyTranslation("retry");
  else if (action === "peek") openFocusLookup(target, event.detail === 0);
  else if (action === "close-peek") dismissLookup(event.detail === 0 || document.activeElement === target, event.detail === 0);
  else if (action === "definitions") { moreDefinitions = !moreDefinitions; render(); }
  else if (action === "word") {
    moreDefinitions = false;
    wordIndex = Number(target.dataset.word);
    senses = [];
    if (focus) openFocusLookup(target, event.detail === 0);
    else {
      if (!preferences.showStudyWords) peek = true;
      tab = "word";
      render();
    }
    if (activeReference()) void refreshWord().catch(report);
  } else if (action === "study-sentence" || action.startsWith("tab-")) {
    tab = action === "study-sentence" ? (tab === "sentence" ? "grammar" : "sentence") : action.slice(4);
    render();
    app.querySelector<HTMLButtonElement>(`[data-action="${action}"]`)?.focus({preventScroll: true});
  }
  else if (action === "speak-word" || action === "speak-sentence") void speak(action === "speak-word");
  else if (action === "speak-summary" || action === "speak-passage") void speakOverview(action === "speak-summary" ? "summary" : "passage");
  else if (action === "retry-overview") retryOverview();
  else if (action === "retry-overview-translation") retryOverviewTranslation(target.dataset.summaryReference);
  else if (action === "examples") void loadExamples().catch(report);
  else if (action === "analyze") void runAnalysis().catch(report);
});

app.addEventListener("change", (event) => {
  const select = event.target as HTMLInputElement;
  if (select.closest("#mistake-drill, #personal-page, #remote-llm-page, #discover-search, .discover-filter-dialog")) return;
  if (select.id === "resource-delete-original" && resourceTransfer?.preview?.canDeleteOriginal) {
    resourceTransfer.deleteOriginal = select.checked;
    return;
  }
  if (select.id === "cache-rebuild-range" && cacheRebuild) {
    cacheRebuild.selected = Number(select.value);
    return;
  }
  if (page === "feed-editor" && feedDraft) {
    if (select.id === "feed-enabled") feedDraft.enabled = select.checked;
    return;
  }
  if (page === "import" && importDraft) {
    if (select.id === "import-file") {
      const file = select.files?.[0];
      if (file) void prepareImportFile(file);
    } else if (select.id === "import-chapter" && importDraft.epub) {
      const index = Number(select.value);
      if (!select.value || !Number.isInteger(index) || !importDraft.epub.chapters[index]) return;
      importDraft.chapter = index;
      importDraft.requestId = nextRequestId();
      importDraft.error = undefined;
      refreshArticleImportControls(importDraft);
    }
    return;
  }
  if (select.id === "review-grammar-filter") {
    reviewSentenceFilter = select.value ? Number(select.value) : undefined;
    render();
    document.getElementById(select.id)?.focus({preventScroll: true});
    return;
  }
  const target = select.id.startsWith("review-level-grammar-") ? "grammar" : "word";
  const scheme = levelSchemes.find((scheme) => select.id === `review-level-${target}-${scheme}`);
  if (scheme) {
    if (target === "grammar") {
      reviewGrammarLevels[scheme] = select.value;
    } else {
      reviewWordLevels[scheme] = select.value;
    }
    render();
    document.getElementById(select.id)?.focus({preventScroll: true});
    return;
  }
  const classification = classificationAxes.find((axis) => select.id === `review-classification-${axis}`);
  if (classification) {
    reviewClassifications[classification] = select.value;
    render();
    document.getElementById(select.id)?.focus({preventScroll: true});
    return;
  }
  if (page === "daily" && dailyDraft) {
    if (select.name === "daily-unit" && (select.value === "characters" || select.value === "words")) {
      dailyDraft.target.unit = select.value;
      dailyDraft.sliderLimit = Math.max(dailyDraft.target.quantity, select.value === "words" ? 200 : 400);
      requestDailyEstimate();
      render();
      app.querySelector<HTMLInputElement>('input[name="daily-unit"]:checked')?.focus({preventScroll: true});
    } else if (select.id === "daily-prefer-over") {
      dailyDraft.target.preferOverTarget = select.checked;
      app.querySelector("#daily-placement-label")!.textContent =
        t(select.checked ? "settings.daily.slightly_above" : "settings.daily.slightly_below");
    }
    return;
  }
  if (select.id === "portion-chapter") {
    const refocus = select.matches(":focus-visible") ? select.dataset.studyFocus : undefined;
    void changePortionWindow(Number(select.value), refocus)?.catch(report);
    return;
  } else if (select.id === "portion-target" || select.id === "portion-prefer-over") {
    if (!portion?.data) return;
    const {targetQuantity, targetUnit, preferOver} = portion.data;
    const amount = Number.isInteger(select.valueAsNumber) ? Math.min(10_000, Math.max(1, select.valueAsNumber)) : targetQuantity;
    const returnFocus = select.matches(":focus-visible, [data-study-keyboard-focus]") ? select.dataset.studyFocus : undefined;
    void refreshPortion({targetUnit, targetQuantity: select.id === "portion-target" ? amount : targetQuantity,
      preferOver: select.id === "portion-prefer-over" ? select.checked : preferOver}, {returnFocus}).catch(report);
    return;
  } else if (select.id === "pref-cross-article-review" && select instanceof HTMLInputElement) {
    void setCrossArticleReview(select).catch(report);
    return;
  } else if (select.id === "locale-select") {
    locale = select.value;
    localStorage.setItem("locale", locale);
  } else if (select.id === "appearance-select") {
    void updateStudySettings("shared", {appearance: appearance(select.value)}).then((saved) => {
      if (saved) render();
    });
    return;
  } else if (saveStudyControl(select)) return;
  else if (editPreferences) {
    const profiles = editPreferences.profiles;
    if (select.id === "reference-inherit") {
      if (select.checked) delete profiles[referenceTarget];
      else profiles[referenceTarget] = references(editPreferences, referenceTarget, supported(referenceTarget));
    }
  }
  savePreferences(preferences);
  render();
});

function queueStudyControl(scope: string, changes: object) {
  pendingStudyControl = pendingStudyControl.then(async () => {
    if (await updateStudySettings(scope, changes)) render();
  }).catch(report);
  return true;
}

function saveStudyControl(select: HTMLInputElement | HTMLSelectElement) {
  const languageFields = {
    "pref-lenient-romaji": ["ja", "typing", "lenientRomajiMatching"],
    "pref-kana": ["ja", "display", "showFurigana"],
    "pref-romaji": ["ja", "display", "showRomajiOnKana"],
    "pref-ipa": ["en", "display", "showIPA"],
  } as Record<string, [string, string, string]>;
  const sharedFields: Record<string, string> = {
    "pref-punctuation": "autoSkipPunctuation", "pref-haptic": "hapticFeedback",
    "pref-study-words": "showStudyWords", "pref-study-grammar": "showStudyGrammar",
    "hide-soft-keyboard": "hideSoftKeyboard", "pref-stats": "stats", "pref-summary": "summary",
  };
  if (!(select instanceof HTMLInputElement)) return false;
  if (select.name === "typing-pace" && select.checked && (select.value === "cpm" || select.value === "wpm")) {
    return queueStudyControl("shared", {pace: select.value});
  }
  const language = languageFields[select.id];
  if (language) {
    const [tag, group, field] = language;
    return queueStudyControl(tag, {[group]: {[field]: select.checked}});
  }
  const field = sharedFields[select.id];
  return field ? queueStudyControl("shared", {[field]: select.checked}) : false;
}

app.addEventListener("input", (event) => {
  const field = event.target;
  if (page === "feed-editor" && feedDraft && field instanceof HTMLInputElement) {
    if (field.id === "feed-name") feedDraft.name = field.value;
    if (field.id === "feed-url") feedDraft.url = field.value;
    return;
  }
  if (field instanceof HTMLInputElement && field.id === "discover-query") {
    discoverQuery = field.value;
    validateDiscoverPane();
    app.querySelector("#library-results")!.innerHTML = renderLibraryGroups(true);
    return;
  }
  if (page === "import" && importDraft && (field instanceof HTMLInputElement || field instanceof HTMLTextAreaElement)) {
    const name = {"import-title": "title", "import-text": "text", "import-url": "url"}[field.id] as "title" | "text" | "url" | undefined;
    if (name) {
      importDraft[name] = field.value;
      if (name === "url") importDraft.feed = undefined;
      importDraft.requestId = nextRequestId();
      importDraft.error = undefined;
      refreshArticleImportControls(importDraft);
    }
    return;
  }
  if (!dailyDraft || page !== "daily" || !(field instanceof HTMLInputElement)
      || !["daily-number", "daily-slider"].includes(field.id)) return;
  const draft = dailyDraft;
  const number = app.querySelector<HTMLInputElement>("#daily-number")!;
  const slider = app.querySelector<HTMLInputElement>("#daily-slider")!;
  if (field === slider) number.value = slider.value;
  draft.quantityText = number.value;
  const quantity = Number(draft.quantityText);
  draft.invalidQuantity = !/^\d+$/.test(draft.quantityText) || quantity < 1 || quantity > 10_000;
  const save = app.querySelector<HTMLButtonElement>('[data-action="save-daily"]')!;
  save.disabled = draft.invalidQuantity;
  number.setAttribute("aria-invalid", String(draft.invalidQuantity));
  number.setAttribute("aria-describedby", draft.invalidQuantity ? "daily-number-unit daily-number-error" : "daily-number-unit");
  app.querySelector<HTMLElement>("#daily-number-error")!.hidden = !draft.invalidQuantity;
  if (!draft.invalidQuantity) {
    draft.target.quantity = quantity;
    if (quantity > draft.sliderLimit) {
      draft.sliderLimit = quantity;
      slider.max = String(quantity);
      app.querySelector("#daily-slider-limit")!.textContent = String(quantity);
    }
    slider.value = String(quantity);
  }
  requestDailyEstimate();
});

app.addEventListener("submit", (event) => {
  if (!(event.target instanceof HTMLFormElement) || event.target.method === "dialog") return;
  event.preventDefault();
  const keyboard = event.submitter !== document.activeElement || event.submitter?.matches(":focus-visible") === true;
  if (event.target.id === "article-import") void submitImport(keyboard);
  if (event.target.id === "feed-editor") void saveFeed();
  if (event.target.id === "discover-search") submitDiscoverSearch(keyboard);
});

document.addEventListener("keydown", (event) => {
  if (page === "import" && importDraft && event.key === "Escape" && !event.defaultPrevented && !event.isComposing &&
      !(event.target instanceof HTMLSelectElement) && !document.querySelector("dialog[open]")) {
    event.preventDefault();
    cancelArticleImport(true);
    return;
  }
  if (page === "portion" && event.target instanceof HTMLElement) {
    const edge = event.target.dataset.portionHandle;
    const step = ["ArrowUp", "ArrowLeft"].includes(event.key) ? -1 : ["ArrowDown", "ArrowRight"].includes(event.key) ? 1 : 0;
    if (step && (edge === "start" || edge === "end")) {
      event.preventDefault();
      void adjustPortion(edge, step)?.catch(report);
      return;
    }
  }
  if (page === "portion" && event.key === "Enter" && event.target instanceof HTMLInputElement && event.target.id === "portion-target") {
    event.preventDefault();
    event.target.blur();
    return;
  }
  if (page !== "practice" || overview || personal || mistakeDrill || occurrence || wordDetail || archivedPractice ||
      !study || study.checkpoint.complete || document.querySelector("dialog[open]")) return;
  const target = event.target as HTMLElement;
  if (event.isComposing || (target !== input && target.closest?.("input, textarea, select, [contenteditable]"))) return;
  if (event.key === "Escape" && focus) {
    event.preventDefault();
    if (event.repeat) return;
    if (peek) dismissLookup(document.activeElement !== input);
    else switchFocusMode(document.activeElement !== input);
    return;
  }
  const binding = chord(event);
  const action = shortcuts.find((item) => preferences.shortcuts[item] === binding);
  if (action && (binding !== "Tab" || target === input || (!focus && !target.closest?.("button, a, [tabindex]")))) {
    event.preventDefault();
    if (event.repeat) return;
    if (action === "toggleTranslation") {
      if (!focus) { translation = !translation; render(); }
    }
    else if (action === "speakWord" || action === "speakSentence") void speak(action === "speakWord");
    else mutate(action);
    return;
  }
  if (usingIme() || event.altKey || event.ctrlKey || event.metaKey || (event.key === " " && target.closest?.("button"))) return;
  const koreanKey = study.lesson.target === "ko" && /^Key[A-Z]$/.test(event.code) ? event.code.slice(-1) : "";
  const key = koreanKey ? (event.shiftKey ? koreanKey : koreanKey.toLowerCase()) : event.key;
  if (/^[ -~]$/.test(key)) {
    event.preventDefault();
    if (library?.platform !== "android" && library?.platform !== "ios" &&
        preferences.hideSoftKeyboard && event.isTrusted && event.keyCode !== 229 &&
        event.code && event.code !== "Unidentified" && target === input &&
        matchMedia("(any-pointer: coarse)").matches) {
      input.inputMode = "none";
      input.blur();
    }
    mutate({key});
  }
});

let composing = false;
const graphemes = typeof Intl.Segmenter === "function" ? new Intl.Segmenter("ja", {granularity: "grapheme"}) : undefined;

function consumeInput() {
  const text = input.value;
  input.value = "";
  if (input.hidden || !text) return;
  if (usingIme()) {
    const normalized = text.normalize("NFC");
    const entered = graphemes ? [...graphemes.segment(normalized)].map((part) => part.segment) : Array.from(normalized);
    for (const key of entered) if (!/\p{Cc}/u.test(key)) mutate({key});
  } else {
    for (const key of text) if (/^[ -~]$/.test(key)) mutate({key});
  }
}

input.addEventListener("focus", () => { syncStudyKeyboardCapture(); });
input.addEventListener("blur", () => { syncStudyKeyboardCapture(false); });
input.addEventListener("compositionstart", () => { composing = true; });
input.addEventListener("compositionend", () => {
  composing = false;
  queueMicrotask(consumeInput);
});
input.addEventListener("input", (event) => {
  if (!composing && !(event as InputEvent).isComposing) consumeInput();
});

onVoiceChange(() => { if (study || linkedOverview || (page === "discover" && discoverPane?.data?.summary)) render(); });
render();
engine.library().then(async (data) => {
  if (data.protocolVersion !== 1) throw new Error("Unsupported engine protocol");
  if (data.restoredPreferences) applyRestoredPreferences(data.restoredPreferences);
  await migrateDailyTargets(data);
  await migrateStudySettings(data);
  applyLibrary(data);
  void ensureRemoteLlm().refresh().catch(() => {});
  const activation = takePortionActivation();
  if (!data.restoredPreferences && activation && await restorePortionActivation(activation)) return;
  render();
  return restoreResourceImport("practice");
}).catch(report);
