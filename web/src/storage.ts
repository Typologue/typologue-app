import type {AnalysisRebuild, AnalysisRebuildTarget, CleanupEstimate, CleanupScope, ModelHubCatalog, ModelHubSource, StorageCategory, StorageEntry, StorageOverview, WorkRange} from "./bridge";

export type StorageRoute = {page: "overview" | "cache" | "detail" | "rebuild"; entry?: string};

export function storageOpener(route: StorageRoute): string {
  switch (route.page) {
    case "overview": return "storage-overview";
    case "cache": return "storage-cache";
    case "detail": return `storage-detail:${route.entry}`;
    case "rebuild": return "cache-rebuild";
  }
}
export type CacheCleanup = CleanupScope & {title: string; mutation: string; estimate?: CleanupEstimate; busy?: boolean; error?: string};
export interface ReleaseRemoval {entry: StorageEntry; keyboard: boolean; busy: boolean; error?: string}
export interface ReleaseStatus {id: string; busy: boolean; error?: string}
export interface CacheRebuild {
  articleId: string;
  targets?: AnalysisRebuildTarget[];
  selected: number;
  overviewTotal: number;
  progress?: AnalysisRebuild;
  busy?: boolean;
  error?: string;
}

interface ViewTools {
  t: (key: string, values?: Record<string, string | number>) => string;
  escape: (text: string | number) => string;
  button: (action: string, text: string, attributes?: string) => string;
  back: () => string;
  backOnResources?: boolean;
  compact?: boolean;
  icon: (name: string) => string;
  locale: string;
  portionRangeLabel: (range: WorkRange) => string;
}

const categories: [StorageCategory, string, string][] = [
  ["languagePack", "resources.language_packs", "#5545be"],
  ["languageModel", "storage.language_models", "#176a7b"],
  ["translationModel", "storage.translation_models", "#2c7d4f"],
  ["voicePack", "resources.voices", "#ae611d"],
  ["articleCache", "storage.cache.title", "#9e4876"],
  ["otherLocalData", "storage.other_local_data", "#697184"],
];

function sizeScale(bytes: number) {
  const unit = bytes >= 1e9 ? "GB" : bytes >= 1e6 ? "MB" : bytes >= 1e3 ? "KB" : "B";
  const divisor = {GB: 1e9, MB: 1e6, KB: 1e3, B: 1}[unit];
  const fraction = unit === "GB" ? 2 : unit === "B" ? 0 : 1;
  return {unit, divisor, fraction};
}

export function formatSize(bytes: number, locale: string) {
  const {unit, divisor, fraction} = sizeScale(bytes);
  return `${new Intl.NumberFormat(locale, {maximumFractionDigits: fraction}).format(bytes / divisor)} ${unit}`;
}

export function sizeRange(min: number, max: number) {
  const {unit, divisor, fraction} = sizeScale(max);
  const increment = divisor / 10 ** fraction;
  return {unit, min: Math.floor(min / increment) * increment / divisor, max: Math.ceil(max / increment) * increment / divisor};
}

