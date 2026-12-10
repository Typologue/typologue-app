import type {DailyDefaults, DailyTarget, InputMode, InputProfile} from "./bridge";
import {loadBindings, type Bindings} from "./shortcuts";
import {appearance, type Appearance} from "./appearance";

export const languages = ["zh-CN", "en", "ja", "ko"];

export interface LanguageProfile {
  display?: {showFurigana?: boolean; showRomajiOnKana?: boolean; showIPA?: boolean};
  typing?: {inputMode?: InputMode; lenientRomajiMatching?: boolean};
  referenceLanguages?: string[];
}

interface LanguageProfiles extends Record<string, LanguageProfile> {
  ja: {display: {showFurigana: boolean; showRomajiOnKana: boolean}; typing: {inputMode: InputMode; lenientRomajiMatching: boolean}};
  en: {display: {showIPA: boolean}};
}

export interface Preferences {
  target: string;
  appearance: Appearance;
  order: string[];
  profiles: Record<string, string[]>;
  languageProfiles: LanguageProfiles;
  dailyTargets: Record<string, DailyTarget>;
  stats: boolean;
  pace: "cpm" | "wpm";
  kana: boolean;
  romaji: boolean;
  ipa: boolean;
  summary: boolean;
  shortcuts: Bindings;
  hideSoftKeyboard: boolean;
  japaneseInputMode: InputMode;
  lenientRomaji: boolean;
  autoSkipPunctuation: boolean;
  hapticFeedback: boolean;
  showStudyGrammar: boolean;
  showStudyWords: boolean;
}

export type StoredPreferences = Omit<Preferences, "languageProfiles"> & {
  languageProfiles?: Record<string, LanguageProfile>;
  nativeLanguage?: unknown;
  additionalNativeLanguages?: unknown;
  articleAnalysis?: Record<string, unknown>;
  referenceLanguages?: string[];
};

export interface StudyPreferences {
  version: number;
  shared: Partial<Preferences>;
  referenceLanguages: string[];
  languageProfiles: Record<string, LanguageProfile>;
}

export function applyStudyPreferences(value: Preferences, saved: StudyPreferences): Preferences {
  const profiles = Object.fromEntries(Object.entries(saved.languageProfiles)
    .filter(([, profile]) => Array.isArray(profile?.referenceLanguages))
    .map(([language, profile]) => [language, [...profile.referenceLanguages!]]));
  const projected: StoredPreferences = {...value, ...saved.shared, order: saved.referenceLanguages,
    referenceLanguages: saved.referenceLanguages,
    profiles, languageProfiles: saved.languageProfiles};
  delete projected.nativeLanguage;
  delete projected.additionalNativeLanguages;
  if (projected.articleAnalysis && Object.hasOwn(projected.articleAnalysis, "translateSummaryTo")) {
    projected.articleAnalysis = {...projected.articleAnalysis};
    delete projected.articleAnalysis.translateSummaryTo;
  }
  return normalizeLanguageProfiles(projected);
}

const storageKey = "study-preferences-v1";

function legacyLanguageFields({ja, en}: LanguageProfiles) {
  return {kana: ja.display.showFurigana, romaji: ja.display.showRomajiOnKana, ipa: en.display.showIPA,
    japaneseInputMode: ja.typing.inputMode, lenientRomaji: ja.typing.lenientRomajiMatching};
}

export function normalizeLanguageProfiles(value: StoredPreferences): Preferences {
  const existing = value.languageProfiles ?? {};
  const {ja, en} = existing;
  const boolean = (current: unknown, legacy: boolean) => typeof current === "boolean" ? current : legacy !== false;
  const mode = ja?.typing?.inputMode;
  const languageProfiles: LanguageProfiles = {
    ...existing,
    ja: {...ja, display: {...ja?.display,
      showFurigana: boolean(ja?.display?.showFurigana, value.kana),
      showRomajiOnKana: boolean(ja?.display?.showRomajiOnKana, value.romaji),
    }, typing: {...ja?.typing,
      inputMode: mode === "direct" || mode === "japaneseIme" ? mode : value.japaneseInputMode === "japaneseIme" ? "japaneseIme" : "direct",
      lenientRomajiMatching: boolean(ja?.typing?.lenientRomajiMatching, value.lenientRomaji),
    }},
    en: {...en, display: {...en?.display, showIPA: boolean(en?.display?.showIPA, value.ipa)}},
  };
  return {...value, ...legacyLanguageFields(languageProfiles), languageProfiles};
}

