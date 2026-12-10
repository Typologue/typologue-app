import {engine, type MistakeAnswer, type MistakeDrillWord, type MistakeSource, type Selection, type SourceContextLine} from "./bridge";
import {dialogueSpeaker} from "./reading";

interface Actions {
  t(key: string, values?: Record<string, string | number>): string;
  escape(value: string | number): string;
  icon(name: string): string;
  keyboard: boolean;
  back(keyboard: boolean): void;
}

interface SourcePreview {
  index: number;
  link: MistakeSource;
  scroll: number;
  lines?: SourceContextLine[] | null;
  failed?: boolean;
}

const nativeDialog = typeof globalThis.HTMLDialogElement?.prototype.showModal === "function";

export class MistakeDrill {
  private container: HTMLElement | undefined;
  private words: MistakeDrillWord[] = [];
  private index = 0;
  private correct = 0;
  private input = "";
  private answer: MistakeAnswer | undefined;
  private hint = false;
  private loaded = false;
  private busy = false;
  private failed = false;
  private closed = false;
  private source: SourcePreview | undefined;

  constructor(private track: string, private language: string, private selection: Selection | undefined, private actions: Actions) {}

  mount(container: HTMLElement) {
    const initial = !this.container;
    this.container = container;
    if (!this.loaded && !this.busy && !this.failed) void this.load(initial);
    else this.draw();
    if (initial && this.actions.keyboard) this.focusBack();
  }

  dispose() {
    this.closed = true;
    this.container = undefined;
  }

  private resetWord() {
    this.input = "";
    this.answer = undefined;
    this.hint = false;
    this.failed = false;
  }

  private focusBack() {
    this.container?.querySelector<HTMLButtonElement>('[data-mistake="back"]')?.focus({preventScroll: true});
  }

  private async load(initial = false) {
    this.resetWord();
    this.busy = true;
    this.draw();
    try {
      this.words = await engine.generateMistakeDrill(this.track, this.selection);
      this.index = this.correct = 0;
      this.loaded = true;
    } catch (error) {
      console.error(error);
      this.failed = true;
    } finally {
      this.busy = false;
      this.draw(!initial || !this.actions.keyboard);
    }
  }

  private async check() {
    if (this.busy || this.answer?.correct || !this.input.trim()) return;
    this.busy = true;
    this.failed = false;
    this.draw();
    try {
      this.answer = await engine.checkMistakeWord(this.words[this.index], this.input);
      if (this.answer.correct) this.correct++;
    } catch (error) {
      console.error(error);
      this.failed = true;
    } finally {
      this.busy = false;
      if (!this.source) this.draw(true);
    }
  }

  private advance() {
    this.index++;
    this.resetWord();
    this.draw(true);
  }

  private async openSource(index: number, link: MistakeSource) {
    if (this.source) return;
    const source: SourcePreview = {index, link, scroll: window.scrollY};
    this.source = source;
    this.draw();
    if (!nativeDialog) window.scrollTo(0, 0);
    try {
      source.lines = await engine.mistakeSource(link);
    } catch (error) {
      console.error(error);
      source.failed = true;
    } finally {
      if (this.source === source) this.updateSourceContent(source);
    }
  }

  private closeSource() {
    const source = this.source;
    if (!source) return;
    this.source = undefined;
    this.draw();
    window.scrollTo(0, source.scroll);
    this.container?.querySelector<HTMLButtonElement>(`[data-mistake="source"][data-index="${source.index}"]`)
      ?.focus({preventScroll: true});
  }

  private sourcePreview(source: SourcePreview) {
    const {escape, t} = this.actions;
    return `<h2 id="mistake-source-title" lang="${escape(this.language)}">${escape(source.link.title)}</h2>
      <div class="mistake-context"></div>
      <div class="settings-actions"><button type="button" class="surface-button" data-mistake="source-back"
        data-study-focus="mistake-source-back" autofocus>${escape(t("common.back"))}</button></div>`;
  }

