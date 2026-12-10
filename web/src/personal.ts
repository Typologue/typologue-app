import {waitForSentenceResult, type InputProfile, type LevelAssignment, type Selection, type Sense, type SentenceCursor, type SourceContextLine} from "./bridge";
import {lexicalChoice, renderEnglishDefinitions, renderPronunciations, type LexicalRelation, type LexicalRelationNeighborhood, type LexicalRelationSeed} from "./lexical-relations";
import {levelKey, levelLabel, levelQuery, levelSchemes} from "./levels";
import {dialogueSpeaker} from "./reading";
import {volumePath} from "./speaker";

export type PersonalTarget =
  | {kind: "word"; selection: Selection; sentence: number; unit: number; sessionId?: string; sense?: {source: string; entry: string} | null}
  | ({kind: "dictionary"; surface: string; origin?: Selection} & LexicalRelationSeed)
  | {kind: "grammar"; selection: Selection; sentence: number; point: number}
  | {kind: "sentence"; selection: Selection; sentence: number}
  | {kind: "saved"; id: string; noteDraftId?: string};
type Kind = "word" | "grammar" | "sentence";
type Filter = Kind | "notes";
type ElementTab = "word" | "grammar";
type ElementOrder = "appearance" | "form";
const otherWordGroups = ["verb", "adjective", "verbalNoun", "locationExpression", "placeName"] as const;
type WordGroupOption = "noun" | "demonstrative" | typeof otherWordGroups[number];
type WordGroup = "all" | WordGroupOption;
type WordClassifications = NonNullable<Sense["classifications"]>;

interface WordForm {
  form: string;
  reading?: string | null;
  typingHint?: {profile: InputProfile; keys: string[]};
}

export interface PersonalItem {
  id: string;
  version: number;
  favorite: boolean;
  lexicalSeed?: LexicalRelationSeed;
  canSpeakWord?: boolean;
  wordOccurrence?: WordForm & {anchorId: string; planId: string};
  playableWordForms?: Record<string, string>;
  snapshot?: {
    kind: Kind; language: string; label: string; reading: string | null; keys: string[];
    gloss: string | null; referenceLanguage: string | null;
    evidence: {name: string; url: string | null; edition?: string; locator?: string} | null;
    wordForm?: WordForm & {anchorId: string};
    classifications?: WordClassifications & {source: string; sourceName?: string};
    levelAssignments?: LevelAssignment[];
  };
  anchors?: Anchor[];
  notes?: Note[];
}

interface Anchor {
  id: string; title: string; excerpt: string | null; hasAudio: boolean; available?: boolean;
  selection: Selection; sentence: number; units: [number, number];
}
interface Note {id: string; anchorId: string | null; text: string}
interface SourceAttribution {source: string; author: string; name?: string; url?: string}
export interface SourceView {
  title: string; author: string; language: string; excerpt: string | null; available: boolean;
  hasAudio: boolean; context: SourceContextLine[];
  attribution?: SourceAttribution;
  selection?: Selection;
}
interface PersonalCaller {scroll: number; listScroll: number; focusKey?: string; keyboard: boolean; width: number}
type Cursor = {updatedAt: number; id: string};
interface Page {items: PersonalItem[]; next: Cursor | null; partsOfSpeech?: string[]; levelOptions?: LevelAssignment[]}
interface IndexPage {coverage?: "full" | "slim" | "partial" | "absent"; omittedSources?: number; pageVersion?: string; reset?: boolean}
interface ElementPage extends IndexPage {
  choices: Choice[];
  next: number | null;
  levelOptions?: LevelAssignment[];
  wordGroupOptions?: WordGroupOption[];
}
interface DiscoveredOccurrence {anchor: Anchor; target: PersonalTarget; matchKind: "confirmed" | "candidate"}
interface OccurrencePage extends IndexPage {items: DiscoveredOccurrence[]; next: number | null}
interface Choice {target: PersonalTarget; label: string; reading?: string | null; gloss?: string | null; articleTitle?: string; partsOfSpeech?: string[]}
interface RelationProvenance {
  source: string; catalogId: string; revision: number; entryId: string;
  locator?: string; url?: string;
}
interface RelatedConstruction {entryId: string; language: string; form: string; explanation: string; evidence: RelationProvenance}
interface RelatedLink {
  kind: "registerContrast" | "predicateContrast" | "sentenceTypeContrast" | "requestContrast" | "abilityContrast" | "negationContrast";
  construction: RelatedConstruction;
  explanation: string;
  evidence: RelationProvenance;
}
interface RelationNeighborhood {
  trackId: string;
  origin: Selection | null;
  referenceLanguage: string;
  construction: RelatedConstruction;
  links: RelatedLink[];
  occurrence: {anchor: Anchor; target: PersonalTarget} | null;
  canSuggest?: boolean;
}
interface GrammarSuggestion {
  kind: "form" | "usage" | "register";
  construction: RelatedConstruction;
  occurrence: NonNullable<RelationNeighborhood["occurrence"]>;
}
interface GrammarSuggestions {
  state: "unavailable" | "pending" | "ready" | "failed";
  suggestions: GrammarSuggestion[];
  cursor?: SentenceCursor;
}
type Scope = "article" | "studied";
type RelationLayout = "list" | "graph";
interface RelationNode {index: number; label: string; relation: string; reading?: string; kind?: string}

function coverageNotice(page?: IndexPage) {
  if (!page?.omittedSources) return undefined;
  return page.coverage === "partial" ? "language_elements.coverage_partial" : "language_elements.coverage_absent";
}

export type PersonalEntry =
  | {kind: "favorites"}
  | {kind: "elements"; selection: Selection; title: string; sessionId?: string}
  | {kind: "item" | "note"; target: PersonalTarget};

export function personalRequest<T>(operation: string, payload: object): Promise<T> {
  const core = window.__TAURI__?.core;
  if (!core) return Promise.reject(new Error("The Tauri bridge is unavailable"));
  return core.invoke<T>("engine", {request: {operation, payload}});
}

export async function loadLexicalRelations(seed: LexicalRelationSeed): Promise<LexicalRelationNeighborhood | undefined> {
  const {source, entry} = seed.sense;
  let supported;
  if (seed.trackId === "en-zh-CN") {
    supported = source === "ecdict" && /^.+:\d{1,12}$/.test(entry)
      || source === "wordnet" && !!entry
      || source === "unresolved" && !!seed.surface;
  } else {
    supported = /^\d{1,12}:\d{1,12}$/.test(entry) && (source === "jmdict" && seed.trackId === "ja-en"
      || source === "tomoshi" && seed.trackId === "ja-zh-CN"
      || source === "krdict" && seed.trackId.startsWith("ko-"));
  }
  if (!supported) return;
  return personalRequest<LexicalRelationNeighborhood>("listLexicalRelations", seed);
}

export function personalMutationId(): string {
  return [...crypto.getRandomValues(new Uint32Array(4))].map((value) => value.toString(16).padStart(8, "0")).join("");
}

export function relatedWordTarget(trackId: string, sense: Sense, origin?: Selection): PersonalTarget {
  return {kind: "dictionary", trackId, sense: {source: sense.source, entry: sense.entry}, surface: sense.headword, origin};
}

interface Actions {
  crossArticleReview: boolean;
  focusBackOnEntry?: boolean;
  t(key: string, values?: Record<string, string | number>): string;
  escape(value: string | number): string;
  levelCitation(assignment: LevelAssignment): string;
  sourceAttribution(attribution: SourceAttribution): string;
  back(keyboard: boolean): void;
  overview(selection: Selection, returnToSource: (keyboard: boolean) => void): Promise<void>;
  changed?(): void;
}

export function wordClassificationLabels(classifications: WordClassifications | undefined, t: Actions["t"]) {
  return [...new Set((classifications?.tags ?? []).flatMap(({value}) => {
    const key = `review.classification.${value}`;
    const label = t(key);
    return label === key ? [] : [label];
  }))];
}

export function renderWordForm(
  context: WordForm | undefined, canonical: Pick<WordForm, "form" | "reading">, language: string,
  {t, escape}: Pick<Actions, "t" | "escape">, showReading = true,
) {
  if (!context) return "";
  const reading = showReading && context.reading !== context.form ? context.reading : undefined;
  const displayForm = context.form !== canonical.form || !!(reading && reading !== canonical.reading);
  const form = displayForm ? `<p class="word-context-form" data-personal-word-form>${escape(t("review.word_form", {form: "{form}"})).replace(
    "{form}", () => `<span lang="${escape(language)}">${escape(context.form)}${reading ? ` (${escape(reading)})` : ""}</span>`,
  )}</p>` : "";
  const hint = context.typingHint;
  if (!hint?.keys.length) return form;
  let profileKey = "review.typing_keys";
  if (hint.profile.mode === "japaneseIme") profileKey = "settings.typing.japanese_ime";
  else if (language === "ja") profileKey = hint.profile.lenient ? "review.typing_romaji_lenient" : "review.typing_romaji_strict";
  else if (language === "ko") profileKey = "review.typing_korean";
  const keyLanguage = hint.profile.mode === "japaneseIme" ? ' lang="ja"' : "";
  return `${form}<div class="word-typing-hint" data-personal-typing-hint>
    <small>${escape(t(profileKey))}</small>
    <div class="personal-inputs"${keyLanguage}>${hint.keys.map((key) => `<kbd>${escape(key)}</kbd>`).join("")}</div>
  </div>`;
}

