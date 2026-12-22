type Point = Pick<MouseEvent, 'clientX' | 'clientY' | 'timeStamp'>;

export function openingPoint({clientX, clientY, timeStamp, detail}: Point & {detail:number}) {
  return detail ? {clientX, clientY, timeStamp} : undefined;
}

function distance(a: Point, b: Point) {
  return Math.hypot(a.clientX - b.clientX, a.clientY - b.clientY);
}

// A touch click can be retargeted after the glass reveals a control. Only
// accept the original press, even if the option contains several text nodes.
export function guardGeneration(dialog: HTMLDialogElement, opening?: Point) {
  const control = (event: Event) =>
    (event.target as Element).closest('.foot button, .p0-check, [data-preset]');
  const style = () => dialog.ownerDocument.documentElement.dataset.siteStyle;
  let press: {start: PointerEvent; target: Element; style?: string; released: boolean} | undefined;

  function down(event: PointerEvent) {
    press = undefined;
    const target = control(event);
    if (!target || !event.isPrimary || event.button !== 0) return;
    // Classify a burst at the opener on DOWN. A long hold must not turn a
    // repeated tap into consent, and tapping a different option stays instant.
    if (target.matches('.foot button, .p0-check') && opening && event.timeStamp - opening.timeStamp < 500 && distance(event, opening) <= 24) {
      opening = {...opening, timeStamp:event.timeStamp};
      return;
    }
    if (!target.matches(':disabled,[aria-disabled=true]')) {
      press = {start:event, target, style:style(), released:false};
    }
  }
  function move(event: PointerEvent) {
    if (press && (event.pointerId !== press.start.pointerId || distance(event, press.start) > 12)) press = undefined;
  }
  function up(event: PointerEvent) {
    move(event);
    if (press && control(event) === press.target) press.released = true;
  }
  function cancel() {
    press = undefined;
  }
  function click(event: MouseEvent) {
    const target = control(event);
    const previous = press;
    press = undefined;
    if (!target) return;
    // Keyboard and assistive activations need no pointer sequence.
    if (event.detail && (!previous?.released || previous.target !== target || previous.style !== style())) {
      event.preventDefault();
      event.stopPropagation();
      return;
    }
    // Clicking label text also dispatches a native click on its input.
    // Let that input consume the validated press without synthesizing a click.
    if (target.matches('label.p0-check') && event.target === target) press = previous;
    opening = undefined;
  }
  function key(event: KeyboardEvent) {
    if (event.repeat && (event.key === 'Enter' || event.key === ' ')) {
      event.preventDefault();
      event.stopPropagation();
    }
  }

  const controller = new AbortController();
  const options = {capture:true, signal:controller.signal};
  dialog.addEventListener('pointerdown', down, options);
  dialog.addEventListener('pointermove', move, options);
  dialog.addEventListener('pointerup', up, options);
  dialog.addEventListener('pointercancel', cancel, options);
  dialog.addEventListener('click', click, options);
  dialog.addEventListener('keydown', key, options);
  return () => controller.abort();
}

// Bind to this mounted dialog only. The ref cleanup also runs on route changes.
export function generationBodyRef(opening?: Point) {
  return (body: HTMLDivElement | null) => {
    const dialog = body?.closest('dialog');
    if (dialog) return guardGeneration(dialog, opening);
  };
}
