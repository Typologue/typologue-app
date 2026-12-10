import type {WorkPreview, WorkRange} from "./bridge";

export type Boundary = keyof WorkRange;
type Preview = {data?: WorkPreview; loading: boolean};
type Drag = {view: Preview; pointer: number; edge: Boundary; origin: number; y: number; ended: boolean; edgeSince?: number};

const edgeZone = 38;

export function installPortionDrag(
  app: HTMLElement,
  current: () => Preview | undefined,
  apply: (range: WorkRange, window: number) => Promise<void>,
  beginInteraction: () => void,
) {
  let drag: Drag | undefined;

  function schedule(active: Drag) {
    requestAnimationFrame(() => frame(active));
  }

  function frame(active: Drag) {
    if (drag !== active) return;
    const data = active.view.data;
    const sheet = app.querySelector<HTMLElement>(".portion-sheet");
    if (current() !== active.view || !data || !sheet) {
      drag = undefined;
      return;
    }
    if (active.view.loading) {
      schedule(active);
      return;
    }

    const moved = Math.abs(active.y - active.origin) >= 4;
    if (moved) {
      const box = sheet.getBoundingClientRect();
      const first = data.sentences[0].index;
      const after = data.sentences[data.sentences.length - 1].index + 1;
      const y = Math.min(box.bottom - 2, Math.max(box.top + 2, active.y));
      const earlier = y < box.top + edgeZone;
      const later = y > box.bottom - edgeZone;
      let window = first;
      if (earlier || later) active.edgeSince ??= performance.now();
      else active.edgeSince = undefined;
      if (!active.ended && active.edgeSince !== undefined && performance.now() - active.edgeSince >= 180) {
        const speed = earlier ? box.top + edgeZone - y : y - box.bottom + edgeZone;
        const step = Math.ceil(speed / 3);
        const increment = Math.max(1, Math.floor(data.sentences.length / 2));
        if (earlier && sheet.scrollTop > 1) sheet.scrollTop -= step;
        else if (later && sheet.scrollTop + sheet.clientHeight < sheet.scrollHeight - 1) sheet.scrollTop += step;
        else if (earlier && first > 0 && (active.edge === "start" || data.range.start < first)) {
          window = Math.max(0, first - increment);
        } else if (later && after < data.work.sentenceCount && (active.edge === "end" || data.range.end > after)) {
          window = first + increment;
        }
      }

      const rows = [...sheet.querySelectorAll<HTMLElement>(".portion-sentence")];
      const row = rows.find((item) => y < item.getBoundingClientRect().bottom) ?? rows[rows.length - 1];
      const index = row ? Number(row.dataset.sentence) : first;
      const range = {...data.range};
      if (active.edge === "start") range.start = Math.min(range.end - 1, index);
      else range.end = Math.max(range.start + 1, index + 1);
      if (range[active.edge] !== data.range[active.edge] || window !== first) {
        void apply(range, window).then(
          () => { if (drag === active) schedule(active); },
          () => { if (drag === active) drag = undefined; },
        );
        return;
      }
    }

    if (active.ended) drag = undefined;
    else schedule(active);
  }

  app.addEventListener("pointerdown", (event) => {
    const edge = (event.target as HTMLElement).closest<HTMLElement>("[data-portion-handle]")?.dataset.portionHandle;
    const view = current();
    if ((drag && !drag.ended) || !view || view.loading || event.button !== 0 || (edge !== "start" && edge !== "end")) return;
    event.preventDefault();
    beginInteraction();
    app.setPointerCapture(event.pointerId);
    drag = {view, pointer: event.pointerId, edge, origin: event.clientY, y: event.clientY, ended: false};
    schedule(drag);
  });

  app.addEventListener("pointermove", (event) => {
    if (drag?.pointer === event.pointerId) drag.y = event.clientY;
  });

  app.addEventListener("pointerup", (event) => {
    if (drag?.pointer === event.pointerId) {
      drag.y = event.clientY;
      drag.ended = true;
    }
  });

  app.addEventListener("pointercancel", (event) => {
    if (drag?.pointer === event.pointerId) drag = undefined;
  });
  app.addEventListener("lostpointercapture", (event) => {
    if (drag?.pointer === event.pointerId && !drag.ended) drag = undefined;
  });
  return () => drag !== undefined;
}