const filterLabels: Record<Filter, string> = {
  word: "practice.word_tab",
  grammar: "practice.grammar_tab",
  sentence: "practice.sentence_tab",
  notes: "favorites.notes",
};
const wordGroupLabels: Record<WordGroup, string> = {
  all: "language_elements.all_words",
  noun: "language_elements.noun",
  demonstrative: "language_elements.demonstrative",
  verb: "review.classification.verb",
  adjective: "review.classification.adjective",
  verbalNoun: "language_elements.verbal_noun",
  locationExpression: "language_elements.location_expression",
  placeName: "review.classification.placeName",
};
const icons = {
  chevron: "M10 6L8.59 7.41 13.17 12l-4.58 4.59L10 18l6-6z",
  back: "M20 11H7.83l5.59-5.59L12 4l-8 8 8 8 1.42-1.41L7.83 13H20z",
  filled: "M17 3H7a2 2 0 0 0-2 2v16l7-3 7 3V5a2 2 0 0 0-2-2z",
  outline: "M17 3H7a2 2 0 0 0-2 2v16l7-3 7 3V5a2 2 0 0 0-2-2zm0 15-5-2.18L7 18V5h10z",
  volume: volumePath,
  edit: "M3 17.25V21h3.75L17.81 9.94l-3.75-3.75zm17.71-10.04a.996.996 0 0 0 0-1.41l-2.5-2.5a.996.996 0 0 0-1.41 0l-1.83 1.83 3.75 3.75z",
};

const rowArrow = `<svg class="personal-row-arrow" viewBox="0 0 24 24" width="18" height="18"
  fill="currentColor" aria-hidden="true"><path d="${icons.chevron}"/></svg>`;

export class PersonalScreen {
  private container: HTMLElement | undefined;
  private filter: Filter = "word";
  private scope: Scope = "article";
  private wordGroup: WordGroup = "all";
  private wordGroupOptions: WordGroupOption[] | undefined = [];
  private favoritePartOfSpeech = "";
  private favoritePartsOfSpeech: string[] = [];
  private expressionsOnly = false;
  private readonly levelFilters: Partial<Record<ElementTab, LevelAssignment>> = {};
  private readonly levelOptions: Partial<Record<ElementTab, LevelAssignment[]>> = {};
  private readonly elementOrder: Record<ElementTab, ElementOrder> = {word: "appearance", grammar: "appearance"};
  private choices: Choice[] = [];
  private cursor: Cursor | number | null = null;
  private elementPage?: IndexPage;
  private target: PersonalTarget | undefined;
  private item: PersonalItem | undefined;
  private lexical: LexicalRelationNeighborhood | undefined;
  private lexicalDetail: {screen: PersonalScreen; caller: PersonalCaller; dirty: boolean} | undefined;
  private related: RelationNeighborhood | null = null;
  private readonly relationTrail: {view: RelationNeighborhood; incoming: RelatedLink; caller: PersonalCaller; layout: RelationLayout}[] = [];
  private readonly grammarSuggestions = new WeakMap<RelationNeighborhood, GrammarSuggestions>();
  private discovered: DiscoveredOccurrence[] = [];
  private occurrenceCursor: number | null = null;
  private occurrencePage?: IndexPage;
  private discoveryGeneration = 0;
  private discoveryPending = false;
  private discoveryFailed = false;
  private selected = 0;
  private busy = false;
  private mutating = false;
  private loaded = false;
  private closed = false;
  private error = "";
  private note: {id?: string; text: string; anchorId: string | null; attached: boolean; canAttach: boolean; caller?: PersonalCaller} | undefined;
  private source: {view: SourceView; anchorId: string; caller: PersonalCaller; target: PersonalTarget} | undefined;
  private audio: HTMLAudioElement | undefined;

  constructor(private readonly entry: PersonalEntry, private readonly actions: Actions,
    private readonly incomingLexical?: LexicalRelation,
    private relationLayout: RelationLayout = "list") {}

  mount(container: HTMLElement) {
    this.container = container;
    this.draw();
    if (!this.loaded && !this.busy) void this.load();
  }

  dispose() {
    this.closed = true;
    if (!this.mutating) void this.discardNoteDraft();
    this.audio?.pause();
    this.lexicalDetail?.screen.dispose();
  }

  private async load() {
    this.loaded = true;
    await this.perform(async () => {
      if (this.entry.kind === "item" || this.entry.kind === "note") {
        this.target = this.entry.target;
        await this.loadItem();
        if (this.entry.kind === "note") this.editNote();
      } else {
        await this.loadChoices(false);
      }
    });
    if (this.closed) return;
    if (this.actions.focusBackOnEntry) {
      if (document.activeElement === document.body) {
        this.focusSourceControl("personal-page-back", true);
      }
    } else if (this.incomingLexical) {
      this.container?.querySelector<HTMLElement>("[data-lexical-word-title]")?.focus({preventScroll: true});
    }
  }

  private async loadItem() {
    await this.refreshItem();
    this.lexical = undefined;
    if (this.item?.lexicalSeed) void this.loadWordRelations(this.item, this.item.lexicalSeed);
    this.related = this.target && this.item?.snapshot?.kind === "grammar"
      ? await personalRequest("listRelatedExpressions", {kind: "personal", target: this.target}) : null;
    this.discoveryGeneration++;
    this.discovered = [];
    this.occurrenceCursor = null;
    this.occurrencePage = undefined;
    this.discoveryPending = this.discoveryFailed = false;
    const snapshot = this.item?.snapshot;
    const hasLinkedIdentity = snapshot?.kind === "grammar" || snapshot?.kind === "word" && !!snapshot.referenceLanguage;
    if (this.actions.crossArticleReview && this.target && hasLinkedIdentity &&
        (this.entry.kind === "favorites" || this.entry.kind === "item" || this.scope === "studied")) {
      void this.loadOccurrences();
    }
  }

  private async refreshItem() {
    this.item = this.target ? await personalRequest("getPersonalItem", this.target) : undefined;
  }

  private async loadWordRelations(item: PersonalItem, seed: LexicalRelationSeed) {
    try {
      const neighborhood = await personalRequest<LexicalRelationNeighborhood>("listLexicalRelations", seed);
      if (this.closed || this.item !== item) return;
      this.lexical = neighborhood;
      if (!this.busy && !this.lexicalDetail) {
        const pronunciations = this.container?.querySelector("[data-personal-pronunciations]");
        if (pronunciations) pronunciations.innerHTML = renderPronunciations(this.lexical, this.actions);
        const region = this.container?.querySelector("[data-personal-lexical]");
        if (region) region.innerHTML = this.wordRelations();
      }
    } catch (error) {
      console.error(error);
    }
  }

  private async loadOccurrences(append = false) {
    if (this.discoveryPending || this.closed || !this.target) return;
    const generation = ++this.discoveryGeneration;
    this.discoveryPending = true;
    this.discoveryFailed = false;
    if (!this.busy) this.refreshOccurrences();
    try {
      const target = this.target;
      let page = await personalRequest<OccurrencePage>("listPersonalOccurrences", {
        target, offset: append ? this.occurrenceCursor : 0,
        pageVersion: append ? this.occurrencePage?.pageVersion : undefined,
      });
      if (generation !== this.discoveryGeneration || this.closed) return;
      if (page.reset) {
        this.discovered = [];
        this.occurrenceCursor = null;
        this.occurrencePage = page;
        if (!this.busy) this.refreshOccurrences();
        append = false;
        page = await personalRequest<OccurrencePage>("listPersonalOccurrences", {target, offset: 0});
        if (generation !== this.discoveryGeneration || this.closed) return;
        if (page.reset) throw new Error("Studied sources changed during pagination");
      }
      this.discovered = append ? [...this.discovered, ...page.items] : page.items;
      this.occurrenceCursor = page.next;
      this.occurrencePage = page;
    } catch (error) {
      console.error(error);
      if (generation === this.discoveryGeneration) this.discoveryFailed = true;
    } finally {
      if (generation === this.discoveryGeneration) {
        this.discoveryPending = false;
        if (!this.busy) this.refreshOccurrences();
      }
    }
  }

