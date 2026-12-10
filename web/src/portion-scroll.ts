export type ReadingDirection = -1 | 1;

export function nearReadingEdge(sheet: HTMLElement, direction: ReadingDirection) {
  const remaining = direction < 0 ? sheet.scrollTop : sheet.scrollHeight - sheet.clientHeight - sheet.scrollTop;
  return remaining <= 32;
}

export function installPortionScrolling(
  app: HTMLElement,
  browse: (sheet: HTMLElement, direction: ReadingDirection) => void,
  onScroll: () => void,
  canBrowse: () => boolean,
) {
  const offsets = new WeakMap<HTMLElement, number>();
  let timer: number | undefined;
  let touch: {sheet: HTMLElement; y: number} | undefined;

  function sheetAt(target: EventTarget | null) {
    return target instanceof Element ? target.closest<HTMLElement>(".portion-sheet") : null;
  }

  function approach(sheet: HTMLElement, delta: number) {
    if (!delta) return;
    clearTimeout(timer);
    const direction = delta < 0 ? -1 : 1;
    if (canBrowse() && nearReadingEdge(sheet, direction)) {
      timer = window.setTimeout(() => {
        if (sheet.isConnected && canBrowse() && nearReadingEdge(sheet, direction)) browse(sheet, direction);
      }, 100);
    }
  }

  app.addEventListener("scroll", (event) => {
    const sheet = sheetAt(event.target);
    if (!sheet || sheet !== event.target) return;
    const previous = offsets.get(sheet) ?? 0;
    offsets.set(sheet, sheet.scrollTop);
    approach(sheet, sheet.scrollTop - previous);
    onScroll();
  }, true);

  app.addEventListener("wheel", (event) => {
    const sheet = sheetAt(event.target);
    if (sheet && !event.ctrlKey) approach(sheet, event.deltaY);
  }, {passive: true});

  app.addEventListener("touchstart", (event) => {
    const sheet = sheetAt(event.target);
    touch = sheet && event.touches.length === 1 ? {sheet, y: event.touches[0].clientY} : undefined;
  }, {passive: true});
  app.addEventListener("touchmove", (event) => {
    if (!touch || event.touches.length !== 1) return;
    const y = event.touches[0].clientY;
    if (Math.abs(y - touch.y) < 4) return;
    approach(touch.sheet, touch.y - y);
    touch.y = y;
  }, {passive: true});
  for (const event of ["touchend", "touchcancel"]) {
    app.addEventListener(event, () => { touch = undefined; }, {passive: true});
  }

  app.addEventListener("keydown", (event) => {
    const sheet = sheetAt(event.target);
    if (!sheet || sheet !== event.target || event.altKey || event.ctrlKey || event.metaKey) return;
    if (["ArrowUp", "PageUp"].includes(event.key)) approach(sheet, -1);
    else if (["ArrowDown", "PageDown"].includes(event.key)) approach(sheet, 1);
    else if (event.key === " ") approach(sheet, event.shiftKey ? -1 : 1);
  });

  return (sheet: HTMLElement) => offsets.set(sheet, sheet.scrollTop);
}