  private updateSourceContent(source: SourcePreview) {
    const context = this.container?.querySelector<HTMLElement>(".mistake-context");
    if (!context) return;
    const {escape, t} = this.actions;
    const language = escape(this.language);
    const excerpt = `<p lang="${language}">${escape(source.link.excerpt)}</p>`;
    const lines = source.lines;
    context.innerHTML = source.failed ? `<p role="alert" class="error">${escape(t("draft.error"))}</p>${excerpt}` :
      lines === undefined ? `<p role="status">${escape(t("draft.loading"))}</p>` :
      lines ? lines.map((line, index) => {
        const name = dialogueSpeaker(line.speaker, escape, line.highlighted ? undefined : lines[index - 1]?.speaker);
        return `<p lang="${language}"${line.highlighted ? ' class="mistake-source-current" aria-current="true"' : ""}>${name}${escape(line.text)}</p>`;
      }).join("") :
        `<p role="status">${escape(t("favorites.source_unavailable"))}</p>${excerpt}`;
    const current = context.querySelector<HTMLElement>(".mistake-source-current");
    if (context.scrollHeight <= context.clientHeight) context.removeAttribute("tabindex");
    else {
      context.tabIndex = 0;
      if (current) {
        const bounds = context.getBoundingClientRect();
        const line = current.getBoundingClientRect();
        context.scrollTop += line.top - bounds.top - Math.max(0, context.clientHeight - line.height) / 2;
      }
    }
  }

