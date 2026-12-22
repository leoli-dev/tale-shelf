/** 仅供主动启用的非编辑面板使用，滚动、控件和焦点仍由浏览器原生处理。 */
export function allowSheetDismiss(dialog: HTMLDialogElement) {
  const header = dialog.querySelector<HTMLElement>(':scope > header');
  if (!header) return;
  const mobile = matchMedia('(max-width: 767px)');
  const reduceMotion = matchMedia('(prefers-reduced-motion: reduce)');
  let start: { pointer: number; y: number; time: number } | undefined;
  let settling: Animation | undefined;
  const close = () => dialog.dispatchEvent(new Event('cancel', { cancelable: true }));

  function down(event: PointerEvent) {
    if (!mobile.matches || !event.isPrimary || event.button !== 0 || settling || start) return;
    if ((event.target as Element).closest('button,a,input,select,textarea')) return;
    (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
    start = { pointer: event.pointerId, y: event.clientY, time: event.timeStamp };
  }
  function move(event: PointerEvent) {
    if (event.pointerId !== start?.pointer) return;
    dialog.style.translate = '0 ' + Math.max(0, event.clientY - start.y) + 'px';
  }
  function release(event: PointerEvent) {
    if (event.pointerId !== start?.pointer) return;
    const distance = event.clientY - start.y;
    const flick = distance > 44 && distance / Math.max(1, event.timeStamp - start.time) > 0.55;
    const dismiss =
      mobile.matches && event.type === 'pointerup' &&
      (distance >= Math.min(96, dialog.offsetHeight / 4) || flick);
    start = undefined;
    const from = dialog.style.translate;
    dialog.style.removeProperty('translate');
    if (!from || reduceMotion.matches || !mobile.matches) {
      if (dismiss) close();
      return;
    }
    settling = dialog.animate(
      [{ translate: from }, { translate: dismiss ? '0 100%' : '0 0' }],
      {
        duration: dismiss ? 195 : 270,
        easing: dismiss ? 'ease-in' : 'cubic-bezier(.2,1.15,.4,1)',
        fill: dismiss ? 'forwards' : 'none',
      },
    );
    settling.onfinish = () => {
      if (dismiss && dialog.open) close();
      else settling = undefined;
    };
  }

  // Native light dismiss goes through the same cancel handler as Escape.
  dialog.setAttribute('closedby', 'any');
  const events = new AbortController();
  const options = { signal: events.signal };
  header.addEventListener('pointerdown', down, options);
  header.addEventListener('pointermove', move, options);
  header.addEventListener('pointerup', release, options);
  header.addEventListener('pointercancel', release, options);
  header.addEventListener('lostpointercapture', release, options);
  return () => {
    events.abort();
    if (settling) {
      settling.onfinish = null;
      settling.cancel();
    }
    dialog.style.removeProperty('translate');
    dialog.removeAttribute('closedby');
  };
}
