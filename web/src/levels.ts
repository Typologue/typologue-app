import type {LevelAssignment} from "./bridge";

export type LevelScheme = LevelAssignment["scheme"];
export const levelSchemes = ["curriculum", "exam"] as const;

export function levelKey(assignment: LevelAssignment) {
  return JSON.stringify([assignment.source, assignment.revision, assignment.levelId, assignment.status]);
}

export function levelQuery({source, revision, levelId, status}: LevelAssignment) {
  return {source, revision, levelId, status};
}

export function levelLabel(assignment: LevelAssignment, locale: string, translate: (key: string) => string) {
  const label = assignment.label[locale] ?? assignment.label.en;
  return assignment.status === "mapped" ? label : `${label} · ${translate(`review.classification.${assignment.status}`)}`;
}

export function levelCitation(assignment: LevelAssignment, locale: string, translate: (key: string) => string) {
  const unit = assignment.unit?.[locale] ?? assignment.unit?.en;
  return [levelLabel(assignment, locale, translate), assignment.sourceName, assignment.edition, unit, assignment.locator]
    .filter(Boolean).join(" · ");
}