  private async loadChoices(append: boolean, pick = true) {
    let entries: Choice[];
    if (this.entry.kind === "favorites") {
      const selected = this.filter === "word" ? this.levelFilters.word : undefined;
      const response = await personalRequest<Page>("listSavedItems", {
        filter: this.filter, after: append ? this.cursor : null,
        ...(this.filter === "word" && this.favoritePartOfSpeech ? {partOfSpeech: this.favoritePartOfSpeech} : {}),
        ...(selected ? {level: levelQuery(selected)} : {}),
      });
      if (this.filter === "word") {
        this.favoritePartsOfSpeech = response.partsOfSpeech ?? [];
        this.levelOptions.word = response.levelOptions;
      }
      this.cursor = response.next;
      entries = response.items.flatMap((item) => item.snapshot ? [{
        target: {kind: "saved", id: item.id},
        label: item.snapshot.label || this.actions.t("review.original_sentence"),
        reading: item.snapshot.reading,
        gloss: this.filter === "notes" ? item.notes?.[0]?.text : item.snapshot.gloss,
        partsOfSpeech: this.filter === "word" ? [...new Set(item.snapshot.classifications?.tags
          .filter(({axis}) => axis === "partOfSpeech").map(({value}) => value))] : undefined,
      }] : []);
    } else if (this.entry.kind === "elements") {
      const kind = this.filter;
      const selected = kind === "word" || kind === "grammar" ? this.levelFilters[kind] : undefined;
      const level = selected && levelQuery(selected);
      const query = {
        selection: this.entry.selection, kind, scope: this.scope,
        ...(kind === "word" && this.wordGroup !== "all" ? {wordGroup: this.wordGroup} : {}),
        ...(kind === "grammar" && this.expressionsOnly ? {expressionsOnly: true} : {}),
        ...(kind === "word" || kind === "grammar" ? {order: this.elementOrder[kind]} : {}),
        ...(level ? {level} : {}),
      };
      let response = await personalRequest<ElementPage>("listArticleElements", {
        ...query, offset: append ? this.cursor : 0,
        pageVersion: append ? this.elementPage?.pageVersion : undefined,
      });
      if (response.reset) {
        this.choices = [];
        this.cursor = null;
        this.elementPage = response;
        append = false;
        response = await personalRequest<ElementPage>("listArticleElements", {...query, offset: 0, restore: false});
        if (response.reset) throw new Error("Language elements changed during pagination");
      }
      this.elementPage = response;
      if (kind === "word") this.wordGroupOptions = response.wordGroupOptions;
      if (kind === "word" || kind === "grammar") this.levelOptions[kind] = response.levelOptions;
      this.cursor = response.next;
      entries = response.choices;
    } else return;
    this.choices = append ? [...this.choices, ...entries] : entries;
    if (!append && pick) await this.choose(0);
  }

  private async reloadChoices(focus: string) {
    this.choices = [];
    this.cursor = null;
    this.elementPage = undefined;
    await this.perform(() => this.loadChoices(false));
    if (!this.closed) this.container?.querySelector<HTMLElement>(focus)?.focus({preventScroll: true});
  }

  private async choose(index: number) {
    this.selected = index;
    const target = this.choices[index]?.target;
    const entry = this.entry;
    this.target = entry.kind === "elements" && entry.sessionId && target?.kind === "word" &&
      entry.selection.lessonId === target.selection.lessonId && entry.selection.revision === target.selection.revision &&
      entry.selection.trackId === target.selection.trackId ? {...target, sessionId: entry.sessionId} : target;
    await this.loadItem();
  }

  private async perform(work: () => Promise<void>) {
    if (this.busy || this.closed) return;
    const focus = this.sourceControlFocus(this.container);
    this.busy = true;
    this.error = "";
    this.draw();
    try {
      await work();
    } catch (error) {
      console.error(error);
      const conflict = typeof error === "object" && error !== null && "code" in error && error.code === "version_conflict";
      this.error = conflict ? "favorites.conflict" : "draft.error";
      if (conflict) {
        try { await this.loadItem(); } catch (reloadError) { console.error(reloadError); }
      }
    } finally {
      this.busy = false;
      this.draw();
      if (focus && document.activeElement === document.body) this.focusSourceControl(focus.key, focus.keyboard);
    }
  }

  private async mutate(edit: object) {
    const {item, target} = this;
    if (!item || !target) return;
    this.mutating = true;
    try {
      const {noteDraftId} = await personalRequest<{noteDraftId?: string}>("editPersonalItem", {
        target, expectedVersion: item.version, mutationId: personalMutationId(), ...edit,
      });
      if (target.kind === "saved" && (target.noteDraftId || noteDraftId)) {
        this.target = {kind: "saved", id: target.id, noteDraftId};
      }
    } finally {
      this.mutating = false;
      if (this.closed) await this.discardNoteDraft();
    }
    if (this.closed) return;
    this.actions.changed?.();
    await this.loadItem();
    if (this.closed) return;
    await this.reconcileFavorites();
  }

  private async discardNoteDraft() {
    const target = this.target;
    if (target?.kind !== "saved" || !target.noteDraftId) return false;
    this.target = {kind: "saved", id: target.id};
    try {
      await personalRequest("discardPersonalNoteDraft", {noteDraftId: target.noteDraftId});
    } catch (error) {
      console.error(error);
    }
    return true;
  }

  private async reconcileFavorites() {
    if (this.entry.kind !== "favorites") return;
    const id = this.item?.id;
    const previousCount = this.choices.length;
    const matches = (choice: Choice) => choice.target.kind === "saved" && choice.target.id === id;
    const remainsInFilter = this.filter === "notes" ? !!this.item?.notes?.length :
      this.item?.favorite && this.item.snapshot?.kind === this.filter;
    await this.loadChoices(false, false);
    while (this.cursor !== null && (this.choices.length < previousCount || (remainsInFilter && !this.choices.some(matches)))) {
      const loaded = this.choices.length;
      await this.loadChoices(true);
      if (this.choices.length === loaded) break;
    }
    const index = this.choices.findIndex(matches);
    if (index === -1 && !this.note) await this.choose(0);
    else if (index >= 0) this.selected = index;
  }

  private openNoteAnchor(): Anchor | undefined {
    return this.item?.anchors?.find((anchor) => anchor.available !== false &&
      !this.item?.notes?.some((note) => note.anchorId === anchor.id));
  }

  private editNote(note?: Note, create = false, caller?: PersonalCaller) {
    if (!this.item?.snapshot) return;
    const primary = this.item.anchors?.[0]?.id ?? null;
    const sentence = this.item.snapshot.kind === "sentence";
    const existing = create ? undefined : note ?? this.item.notes?.find((candidate) => candidate.anchorId === null) ??
      (sentence ? this.item.notes?.find((candidate) => candidate.anchorId === primary) : undefined);
    const anchorId = (create ? this.openNoteAnchor()?.id : existing?.anchorId ?? primary) ?? null;
    this.note = {
      id: existing?.id,
      text: existing?.text ?? "",
      anchorId,
      attached: existing ? existing.anchorId !== null : sentence || create,
      canAttach: !!anchorId && !existing && !create && !sentence &&
        this.item.anchors?.some((anchor) => anchor.id === anchorId && anchor.available !== false) === true &&
        !this.item.notes?.some((candidate) => candidate.anchorId === anchorId),
      caller,
    };
    this.draw();
    window.scrollTo(0, 0);
    if (caller?.keyboard) this.focusSourceControl("personal-page-back", true);
  }

  private async closeNote(keyboard: boolean, edit?: object) {
    const note = this.note;
    const itemId = this.item?.id;
    if (!note || this.busy) return;
    await this.perform(async () => {
      if (edit) await this.mutate(edit);
      if (this.closed) return;
      const discarded = await this.discardNoteDraft();
      if (this.closed) return;
      if (this.entry.kind === "favorites" &&
          !this.choices.some(({target}) => target.kind === "saved" && target.id === itemId)) {
        await this.choose(0);
      } else if (discarded && this.entry.kind !== "note") {
        await this.loadItem();
      }
      this.note = undefined;
    });
    if (this.closed || this.note) return;
    if (this.entry.kind === "note") this.actions.back(keyboard);
    else if (note.caller) {
      const saved = edit && this.item?.notes?.find(({anchorId}) => anchorId === (note.attached ? note.anchorId : null));
      const sameItem = itemId === this.item?.id;
      const fallback = sameItem
        ? saved ? `personal-edit-note:${saved.id}` : "personal-notes"
        : this.choices.length ? `personal-choice:${this.selected}` : `personal-filter:${this.filter}`;
      this.restoreCaller(note.caller, keyboard, sameItem ? note.caller.focusKey : fallback, fallback);
    }
  }

  private saveNote(keyboard: boolean) {
    if (!this.note?.text.trim()) return;
    const {text, attached, anchorId} = this.note;
    return this.closeNote(keyboard, {action: "saveNote", text, anchorId: attached ? anchorId : null});
  }

  private deleteNote(keyboard: boolean) {
    if (!this.note?.id) return;
    return this.closeNote(keyboard, {action: "deleteNote", noteId: this.note.id});
  }