export function loadPreferences(): Preferences {
  const previous = localStorage.getItem("track");
  const defaults: StoredPreferences = {
    target: previous === "en-zh-CN" ? "en" : "ja",
    appearance: "system",
    order: previous === "ja-en" ? ["en", "zh-CN", "ja"] : ["zh-CN", "en", "ja"],
    profiles: {}, dailyTargets: {}, stats: true, pace: "cpm", kana: true, romaji: true, ipa: true, summary: true,
    shortcuts: loadBindings(undefined), hideSoftKeyboard: true,
    japaneseInputMode: "direct", lenientRomaji: true, autoSkipPunctuation: true, hapticFeedback: true,
    showStudyGrammar: true, showStudyWords: true,
  };
  try {
    const stored = localStorage.getItem(storageKey);
    if (!stored) return normalizeLanguageProfiles(defaults);
    const saved = JSON.parse(stored) as Partial<StoredPreferences>;
    if (!Array.isArray(saved.order)) {
      const earlier = [saved.nativeLanguage, ...list(saved.additionalNativeLanguages),
        ...list(saved.articleAnalysis?.translateSummaryTo)];
      const order = [...new Set(earlier.map((tag) => tag === "zh" ? "zh-CN" : tag))]
        .filter((tag): tag is string => typeof tag === "string" && languages.includes(tag));
      if (order.length) saved.order = order;
    }
    const normalized = normalizeLanguageProfiles({...defaults, ...saved, appearance: appearance(saved.appearance), shortcuts: loadBindings(saved.shortcuts)});
    if (!saved.languageProfiles) savePreferences(normalized);
    return normalized;
  } catch (error) {
    console.warn("Invalid local study preferences", error);
    return normalizeLanguageProfiles(defaults);
  }
}

function list(value: unknown): unknown[] {
  return Array.isArray(value) ? value : [];
}

export function inputProfile(value: Preferences, language: string): InputProfile {
  const {inputMode, lenientRomajiMatching} = value.languageProfiles.ja.typing;
  return {
    mode: language === "ja" ? inputMode : "direct",
    lenient: language !== "ja" || lenientRomajiMatching,
    autoSkipPunctuation: value.autoSkipPunctuation !== false,
  };
}

export function savePreferences(value: Preferences) {
  Object.assign(value, legacyLanguageFields(value.languageProfiles));
  localStorage.setItem(storageKey, JSON.stringify(value));
}

export function references(value: Preferences, target: string, available: string[]) {
  return (value.profiles[target] ?? value.order).filter((tag) => tag !== target && value.order.includes(tag) && available.includes(tag)).slice(0, 2);
}

export function validDailyTarget(saved: DailyTarget | undefined): saved is DailyTarget {
  return Boolean(saved && Number.isInteger(saved.quantity) && saved.quantity >= 1 && saved.quantity <= 10_000
    && (saved.unit === "characters" || saved.unit === "words"));
}

export function dailyTarget(targets: Record<string, DailyTarget> | undefined, defaults: DailyDefaults, language: string): DailyTarget {
  const baseline = defaults.targetsByLanguage[language] ?? defaults.defaultTarget;
  const saved = targets?.[language];
  return validDailyTarget(saved)
    ? {...saved, preferOverTarget: typeof saved.preferOverTarget === "boolean" ? saved.preferOverTarget : baseline.preferOverTarget}
    : baseline;
}
