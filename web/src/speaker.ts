export const volumePath = "M3 9v6h4l5 5V4L7 9zm13.5 3c0-1.77-1.02-3.29-2.5-4.03v8.05c1.48-.73 2.5-2.25 2.5-4.02zM14 3.23v2.06c2.89.86 5 3.54 5 6.71s-2.11 5.85-5 6.71v2.06c4.01-.91 7-4.49 7-8.77s-2.99-7.86-7-8.77z";

const speakerControl = "button.speaker[data-tooltip]:enabled";
const margin = 8;
const gap = 4;

export function installSpeakerTooltips(app: HTMLElement) {
  const tooltip = document.createElement("span");
  tooltip.className = "speaker-tooltip";
  tooltip.setAttribute("aria-hidden", "true");
  tooltip.hidden = true;
  document.body.append(tooltip);

  let hovered: HTMLButtonElement | undefined;
  let shown: HTMLButtonElement | undefined;
  let dismissed: HTMLButtonElement | undefined;
  let preferHovered = false;
  let frame = 0;

  function control(target: EventTarget | null) {
    const button = target instanceof Element ? target.closest<HTMLButtonElement>(speakerControl) : null;
    return button && app.contains(button) ? button : undefined;
  }

  function keyboardControl() {
    const button = control(document.activeElement);
    return button?.matches(":focus-visible, [data-study-keyboard-focus]") ? button : undefined;
  }

  function update() {
    frame = 0;
    if (hovered && !control(hovered)) hovered = undefined;
    const button = (preferHovered ? hovered : undefined) ?? keyboardControl() ?? hovered;
    if (button !== dismissed) dismissed = undefined;
    const text = button?.dataset.tooltip;
    const bounds = button?.getBoundingClientRect();
    if (!button || button === dismissed || !text || !bounds?.width ||
        bounds.bottom <= 0 || bounds.right <= 0 || bounds.top >= innerHeight || bounds.left >= innerWidth) {
      tooltip.hidden = true;
      shown = undefined;
      return;
    }
    const x = Math.max(0, Math.min(innerWidth - 1, bounds.left + bounds.width / 2));
    const y = Math.max(0, Math.min(innerHeight - 1, bounds.top + bounds.height / 2));
    if (!button.contains(document.elementFromPoint(x, y))) {
      tooltip.hidden = true;
      shown = undefined;
      return;
    }
    if (tooltip.textContent !== text) tooltip.textContent = text;
    tooltip.hidden = false;
    shown = button;
    const {width, height} = tooltip.getBoundingClientRect();
    const below = bounds.bottom + gap;
    const top = below + height <= innerHeight - margin ? below : bounds.top - gap - height;
    tooltip.style.left = `${Math.max(margin, Math.min(bounds.right - width, innerWidth - margin - width))}px`;
    tooltip.style.top = `${Math.max(margin, Math.min(top, innerHeight - margin - height))}px`;
  }

  function schedule() {
    if (!frame && (shown || hovered || keyboardControl())) frame = requestAnimationFrame(update);
  }

  app.addEventListener("pointerover", (event) => {
    if (event.pointerType === "touch") return;
    const button = control(event.target);
    if (!button || button === hovered) return;
    hovered = button;
    preferHovered = true;
    schedule();
  });
  app.addEventListener("pointerout", (event) => {
    if (!hovered || control(event.target) !== hovered || control(event.relatedTarget) === hovered) return;
    hovered = undefined;
    if (dismissed && keyboardControl() !== dismissed) dismissed = undefined;
    schedule();
  });
  app.addEventListener("focusin", () => {
    if (keyboardControl()) preferHovered = false;
    schedule();
  });
  app.addEventListener("focusout", () => {
    if (dismissed && dismissed !== hovered) dismissed = undefined;
    schedule();
  });
  // Study's typing input sits outside the controls in the document.
  document.addEventListener("keydown", (event) => {
    if (event.key !== "Escape" || event.isComposing || event.defaultPrevented || !shown) return;
    event.preventDefault();
    event.stopPropagation();
    dismissed = shown;
    shown = undefined;
    tooltip.hidden = true;
  }, {capture: true});
  window.addEventListener("resize", schedule);
  window.addEventListener("scroll", schedule, {capture: true, passive: true});
  new MutationObserver(schedule).observe(app, {childList: true, subtree: true});
}