export function storageView(
  snapshot: StorageOverview | undefined,
  route: StorageRoute | undefined,
  tools: ViewTools,
  attributions = "",
  canRebuild = false,
  rebuild?: CacheRebuild,
  resourceAction = "",
  releaseStatus?: ReleaseStatus,
  canManageModels = false,
  loadFailed = false,
  modelHub?: ModelHubCatalog,
  modelHubSource: ModelHubSource = "huggingface",
) {
  const {t, escape, button, back, locale} = tools;
  const isResource = !route;
  const isOverview = route?.page === "overview";
  const isCache = route?.page === "cache";
  const entry = snapshot?.entries.find((item) => item.id === route?.entry);
  const name = (item: StorageEntry) => item.release
    ? releaseName(item, t)
    : item.title ?? t(item.labelKey ?? "");
  const heading = route?.page === "rebuild" ? t("storage.cache.reanalyze")
    : entry?.category === "articleCache" ? t("storage.cache.manage_articles") : entry ? name(entry)
    : t(isResource ? "resources.title" : isCache ? "storage.cache.title" : "storage.title");
  const storageButton = (label: string) => button("storage-overview", t(label),
    `class="surface-button" data-study-focus="storage-overview"${label === "storage.view_details"
      ? ` aria-label="${escape(t("storage.open_details"))}"` : ""}`);
  const header = `<header class="page-header"><div class="title-line">${route || tools.backOnResources ? back() : ""}<h1>${escape(heading)}</h1></div>
    ${isResource ? `<div class="discover-actions">${tools.compact || !snapshot ? storageButton("storage.title") : ""}${resourceAction}</div>`
      : ""}</header>${loadFailed ? `<div class="card storage-retry">
        <p role="alert">${escape(t("storage.load_failed"))}</p>
        ${button("storage-retry", t("common.retry"), 'class="surface-button" data-study-focus="storage-retry"')}</div>` : ""}`;
  if (!snapshot) return `${header}${attributions}`;
  if (route?.entry && !entry) {
    return `${header}<p class="card storage-empty" role="status">${escape(t("storage.entry_unavailable"))}</p>`;
  }
  const size = (bytes: number) => formatSize(bytes, locale);
  const entrySize = (item: StorageEntry) => item.details?.kind === "translation"
    ? t("resources.shared_model")
    : item.sizeBasis === "estimated" && item.sizeBytes > 0
    ? t("storage.size.estimated", {size: size(item.sizeBytes)}) : size(item.sizeBytes);
  const itemRows = (items: StorageEntry[], manage: boolean, breakdown = false, extra = "") =>
    `<ul class="${isResource ? "storage-rows resource-catalog-items" : "card storage-rows"}">${items.map((item) => {
    const detail = item.details;
    const systemVoice = detail?.kind === "systemSpeech";
    const viewOnly = systemVoice || (detail?.kind === "dedicatedTranslation" && !item.modelRelease);
    const sizeText = entrySize(item);
    const amount = `<span>${escape(isResource && item.sizeBytes > 0 ? t("resources.size.occupied", {size: sizeText}) : sizeText)}</span>`;
    return `<li${isResource ? ' class="card"' : ""}><div><strong class="resource-name">${escape(name(item))}</strong>
       ${systemVoice ? `<span>${escape(detail.provider)}</span>` : detail?.kind === "dedicatedTranslation" ? `<span>${escape(detail.runtime)}</span>` : ""}${breakdown ? "" : amount}
       ${item.protectedBytes ? `<span>${escape(item.protectedBytes === item.sizeBytes
         ? t("storage.cache.kept_for_study")
         : t("storage.cache.kept_size", {size: t("storage.size.estimated", {size: size(item.protectedBytes)})}))}</span>` : ""}
       ${item.release ? `<span>${escape(releaseLabels(item.release, t))}</span>` : ""}
       ${item.modelRelease && (item.modelRelease.running || item.modelRelease.selected)
         ? `<span>${escape(modelStatus(item.modelRelease, t))}</span>` : ""}
       ${detail?.kind === "recordings" ? `<span>${escape(t("resources.release_name", {name: detail.packId, revision: detail.revision}))}</span>` : ""}
       </div>
       ${breakdown ? amount : ""}
       ${manage ? `<div class="resource-status">
         ${isResource ? `<span class="resource-install-status">${viewOnly ? "" : tools.icon("check")}${escape(t(viewOnly ? "resources.available" : "resources.installed"))}</span>` : ""}
         ${button("storage-detail", t(viewOnly ? "common.view" : "common.manage"),
           `data-entry="${escape(item.id)}" data-study-focus="${escape(storageOpener({page: "detail", entry: item.id}))}" aria-label="${escape(t(viewOnly ? "storage.view_named" : "storage.manage_named", {name: name(item)}))}"`)}
       </div>` : ""}</li>`;
  }).join("")}${extra}</ul>`;
  const group = (label: string, items: StorageEntry[], extra = "") =>
    `<section class="storage-group"><h2>${escape(t(label))}</h2>${items.length || extra
      ? itemRows(items, true, false, extra) : `<p class="card storage-empty">${escape(t("storage.empty"))}</p>`}</section>`;
  const overviewRows = (items: StorageEntry[]) => `<ul class="card storage-overview-rows">${items.map((item) => {
    const amount = entrySize(item);
    const label = item.category === "otherLocalData" ? t("storage.view_other_local_data")
      : t("storage.view_named", {name: name(item)});
    const color = categories.find(([category]) => category === item.category)?.[2];
    return `<li><button type="button" data-action="storage-detail" data-entry="${escape(item.id)}"
      data-study-focus="${escape(storageOpener({page: "detail", entry: item.id}))}" aria-label="${escape(`${label}, ${amount}`)}">
      <span class="storage-category-dot" aria-hidden="true" style="background:${color}"></span>
      <strong>${escape(name(item))}</strong><span class="storage-entry-size">${escape(amount)}</span>${tools.icon("chevron")}
    </button></li>`;
  }).join("")}</ul>`;
  const overviewGroup = (label: string, items: StorageEntry[], action = "") =>
    `<section class="storage-group"><div class="storage-group-heading"><h2>${escape(t(label))}</h2>${action}</div>
      ${items.length ? overviewRows(items) : `<p class="card storage-empty">${escape(t("storage.empty"))}</p>`}</section>`;
  const installed = snapshot.entries.filter((item) => !["articleCache", "otherLocalData"].includes(item.category));
  const articles = snapshot.entries.filter((item) => item.category === "articleCache");
  const actions = (article?: StorageEntry) => {
    const scope = article ? `data-article="${escape(article.id.slice(8))}"` : "";
    return `<div class="settings-actions cache-actions">
      ${button("cache-slim", t("storage.cache.trim"), `class="surface-button" ${scope}`)}
      ${button("cache-clear", t("storage.cache.clear_analysis"), `class="surface-button cache-danger" ${scope}`)}
      ${article ? button("cache-rebuild", t("storage.cache.reanalyze"), `class="surface-button" data-study-focus="cache-rebuild" ${scope} ${canRebuild ? "" : "disabled"}`) : ""}
    </div>`;
  };
  if (route?.page === "rebuild" && entry && rebuild) {
    return header + renderRebuild(entry, rebuild, tools);
  }
  if (entry?.category === "articleCache") {
    return `${header}<div class="storage-layout article-cache-detail">
      <section class="card storage-totals"><h2>${escape(name(entry))}</h2>
        <div class="article-cache-usage"><span>${escape(t("storage.cache.usage"))}</span><strong>${escape(entrySize(entry))}</strong></div>
      </section>${itemRows(entry.children ?? [], false, true)}${actions(entry)}</div>`;
  }
  if (entry) {
    if (entry.release) return header + releaseDetail(entry, tools, resourceAction, releaseStatus);
    if (entry.details) return header + runtimeDetail(entry, tools, resourceAction,
      canManageModels ? releaseStatus : undefined, canManageModels);
    return `${header}<div class="storage-layout storage-breakdown"><section class="card storage-totals">
      <div><h2>${escape(t("storage.local_usage"))}</h2><strong>${escape(entrySize(entry))}</strong></div>
    </section>${entry.children?.length ? itemRows(entry.children, false, true) : ""}</div>`;
  }
  if (isCache) {
    const total = size(snapshot.categories.articleCache);
    const approximate = articles.some((article) => article.sizeBasis === "estimated");
    return `${header}<div class="storage-layout article-cache-catalog">
      <section class="card storage-totals"><div><h2>${escape(t("storage.cache.usage"))}</h2>
        <strong>${escape(approximate ? t("storage.size.estimated", {size: total}) : total)}</strong></div></section>
      ${articles.length ? `<div class="storage-columns">${articles.map((article) => `<article class="card article-cache-card">
        <header class="article-cache-usage"><h2>${escape(name(article))}</h2><strong>${escape(entrySize(article))}</strong></header>
        <dl>${(article.children ?? []).map((part) => `<div class="article-cache-usage">
          <dt>${escape(name(part))}</dt><dd>${escape(entrySize(part))}</dd></div>`).join("")}</dl>
        <button type="button" class="article-cache-manage" data-action="storage-detail" data-entry="${escape(article.id)}"
          data-study-focus="${escape(storageOpener({page: "detail", entry: article.id}))}"
          aria-label="${escape(t("storage.manage_named", {name: name(article)}))}">${escape(t("common.manage"))}${tools.icon("chevron")}</button>
      </article>`).join("")}</div>` : `<p class="card storage-empty">${escape(t("storage.empty"))}</p>`}
      ${actions()}</div>`;
  }
  if (isResource) {
    const packs = installed.filter((item) => item.category === "languagePack");
    const modelsAndVoices = installed.filter((item) => item.category !== "languagePack");
    const installedModelTitles = new Set(modelsAndVoices.map((item) => item.title ?? ""));
    const activeDl = modelHub?.activeDownload ?? undefined;
    const dlRunning = activeDl?.stage === "downloading" || activeDl?.stage === "verifying";
    const pct = activeDl && activeDl.totalBytes > 0
      ? Math.min(100, Math.round((activeDl.downloadedBytes / activeDl.totalBytes) * 100))
      : 0;
    const hubSection = modelHub?.models?.length ? `<section class="storage-group model-hub-section">
      <div class="storage-group-heading">
        <h2>${escape(t("resources.hub.title"))}</h2>
        <div class="hub-source-switch" role="group" aria-label="${escape(t("resources.hub.source"))}">
          ${modelHub.sources.map((src) => button(`hub-source-${src}`, t(`resources.hub.source_${src}`),
            `class="surface-button${modelHubSource === src ? " active-source" : ""}" aria-pressed="${modelHubSource === src}"${dlRunning ? " disabled" : ""}`)).join("")}
        </div>
      </div>
      ${activeDl ? `<div class="card model-download-banner" role="status">
        <div class="model-download-head">
          <strong>${escape(activeDl.title)}</strong>
          <span>${escape(
            activeDl.stage === "downloading"
              ? `${t("resources.hub.downloading")} ${size(activeDl.downloadedBytes)}${activeDl.totalBytes > 0 ? ` / ${size(activeDl.totalBytes)} (${pct}%)` : ""}`
              : activeDl.stage === "verifying" ? t("resources.hub.verifying")
              : activeDl.stage === "completed" ? t("resources.hub.completed")
              : activeDl.stage === "failed" ? `${t("resources.hub.failed")}${activeDl.error ? `: ${activeDl.error}` : ""}`
              : t("common.cancel")
          )}</span>
        </div>
        ${dlRunning ? `<progress value="${pct}" max="100"></progress>
          <div class="settings-actions">${button("hub-download-cancel", t("common.cancel"), 'class="surface-button"')}</div>` : ""}
      </div>` : ""}
      <ul class="storage-rows resource-catalog-items">${modelHub.models.map((model) => {
        const isInstalled = installedModelTitles.has(model.title);
        const isDownloading = dlRunning && activeDl?.modelId === model.id;
        return `<li class="card"><div><strong class="resource-name">${escape(model.title)}</strong>
          <span>${escape(t(model.descriptionKey))}</span>
          <span>${escape(t("resources.size.published", {size: size(model.sizeBytes)}))}</span></div>
          <div class="resource-status">
            ${isInstalled ? `<span class="resource-install-status">${tools.icon("check")}${escape(t("resources.installed"))}</span>` : ""}
            ${modelHub.canDownload ? button("hub-download-start", t(isDownloading ? "resources.hub.downloading" : "resources.hub.download"),
              `class="surface-button" data-model-id="${escape(model.id)}" ${dlRunning ? "disabled" : ""}`) : ""}
          </div></li>`;
      }).join("")}</ul>
      <p class="hub-runner-note">${escape(t(modelHub.runnerConfigured ? "resources.hub.runner_ready" : "resources.hub.runner_missing"))}</p>
    </section>` : "";
    return `${header}<div class="storage-columns">
      <div class="storage-layout">
        <section class="storage-group"><h2>${escape(t("resources.language_packs"))}</h2>
          ${packs.length ? itemRows(packs, true, false) : `<p class="card storage-empty">${escape(t("resources.no_packs_loaded"))}</p>`}
        </section>
        ${tools.compact ? "" : `<section class="card resource-storage-summary">
          <div><h2>${escape(t("storage.title"))}</h2><strong>${escape(size(snapshot.totalBytes))}</strong></div>
          ${storageButton("storage.view_details")}</section>`}
      </div>
      <div class="storage-layout">
        ${group("resources.models_and_voices", modelsAndVoices)}
        ${hubSection}
      </div>
    </div>${attributions}`;
  }
  if (!isOverview) return header;
  const total = size(snapshot.totalBytes);
  const other = snapshot.entries.find((item) => item.category === "otherLocalData");
  return `${header}<div class="storage-layout">
    <section class="card storage-totals"><div><h2>${escape(t("storage.used_by_app"))}</h2><strong>${escape(total)}</strong></div>
      <div class="storage-bar" aria-hidden="true">${categories.filter(([key]) => snapshot.categories[key] > 0).map(([key, , color]) =>
        `<span style="background:${color};flex-grow:${snapshot.categories[key]};"></span>`).join("")}</div>
      <dl class="storage-legend">${categories.map(([id, label, color]) =>
        `<div><dt><span aria-hidden="true" style="background:${color}"></span>${escape(t(label))}</dt>
          <dd>${escape(size(snapshot.categories[id]))}</dd></div>`).join("")}</dl>
    </section>
    <div class="storage-columns">
      ${overviewGroup("storage.installed_resources", installed)}
      <div class="storage-layout">${overviewGroup("storage.cache.title", articles,
        button("storage-cache", t("common.manage"),
          `class="surface-button" data-study-focus="storage-cache" aria-label="${escape(t("storage.cache.manage_articles"))}"`))}
        ${other ? overviewRows([other]) : ""}
      </div>
    </div>
  </div>`;
}

