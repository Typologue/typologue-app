import type {ImportedResource, ModelKind, ResourceImportProgress, ResourcePreview} from "./bridge";
import type {PendingResourceImport} from "./resource-recovery";
import {formatSize, sizeRange} from "./storage";

export interface ResourceTransfer {
  picker?: {expectedPackId?: string; variant?: string};
  origin?: {scroll: number; keyboard: boolean; focusKey?: string};
  preview?: ResourcePreview;
  pending?: PendingResourceImport;
  progress?: ResourceImportProgress;
  installed?: ImportedResource;
  alreadyRunning?: boolean;
  busy: boolean;
  canceling?: boolean;
  failed: boolean;
  deleteOriginal: boolean;
  modelKind?: ModelKind;
}

interface Tools {
  t: (key: string, values?: Record<string, string | number>) => string;
  escape: (value: string | number) => string;
  button: (action: string, text: string, attributes?: string) => string;
  back: (action?: string) => string;
  icon: (name: string) => string;
  locale: string;
}

export function canCancelResourceBuild({preview, busy, installed, canceling, progress}: ResourceTransfer) {
  return busy && !installed && !canceling && preview !== undefined && progress?.canCancel !== false;
}

function progressStatus(transfer: ResourceTransfer) {
  if (transfer.canceling) return "resource_import.canceling";
  switch (transfer.progress?.stage) {
    case "verifying": return "resource_import.verifying_installation";
    case "publishing": return "resource_import.publishing";
    case "removingOriginal": return transfer.preview?.originalRemoval === "delete"
      ? "resource_import.deleting_original" : "resource_import.removing_original";
    default: return transfer.preview && "buildsDatabase" in transfer.preview && transfer.preview.buildsDatabase
      ? "resource_import.building_database" : "resource_import.importing_content";
  }
}

export function updateResourceProgress(root: HTMLElement, transfer: ResourceTransfer, t: Tools["t"], locale: string) {
  const bar = root.querySelector<HTMLProgressElement>("[data-resource-progress]");
  if (!bar) return;
  const status = root.querySelector<HTMLElement>("[data-resource-progress-status]")!;
  const percent = root.querySelector<HTMLElement>("[data-resource-progress-percent]")!;
  const label = t(progressStatus(transfer));
  if (status.textContent !== label) status.textContent = label;
  bar.setAttribute("aria-label", label);
  const progress = transfer.progress;
  if (progress?.stage === "staging" && progress.totalBytes > 0 && !transfer.canceling) {
    const value = Math.floor(100 * progress.bytesRead / progress.totalBytes);
    bar.value = value;
    percent.textContent = new Intl.NumberFormat(locale, {style: "percent"}).format(value / 100);
    percent.hidden = false;
  } else {
    bar.removeAttribute("value");
    percent.hidden = true;
  }
  for (const button of root.querySelectorAll<HTMLButtonElement>('[data-action="resource-cancel-build"]')) {
    button.disabled = !canCancelResourceBuild(transfer);
  }
}

