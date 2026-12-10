import {engine, type BackupPreview, type PortablePreferences, type RestoredPreferences, type StudyExport} from "./bridge";

const sizeLimit = 64 * 1024 * 1024;
const nextIcon = '<svg aria-hidden="true" viewBox="0 0 24 24" width="18" height="18" fill="currentColor"><path d="m10 6-1.41 1.41L13.17 12l-4.58 4.59L10 18l6-6z"/></svg>';

interface Actions {
  translate(key: string): string;
  preferences(): PortablePreferences;
  nativeSave(): boolean;
  nativeOpen(): boolean;
  restored(value: RestoredPreferences): Promise<void>;
  back(): void;
}

export class BackupPage {
  private container: HTMLElement | undefined;
  private staged: BackupPreview | undefined;
  private operation: "validate" | "restore" | "save" | undefined;
  private message = "";
  private failed = false;
  private closed = false;

  constructor(private readonly actions: Actions) {}

  mount(container: HTMLElement) {
    this.container = container;
    this.render();
  }

  dispose() {
    this.closed = true;
    if (this.staged && this.operation !== "restore") this.cancel(this.staged.token);
  }

  private render() {
    if (!this.container || this.closed) return;
    // Catalog messages are shipped with the application. Filenames are inserted as text below.
    const t = this.actions.translate;
    const busy = this.operation !== undefined;
    this.container.innerHTML = `<header class="page-header"><div class="title-line">
      <button type="button" class="icon-button" data-backup="back" data-study-focus="backup-back" aria-label="${t("common.back")}" title="${t("common.back")}">
        <svg aria-hidden="true" viewBox="0 0 24 24" width="22" height="22" fill="currentColor"><path d="M20 11H7.83l5.59-5.59L12 4l-8 8 8 8 1.42-1.41L7.83 13H20z"/></svg>
      </button><h1>${t("settings.backup_restore")}</h1></div></header>
      <div class="card backup-actions">
        <button type="button" data-backup="export" ${busy ? "disabled" : ""}>${t("settings.backup.export")} <span>ZIP ${nextIcon}</span></button>
        <button type="button" data-backup="pick" ${busy ? "disabled" : ""}>${t("settings.backup.restore")} <span>ZIP ${nextIcon}</span></button>
        <button type="button" data-backup="mistakes" ${busy ? "disabled" : ""}>${t("settings.backup.export_mistakes")} <span>CSV ${nextIcon}</span></button>
      </div>
      ${this.message && !this.staged ? `<p class="backup-status" role="${this.failed ? "alert" : "status"}">${t(this.message)}</p>` : ""}
      ${this.staged ? `<dialog class="backup-confirm" aria-labelledby="backup-confirm-title" aria-describedby="backup-replacement">
        <h2 id="backup-confirm-title">${t("settings.backup.restore")}</h2>
        <p class="backup-filename"></p><dl>
          <dt>${t("settings.backup.validation")}</dt><dd>${t("common.validation_passed")}</dd>
          <dt>${t("settings.backup.local_data")}</dt><dd id="backup-replacement">${t("settings.backup.replaces_local_data")}</dd>
        </dl>
        ${this.message ? `<p role="${this.failed ? "alert" : "status"}">${t(this.message)}</p>` : ""}
        <div class="settings-actions">
          <button type="button" class="surface-button" autofocus data-backup="cancel" ${busy ? "disabled" : ""}>${t("common.cancel")}</button>
          <button type="button" class="primary backup-danger" data-backup="restore" ${busy ? "disabled" : ""}>${t("settings.backup.restore")}</button>
        </div></dialog>` : ""}`;
    for (const button of this.container.querySelectorAll<HTMLButtonElement>("button[data-backup]")) {
      button.onclick = () => {
        switch (button.dataset.backup) {
          case "back": this.actions.back(); break;
          case "pick":
            if (this.actions.nativeOpen()) void this.prepareRestore(() => engine.chooseStudyBackup({
              title: t("settings.backup.restore"), open: t("files.choose"), cancel: t("common.cancel"),
            }));
            else void this.prepareRestore(() => this.chooseBrowserBackup());
            break;
          case "export": void this.save("backup"); break;
          case "mistakes": void this.save("mistakes"); break;
          case "cancel": this.closeConfirmation(); break;
          case "restore": void this.restore(); break;
        }
      };
    }
    const dialog = this.container.querySelector<HTMLDialogElement>("dialog");
    if (dialog && this.staged) {
      dialog.querySelector(".backup-filename")!.textContent = this.staged.filename;
      dialog.oncancel = (event) => {
        event.preventDefault();
        if (!this.operation) this.closeConfirmation();
      };
      dialog.showModal();
    }
  }