  private showSource(button: HTMLButtonElement, keyboard: boolean, anchorId: string, target = this.target) {
    if (!target || this.busy || this.closed) return;
    const caller = this.callerPosition(button, keyboard);
    void this.perform(async () => {
      const view = await personalRequest<SourceView>("getPersonalSource", {target, anchorId});
      if (this.closed) return;
      this.audio?.pause();
      this.source = {caller, anchorId, view, target};
    }).then(() => {
      if (this.closed) return;
      if (this.source?.caller !== caller) {
        this.restoreCaller(caller, keyboard);
        return;
      }
      window.scrollTo(0, 0);
      this.container?.querySelector(".personal-highlight, .personal-source-unavailable")?.scrollIntoView({block: "nearest"});
      if (keyboard) this.focusSourceControl("personal-source-content", true);
    });
  }

  private callerPosition(button: HTMLButtonElement, keyboard: boolean): PersonalCaller {
    return {
      scroll: window.scrollY,
      listScroll: this.container?.querySelector(".personal-list-scroll")?.scrollTop ?? 0,
      focusKey: button.dataset.studyFocus,
      keyboard,
      width: window.innerWidth,
    };
  }

  private restoreCaller(caller: PersonalCaller, keyboard: boolean, focusKey = caller.focusKey, fallback?: string) {
    const list = this.container?.querySelector(".personal-list-scroll");
    if (list) list.scrollTop = caller.listScroll;
    const control = (caller.keyboard || keyboard)
      ? this.focusSourceControl(focusKey, true) ?? this.focusSourceControl(fallback, true) : undefined;
    // Restoring the inner list and focus can move the enclosing page in WebKit.
    window.scrollTo(0, caller.scroll);
    if (caller.width !== window.innerWidth) control?.scrollIntoView({block: "center"});
  }

  private openSourceOverview(keyboard: boolean) {
    const source = this.source;
    const address = source?.view.available ? source.view.selection : undefined;
    if (!address) return;
    const scroll = window.scrollY;
    void this.perform(async () => {
      this.audio?.pause();
      await this.actions.overview(address, (returnWithKeyboard) => {
        if (this.closed || this.source !== source) return;
        window.scrollTo(0, scroll);
        this.focusSourceControl("personal-source-overview", keyboard || returnWithKeyboard);
      });
    });
  }

  private focusSourceControl(key: string | undefined, keyboard: boolean) {
    if (!key) return;
    const control = this.container?.querySelector<HTMLElement>(`[data-study-focus="${CSS.escape(key)}"]:not(:disabled)`);
    control?.focus({preventScroll: true});
    if (control && control === document.activeElement && keyboard) control.setAttribute("data-study-keyboard-focus", "");
    return control;
  }

  private sourceControlFocus(container: Element | undefined) {
    const active = document.activeElement;
    if (!(active instanceof HTMLElement) || !container?.contains(active) || !active.dataset.studyFocus) return;
    return {key: active.dataset.studyFocus, keyboard: active.matches(":focus-visible, [data-study-keyboard-focus]")};
  }

  private async openRelation(index: number, caller: PersonalCaller) {
    const current = this.relationTrail[this.relationTrail.length - 1]?.view ?? this.related;
    const link = current?.links[index];
    if (!current || !link) return;
    const view = await personalRequest<RelationNeighborhood | null>("listRelatedExpressions", {
      kind: "construction", entryId: link.construction.entryId, trackId: current.trackId, origin: current.origin,
    });
    if (view && !this.closed) {
      this.relationTrail.push({view, incoming: link, caller, layout: this.relationLayout});
      window.scrollTo(0, 0);
    }
  }

  private openLexical(index: number, caller: PersonalCaller) {
    const neighborhood = this.lexical;
    if (!neighborhood) return;
    const link = lexicalChoice(neighborhood, index);
    const sense = link?.relatedSense;
    if (!link || !sense) return;
    const origin = this.target?.kind === "word" ? this.target.selection :
      this.target?.kind === "dictionary" ? this.target.origin : undefined;
    const target = relatedWordTarget(neighborhood.trackId, sense, origin);
    const screen = new PersonalScreen({kind: "item", target}, {
      ...this.actions,
      focusBackOnEntry: caller.keyboard,
      back: (keyboard) => void this.closeLexical(keyboard),
      changed: () => {
        if (this.lexicalDetail?.screen !== screen) return;
        this.lexicalDetail.dirty = true;
        this.actions.changed?.();
      },
    }, link, this.relationLayout);
    this.audio?.pause();
    this.lexicalDetail = {screen, caller, dirty: false};
    this.draw();
    window.scrollTo(0, 0);
  }

  private async closeLexical(keyboard: boolean) {
    const detail = this.lexicalDetail;
    if (!detail) return;
    detail.screen.dispose();
    this.lexicalDetail = undefined;
    const target = this.target;
    if (detail.dirty) {
      await this.perform(async () => {
        await this.refreshItem();
        await this.reconcileFavorites();
      });
    } else this.draw();
    if (this.closed) return;
    const focusKey = this.target === target ? detail.caller.focusKey : `personal-choice:${this.selected}`;
    this.restoreCaller(detail.caller, keyboard, focusKey);
  }

  private async speak(anchorId: string | undefined, word: boolean) {
    const target = this.source?.target ?? this.target;
    if (!target || (!anchorId && (!word || !this.item?.canSpeakWord))) return;
    this.audio?.pause();
    const clip = anchorId ? await personalRequest<string>("speakPersonalSource", {target, anchorId, word}) :
      await personalRequest<string>("speakPersonalWord", target);
    if (this.closed) return;
    this.audio = new Audio(clip);
    await this.audio.play();
  }

  private heading(key: string, back = true) {
    const focus = this.source ? 'data-study-focus="personal-source-back"' : 'data-study-focus="personal-page-back"';
    return `<header class="page-header"><div class="title-line">${back ? this.iconButton("back", "common.back", "back", focus) : ""}
      <h1${this.incomingLexical && key === "practice.word_tab" ? ' data-lexical-word-title tabindex="-1"' : ""}>${this.label(key)}</h1></div></header>`;
  }

  private label(key: string) {
    return this.actions.escape(this.actions.t(key));
  }

  private iconButton(action: string, label: string, icon: keyof typeof icons, extra = "", parameters?: Record<string, string>) {
    const isSpeaker = icon === "volume";
    const size = isSpeaker ? 24 : 22;
    const name = this.actions.escape(this.actions.t(label, parameters));
    return `<button type="button" class="icon-button personal-icon${isSpeaker ? " speaker" : ""}" data-personal="${action}" aria-label="${name}"
      ${isSpeaker ? "data-tooltip" : "title"}="${name}" ${extra} ${this.busy ? "disabled" : ""}>
      <svg viewBox="0 0 24 24" width="${size}" height="${size}" fill="currentColor" aria-hidden="true"><path d="${icons[icon]}"/></svg></button>`;
  }

  private button(action: string, key: string, extra = "", className = "surface-button") {
    return `<button type="button" data-personal="${action}" class="${className}" ${extra} ${this.busy ? "disabled" : ""}>${this.label(key)}</button>`;
  }

  private citation(text: string, url?: string | null) {
    const label = this.actions.escape(text);
    return url && /^https?:\/\//i.test(url)
      ? `<a rel="noreferrer noopener" target="_blank" href="${this.actions.escape(url)}">${label}</a>`
      : `<small>${label}</small>`;
  }

  private card() {
    const {item} = this;
    const {escape, t} = this.actions;
    const snapshot = item?.snapshot;
    if (!item || !snapshot) return "";
    const anchor = item.anchors?.find((entry) => entry.hasAudio && entry.id === item.wordOccurrence?.anchorId) ??
      item.anchors?.find((entry) => entry.hasAudio && entry.id === snapshot.wordForm?.anchorId) ??
      item.anchors?.find((entry) => entry.hasAudio);
    const evidence = snapshot.evidence;
    const classes = snapshot.classifications;
    const classifications = wordClassificationLabels(classes, t).join(" · ");
    const publisher = classes && (classes.sourceName ?? classes.source);
    const linkedPublisher = classes && publisher !== evidence?.name;
    const citation = evidence && [...new Set([evidence.name, evidence.edition,
      classifications && !linkedPublisher ? classes?.edition : undefined, evidence.locator].filter(Boolean))].join(" · ");
    const wordForm = item.wordOccurrence ?? snapshot.wordForm;
    const pressed = `aria-pressed="${item.favorite}" data-study-focus="personal-favorite"`;
    const audioWord = snapshot.kind === "word" && (!anchor ? snapshot.label
      : item.playableWordForms?.[anchor.id] ??
        [item.wordOccurrence, snapshot.wordForm].find((form) => form?.anchorId === anchor.id)?.form);
    const playbackLabel = snapshot.kind !== "word" ? "a11y.read_original_sentence"
      : audioWord ? "a11y.read_word" : "a11y.read_current_word";
    const speaker = anchor || item.canSpeakWord ? this.iconButton("speak", playbackLabel, "volume",
      `data-study-focus="personal-item-audio" ${anchor ? `data-anchor="${escape(anchor.id)}"` : ""}`,
      audioWord ? {word: audioWord} : undefined) : "";
    return `<section class="card personal-card"><div class="panel-header">
        <div class="personal-form"><h2 lang="${escape(snapshot.language)}">${escape(snapshot.label || this.actions.t("review.original_sentence"))}</h2>
        ${snapshot.reading && snapshot.reading !== snapshot.label ? `<span lang="${escape(snapshot.language)}">${escape(snapshot.reading)}</span>` : ""}</div>
        <div class="personal-controls">${speaker}
          ${this.iconButton("favorite", item.favorite ? "favorites.remove" : "favorites.save", item.favorite ? "filled" : "outline", pressed)}</div>
      </div>${snapshot.gloss ? `<p lang="${escape(snapshot.referenceLanguage ?? "")}">${escape(snapshot.gloss)}</p>` :
        snapshot.kind === "word" && !snapshot.referenceLanguage ? `<p>${this.label("review.no_definition")}</p>` : ""}
      ${renderWordForm(wordForm, {form: snapshot.label, reading: snapshot.reading}, snapshot.language, this.actions)}
      ${!wordForm && snapshot.keys.length ? `<div class="personal-inputs">${snapshot.keys.map((key) => `<kbd>${escape(key)}</kbd>`).join("")}</div>` : ""}
      ${classifications ? `<p data-personal-word-classifications>${escape(classifications)}</p>` : ""}
      ${evidence && citation ? this.citation(citation, evidence.url) : ""}
      ${classifications && linkedPublisher ? `<small class="level-evidence">${escape([publisher, classes.edition].filter(Boolean).join(" · "))}</small>` : ""}
      ${(snapshot.levelAssignments ?? []).map((assignment) =>
        `<small class="level-evidence">${escape(this.actions.levelCitation(assignment))}</small>`).join("")}</section>`;
  }