export function renderResourceTransfer(transfer: ResourceTransfer, {t, escape, button, back, icon, locale}: Tools) {
  const {preview, installed, busy, canceling, failed, deleteOriginal} = transfer;
  const locked = busy || canceling === true;
  if (preview && !installed && locked) {
    const label = escape(t(progressStatus(transfer)));
    const name = "title" in preview ? preview.title : `${preview.packId} ${preview.revision}`;
    return `<header class="page-header"><div class="title-line">${back("resource-cancel-build")}<h1>${escape(t("resource_import.in_progress"))}</h1></div></header>
      <section class="card transfer-card resource-progress-card">
        <h2>${escape(name)}</h2>
        <div class="resource-progress-label"><span role="status" data-resource-progress-status>${label}</span><span data-resource-progress-percent hidden></span></div>
        <progress aria-label="${label}" max="100" data-resource-progress></progress>
        <p class="resource-progress-file">${escape(preview.filename)}</p>
      </section>
      <div class="resource-progress-actions">${button("resource-cancel-build", t("resource_import.cancel"), `class="surface-button" ${canCancelResourceBuild(transfer) ? "" : "disabled"}`)}</div>`;
  }
  const identity = installed ?? preview;
  const source = preview ?? transfer.pending;
  const kind = identity?.kind ?? transfer.modelKind;
  const model = kind !== undefined && kind !== "languagePack";
  const executable = kind === "languageModel" && preview && "title" in preview && preview.includesExecutable !== false;
  const direction = identity && "direction" in identity && identity.direction;
  const languages = direction && direction.match(/^(zh-CN|en|ja|ko)-(zh-CN|en|ja|ko)$/);
  const voiceLanguage = identity && "language" in identity && identity.language;
  const languageName = (tag: string) => t(`language.name.${tag === "zh-CN" ? "zh" : tag}`);
  const heading = installed ? "resource_import.complete" : "resource_import.title";
  const amount = (bytes: number) => formatSize(bytes, locale);
  const pack = preview && "packId" in preview ? preview : undefined;
  const min = pack?.estimatedInstalledMinBytes;
  const peak = installed ? undefined : pack?.estimatedPeakAdditionalBytes;
  const size = installed ? amount(installed.installedBytes) : preview && min !== undefined
    ? t("resource_import.estimated_size_range", sizeRange(min, preview.estimatedInstalledBytes))
    : preview && amount(preview.estimatedInstalledBytes);
  const status = preview ? "resource_import.in_progress" : kind === "translationModel" ? "resource_import.translation_verifying"
    : kind === "speechModel" ? "resource_import.speech_verifying"
    : model ? "resource_import.model_verifying" : "resource_import.verifying";
  const originalStatus = installed && t(installed.sourceOutcome === "trashed" ? "resource_import.original_trashed"
    : installed.sourceOutcome === "deleted" ? "resource_import.original_deleted"
    : installed.sourceOutcome === "unconfirmed" ? "resource_import.original_removal_unconfirmed"
    : "resource_import.original_retained");
  const restart = installed?.restartRequired && !transfer.alreadyRunning;
  return `<header class="page-header"><div class="title-line">${locked ? "" : back()}<h1>${escape(t(heading))}</h1></div></header>
    <div class="resource-transfer-layout" aria-busy="${locked}">
    <section class="card transfer-card">
      ${identity && source ? `<h2 class="resource-transfer-name">${installed ? icon("check") : ""}
        <span>${"title" in identity ? escape(identity.title) :
          `${escape(identity.packId)} <span class="resource-revision">${escape(identity.revision)}</span>`}</span></h2>
        ${installed ? "" : `<p class="resource-transfer-filename">${escape(source.filename)}</p>`}
        <dl class="transfer-rows">
          ${languages ? `<div><dt>${escape(t("resources.translation_directions"))}</dt><dd>${escape(languageName(languages[1]))} → ${escape(languageName(languages[2]))}</dd></div>` : ""}
          ${voiceLanguage ? `<div><dt>${escape(t("language.learning_language"))}</dt><dd>${escape(languageName(voiceLanguage))}</dd></div>` : ""}
          ${installed ? "" : `<div><dt>${escape(t(kind === "translationModel" ? "resource_import.translation_source_size"
            : kind === "languageModel" ? "resource_import.model_source_size" : "resource_import.source_size"))}</dt><dd>${escape(amount(source.sourceBytes))}</dd></div>`}
          <div><dt>${escape(t(installed ? "resource_import.actual_installed_size" : "resource_import.estimated_installed"))}</dt>
            <dd>${escape(size ?? "")}</dd></div>
          ${peak !== undefined ? `<div><dt>${escape(t("resource_import.estimated_peak_space"))}</dt><dd>${escape(amount(peak))}</dd></div>` : ""}
          ${originalStatus ? `<div><dt>${escape(t("resource_import.original_file"))}</dt><dd role="status">${escape(originalStatus)}</dd></div>` : ""}
        </dl>
        ${"runnerConfigured" in identity && identity.runnerConfigured === false ? `<p>${escape(t(kind === "speechModel" ? "resources.speech_runner_required" : "resources.translation_runner_required"))}</p>` : ""}
        ${installed?.sourceOutcome === "retained" ? `<p role="status">${escape(t("resource_import.original_removal_failed"))}</p>` : ""}
        ${executable ? `<p>${escape(t("resource_import.model_executable"))}</p>` : ""}
      ` : ""}
      ${failed && !canceling ? `<p role="alert">${escape(t(kind === "translationModel" ? "resource_import.translation_failed"
        : kind === "speechModel" ? "resource_import.speech_failed" : model ? "resource_import.model_failed" : "resource_import.failed"))}</p>` : ""}
      ${locked ? `<p role="status">${escape(t(status))}</p>` : ""}
    </section>
      ${!installed && preview ? `<label class="card setting-toggle resource-transfer-delete"><span>${escape(t(preview.originalRemoval === "delete" ? "resource_import.delete_original_permanently" : "resource_import.delete_original"))}</span>
        <input id="resource-delete-original" type="checkbox" role="switch" ${deleteOriginal ? "checked" : ""} ${!preview.canDeleteOriginal || locked ? "disabled" : ""}></label>` : ""}
      <div class="resource-transfer-actions">
        ${button("resource-cancel", t(installed ? "common.done" : "common.cancel"),
          `class="${installed && !restart ? "primary" : "surface-button"}" ${locked ? "disabled" : ""}`)}
        ${restart ? button("resource-activate", t(kind === "speechModel" ? "resource_import.speech_restart"
          : model ? "resource_import.model_restart" : "resource_import.restart"), `class="primary" ${locked ? "disabled" : ""}`) : preview && !installed
          ? button("resource-install", t("common.import"), `class="primary" ${locked ? "disabled" : ""}`)
          : failed && !locked && transfer.picker ? button("resource-pick-again", t("resource_import.choose_file"), 'class="primary"') : ""}
      </div>
    </div>`;
}