function resourceSummary(tools: ViewTools, label: string, amount: string, installed?: boolean) {
  const {t, escape, icon} = tools;
  return `<section class="card storage-totals resource-summary">
    <div><h2>${escape(t(label))}</h2>${installed ? `<span class="resource-install-status">${icon("check")}${escape(t("resources.installed"))}</span>` : ""}</div>
    <strong>${escape(amount)}</strong>
  </section>`;
}

function runtimeDetail(entry: StorageEntry, tools: ViewTools,
  resourceAction: string, state: ReleaseStatus | undefined, canManageModels: boolean) {
  const {t, escape, button, icon, locale} = tools;
  const detail = entry.details!;
  const size = (bytes: number) => formatSize(bytes, locale);
  const language = (tag: string) => t(`language.name.${tag === "zh-CN" ? "zh" : tag}`);
  const row = (label: string, value: string) => `<div><dt>${escape(label)}</dt><dd>${escape(value)}</dd></div>`;
  const voiceRow = (tag: string, canPreview: boolean, count?: number) => {
    const name = escape(language(tag));
    const preview = escape(t("a11y.preview_voice", {language: language(tag)}));
    return `<div class="resource-recording">
      <div><strong>${name}</strong>${count === undefined ? "" : `<p>${escape(t("resources.clip_count", {count}))}</p>`}</div>
      ${canPreview ? `<button type="button" data-action="storage-voice-preview"
        data-language="${escape(tag)}" data-study-focus="storage-voice-preview:${escape(tag)}"
        aria-label="${preview}" data-tooltip="${preview}" class="icon-button speaker">${icon("volume")}</button>` : ""}
      </div>`;
  };
  let rows: string;
  let action = "";
  let status = "";
  let preview = "";
  if (detail.kind === "languageModel") {
    rows = row(t("resources.purpose"), t("resources.local_model_purpose"))
      + row(t("resources.model_runtime"), detail.runtime)
      + (detail.source ? row(t("resources.model_source"), t(`resources.model_source_${detail.source}`)) : "")
      + (entry.children ?? []).map((part) => row(t(part.labelKey!), size(part.sizeBytes))).join("");
  } else if (detail.kind === "translation" || detail.kind === "dedicatedTranslation") {
    const managed = detail.kind === "dedicatedTranslation" && !!detail.direction;
    rows = Object.entries(detail.directions).map(([source, targets]) => {
      const translated = targets.map(language).join(locale === "en" ? ", " : "、");
      return managed ? row(t("resources.translation_source_language"), language(source))
        + row(t("resources.translation_target_language"), translated) : row(language(source), translated);
    }).join("");
    if (detail.kind === "translation") {
      action = button("storage-detail", t("resources.shared_model"), `class="surface-button" data-entry="${escape(detail.modelEntry)}" data-study-focus="${escape(storageOpener({page: "detail", entry: detail.modelEntry}))}"`);
    } else {
      rows = row(t("resources.model_runtime"), detail.runtime) + rows;
      if (detail.runnerConfigured === false) status = `<p>${escape(t("resources.translation_runner_required"))}</p>`;
    }
  } else if (detail.kind === "recordings") {
    rows = row(t("resources.voice_type"), t("resources.recorded_voice"))
      + row(t("resources.language_pack"), t("resources.release_name", {name: detail.packId, revision: detail.revision}));
    const recordings = detail.languages.map(({tag, clipCount, canPreview}) => voiceRow(tag, canPreview, clipCount)).join("");
    action = recordings + button("storage-detail", t("resources.manage_owner_pack"),
      `class="surface-button" data-entry="${escape(detail.releaseEntry)}" data-study-focus="${escape(storageOpener({page: "detail", entry: detail.releaseEntry}))}"`);
  } else if (detail.kind === "neuralSpeech") {
    rows = row(t("resources.voice_type"), t("resources.neural_voice"))
      + row(t("resources.voice_engine"), detail.provider);
    preview = voiceRow(detail.language, detail.runnerConfigured);
    if (!detail.runnerConfigured) status = `<p>${escape(t("resources.speech_runner_required"))}</p>`;
  } else {
    rows = row(t("resources.voice_engine"), detail.provider);
    action = detail.languages.map((tag) => voiceRow(tag, true)).join("");
  }
  const managedType = detail.kind === "languageModel" || detail.kind === "dedicatedTranslation" || detail.kind === "neuralSpeech";
  if (managedType) {
    action = resourceAction;
    const release = entry.modelRelease;
    if (release) {
      const activity = releaseActivity(release, t);
      if (activity.length) status += `<p class="resource-release-status">${escape(activity.join(" · "))}</p>`;
    }
    if (release && canManageModels) {
      const busy = state?.id === entry.id && state.busy;
      const attrs = `class="surface-button" data-release="${escape(entry.id)}"`;
      const disabled = busy ? "disabled" : "";
      if (release.canSelect) {
        action += release.selected ? button("resource-deactivate", t("resources.model_stop_using"), `${attrs} ${disabled}`)
          : button("resource-select", t("resources.release_use"), `${attrs} ${disabled}`);
      }
      if (release.restartRequired) {
        action += button("resource-restart", t("resources.model_restart_app"), `${attrs} ${disabled}`);
      }
      if (release.selected || release.running) {
        status += `<p>${escape(t(release.selected ? "resources.model_remove_selected" : "resources.release_remove_running"))}</p>`;
      }
      action += button("resource-remove", t("resources.uninstall"),
        `class="surface-button cache-danger" data-release="${escape(entry.id)}" ${busy || !release.canRemove ? "disabled" : ""}`);
      if (state?.id === entry.id && state.error) status += `<p role="alert">${escape(t(state.error))}</p>`;
    }
  }
  const bytes = detail.kind === "translation" ? t("resources.shared_disk_bytes", {size: size(detail.sharedBytes)})
    : detail.kind === "systemSpeech" ? size(entry.sizeBytes) : t("resources.size.occupied", {size: size(entry.sizeBytes)});
  const label = detail.kind === "translation" ? "resources.sentence_translation"
    : detail.kind === "systemSpeech" ? "storage.used_by_app"
    : detail.kind === "languageModel" ? "resources.local_language_model"
    : detail.kind === "dedicatedTranslation" ? "resources.translation_model" : "resources.voice_pack";
  const inlineActions = action && !managedType
    ? `<div class="runtime-details-actions${detail.kind === "systemSpeech" ? " system-voice-previews" : ""}">${action}</div>` : "";
  return `<div class="storage-layout runtime-details">
    ${resourceSummary(tools, label, bytes, detail.kind !== "translation" && detail.kind !== "systemSpeech" &&
      (detail.kind !== "dedicatedTranslation" || !!entry.modelRelease))}
    <section class="card transfer-card">
      ${detail.kind === "translation" || detail.kind === "dedicatedTranslation" ? `<h2>${escape(t("resources.translation_directions"))}</h2>` : ""}
      <dl class="transfer-rows">${rows}</dl>
      ${preview}
      ${status}
      ${inlineActions}
    </section>
    ${managedType && action ? `<div class="resource-detail-actions">${action}</div>` : ""}</div>`;
}