  private occurrences(only?: string) {
    const {escape} = this.actions;
    const anchors = only ? this.item?.anchors?.filter((anchor) => anchor.id === only) : this.item?.anchors;
    if (!anchors?.length) return "";
    return `<section class="personal-occurrence-list">${only ? "" : `<h2>${this.label("review.source_articles")}</h2>`}
      ${anchors.map((anchor) => `<button type="button" class="card personal-row personal-linked-row" data-personal="source" data-anchor="${escape(anchor.id)}"
        data-study-focus="personal-saved-source:${escape(anchor.id)}"
        ${this.busy ? "disabled" : ""}><strong>${escape(anchor.title)}</strong>
        ${anchor.excerpt ? `<span>${escape(anchor.excerpt)}</span>` : ""}
        ${anchor.available === false ? `<small>${this.label("favorites.source_unavailable")}</small>` : ""}${rowArrow}</button>`).join("")}</section>`;
  }

  private discoveredOccurrences() {
    const notice = coverageNotice(this.occurrencePage);
    if (!this.discovered.length && !this.discoveryPending && !this.discoveryFailed && !notice) return "";
    const {escape} = this.actions;
    return `<section class="personal-occurrence-list" aria-labelledby="personal-discovered">
      <h2 id="personal-discovered">${this.label("favorites.other_studied_articles")}</h2>
      ${notice ? `<p role="status">${this.label(notice)}</p>` : ""}
      ${this.discovered.map(({anchor, matchKind}, index) => `<button type="button" class="card personal-row" data-personal="studied-source" data-index="${index}"
        data-study-focus="personal-studied-source:${escape(anchor.id)}"
        ${this.busy ? "disabled" : ""}><strong>${escape(anchor.title)}</strong>
        ${matchKind === "candidate" ? `<small>${this.label("favorites.possible_sense")}</small>` : ""}
        ${anchor.excerpt ? `<span>${escape(anchor.excerpt)}</span>` : ""}</button>`).join("")}
      ${this.discoveryPending ? `<p role="status">${this.label("draft.loading")}</p>` : ""}
      ${this.discoveryFailed ? `<p role="status">${this.label("draft.error")}</p>` : ""}
      ${!this.discoveryPending && (this.occurrenceCursor !== null || this.discoveryFailed)
        ? this.button("more-occurrences", "favorites.more_sources") : ""}</section>`;
  }

  private refreshOccurrences() {
    if (this.lexicalDetail) return;
    const region = this.container?.querySelector("[data-personal-discovery]");
    if (!region || this.closed) return;
    const focused = this.sourceControlFocus(region);
    region.innerHTML = this.discoveredOccurrences();
    if (focused) this.focusSourceControl(focused.key, focused.keyboard);
  }

  private wordRelations() {
    const neighborhood = this.lexical;
    const language = this.item?.snapshot?.language;
    if (!neighborhood || !language) return "";
    const definitions = renderEnglishDefinitions(neighborhood, this.actions, true, this.busy);
    const nodes = neighborhood.links.flatMap(({relatedSense: sense, kind}, index) => sense ? [{
      index, label: sense.headword, relation: `lexical_relations.${kind}`,
      reading: sense.reading !== sense.headword ? sense.reading : undefined, kind,
    }] : []);
    if (!nodes.length) return definitions;
    const headword = this.item?.snapshot?.label;
    const showGraph = !!headword && nodes.length > 1;
    const content = showGraph && this.relationLayout === "graph"
      ? this.relationGraph(headword, language, nodes, "lexical-related") : this.wordRelationRows(neighborhood, language);
    return `${definitions}<section class="personal-occurrence-list" aria-labelledby="personal-lexical-title">
      ${this.relationHeading("personal-lexical-title", showGraph)}${content}</section>`;
  }

  private wordRelationRows(neighborhood: LexicalRelationNeighborhood, language: string) {
    const {escape} = this.actions;
    const rows = neighborhood.links.map(({relatedSense: sense, kind}, index) => sense
      ? `<button type="button" class="card personal-row" data-personal="lexical-related" data-index="${index}"
          data-study-focus="personal-lexical-related:${index}"
          data-lexical-kind="${escape(kind)}" ${this.busy ? "disabled" : ""}>
          <div class="panel-header"><strong lang="${escape(language)}">${escape(sense.headword)}</strong>
            <svg viewBox="0 0 24 24" width="18" height="18" fill="currentColor" aria-hidden="true"><path d="${icons.chevron}"/></svg></div>
          <small>${this.label(`lexical_relations.${kind}`)}</small>
          ${sense.reading && sense.reading !== sense.headword ? `<span lang="${escape(language)}">${escape(sense.reading)}</span>` : ""}
          ${sense.gloss ? `<span lang="${escape(neighborhood.referenceLanguage)}">${escape(sense.gloss)}</span>` : ""}
          </button>` : "").join("");
    return rows;
  }

  private lexicalEvidence() {
    if (!this.incomingLexical || this.incomingLexical.kind === "englishDefinition") return "";
    const {kind, evidence, relatedSense} = this.incomingLexical;
    const {escape, t} = this.actions;
    const citedReading = relatedSense?.reading;
    const reading = citedReading && citedReading !== this.item?.snapshot?.reading
      ? `<p>${escape(t("lexical_relations.cited_reading", {reading: citedReading}))}</p>` : "";
    const citation = [evidence.edition || evidence.source, evidence.locator].filter(Boolean).join(" · ");
    return `<section class="card personal-card" data-lexical-evidence data-lexical-kind="${escape(kind)}">
      <h2>${this.label(`lexical_relations.${kind}`)}</h2>${reading}${this.citation(citation, evidence.url)}</section>`;
  }

  private detail() {
    return `${this.card()}<div data-personal-pronunciations>${renderPronunciations(this.lexical, this.actions)}</div>
      ${this.lexicalEvidence()}${this.occurrences()}
      <div data-personal-discovery>${this.discoveredOccurrences()}</div>${this.relatedLinks(this.related)}
      <div data-personal-lexical>${this.wordRelations()}</div>${this.item?.snapshot ? this.notes() : ""}`;
  }

  private relatedLinks(view: RelationNeighborhood | null) {
    if (!view || (!view.links.length && !view.canSuggest)) return "";
    const {escape} = this.actions;
    const showGraph = view.links.length > 1;
    const content = showGraph && this.relationLayout === "graph"
      ? this.relationGraph(view.construction.form, view.construction.language, view.links.map((link, index) => ({
          index, label: link.construction.form, relation: `language_elements.relation.${link.kind}`,
        })), "related")
      : view.links.map((link, index) => `<button type="button" class="card personal-row" data-personal="related" data-index="${index}"
        data-study-focus="personal-related:${index}"
        ${this.busy ? "disabled" : ""}><strong lang="${escape(link.construction.language)}">${escape(link.construction.form)}</strong>
        <small>${this.label(`language_elements.relation.${link.kind}`)}</small></button>`).join("");
    return `<section class="personal-occurrence-list" aria-labelledby="personal-related">
      ${this.relationHeading("personal-related", showGraph)}${content}${this.suggestionList(view)}</section>`;
  }

