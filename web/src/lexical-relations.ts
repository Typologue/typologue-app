import type {Sense} from "./bridge";

export interface LexicalRelationSeed {
  trackId: string;
  sense: {source: string; entry: string};
  surface?: string;
}

type RelationKind = "alternateForm" | "inflection" | "nearSynonym" | "antonym" | "demonstrativeContrast"
  | "crossReference" | "honorificForm" | "lowerRegisterForm" | "shortenedForm" | "fullForm"
  | "smallSoundVariant" | "largeSoundVariant" | "softSoundVariant" | "strongSoundVariant"
  | "synonym" | "derivation" | "englishDefinition";

export interface LexicalRelation {
  kind: RelationKind;
  form?: string;
  reading?: string;
  relatedSense?: Sense;
  evidence: {source: string; edition: string; entry: string; field: string; locator: string; url?: string | null};
}

export interface LexicalRelationNeighborhood {
  trackId: string;
  referenceLanguage: string;
  sense: LexicalRelationSeed["sense"];
  links: LexicalRelation[];
  pronunciations?: {phones: string; evidence: LexicalRelation["evidence"]}[];
  englishDefinitions?: (Sense & {
    partOfSpeech: "noun" | "verb" | "adjective" | "adverb";
    evidence: LexicalRelation["evidence"];
  })[];
}

interface RelationView {
  t: (key: string, values?: Record<string, string>) => string;
  escape: (text: string) => string;
  source: (id: string, edition: string) => string;
  targetLanguage: string;
}

export function lexicalChoice(neighborhood: LexicalRelationNeighborhood, index: number): LexicalRelation | undefined {
  if (index < neighborhood.links.length) return neighborhood.links[index];
  const definition = neighborhood.englishDefinitions?.[index - neighborhood.links.length];
  if (!definition) return undefined;
  return {kind: "englishDefinition", relatedSense: definition, evidence: definition.evidence};
}

export function renderEnglishDefinitions(
  neighborhood: LexicalRelationNeighborhood | null | undefined,
  {t, escape}: Pick<RelationView, "t" | "escape">,
  personal = false,
  disabled = false,
) {
  if (!neighborhood?.englishDefinitions?.length) return "";
  const action = personal ? 'data-personal="lexical-related"' : 'data-action="review-lexical-word"';
  const prefix = personal ? "personal-lexical-related" : "review-lexical-word";
  const heading = escape(t("lexical_relations.english_definitions"));
  return `<section class="personal-occurrence-list" aria-label="${heading}" data-english-definitions>
    <h2>${heading}</h2><div class="personal-occurrence-list" role="list">
    ${neighborhood.englishDefinitions.map(({headword, gloss, partOfSpeech, evidence}, offset) => {
      const index = neighborhood.links.length + offset;
      const descriptionId = `${prefix}-definition-${index}`;
      const citation = escape(`${evidence.edition} \u00b7 ${evidence.locator}`);
      const credit = evidence.url && /^https:\/\//i.test(evidence.url)
        ? `<a href="${escape(evidence.url)}" target="_blank" rel="noopener noreferrer">${citation}</a>` : citation;
      return `<article class="card personal-row" role="listitem" data-lexical-kind="englishDefinition">
        <button type="button" class="review-lexical-choice" ${action} data-index="${index}" ${disabled ? "disabled" : ""}
          data-study-focus="${prefix}:${index}" aria-label="${escape(t("a11y.view_item", {item: headword}))}"
          aria-describedby="${descriptionId}">
          <span class="panel-header"><strong lang="en">${escape(headword)}</strong>
            <svg viewBox="0 0 24 24" width="18" height="18" fill="currentColor" aria-hidden="true"><path d="M10 6L8.59 7.41 13.17 12l-4.58 4.59L10 18l6-6z"/></svg></span>
          <span id="${descriptionId}" class="review-lexical-description">
            <small>${escape(t(`review.classification.${partOfSpeech}`))}</small>
            <span class="lexical-gloss" lang="en">${escape(gloss)}</span></span></button>
        <small>${credit}</small></article>`;
    }).join("")}</div></section>`;
}

export function renderPronunciations(
  neighborhood: LexicalRelationNeighborhood | null | undefined,
  {t, escape}: Pick<RelationView, "t" | "escape">,
) {
  const rows = neighborhood?.pronunciations;
  if (!rows?.length) return "";
  const {edition, url} = rows[0].evidence;
  const credit = url && /^https:\/\//i.test(url)
    ? `<a href="${escape(url)}" target="_blank" rel="noopener noreferrer">${escape(edition)}</a>`
    : escape(edition);
  return `<section class="card pronunciation-card" data-pronunciations>
    <h2>${escape(t("lexical_relations.pronunciations"))}</h2>
    <ul>${rows.map(({phones, evidence}) => `<li><span lang="en-US">${escape(phones)}</span>
      <small>${escape(evidence.locator)}</small></li>`).join("")}</ul>
    <small>${credit}</small></section>`;
}

export function renderLexicalRelations(
  neighborhood: LexicalRelationNeighborhood | null | undefined,
  {t, escape, source, targetLanguage}: RelationView,
) {
  const definitions = renderPronunciations(neighborhood, {t, escape}) + renderEnglishDefinitions(neighborhood, {t, escape});
  if (!neighborhood?.links.length) return definitions;
  const heading = escape(t("lexical_relations.title"));
  const rows = neighborhood.links.map((link, index) => {
    const form = link.form ?? link.relatedSense?.headword;
    if (!form) return "";
    const reading = link.reading ?? link.relatedSense?.reading;
    const gloss = link.relatedSense?.gloss;
    const {evidence} = link;
    const caption = [evidence.edition || evidence.source, evidence.locator].filter(Boolean).join(" · ");
    const provenance = evidence.url && /^https:\/\//i.test(evidence.url)
      ? `<a href="${escape(evidence.url)}" target="_blank" rel="noopener noreferrer">${escape(caption)}</a>`
      : source(evidence.source, caption) || escape(caption);
    const language = escape(targetLanguage);
    const headword = `<strong lang="${language}">${escape(form)}</strong>`;
    const descriptionId = `review-lexical-description-${index}`;
    const content = `
      <small>${escape(t(`lexical_relations.${link.kind}`))}</small>
      ${reading && reading !== form ? `<span lang="${language}">${escape(reading)}</span>` : ""}
      ${gloss ? `<span class="lexical-gloss" lang="${escape(neighborhood.referenceLanguage)}">${escape(gloss)}</span>` : ""}`;
    return `<article class="card personal-row" role="listitem" data-lexical-kind="${escape(link.kind)}">
      ${link.relatedSense ? `<button type="button" class="review-lexical-choice" data-action="review-lexical-word" data-index="${index}"
        data-study-focus="review-lexical-word:${index}"
        aria-label="${escape(t("a11y.view_item", {item: form}))}" aria-describedby="${descriptionId}"><span class="panel-header">${headword}
        <svg viewBox="0 0 24 24" width="18" height="18" fill="currentColor" aria-hidden="true"><path d="M10 6L8.59 7.41 13.17 12l-4.58 4.59L10 18l6-6z"/></svg></span>
        <span id="${descriptionId}" class="review-lexical-description">${content}</span></button>` : `${headword}${content}`}
      ${provenance ? `<small>${provenance}</small>` : ""}
    </article>`;
  }).join("");
  return definitions + (rows ? `<section class="personal-occurrence-list" data-lexical-relations aria-label="${heading}">
    <h2>${heading}</h2><div class="personal-occurrence-list" role="list">${rows}</div>
  </section>` : "");
}