function languagePackName(language: string, t: ViewTools["t"], packKind?: "language" | "corpus") {
  const key = packKind === "corpus" ? "resources.name.corpus_pack" : "resources.name.language_pack";
  return t(key, {language: t(`language.name.${language === "zh-CN" ? "zh" : language}`)});
}

function releaseName(entry: StorageEntry, t: ViewTools["t"]) {
  const name = entry.packLanguage ? languagePackName(entry.packLanguage, t, entry.release?.packKind) : entry.release!.packId;
  return t("resources.release_name", {name, revision: entry.release!.revision});
}

function releaseActivity({running, selected}: {running: boolean; selected: boolean}, t: ViewTools["t"]) {
  return [...(running ? [t("resources.release_running")] : []),
    ...(selected ? [t("resources.release_selected")] : [])];
}

function packReleaseLabels(release: NonNullable<StorageEntry["release"]>, t: ViewTools["t"]) {
  return [t(`resources.release_${release.origin}`), ...releaseActivity(release, t)];
}

function releaseLabels(release: NonNullable<StorageEntry["release"]>, t: ViewTools["t"]) {
  return packReleaseLabels(release, t).join(" · ");
}

function modelStatus(release: NonNullable<StorageEntry["modelRelease"]>, t: ViewTools["t"]) {
  return t(release.running ? "resources.release_running" : "resources.release_selected");
}

