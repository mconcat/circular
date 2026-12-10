import '../renderer/views.mjs';
import assert from 'node:assert/strict';
import test from 'node:test';
import notification, { notificationFaceData } from '../renderer/view-notification.mjs';

test('notification windows identify the declared delivery target and any outlet supplying it', () => {
  for (const [slot, value, label] of [
    ['program', '/opt/bin/notify', 'Program'],
    ['webhook_url', 'https://example.org/notify', 'Webhook URL'],
    ['webhook_secret', 'alerts', 'Webhook secret'],
  ]) {
    const node = { declaration: { config: { [slot]: value } } };
    assert.equal(notificationFaceData(node).targets[0].label, `${label}: ${value}`);
    assert.ok(notification.render(node).includes(`${label}: ${value}`));
    node.declaration = { config: {}, configRefs: [{ slot: [slot], from: {
      actor: { scope: [{ name: 'settings' }], local: 'destination' }, port: 'value',
    } }] };
    const face = notificationFaceData(node);
    assert.equal(face.undeclared, null);
    assert.equal(face.targets[0].label, `${label} ← /settings/destination · value`);
  }
});

test('an undeclared notification target still shows a recorded delivery and its outcome', () => {
  const actor = { scope: [], local: 'alerts' };
  const arrival = { kind: 'actor_arrival', actor, port: 'message', index: 1n, observed_at_ms: 10n,
    origin: [0n, 0n, { scope: [], local: 'source' }, 1n, 1n] };
  const outcome = { kind: 'actor_arrival', actor, index: 2n, observed_at_ms: 12n,
    origin: [0n, 0n, actor, 2n, 1n], occasion: { origin: arrival.origin },
    body: { kind: 'notification_delivered', ok: true } };
  const node = { config: {}, arrivals: [arrival, outcome], latest: { received: { arrival, elements: [[1n, 'Delivered text', [1n]]] } } };
  const paired = notificationFaceData(node);
  assert.equal(paired.undeclared, 'UNDECLARED');
  assert.deepEqual(paired.top.in.lines, ['Delivered text']);
  assert.equal(paired.top.out.seq, outcome.index);
  assert.equal(paired.top.out.st, 'ok');
  const outcomeOnly = notificationFaceData({ config: {}, arrivals: [outcome] });
  assert.equal(outcomeOnly.top.loose, true);
  assert.equal(outcomeOnly.top.out.seq, outcome.index);
});