  private relationHeading(id: string, showLayout: boolean) {
    return `<div class="personal-relation-heading">
      <h2 id="${id}">${this.label("language_elements.related_expressions")}</h2>
      ${showLayout ? `<div class="personal-relation-layout" role="group" aria-label="${this.label("language_elements.relationship_view")}">
        ${(["list", "graph"] as const).map((layout) => this.button("relation-layout", `language_elements.relationship_${layout}`,
          `data-layout="${layout}" data-study-focus="${id}-${layout}" aria-pressed="${layout === this.relationLayout}"`)).join("")}
      </div>` : ""}</div>`;
  }

  private relationGraph(root: string, language: string, nodes: RelationNode[], action: "related" | "lexical-related") {
    const {escape} = this.actions;
    const branches = [];
    for (let index = 0; index < nodes.length; index += 2) {
      const row = nodes.slice(index, index + 2);
      branches.push(`<div class="personal-relation-branch${row.length === 1 ? " single" : ""}">
        ${row.map(({index, label, relation, reading, kind}) => `<button type="button" class="card personal-row" data-personal="${action}"
          data-index="${index}" data-study-focus="personal-${action}:${index}"
          ${kind ? `data-lexical-kind="${escape(kind)}"` : ""} ${this.busy ? "disabled" : ""}>
          <strong lang="${escape(language)}">${escape(label)}</strong>
          ${reading ? `<span lang="${escape(language)}">${escape(reading)}</span>` : ""}
          <small>${this.label(relation)}</small></button>`).join("")}</div>`);
    }
    return `<div class="personal-relation-graph" role="group" aria-label="${escape(this.actions.t("language_elements.relationship_graph_for", {item: root}))}">
      <strong class="personal-relation-root" lang="${escape(language)}">${escape(root)}</strong>${branches.join("")}</div>`;
  }

  private activeRelated() {
    return this.relationTrail[this.relationTrail.length - 1]?.view ?? this.related;
  }

  private async loadGrammarSuggestions(view: RelationNeighborhood | null) {
    if (!view?.occurrence || !view.canSuggest || this.grammarSuggestions.get(view)?.state === "pending") return;
    const current = () => !this.closed && this.activeRelated() === view;
    const seed = {kind: "personal", target: view.occurrence.target};
    this.grammarSuggestions.set(view, {state: "pending", suggestions: []});
    this.draw();
    try {
      let result = await personalRequest<GrammarSuggestions>("getRelatedGrammarSuggestions", {seed, prepare: true});
      while (current() && result.state === "pending") {
        await waitForSentenceResult(result.cursor);
        if (!current()) break;
        result = await personalRequest<GrammarSuggestions>("getRelatedGrammarSuggestions", {seed});
      }
      if (current()) this.grammarSuggestions.set(view, result);
      else this.grammarSuggestions.delete(view);
    } catch (error) {
      console.error(error);
      this.grammarSuggestions.set(view, {state: "failed", suggestions: []});
    } finally {
      if (current()) this.draw();
    }
  }

  private suggestionList(view: RelationNeighborhood) {
    if (!view.canSuggest) return "";
    const result = this.grammarSuggestions.get(view);
    const {escape} = this.actions;
    if (result?.state === "ready" && result.suggestions.length) {
      return `<h3>${this.label("language_elements.suggestions")}</h3>${result.suggestions.map(({construction, occurrence, kind}, index) =>
        `<button type="button" class="card personal-row" data-personal="suggestion-source" data-index="${index}"
          data-study-focus="personal-suggestion:${escape(occurrence.anchor.id)}" ${this.busy ? "disabled" : ""}>
          <strong lang="${escape(construction.language)}">${escape(construction.form)}</strong>
          <small>${this.label(`language_elements.comparison.${kind}`)}</small>
          ${occurrence.anchor.excerpt ? `<span lang="${escape(construction.language)}">${escape(occurrence.anchor.excerpt)}</span>` : ""}</button>`).join("")}`;
    }
    const status = result?.state === "pending" ? "draft.loading" : result?.state === "ready" ? "language_elements.suggestions_empty" :
      result?.state === "failed" || result?.state === "unavailable" ? "language_elements.suggestions_failed" : undefined;
    return `${status ? `<p role="status">${this.label(status)}</p>` : ""}
      ${result?.state !== "pending" && result?.state !== "ready" ? this.button("grammar-suggestions", "language_elements.find_suggestions") : ""}`;
  }

  private relationPage() {
    const current = this.relationTrail[this.relationTrail.length - 1];
    const {construction, occurrence, referenceLanguage} = current.view;
    const {escape} = this.actions;
    const language = `lang="${escape(referenceLanguage)}"`;
    const evidence = (value: RelationProvenance) =>
      this.citation([value.source, value.locator].filter(Boolean).join(" · "), value.url);
    return `${this.heading("language_elements.related_expressions")}<div class="personal-detail review-detail personal-relation">
      <section class="card personal-card"><h2 lang="${escape(construction.language)}" data-related-title tabindex="-1">${escape(construction.form)}</h2>
      <p ${language}>${escape(construction.explanation)}</p>${evidence(construction.evidence)}</section>
      <section class="card personal-card"><h2>${this.label(`language_elements.relation.${current.incoming.kind}`)}</h2>
      <p ${language}>${escape(current.incoming.explanation)}</p>${evidence(current.incoming.evidence)}</section>
      ${occurrence ? `<section class="personal-occurrence-list"><h2>${this.label("review.source_articles")}</h2>
      <button type="button" class="card personal-row" data-personal="related-source"
        data-study-focus="personal-related-source:${escape(occurrence.anchor.id)}" ${this.busy ? "disabled" : ""}>
        <strong>${escape(occurrence.anchor.title)}</strong>${occurrence.anchor.excerpt ? `<span lang="${escape(construction.language)}">${escape(occurrence.anchor.excerpt)}</span>` : ""}
      </button></section>` : ""}${this.relatedLinks(current.view)}</div>`;
  }

  private notes() {
    const {escape} = this.actions;
    const notes = this.item?.notes ?? [];
    const global = notes.some((note) => note.anchorId === null);
    return `<section class="card personal-notes"><div class="panel-header"><h2 tabindex="-1" data-study-focus="personal-notes">${this.label("favorites.notes")}</h2>
      ${global ? "" : this.iconButton("note", "favorites.edit_note", "edit", 'data-study-focus="personal-new-note"')}</div>
      ${notes.map((note, index) => `<div class="personal-note"><p>${escape(note.text)}</p>
        ${this.iconButton("note", "favorites.edit_note", "edit", `data-index="${index}" data-study-focus="personal-edit-note:${escape(note.id)}"`)}</div>`).join("")}
      ${notes.length && this.openNoteAnchor() ? this.button("add-note", "favorites.add_note", 'data-study-focus="personal-add-note"') : ""}</section>`;
  }

  private elementFilters() {
    if (this.entry.kind !== "elements" || (this.filter !== "word" && this.filter !== "grammar")) return "";
    let groups: string;
    if (this.filter === "word") {
      const japanese = this.entry.selection.trackId.startsWith("ja-");
      const quickGroups: WordGroup[] = ["all", ...(["noun", "demonstrative"] as const).filter((group) =>
        this.wordGroupOptions?.includes(group) ?? (group === "noun" || japanese))];
      const moreGroups = otherWordGroups.filter((group) => this.wordGroupOptions?.includes(group) ??
        (japanese || (group !== "verbalNoun" && group !== "locationExpression")));
      const extraSelected = moreGroups.some((group) => group === this.wordGroup);
      groups = `<div class="personal-word-groups" role="group" aria-label="${this.label("language_elements.word_group")}">
        ${quickGroups.map((group) => this.button("word-group", wordGroupLabels[group],
          `data-word-group="${group}" aria-pressed="${group === this.wordGroup}"`, "")).join("")}</div>
        ${moreGroups.length ? `<select id="personal-other-word-group" class="personal-other-word-group" aria-label="${this.label("language_elements.other_groups")}" ${this.busy ? "disabled" : ""}>
          <option value="">${this.label(extraSelected ? "language_elements.all_words" : "language_elements.other_groups")}</option>
          ${moreGroups.map((group) => `<option value="${group}" ${group === this.wordGroup ? "selected" : ""}>
            ${this.label(wordGroupLabels[group])}</option>`).join("")}</select>` : ""}`;
    } else {
      groups = `<div class="personal-grammar-groups" role="group" aria-label="${this.label("practice.grammar_tab")}">
        ${this.button("grammar-group", "language_elements.all_grammar", `data-grammar-group="all" aria-pressed="${!this.expressionsOnly}"`, "")}
        ${this.button("grammar-group", "language_elements.fixed_expressions", `data-grammar-group="fixed-expressions" aria-pressed="${this.expressionsOnly}"`, "")}</div>`;
    }
    const tab = this.filter;
    const alternative = tab === "word" && this.entry.selection.trackId.startsWith("ja-")
      ? "language_elements.order_reading" : "language_elements.order_form";
    return `<div class="review-filters personal-element-filters">${groups}${this.levelFilter(tab)}
        <select id="personal-order-${tab}" class="personal-order" aria-label="${this.label("language_elements.order")}" ${this.busy ? "disabled" : ""}>
          <option value="appearance" ${this.elementOrder[tab] === "appearance" ? "selected" : ""}>${this.label("language_elements.order_appearance")}</option>
          <option value="form" ${this.elementOrder[tab] === "form" ? "selected" : ""}>${this.label(alternative)}</option>
        </select></div>`;
  }