function releaseDetail(entry: StorageEntry, tools: ViewTools, update: string, state?: ReleaseStatus) {
  const {t, escape, button, locale} = tools;
  const release = entry.release!;
  const busy = state?.id === entry.id && state.busy;
  const note = release.origin === "installed" && (release.running || release.selected)
    ? release.selected ? "resources.release_remove_selected" : "resources.release_remove_running"
    : release.origin === "override" ? "resources.release_override_note" : undefined;
  const separator = locale === "en" ? ", " : "、";
  const languages = release.languages.map((tag) => t(`language.name.${tag === "zh-CN" ? "zh" : tag}`)).join(separator);
  const contents = release.contents ?? [];
  const data = `data-release="${escape(entry.id)}"`;
  const actions = update +
      (release.canSelect && (!release.selected || release.running) ? button("resource-select", t(release.origin === "bundled" ? "resources.release_use_bundled" : "resources.release_use"), `class="surface-button" ${data} ${busy ? "disabled" : ""}`) : "") +
      (release.canSelect && release.selected && !release.running ? button("resource-restart", t("resource_import.restart"), `class="primary" ${data} ${busy ? "disabled" : ""}`) : "") +
      (release.origin === "installed" ? button("resource-remove", t("resources.uninstall"), `class="surface-button cache-danger" ${data} ${busy || !release.canRemove ? "disabled" : ""}`) : "");
  const occupied = t("resources.size.occupied", {size: formatSize(release.installedBytes, locale)});
  return `<div class="storage-layout runtime-details resource-release" aria-busy="${busy || false}">
      ${resourceSummary(tools, "resources.language_pack", occupied, true)}
      <section class="card transfer-card">
        <p class="resource-release-status resource-detail-list">
          ${packReleaseLabels(release, t).map(status => `<span>${escape(status)}</span>`).join("")}
        </p>
        <dl class="transfer-rows">
          <div><dt>${escape(t("resources.applicable_language"))}</dt><dd>${escape(languages)}</dd></div>
          ${contents.length ? `<div><dt>${escape(t("resources.contents"))}</dt><dd class="resource-detail-list">
            ${contents.map((kind, index) => `<span>${escape(t(`resources.contents.${kind}`) +
              (index + 1 === contents.length ? "" : separator))}</span>`).join("")}</dd></div>` : ""}
        </dl>
        ${note ? `<p>${escape(t(note))}</p>` : ""}
        ${state?.id === entry.id && state.error ? `<p class="cache-danger" role="alert">${escape(t(state.error))}</p>` : ""}
      </section>
      ${actions ? `<div class="resource-detail-actions">${actions}</div>` : ""}
  </div>`;
}

