import type {ReadingFragment, Unit} from "./bridge";

const trailingPunctuation = /^[\u3002\u3001\uff01\uff1f\uff0e\uff0c\uff1a\uff1b\u300d\u300f\uff09\u3011\u3009\u300b\u3015\u30fb\u2026\u201d\u2019.,!?;:)\]]+$/;

export function isTrailingPunctuation(text: string) {
  return text.length > 0 && trailingPunctuation.test(text);
}

export function groupTrailingPunctuation(items: {text: string; html: string}[]) {
  const out: string[] = [];
  for (let i = 0; i < items.length; i++) {
    let end = i + 1;
    if (items[i].text.trim().length > 0) {
      while (end < items.length && isTrailingPunctuation(items[end].text)) end++;
    }
    if (end > i + 1) {
      out.push(`<span class="reading-cluster">${items.slice(i, end).map((item) => item.html).join("")}</span>`);
      i = end - 1;
    } else {
      out.push(items[i].html);
    }
  }
  return out.join("");
}

export function dialogueSpeaker(name: string | null | undefined, escape: (text: string) => string, previous?: string | null) {
  return name && name !== previous ? `<strong class="dialogue-speaker">${escape(name)}</strong>` : "";
}

export function typingCaret(line: number, unit: number) {
  return `<span class="passage-caret" aria-hidden="true" data-line="${line}" data-unit="${unit}"></span>`;
}

const caretDuration = 90;

export function passageCaret(root: HTMLElement) {
  for (const marker of root.querySelectorAll<HTMLElement>("[data-typing-lines] .passage-caret")) {
    if (getComputedStyle(marker).visibility !== "visible") continue;
    const bounds = marker.getBoundingClientRect();
    const motion = marker.getAnimations()[0];
    const elapsed = motion?.currentTime;
    const duration = motion?.effect?.getTiming().duration;
    const remaining = typeof duration === "number" ? duration - (typeof elapsed === "number" ? elapsed : 0) : 0;
    return {
      marker,
      line: Number(marker.dataset.line),
      unit: Number(marker.dataset.unit),
      x: bounds.left,
      row: bounds.bottom + window.scrollY,
      edge: marker.parentElement!.getBoundingClientRect().right,
      remaining: Math.max(0, remaining),
    };
  }
}

export function movePassageCaret(root: HTMLElement, before: ReturnType<typeof passageCaret>, advance: boolean) {
  if (!before || matchMedia("(prefers-reduced-motion: reduce)").matches) return;
  const after = passageCaret(root);
  if (!after || before.line !== after.line || Math.abs(before.row - after.row) > 4) return;
  const duration = advance && before.unit < after.unit ? caretDuration
    : before.unit === after.unit && Math.abs(before.edge - after.edge) < 1 ? before.remaining : 0;
  const distance = before.x - after.x;
  if (!duration || Math.abs(distance) < 1) return;
  after.marker.animate(
    [{transform: `translateX(${distance}px)`}, {transform: "translateX(0)"}],
    {duration, easing: "ease-out"},
  );
}

interface ReadingOptions {
  reading: string | null;
  romaji: string | null;
  escape: (value: string) => string;
  skipped?: boolean;
  typing?: {
    state: string;
    hint: string;
    typed: string;
    line: number;
    position: number;
    button: boolean;
    currentLine: boolean;
  };
}

