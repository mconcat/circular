import assert from 'node:assert/strict';
import test from 'node:test';
import installHands from '../float/parts/hands.mjs';

test('a late delete refusal is reported only on the canvas that sent the edit', async () => {
  const parts = new Map(), notices = [];
  const refusal = { refusal: { code: 'EDIT_LOST_UNKNOWN' } };
  const canvas = {
    signal: new AbortController().signal,
    stage: { ownerDocument: {}, querySelector: () => null },
    el: (_tag, name) => ({
      dataset: {}, style: {}, classList: { add() {} },
      append(child) { if (name === 'float-hands') notices.push(child.dataset.reason); },
    }),
    part() {}, provide: (name, part) => parts.set(name, part), use: name => parts.get(name),
  };
  installHands(canvas);
  const remove = () => parts.get('hands').removeWindow({ node: { id: 'actor' } }, 'fixed');
  for (const throws of [false, true]) {
    const { promise, resolve, reject } = Promise.withResolvers();
    parts.set('author', { remove: () => promise });
    const pending = remove();
    parts.set('author', { remove: async () => refusal });
    if (throws) reject(Object.assign(new Error('edit reply lost'), refusal.refusal));
    else resolve(refusal);
    await pending;
    assert.deepEqual(notices, []);
  }
  await remove();
  assert.deepEqual(notices, ['EDIT_LOST_UNKNOWN']);
});