export function releaseRemovalDialog(state: ReleaseRemoval, tools: ViewTools) {
  const {t, escape, button, locale} = tools;
  const model = state.entry.modelRelease;
  return `<dialog class="cache-dialog" data-resource-remove-confirm aria-labelledby="resource-remove-title">
    <h2 id="resource-remove-title">${escape(t("resources.uninstall_title"))}</h2>
    <strong>${escape(model?.title ?? releaseName(state.entry, t))}</strong>
    <dl class="transfer-rows">
      <div><dt>${escape(t("resources.installed_size"))}</dt><dd>${escape(formatSize(model?.installedBytes ?? state.entry.release!.installedBytes, locale))}</dd></div>
      <div><dt>${escape(t("resources.study_records"))}</dt><dd>${escape(t("common.retained"))}</dd></div>
    </dl>
    ${state.error ? `<p role="alert" class="cache-danger">${escape(t(state.error))}</p>` : ""}
    <div class="settings-actions"><button type="button" class="surface-button" data-action="resource-remove-cancel" autofocus ${state.busy ? "disabled" : ""}>${escape(t("common.cancel"))}</button>
    ${button("resource-remove-confirm", t("resources.uninstall"), `class="primary cache-danger-primary" ${state.busy ? "disabled" : ""}`)}</div></dialog>`;
}