  private draw(focus = false) {
    if (!this.container || this.closed) return;
    const {escape, t, icon} = this.actions;
    const keepBack = this.container.querySelector('[data-mistake="back"]') === document.activeElement;
    const label = (key: string, values?: Record<string, string | number>) => escape(t(key, values));
    const word = this.words[this.index];
    const complete = this.loaded && this.words.length > 0 && !word;
    const inactive = this.busy ? " disabled" : "";
    const status = this.failed ? `<p role="alert" class="error">${label("draft.error")}</p>` : "";
    const inputLabel = word?.inputProfile.mode === "japaneseIme" ? "mistakes.ime_answer" : "mistakes.answer";
    const drill = `<header class="page-header"><div class="title-line">
      <button type="button" data-mistake="back" data-study-focus="mistake-back" class="icon-button"
        aria-label="${label("common.back")}" title="${label("common.back")}">${icon("back")}</button>
      <h1>${label("mistakes.title")}</h1></div></header>${status}
      ${word ? `<section class="card mistake-card">
        <p class="reading">${label("mistakes.progress", {count: this.index + 1, total: this.words.length})}</p>
        <div class="personal-form" lang="${escape(this.language)}"><h2>${escape(word.word)}</h2>
          ${word.reading && word.reading !== word.word ? `<span class="reading">${escape(word.reading)}</span>` : ""}</div>
        <form class="mistake-form">
          <label for="mistake-answer">${label(inputLabel)}</label>
          <input id="mistake-answer" value="${escape(this.input)}" maxlength="512" autocomplete="off" autocapitalize="off" spellcheck="false"
            ${word.inputProfile.mode === "japaneseIme" ? 'lang="ja"' : ''}${this.busy || this.answer?.correct ? " readonly" : ""}>
          ${this.answer ? `<p role="status" class="${this.answer.correct ? "" : "error"}">${label(this.answer.correct ? "mistakes.correct" : "mistakes.try_again")}</p>` : ""}
          ${this.hint ? `<div class="personal-inputs">${this.answer?.expected.map((key) => `<kbd>${escape(key)}</kbd>`).join("")}</div>` : ""}
          <div class="mistake-actions">
          ${this.answer?.correct ? `<button type="button" data-mistake="next" class="primary">${label("mistakes.next")}</button>` :
          `<button type="submit" data-mistake="check" class="primary"${inactive || (!this.input.trim() ? " disabled" : "")}>${label("mistakes.check")}</button>
           <button type="button" data-mistake="next" class="surface-button"${inactive}>${label("mistakes.skip")}</button>
           ${this.answer && !this.hint ? `<button type="button" data-mistake="hint" class="surface-button">${label("mistakes.show_input")}</button>` : ""}`}
          </div>
        </form></section>
        <section class="mistake-sources"><h2>${label("review.source_articles")}</h2>
        ${word.sources.map((source, index) => `<button type="button" data-mistake="source" data-index="${index}"
          data-study-focus="mistake-source:${index}" class="card personal-row personal-linked-row">
          <strong lang="${escape(this.language)}">${escape(source.title)}</strong>
          <span lang="${escape(this.language)}">${escape(source.excerpt)}</span>
          <span class="personal-row-arrow">${icon("chevron")}</span></button>`).join("")}</section>` :
      `<section class="card mistake-card" aria-live="polite"><p>${complete ?
        label("mistakes.result", {count: this.correct, total: this.words.length}) : this.loaded ? label("mistakes.empty") :
          this.failed ? "" : label("draft.loading")}</p>
        ${complete || this.failed ? `<button type="button" data-mistake="restart" class="surface-button">${label("draft.restart")}</button>` : ""}</section>`}`;
    const preview = this.source && this.sourcePreview(this.source);
    this.container.innerHTML = !preview ? drill : nativeDialog ?
      `${drill}<dialog class="card mistake-source-preview" aria-labelledby="mistake-source-title">${preview}</dialog>` :
      `<section class="card mistake-source-preview" aria-labelledby="mistake-source-title">${preview}</section>`;
    const dialog = this.container.querySelector<HTMLDialogElement>("dialog.mistake-source-preview");
    if (dialog) {
      dialog.oncancel = (event) => { event.preventDefault(); this.closeSource(); };
      dialog.showModal();
    } else if (preview) {
      this.container.querySelector<HTMLButtonElement>('[data-mistake="source-back"]')?.focus({preventScroll: true});
    }
    if (this.source) this.updateSourceContent(this.source);
    this.container.onkeydown = (event) => {
      if (event.key !== "Escape" || event.isComposing || event.keyCode === 229 || event.defaultPrevented) return;
      if (this.source && nativeDialog) return;
      event.preventDefault();
      if (this.source) this.closeSource();
      else this.actions.back(true);
    };
    const input = this.container.querySelector<HTMLInputElement>("#mistake-answer");
    const form = this.container.querySelector<HTMLFormElement>(".mistake-form");
    const submit = this.container.querySelector<HTMLButtonElement>('[data-mistake="check"]');
    if (input && form) {
      input.oninput = () => {
        this.input = input.value;
        if (submit) submit.disabled = !this.input.trim();
      };
      input.onkeydown = (event) => {
        if (event.key === "Enter" && (event.isComposing || event.keyCode === 229)) event.preventDefault();
        if (this.language !== "ko" || input.readOnly || event.isComposing || event.altKey || event.ctrlKey || event.metaKey ||
            !/^Key[A-Z]$/.test(event.code)) return;
        const physical = event.code.slice(-1);
        const symbol = event.shiftKey ? physical : physical.toLowerCase();
        if (symbol === event.key) return;
        event.preventDefault();
        if (input.value.length - ((input.selectionEnd ?? 0) - (input.selectionStart ?? 0)) < input.maxLength) {
          input.setRangeText(symbol, input.selectionStart ?? 0, input.selectionEnd ?? 0, "end");
          input.dispatchEvent(new Event("input", {bubbles: true}));
        }
      };
      form.onsubmit = (event) => { event.preventDefault(); void this.check(); };
    }
    this.container.onclick = (event) => {
      const button = (event.target as Element).closest<HTMLButtonElement>("button[data-mistake]");
      if (!button || button.disabled) return;
      switch (button.dataset.mistake) {
        case "back": this.actions.back(event.detail === 0); break;
        case "next": this.advance(); break;
        case "hint": this.hint = true; this.draw(true); break;
        case "source": {
          const index = Number(button.dataset.index);
          const link = word?.sources[index];
          if (link) void this.openSource(index, link);
          break;
        }
        case "source-back": this.closeSource(); break;
        case "restart": void this.load(); break;
      }
    };
    if (!preview && keepBack) this.focusBack();
    else if (!preview && focus) {
      if (this.answer?.correct || complete || (this.failed && !word)) {
        this.container.querySelector<HTMLButtonElement>(".mistake-actions button, [data-mistake=restart]")?.focus();
      }
      else if (input && word?.inputProfile.mode !== "japaneseIme") {
        input.focus({preventScroll: true});
        input.setSelectionRange(input.value.length, input.value.length);
      }
    }
  }
}