  private levelFilter(tab: ElementTab) {
    const selected = this.levelFilters[tab];
    const options = [...(this.levelOptions[tab] ?? [])];
    if (selected && !options.some((option) => levelKey(option) === levelKey(selected))) options.push(selected);
    if (!options.length) return "";
    const {escape, t} = this.actions;
    const locale = document.documentElement.lang;
    const selectedKey = selected && levelKey(selected);
    const groups = levelSchemes.map((scheme) => {
      const assignments = new Map(options.filter((option) => option.scheme === scheme).map((option) => [levelKey(option), option]));
      if (!assignments.size) return "";
      const sources = new Set([...assignments.values()].map(({source, revision}) => `${source}:${revision}`));
      return `<optgroup label="${this.label(`review.classification.${scheme}`)}">
        ${[...assignments].map(([key, option]) => {
          const label = levelLabel(option, locale, t);
          const caption = sources.size > 1 ? `${label} · ${option.sourceName} · ${option.edition}` : label;
          return `<option value="${escape(key)}" ${key === selectedKey ? "selected" : ""}>${escape(caption)}</option>`;
        }).join("")}</optgroup>`;
    }).join("");
    return `<select id="personal-level-${tab}" class="personal-element-level" aria-label="${this.label("language_elements.level")}" ${this.busy ? "disabled" : ""}>
        <option value="">${this.label("language_elements.all_levels")}</option>${groups}</select>`;
  }

  private favoriteWordFilters() {
    if (this.entry.kind !== "favorites" || this.filter !== "word") return "";
    const parts = [...new Set([...this.favoritePartsOfSpeech, this.favoritePartOfSpeech].filter(Boolean))]
      .filter((part) => this.actions.t(`review.classification.${part}`) !== `review.classification.${part}`);
    const group = parts.length ? `<div class="personal-word-groups" role="group" aria-label="${this.label("review.classification.partOfSpeech")}">
      ${["", ...parts].map((part) => this.button("favorite-part", part ? `review.classification.${part}` : "common.all",
        `data-favorite-part="${this.actions.escape(part)}" aria-pressed="${part === this.favoritePartOfSpeech}"`, "")).join("")}</div>` : "";
    const level = this.levelFilter("word");
    return group || level ? `<div class="review-filters personal-element-filters">${group}${level}</div>` : "";
  }

  private list() {
    const {escape} = this.actions;
    const favorites = this.entry.kind === "favorites";
    const elements = this.entry.kind === "elements";
    const filter = (favorites ? ["word", "grammar", "sentence", "notes"] : ["word", "grammar", "sentence"]) as Filter[];
    const header = this.heading(favorites ? "nav.favorites" : "review.language_elements", !favorites);
    const article = this.entry.kind === "elements" ? `<h2 class="personal-article-title">${escape(this.entry.title)}</h2>` : "";
    const scopes = elements && this.actions.crossArticleReview ? `<div class="review-filters personal-scope" role="group" aria-label="${this.label("favorites.scope")}">
      ${this.button("scope", "favorites.current_article", `data-scope="article" aria-pressed="${this.scope === "article"}"`, "")}
      ${this.button("scope", "favorites.studied_articles", `data-scope="studied" aria-pressed="${this.scope === "studied"}"`, "")}</div>` : "";
    const tabs = `<div class="tabs review-tabs${elements ? " personal-element-tabs" : ""}" role="group" aria-label="${this.label(favorites ? "nav.favorites" : "review.language_elements")}">
      ${filter.map((key) => this.button("filter", filterLabels[key],
        `data-filter="${key}" aria-pressed="${key === this.filter}" data-study-focus="personal-filter:${key}"`, "")).join("")}
    </div>`;
    const notice = favorites ? undefined : coverageNotice(this.elementPage);
    const listHeader = `${header}${article}${scopes}${tabs}${this.favoriteWordFilters()}${this.elementFilters()}
      ${notice ? `<p class="personal-coverage" role="status">${this.label(notice)}</p>` : ""}
      ${notice && this.scope === "article" ? this.button("restore-elements", "language_elements.restore_current") : ""}`;
    if (!this.choices.length) {
      if (notice && !this.busy) return listHeader;
      const empty = favorites && !(this.filter === "word" && (this.favoritePartOfSpeech || this.levelFilters.word)) ? "favorites.empty"
        : this.filter === "word" ? "review.no_words" : "favorites.no_elements";
      return `${listHeader}<p role="status">${this.label(this.busy ? "draft.loading" : empty)}</p>`;
    }
    const singleResult = elements && this.choices.length === 1 && this.cursor === null;
    return `${listHeader}<div class="personal-grid${elements ? " personal-elements-grid" : ""}${singleResult ? " single-result" : ""}">
      <div class="personal-list${this.choices.length >= 3 ? " personal-list-scroll" : ""}">${this.choices.map((choice, index) => {
        const unresolved = choice.target.kind === "word" && !choice.target.sense;
        const gloss = unresolved ? this.actions.t("review.no_definition") : choice.gloss;
        const article = choice.target.kind === "word" && choice.articleTitle
          ? `${choice.articleTitle} · ${this.actions.t("history.archive.revision", {revision: choice.target.selection.revision})}` : "";
        const parts = (choice.partsOfSpeech ?? []).map((part) => `review.classification.${part}`)
          .flatMap((key) => this.actions.t(key) === key ? [] : [this.actions.t(key)]).join(" · ");
        return `<button type="button" class="card personal-row${elements ? " personal-linked-row" : ""}" data-personal="choose" data-index="${index}" data-study-focus="personal-choice:${index}"
          aria-pressed="${index === this.selected}" ${this.busy ? "disabled" : ""}>
          <strong>${escape(choice.label)}</strong>${choice.reading && (!elements || choice.reading !== choice.label) ? `<span>${escape(choice.reading)}</span>` : ""}
          ${gloss ? `<small>${escape(gloss)}</small>` : ""}${parts ? `<small>${escape(parts)}</small>` : ""}
          ${article ? `<small>${escape(article)}</small>` : ""}${elements ? rowArrow : ""}</button>`;
      }).join("")}
        ${this.cursor !== null ? this.button("more", "favorites.more") : ""}</div>
      <div class="personal-detail">${this.detail()}</div>
    </div>`;
  }

  private editor() {
    const note = this.note!;
    const available = this.item?.anchors?.some(({id, available}) => id === note.anchorId && available !== false);
    const anchor = available && note.anchorId ? this.occurrences(note.anchorId) : "";
    return `${this.heading("favorites.edit_note")}<div class="personal-editor">
      <div class="personal-detail">${this.card()}${anchor}</div>
      <section class="card personal-note-editor">
        <label for="personal-note">${this.label("favorites.notes")}</label>
        <textarea id="personal-note" maxlength="4000" rows="7" ${this.busy ? "disabled" : ""}>${this.actions.escape(note.text)}</textarea>
        ${note.canAttach ? `<label class="personal-note-anchor"><input type="checkbox" id="personal-note-anchor" ${note.attached ? "checked" : ""}>
          ${this.label("favorites.note_on_occurrence")}</label>` : ""}
        <div class="settings-actions personal-note-actions">${note.id ? this.button("delete-note", "favorites.delete_note") : ""}
          ${this.button("cancel-note", "common.cancel")}${this.button("save-note", "favorites.save_note", note.text.trim() ? "" : "disabled", "primary")}</div>
      </section>
    </div>`;
  }

  private sourcePage() {
    const {view, anchorId} = this.source!;
    const {escape} = this.actions;
    const focus = 'data-study-focus="personal-source-content" tabindex="-1"';
    const credit = view.attribution ? this.actions.sourceAttribution(view.attribution) : "";
    const byline = [escape(view.author), credit].filter(Boolean).join(" · ");
    return `${this.heading("review.article_source_sentence")}<div class="review-detail source-detail">
        <div><h2 lang="${escape(view.language)}">${escape(view.title)}</h2>${byline ? `<p class="reading">${byline}</p>` : ""}</div>
        ${view.available ? `<section class="card passage review-context" lang="${escape(view.language)}">${view.context.map((line, index) =>
          dialogueSpeaker(line.speaker, escape, line.highlighted ? undefined : view.context[index - 1]?.speaker) + (line.highlighted
            ? `<div class="review-active-sentence personal-highlight"><p ${focus}>${line.span
                ? `${escape(line.span[0])}<strong>${escape(line.span[1])}</strong>${escape(line.span[2])}` : escape(line.text)}</p>
                ${view.hasAudio ? this.iconButton("speak-sentence", "a11y.read_original_sentence", "volume", `data-anchor="${escape(anchorId)}" data-study-focus="personal-source-audio"`) : ""}</div>`
            : `<p>${escape(line.text)}</p>`)).join("")}</section>`
          : `<p role="status" class="personal-source-unavailable" ${focus}>${this.label("favorites.source_unavailable")}</p>${view.excerpt ? `<section class="card" lang="${escape(view.language)}">${escape(view.excerpt)}</section>` : ""}`}
        ${view.available && view.selection ? `<div class="personal-controls">${this.button("open-overview", "review.open_article_overview", 'data-study-focus="personal-source-overview"')}</div>` : ""}
      </div>`;
  }