export function cleanupDialog(state: CacheCleanup, tools: ViewTools) {
  const {t, escape, button, locale} = tools;
  const clear = state.tier === "clear";
  const description = clear ? "storage.cache.clear_description" : "storage.cache.trim_description";
  return `<dialog class="cache-dialog" data-cache-confirm aria-labelledby="cache-confirm-title">
    <h2 id="cache-confirm-title">${escape(t(clear ? "storage.cache.clear_analysis" : "storage.cache.trim"))}</h2>
    <strong>${escape(state.title)}</strong><p>${escape(t(description))}</p>
    ${state.estimate ? `<p class="cache-estimate"><span>${escape(t("storage.cache.estimated_reclaimed"))}</span>
      <strong>${escape(formatSize(state.estimate.bytes, locale))}</strong></p>` : `<p role="status">${escape(t("draft.loading"))}</p>`}
    ${state.error ? `<p role="alert" class="cache-danger">${escape(t(state.error))}</p>` : ""}
    <div class="settings-actions"><button type="button" class="surface-button" data-action="cache-cancel" autofocus ${state.busy ? "disabled" : ""}>${escape(t("common.cancel"))}</button>
    ${button("cache-confirm", t(clear ? "common.clear" : "storage.cache.trim_action"), `class="primary ${clear ? "cache-danger-primary" : ""}" ${state.busy || !state.estimate ? "disabled" : ""}`)}</div>
    </dialog>`;
}