export function readingGroup(unit: Unit, options: ReadingOptions) {
  const {escape, reading, romaji, skipped, typing} = options;
  const group = unit.readingFragments;
  const shownRomaji = romaji && group ? group.map((fragment) => fragment.romaji).join(" ") : romaji;
  const whole = {text: unit.text, kana: reading ?? "", romaji: shownRomaji ?? ""};
  const typed = typing?.typed ?? "";
  const [next = "", ...remaining] = Array.from(typing?.hint.slice(typed.length) ?? "");
  const hint = typing?.hint ? `<span class="hint"><span class="hint-done">${escape(typed)}</span><span
      class="hint-next">${escape(next)}</span>${escape(remaining.join(""))}</span>` : "";
  const presentation = typing ? "" : ' aria-hidden="true"';

  function draw(fragment: ReadingFragment, className: string, first: boolean, last: boolean) {
    const caret = last && typing?.state.startsWith("active") ? typingCaret(typing.line, typing.position) : "";
    const base = typing?.button
      ? `<button type="button" class="reading-base" data-action="word" data-word="${typing.position}" aria-label="${escape(unit.text)}"
          ${typing.currentLine ? first ? `data-study-focus="word:${typing.line}:${typing.position}"` : 'tabindex="-1"' : "disabled"}>${escape(fragment.text)}${caret}</button>`
      : skipped ? `<mark class="reading-base review-skipped-unit">${escape(fragment.text)}</mark>`
      : `<span class="reading-base">${escape(fragment.text)}${caret}</span>`;
    const segments = fragment.romaji && !unit.pronunciation ? fragment.romaji.split(" ") : [fragment.romaji];
    const coreClasses = `reading-core${fragment.romaji ? "" : " no-romaji"}${fragment.kana ? "" : " no-kana"}`;
    return `<span class="unit reading-item ${className} ${typing?.state ?? ""}">
      <span class="reading-core-window"><span class="${coreClasses}">
        <span class="reading-romaji ${unit.pronunciation ? "contextual-pronunciation" : ""}"${presentation}>${segments.map((part) =>
          `<span>${escape(part)}</span>`).join("")}</span>
        <span class="reading-kana"${presentation}>${escape(fragment.kana)}</span>
        ${base}
      </span></span>
      ${typing ? `<span class="reading-keyline">${first ? hint : ""}</span>` : ""}
    </span>`;
  }

  return `<span class="reading-group" data-reading-word="${escape(unit.text)}">
    ${draw(whole, "reading-whole", true, true)}
    ${group ? `<span class="reading-parts">${group.map((fragment, index) =>
      draw({text: fragment.text, kana: reading ? fragment.kana : "", romaji: romaji ? fragment.romaji : ""},
        "reading-fragment", index === 0, index === group.length - 1)).join("")}</span>` : ""}
  </span>`;
}

function fitLine(line: HTMLElement) {
  const width = line.getBoundingClientRect().width;
  line.style.setProperty("--reading-measure", `${width}px`);
  const layout = [...line.querySelectorAll<HTMLElement>(".reading-group")].map((group) => {
    const core = group.querySelector<HTMLElement>(".reading-whole .reading-core")!;
    const pieces = [...group.querySelectorAll<HTMLElement>(".reading-fragment .reading-core")];
    const painted = (node: HTMLElement) => node.getBoundingClientRect().width;
    const mode = painted(core) <= width + 0.1 ? "whole"
      : pieces.length && pieces.every((piece) => painted(piece) <= width + 0.1) ? "split" : "scroll";
    return {group, mode};
  });
  for (const {group, mode} of layout) {
    group.dataset.wrap = mode;
    const viewport = group.querySelector<HTMLElement>(".reading-whole .reading-core-window")!;
    if (mode === "scroll") viewport.tabIndex = 0;
    else viewport.removeAttribute("tabindex");
  }
  const visibleRows = ".reading-group:not([data-wrap=split]) .reading-whole .reading-keyline, " +
    ".reading-group[data-wrap=split] .reading-fragment .reading-keyline";
  for (const row of line.querySelectorAll<HTMLElement>(visibleRows)) {
    const next = row.querySelector<HTMLElement>(".hint-next");
    if (!next || row.scrollWidth <= row.clientWidth) {
      row.removeAttribute("tabindex");
      continue;
    }
    row.tabIndex = 0;
    const region = row.getBoundingClientRect();
    const letter = next.getBoundingClientRect();
    if (letter.right > region.right) row.scrollLeft += letter.right - region.right;
    else if (letter.left < region.left) row.scrollLeft -= region.left - letter.left;
  }
}

const widths = new WeakMap<Element, number>();
const observer = new ResizeObserver((entries) => {
  for (const {target, contentRect} of entries) {
    if (widths.get(target) === contentRect.width) continue;
    widths.set(target, contentRect.width);
    fitLine(target as HTMLElement);
  }
});

export function observeReadings(root: HTMLElement) {
  observer.disconnect();
  for (const line of root.querySelectorAll<HTMLElement>(".reading-line")) {
    fitLine(line);
    observer.observe(line);
  }
}
