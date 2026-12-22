import { test } from 'node:test';
import assert from 'node:assert/strict';
import { allowSheetDismiss } from '../src/ui/sheetPull.ts';

function setup(t, { mobile = true, reduced = false, control = false } = {}) {
  const previous = globalThis.matchMedia;
  globalThis.matchMedia = query => ({ matches: query.includes('motion') ? reduced : mobile });
  t.after(() => {
    if (previous) globalThis.matchMedia = previous;
    else delete globalThis.matchMedia;
  });
  const header = Object.assign(new EventTarget(), {
    closest: () => control ? header : null,
    setPointerCapture: t.mock.fn(),
  });
  const dialog = Object.assign(new EventTarget(), {
    open: true,
    offsetHeight: 420,
    style: { removeProperty(key) { delete this[key]; } },
    querySelector: () => header,
    setAttribute(key, value) { this[key] = value; },
    removeAttribute(key) { delete this[key]; },
    animate: t.mock.fn(() => ({ cancel: t.mock.fn() })),
  });
  const cancel = t.mock.fn();
  dialog.addEventListener('cancel', cancel);
  const dispose = allowSheetDismiss(dialog);
  t.after(dispose);
  const point = (type, y, id = 1) => header.dispatchEvent(
    Object.assign(new Event(type), { clientY: y, pointerId: id, isPrimary: true, button: 0 }),
  );
  return { dialog, header, cancel, dispose, point };
}

test('pulling a sheet tracks one pointer and waits for the closing animation before cancelling', t => {
  const { dialog, point, cancel } = setup(t);
  assert.equal(dialog.closedby, 'any');
  point('pointerdown', 20);
  point('pointermove', 155, 2);
  assert.equal(dialog.style.translate, undefined);
  point('pointermove', 155);
  assert.equal(dialog.style.translate, '0 135px');
  point('pointerup', 155);
  assert.equal(cancel.mock.callCount(), 0);
  dialog.animate.mock.calls[0].result.onfinish();
  assert.equal(cancel.mock.callCount(), 1);
});

test('a small pull, interrupted drag and lost capture all return the panel to its original position', t => {
  const { dialog, point, cancel } = setup(t);
  for (const type of ['pointerup', 'pointercancel', 'lostpointercapture']) {
    const end = type === 'pointerup' ? 25 : 160;
    point('pointerdown', 10);
    point('pointermove', end);
    point(type, end);
    assert.equal(dialog.style.translate, undefined);
    const animation = dialog.animate.mock.calls.at(-1);
    assert.equal(animation.arguments[0][1].translate, '0 0');
    animation.result.onfinish();
  }
  assert.equal(cancel.mock.callCount(), 0);
});

test('reduced motion dismisses immediately and unmount removes gesture handling', t => {
  const { dialog, point, cancel, dispose } = setup(t, { reduced: true });
  for (let i = 0; i < 2; i++) {
    point('pointerdown', 0);
    point('pointermove', 120);
    point('pointerup', 120);
    dispose();
  }
  assert.equal(dialog.closedby, undefined);
  assert.equal(dialog.animate.mock.callCount(), 0);
  assert.equal(cancel.mock.callCount(), 1);
});

test('desktop and interactive elements in a sheet header keep their native pointer behavior', t => {
  for (const mode of [{ mobile: false }, { control: true }]) {
    const { point, header, dialog, cancel } = setup(t, mode);
    point('pointerdown', 0);
    point('pointermove', 155);
    point('pointerup', 155);
    assert.equal(header.setPointerCapture.mock.callCount(), 0);
    assert.equal(dialog.animate.mock.callCount(), 0);
    assert.equal(cancel.mock.callCount(), 0);
  }
});