function renderRebuild(entry: StorageEntry, state: CacheRebuild, tools: ViewTools) {
  const {t, escape, button} = tools;
  const result = state.progress;
  const sentences = result?.sentenceProgress;
  const overviewPrepared = result?.summary ? 1 + Object.keys(result.summary.translations).length : 0;
  const sentenceCounts = sentences && sentences.total > 0 ? sentences : undefined;
  const current = sentenceCounts?.prepared ?? overviewPrepared;
  const total = sentenceCounts?.total ?? state.overviewTotal;
  const progress = t(sentenceCounts ? "storage.cache.prepared_sentences" : "storage.cache.prepared_outputs", {current, total});
  const pending = state.busy || result?.state === "pending";
  const done = result?.state === "ready" || result?.state === "partial";
  const status = pending ? "storage.cache.analyzing_selected_portion"
    : result?.state === "partial" ? "storage.cache.rebuild_partial"
    : done ? "storage.cache.rebuild_ready" : "storage.cache.rebuild_unavailable";
  const incomplete = !pending && sentenceCounts ? sentenceCounts.processed - sentenceCounts.prepared : 0;
  const targetName = ({start, end}: AnalysisRebuildTarget) => start === null || end === null
    ? t("storage.cache.whole_article") : tools.portionRangeLabel({start, end});
  return `<section class="card storage-totals cache-rebuild"><h2>${escape(entry.title ?? state.articleId)}</h2>
    ${state.targets?.length ? `<label class="select-control"><span>${escape(t("storage.cache.range"))}</span><select id="cache-rebuild-range" ${result || pending ? "disabled" : ""}>
      ${state.targets.map((target, index) => `<option value="${index}" ${index === state.selected ? "selected" : ""}>${escape(targetName(target))}</option>`).join("")}</select></label>` : ""}
    ${pending || result ? `<div role="status">${escape(t(status))}</div>
      <progress value="${current}" max="${total}" aria-label="${escape(progress)}"></progress>
      <p>${escape(progress)}</p>
      ${incomplete > 0 ? `<p>${escape(t("storage.cache.incomplete_sentences", {count: incomplete}))}</p>` : ""}`
      : !state.targets?.length && !state.error ? `<p role="status">${escape(t(state.targets ? "storage.cache.no_rebuild_target" : "draft.loading"))}</p>` : ""}
    ${state.error ? `<p role="alert" class="cache-danger">${escape(t(state.error))}</p>` : ""}
    <div class="settings-actions">${button("cache-leave-rebuild", t(pending ? "storage.cache.cancel_analysis" : done ? "common.done" : "common.back"), 'class="surface-button"')}
    ${!pending && !done && state.targets?.length ? button("cache-start-rebuild", t("storage.cache.reanalyze"), 'class="primary"') : ""}</div></section>`;
}
