import type {StudyUnit, WorkAddress, WorkRange} from "./bridge";

const key = "pending-portion-activation-v1";

export type PortionReadingAnchor = {index: number; offset: number};

export interface PortionActivation {
  address: WorkAddress;
  parseId: string;
  range: WorkRange;
  windowStart: number;
  anchor?: PortionReadingAnchor;
  reference: string;
  nextUnread: boolean;
  origin: "practice" | "discover";
  returnScroll: number;
  scroll: number;
  keyboard: boolean;
  targetQuantity: number;
  targetUnit: StudyUnit;
  preferOver: boolean;
  progressVersion?: string;
  completion?: {sessionId: string; characters: number; chapter?: string | null; libraryScroll: number};
  discover?: {query: string; source: string; previewScroll?: number};
}

function ordinal(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

function finite(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value);
}

export function takePortionActivation(): PortionActivation | undefined {
  try {
    const stored = localStorage.getItem(key);
    if (stored === null) return;
    localStorage.removeItem(key);
    const value: PortionActivation | null = JSON.parse(stored);
    if (!value || typeof value.address?.trackId !== "string" || typeof value.address.workId !== "string" ||
        !ordinal(value.address.revision) || typeof value.parseId !== "string" ||
        !ordinal(value.range?.start) || !ordinal(value.range.end) || value.range.start > value.range.end ||
        !ordinal(value.windowStart) || typeof value.reference !== "string" || typeof value.nextUnread !== "boolean" ||
        (value.origin !== "practice" && value.origin !== "discover") || !finite(value.returnScroll) ||
        !finite(value.scroll) || typeof value.keyboard !== "boolean" || !ordinal(value.targetQuantity) ||
        (value.targetUnit !== "characters" && value.targetUnit !== "words") || typeof value.preferOver !== "boolean") return;
    const {anchor, completion, discover} = value;
    if (anchor && (!ordinal(anchor.index) || !finite(anchor.offset))) delete value.anchor;
    if (completion && (typeof completion.sessionId !== "string" || !ordinal(completion.characters) ||
        (completion.chapter != null && typeof completion.chapter !== "string") ||
        !finite(completion.libraryScroll))) delete value.completion;
    if (discover && (typeof discover.query !== "string" || typeof discover.source !== "string" ||
        (discover.previewScroll !== undefined && !finite(discover.previewScroll)))) delete value.discover;
    return value;
  } catch (failure) {
    console.error(failure);
  }
}

export function rememberPortionActivation(value: PortionActivation) {
  localStorage.setItem(key, JSON.stringify(value));
}

export function forgetPortionActivation() {
  localStorage.removeItem(key);
}
