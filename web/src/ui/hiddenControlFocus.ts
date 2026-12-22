// A CSS-hidden node can lose focus without firing blur in a background window.
// Resolve against the actual layout before the browser clears activeElement.
export function recoverHiddenFocus(group: HTMLElement | null, replacement: (previous: Element) => string | null) {
  const active = document.activeElement;
  if (!group || !active || !group.contains(active) || active.getClientRects().length) return;
  const selector = replacement(active);
  if (!selector) return;
  const next = Array.from(group.querySelectorAll<HTMLElement>(selector))
    .find(node => node.getClientRects().length && !node.matches(':disabled'));
  if (!next || document.activeElement !== active) return;
  next.focus({ preventScroll: true });
  next.scrollIntoView({ block: 'center', inline: 'nearest' });
}