  private async chooseBrowserBackup() {
    const file = await new Promise<File | undefined>((resolve) => {
      const picker = document.createElement("input");
      picker.type = "file";
      picker.accept = ".zip,application/zip";
      picker.addEventListener("change", () => resolve(picker.files?.[0]), {once: true});
      picker.addEventListener("cancel", () => resolve(undefined), {once: true});
      picker.click();
    });
    if (!file || this.closed) return null;
    if (file.size > sizeLimit || !file.name.toLowerCase().endsWith(".zip")) {
      throw new Error("Invalid backup file");
    }
    const url = await new Promise<string>((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(reader.result as string);
      reader.onerror = () => reject(reader.error);
      reader.onabort = () => reject(new Error("Backup file read cancelled"));
      reader.readAsDataURL(file);
    });
    return this.closed ? null : engine.stageBackup(file.name, url.slice(url.indexOf(",") + 1));
  }

  private async prepareRestore(load: () => Promise<BackupPreview | null>) {
    if (this.operation) return;
    const previous = {message: this.message, failed: this.failed};
    this.start("validate", "settings.backup.validating");
    try {
      const staged = await load();
      if (this.closed) {
        if (staged) this.cancel(staged.token);
      } else {
        this.staged = staged ?? undefined;
        this.finish(staged ? "" : previous.message, !staged && previous.failed);
      }
    } catch (error) {
      console.error(error);
      this.finish("settings.backup.invalid", true);
    } finally {
      if (!this.staged) this.focus("pick");
    }
  }

  private closeConfirmation() {
    if (this.staged) this.cancel(this.staged.token);
    this.staged = undefined;
    this.finish("");
    this.focus("pick");
  }

  private cancel(token: string) {
    void engine.cancelBackup(token).catch(console.error);
  }

  private async restore() {
    if (!this.staged || this.operation) return;
    const token = this.staged.token;
    this.start("restore", "settings.backup.restoring");
    let result: RestoredPreferences;
    try {
      result = await engine.restoreBackup(token);
    } catch (error) {
      console.error(error);
      this.finish("settings.backup.restore_failed", true);
      return;
    }
    try {
      await this.actions.restored(result);
    } catch (error) {
      console.error(error);
    }
    this.staged = undefined;
    this.finish("settings.backup.restored");
    this.focus("pick");
  }

  private async save(kind: "backup" | "mistakes") {
    if (this.operation) return;
    const t = this.actions.translate;
    const request: StudyExport = kind === "backup" ? {kind, preferences: this.actions.preferences()} : {kind};
    this.start("save", "settings.backup.saving");
    try {
      if (this.actions.nativeSave()) {
        const saved = await engine.saveStudyExport(request, {
          title: t("files.save"), save: t("common.save"), cancel: t("common.cancel"),
        });
        this.finish(saved ? "settings.backup.saved" : "");
      } else {
        const file = await engine.exportStudy(request);
        if (this.closed) return;
        const decoded = atob(file.base64);
        const bytes = Uint8Array.from(decoded, (byte) => byte.charCodeAt(0));
        const blob = new Blob([bytes], {type: file.extension === "zip" ? "application/zip" : "text/csv"});
        const url = URL.createObjectURL(blob);
        const link = document.createElement("a");
        link.href = url;
        link.download = file.filename;
        document.body.append(link);
        link.click();
        link.remove();
        window.setTimeout(() => URL.revokeObjectURL(url), 5_000);
        this.finish("settings.backup.download_ready");
      }
    } catch (error) {
      console.error(error);
      this.finish("settings.backup.export_failed", true);
    } finally {
      const action = kind === "backup" ? "export" : "mistakes";
      this.focus(action);
    }
  }

  private focus(action: "pick" | "export" | "mistakes") {
    if (!this.closed) this.container?.querySelector<HTMLButtonElement>(`[data-backup="${action}"]`)?.focus({preventScroll: true});
  }

  private start(operation: "validate" | "restore" | "save", message: string) {
    this.operation = operation;
    this.message = message;
    this.failed = false;
    this.render();
  }

  private finish(message: string, failed = false) {
    this.operation = undefined;
    this.message = message;
    this.failed = failed;
    this.render();
  }
}