  private draw() {
    if (!this.container || this.closed) return;
    if (this.lexicalDetail) {
      this.lexicalDetail.screen.mount(this.container);
      return;
    }
    const focused = this.sourceControlFocus(this.container);
    const previousList = this.container.querySelector(".personal-list-scroll");
    const listScroll = previousList?.scrollTop;
    const pageScroll = window.scrollY;
    let content: string;
    if (this.source) content = this.sourcePage();
    else if (this.relationTrail.length) content = this.relationPage();
    else if (this.note) content = this.editor();
    else if (this.entry.kind === "item" || this.entry.kind === "note") {
      const wordDetail = this.entry.kind === "item" &&
        (this.entry.target.kind === "dictionary" || this.item?.snapshot?.kind === "word");
      const heading = this.entry.kind === "note" ? "favorites.edit_note" :
        this.entry.target.kind === "dictionary" ? "practice.word_tab" :
        this.item?.snapshot ? filterLabels[this.item.snapshot.kind] : "nav.favorites";
      content = `${this.heading(heading)}<div class="personal-detail review-detail${wordDetail ? " review-word-detail" : ""}">${this.detail()}</div>`;
    } else content = this.list();
    this.container.innerHTML = `${this.error ? `<p class="error" role="alert">${this.label(this.error)}</p>` : ""}${content}`;
    const list = this.container.querySelector(".personal-list-scroll");
    if (list && listScroll !== undefined) list.scrollTop = listScroll;
    this.container.onclick = (event) => {
      const button = (event.target as Element).closest<HTMLButtonElement>("button[data-personal]");
      if (button && !button.disabled) this.handle(button, event.detail === 0);
    };
    if (focused) this.focusSourceControl(focused.key, focused.keyboard);
    if (list && listScroll !== undefined) window.scrollTo(0, pageScroll);
    const input = this.container.querySelector<HTMLTextAreaElement>("#personal-note");
    if (input) input.oninput = () => {
      if (this.note) this.note.text = input.value;
      const button = this.container?.querySelector<HTMLButtonElement>('[data-personal="save-note"]');
      if (button) button.disabled = !input.value.trim();
    };
    const attached = this.container.querySelector<HTMLInputElement>("#personal-note-anchor");
    if (attached) attached.onchange = () => { if (this.note) this.note.attached = attached.checked; };
    const otherGroup = this.container.querySelector<HTMLSelectElement>("#personal-other-word-group");
    if (otherGroup) otherGroup.onchange = () => {
      this.wordGroup = otherWordGroups.find((group) => group === otherGroup.value) ?? "all";
      void this.reloadChoices(`#${otherGroup.id}`);
    };
    if (this.filter === "word" || this.filter === "grammar") {
      const tab = this.filter;
      const selector = `#personal-level-${tab}`;
      const level = this.container.querySelector<HTMLSelectElement>(selector);
      if (level) level.onchange = () => {
        if (this.levelFilters[tab] && levelKey(this.levelFilters[tab]) === level.value) return;
        this.levelFilters[tab] = this.levelOptions[tab]?.find((option) => levelKey(option) === level.value);
        void this.reloadChoices(selector);
      };
      const order = this.container.querySelector<HTMLSelectElement>(`#personal-order-${tab}`);
      if (order) order.onchange = () => {
        const value = order.value === "form" ? "form" : "appearance";
        if (value === this.elementOrder[tab]) return;
        this.elementOrder[tab] = value;
        void this.reloadChoices(`#${order.id}`);
      };
    }
  }

  private handle(button: HTMLButtonElement, keyboard: boolean) {
    switch (button.dataset.personal) {
      case "back":
        if (this.source) {
          const {caller} = this.source;
          this.audio?.pause();
          this.source = undefined;
          this.draw();
          this.restoreCaller(caller, keyboard);
        } else if (this.relationTrail.length) {
          const previous = this.relationTrail.pop()!;
          this.relationLayout = previous.layout;
          this.draw();
          this.restoreCaller(previous.caller, keyboard);
        } else if (this.note) void this.closeNote(keyboard);
        else this.actions.back(keyboard);
        break;
      case "filter": {
        const filter = button.dataset.filter as Filter;
        this.filter = filter;
        void this.reloadChoices(`[data-filter="${filter}"]`);
        break;
      }
      case "scope": {
        const scope = button.dataset.scope as Scope;
        if (scope === this.scope && !this.error) break;
        this.scope = scope;
        void this.reloadChoices(`[data-scope="${scope}"]`);
        break;
      }
      case "favorite-part": {
        const part = button.dataset.favoritePart!;
        if (part === this.favoritePartOfSpeech && !this.error) break;
        this.favoritePartOfSpeech = part;
        void this.reloadChoices(`[data-favorite-part="${CSS.escape(part)}"]`);
        break;
      }
      case "word-group": {
        const group = button.dataset.wordGroup as WordGroup;
        if (group === this.wordGroup && !this.error) break;
        this.wordGroup = group;
        void this.reloadChoices(`[data-word-group="${group}"]`);
        break;
      }
      case "grammar-group": {
        const group = button.dataset.grammarGroup;
        const expressionsOnly = group === "fixed-expressions";
        if (expressionsOnly === this.expressionsOnly && !this.error) break;
        this.expressionsOnly = expressionsOnly;
        void this.reloadChoices(`[data-grammar-group="${group}"]`);
        break;
      }
      case "more": void this.perform(() => this.loadChoices(true)); break;
      case "restore-elements": void this.reloadChoices('[data-personal="choose"], [data-scope="article"]'); break;
      case "choose": void this.perform(() => this.choose(Number(button.dataset.index))); break;
      case "favorite": {
        const favorite = !this.item?.favorite;
        const keepForNote = !favorite && !!this.note && this.target?.kind === "saved";
        void this.perform(() => this.mutate({
          action: "setFavorite", favorite, ...(keepForNote ? {keepForNote} : {}),
        }));
        break;
      }
      case "note":
        this.editNote(button.dataset.index === undefined ? undefined : this.item?.notes?.[Number(button.dataset.index)],
          false, this.callerPosition(button, keyboard));
        break;
      case "add-note": this.editNote(undefined, true, this.callerPosition(button, keyboard)); break;
      case "cancel-note": void this.closeNote(keyboard); break;
      case "save-note": void this.saveNote(keyboard); break;
      case "delete-note": void this.deleteNote(keyboard); break;
      case "source": this.showSource(button, keyboard, button.dataset.anchor!); break;
      case "open-overview": this.openSourceOverview(keyboard); break;
      case "studied-source": {
        const link = this.discovered[Number(button.dataset.index)];
        if (link) this.showSource(button, keyboard, link.anchor.id, link.target);
        break;
      }
      case "more-occurrences": void this.loadOccurrences(this.occurrenceCursor !== null); break;
      case "relation-layout": {
        const layout = button.dataset.layout === "graph" ? "graph" : "list";
        if (layout !== this.relationLayout) {
          this.relationLayout = layout;
          const scroll = window.scrollY;
          this.draw();
          window.scrollTo(0, scroll);
        }
        break;
      }
      case "lexical-related":
        this.openLexical(Number(button.dataset.index), this.callerPosition(button, keyboard));
        break;
      case "related": {
        const depth = this.relationTrail.length;
        const caller = this.callerPosition(button, keyboard);
        void this.perform(() => this.openRelation(Number(button.dataset.index), caller)).then(() => {
          if (this.relationTrail.length <= depth || this.closed) return;
          if (keyboard) this.focusSourceControl("personal-page-back", true);
          else this.container?.querySelector<HTMLElement>("[data-related-title]")?.focus({preventScroll: true});
        });
        break;
      }
      case "related-source": {
        const occurrence = this.relationTrail[this.relationTrail.length - 1]?.view.occurrence;
        if (occurrence) this.showSource(button, keyboard, occurrence.anchor.id, occurrence.target);
        break;
      }
      case "grammar-suggestions": void this.loadGrammarSuggestions(this.activeRelated()); break;
      case "suggestion-source": {
        const view = this.activeRelated();
        const suggestion = view && this.grammarSuggestions.get(view)?.suggestions[Number(button.dataset.index)];
        if (suggestion) this.showSource(button, keyboard, suggestion.occurrence.anchor.id, suggestion.occurrence.target);
        break;
      }
      case "speak":
      case "speak-sentence":
        void this.perform(() => this.speak(button.dataset.anchor, button.dataset.personal === "speak"));
        break;
    }
  }
}
