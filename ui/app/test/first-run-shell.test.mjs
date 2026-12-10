import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { launchShell } from './shell-host.mjs';

test('opening a named project starts its daemon; Reconnect only attaches', async () => {
  const host = await launchShell({ named: true, args: ['--state', '/chosen/state'] });
  try {
    assert.deepEqual(host.calls.map(call => [call.method, call.state]), [['startDaemon', '/chosen/state']]);
    await host.ask({ attach: true });
    assert.deepEqual(host.calls.map(call => call.method), ['startDaemon', 'attachState']);
  } finally { await host.close(); }
});

test('Help asks the document for its guide; a request without a pipeline opens the local document', async () => {
  const scripts = [];
  const host = await launchShell({ evaluate: async script => { scripts.push(script); return true; } });
  try {
    const menu = host.menus.at(-1).find(item => item.role === 'help');
    const guide = menu.submenu.find(item => item.label === 'Getting Started');
    assert.ok(guide);
    assert.deepEqual(await host.ask({ reveal: 'guide' }), { opened: true });
    await guide.click();
    assert.deepEqual(host.calls.map(call => call.method), ['startDaemon', 'openPath']);
    assert.ok(scripts.some(script => script.includes('window.Product.actions["guide"]')));
    assert.equal(fs.realpathSync(host.calls[1].item), fs.realpathSync(new URL('../../../QUICKSTART.md', import.meta.url)));
  } finally { await host.close(); }
});

test('Open project and New project use the same daemon start path', async () => {
  const host = await launchShell();
  try {
    host.dialog.showOpenDialog = async () => ({ canceled: false, filePaths: ['/existing/project'] });
    assert.deepEqual(await host.ask({ open: true }), { opened: true });
    await host.ask();
    host.dialog.showSaveDialog = async () => ({ canceled: false, filePath: path.join(host.root, 'new-project') });
    assert.deepEqual(await host.ask({ create: true }), { created: true });
    await host.ask();
    assert.deepEqual(host.calls.map(call => [call.method, call.state]),
      [['startDaemon', path.join(host.paths.home, '.circular', 'state')], ['startDaemon', '/existing/project'], ['startDaemon', path.join(host.root, 'new-project')]]);
    assert.ok(host.calls.every(call => !Object.hasOwn(call, 'fill')));
  } finally { await host.close(); }
});

test('Help without a document action opens the installed guide and reports an opener failure', async () => {
  const host = await launchShell({ packaged: true, openPathError: 'no associated application', evaluate: async () => false });
  try {
    assert.deepEqual(await host.ask({ reveal: 'guide' }), { code: 'GUIDE_OPEN_FAILED' });
    assert.deepEqual(host.calls.map(call => call.method), ['startDaemon', 'openPath']);
    assert.deepEqual(host.calls[1], { method: 'openPath', item: path.join(host.root, 'install/src/QUICKSTART.md') });
    const errors = [];
    host.dialog.showErrorBox = (...args) => errors.push(args);
    await host.menus.at(-1).find(item => item.role === 'help').submenu[0].click();
    assert.equal(host.calls[2].item, host.calls[1].item);
    assert.equal(errors[0][1], 'The getting started guide could not open');
  } finally { await host.close(); }
});
