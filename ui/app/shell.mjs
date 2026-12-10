import path from 'node:path';
import fs from 'node:fs/promises';
import { app, BrowserWindow, ipcMain, Menu, dialog, shell } from 'electron';
import { readFailureCode, reasonText } from './renderer/reasons.mjs';
import { documentSockets } from './bridge/sockets.mjs';

import { readRecent, rememberState, chooseState, createState, installedCli, daemonStatus, stopDaemon, setupOrGuide, stateFolder, RECENT_FILE } from './bridge/desktop.mjs';

export const MINIMUM_WINDOW = Object.freeze({ width: 901, height: 609 });

export async function runShell({ openTransport, args = process.argv }) {
  if (args.some(arg => arg === '--fixture' || arg.startsWith('--fixture='))) {
    console.error('The --fixture option has been retired. Use --state to select a project.');
    app.exit(1);
    return;
  }
  const here = import.meta.dirname;
  const value = flag => args.includes(flag) ? args[args.indexOf(flag) + 1] : undefined;
  const shot = value('--capture');
  let state = value('--state'), attaching = false;
  app.setName('Circular');
  const named = app.commandLine.getSwitchValue('user-data-dir') || undefined;
  if (!named && (shot || state !== undefined)) {
    console.error('PROFILE_REQUIRED: Use --user-data-dir when specifying a state directory or capture.');
    app.exit(1);
    return;
  }
  app.setPath('userData', named ?? path.join(app.getPath('appData'), 'Circular'));
  if (named) app.setPath('sessionData', named);
  let defaultState = state === undefined && !shot;
  if (defaultState) {
    state = path.join(app.getPath('home'), '.circular', 'state');
    try { await fs.mkdir(state, { recursive: true, mode: 0o700 }); }
    catch {   }
  }
  if (shot) app.commandLine.appendSwitch('force-device-scale-factor', '1');
  const recentFile = path.join(app.getPath('userData'), RECENT_FILE);
  const cli = installedCli(app.getPath('exe'));
  async function openGuide() {
    const file = app.isPackaged ? path.resolve(path.dirname(cli), '../src/QUICKSTART.md')
      : path.resolve(here, '../../docs/public/QUICKSTART.md');
    const local = !app.isPackaged && !await fs.access(file).then(() => true, () => false)
      ? path.resolve(here, '../../QUICKSTART.md') : file;
    try {
      const error = await shell.openPath(local);
      return error ? { code: 'GUIDE_OPEN_FAILED' } : { opened: true };
    } catch { return { code: 'GUIDE_OPEN_FAILED' }; }
  }
  let recent = { paths: [] };
  try { recent = { paths: await readRecent(recentFile) }; }
  catch (error) { recent = { paths: [], code: error.code ?? 'RECENT_READ_FAILED' }; }
  let documentFrames;
  const relayed = (attachment, bytes) => { if (documentFrames && !documentFrames.isDestroyed()) documentFrames.send('frames:incoming', attachment, bytes); };
  const sockets = documentSockets({ deliver: relayed, open: async start => {
    await stateFolder(state);
    return openTransport({ state, cli, start, capture: Boolean(shot) });
  } });
  let reattach = async () => {}, reopen = async () => {}, create = async () => ({ created: false }), open = async () => ({ opened: false });
  let attachment = Promise.resolve();
  ipcMain.handle('circular:connection', async (_event, request) => {
    const answer = await setupOrGuide(request, { state, cli, openGuide });
    if (answer !== undefined) return answer;
    if (request?.create === true) return create();
    if (request?.open === true) return open();
    if (request?.choose === 'program') {
      const name = typeof request.name === 'string' && /^[A-Za-z0-9._-]+$/.test(request.name) ? request.name : undefined;
      const chosen = await dialog.showOpenDialog({ title: name ? `Choose the ${name} program` : 'Choose a program',
        message: 'Choose the installed executable.',
        buttonLabel: 'Choose', properties: ['openFile', 'showHiddenFiles'] });
      return chosen.canceled ? null : chosen.filePaths[0] ?? null;
    }
    if (request?.daemon === 'status') {
      const chosen = request.state;
      if (typeof chosen !== 'string' || (chosen !== state && !recent.paths.includes(chosen)))
        return { code: 'STATE_REQUIRED' };
      try { return await daemonStatus({ state: chosen, cli }); }
      catch (error) { return { code: error.code ?? 'CLI_STATUS_UNAVAILABLE' }; }
    }
    if (request?.daemon === 'stop') {
      if (!state) return { code: 'STATE_REQUIRED' };
      if (attaching) return { code: 'ATTACHING' };
      try { return await stopDaemon({ state, cli }); }
      catch (error) { return { code: error.code ?? 'CLI_UNAVAILABLE', ...(error.evidence ? { evidence: error.evidence } : {}) }; }
    }
    if (request?.reveal === 'config') {
      if (!state) return { code: 'STATE_REQUIRED' };
      const file = path.join(state, 'config.toml');
      const present = await fs.stat(file).then(entry => entry.isFile(), () => false);
      shell.showItemInFolder(present ? file : state);
      return { revealed: present ? 'config' : 'state' };
    }
    if (request?.open === 'config') {
      if (!state) return { code: 'STATE_REQUIRED' };
      const file = path.join(state, 'config.toml');
      if (!await fs.stat(file).then(entry => entry.isFile(), () => false)) return { code: 'CONFIG_FILE_ABSENT' };
      try { return await shell.openPath(file) ? { code: 'CONFIG_OPEN_FAILED' } : { opened: true }; }
      catch { return { code: 'CONFIG_OPEN_FAILED' }; }
    }
    if (typeof request?.state === 'string') {
      if (!recent.paths.includes(request.state)) return { connection: 'STATE_REQUIRED' };
      void reopen(request.state);
      return { connection: 'ATTACHING' };
    }
    if (request?.pipeline === true) {
      if (!state) return { connection: 'STATE_REQUIRED' };
      await attachment;
      return sockets.pipeline();
    }
    if (request?.attach === true) await reattach({ start: request.start === true });
    await attachment;
    return sockets.connection();
  });
  ipcMain.handle('frames:send', (_event, attachment, bytes) => sockets.send(attachment, bytes));
  ipcMain.handle('frames:close', (_event, attachment) => sockets.close(attachment));

  app.on('will-quit', event => {
    event.preventDefault();
    sockets.end().finally(() => { app.exit(process.exitCode ?? 0); });
  });
  for (const signal of ['SIGINT', 'SIGTERM']) process.on(signal, () => app.quit());

  app.on('window-all-closed', () => app.quit());
  app.whenReady().then(ready).catch(error => { console.error(error); app.exit(1); });
  async function ready() {
    if (!app.isPackaged && app.dock) {
      app.dock.setIcon(path.join(here, 'build/dock.png'));
    }
    const window = new BrowserWindow({
      useContentSize: true, width: 1600, height: 1050, show: false,
      minWidth: MINIMUM_WINDOW.width, minHeight: MINIMUM_WINDOW.height,
      backgroundColor: '#101114', title: 'Circular',
      titleBarStyle: 'hiddenInset',
      webPreferences: { preload: path.join(here, 'preload.mjs'), contextIsolation: true,
        nodeIntegration: false, sandbox: false, spellcheck: false, backgroundThrottling: !shot },
    });
    documentFrames = window.webContents;
    let loaded = false;
    window.webContents.on('render-process-gone', () => { loaded = false; });
    window.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));
    window.webContents.on('will-navigate', event => event.preventDefault());
    async function handoff() {
      if (!loaded) return {};
      try {
        const answer = await window.webContents.executeJavaScript('window.Product?.handoff?.()');
        if (answer === null || typeof answer !== 'object') return {};
        return { pipeline: typeof answer.pipeline === 'string' ? answer.pipeline : undefined };
      } catch (error) { console.error('handoff', readFailureCode(error)); return {}; }
    }
    async function loadCanvas({ pipeline } = {}) {
      const query = { ...(state && !defaultState ? { state } : {}),
        ...(value('--theme') ? { theme: value('--theme') } : {}),
        ...(pipeline ? { pipeline } : {}), ...(recent.code ? { recentCode: recent.code } : {}) };
      await window.loadFile(path.join(here, 'float.html'), { query });
      loaded = true;
    }
    async function changeState({ chosen, start = true, pipeline } = {}) {
      if (attaching) return;
      attaching = true;
      let settled;
      attachment = new Promise(resolve => { settled = resolve; });
      try {
        const carried = !chosen || chosen === state ? await handoff() : {};
        await sockets.endPipeline();
        if (chosen && chosen !== state) defaultState = false;
        if (chosen) state = chosen;
        try { recent = { paths: await rememberState(recentFile, state) }; }
        catch (error) { recent = { paths: recent.paths, code: error.code ?? 'RECENT_WRITE_FAILED' }; }
        installMenu();
        await loadCanvas({ pipeline: carried.pipeline ?? pipeline });
        if (!shot) window.show();
        await sockets.attach(start);
      } finally { attaching = false; settled(); }
    }
    reopen = chosen => changeState({ chosen });
    create = async () => {
      if (attaching) return { code: 'ATTACHING' };
      let chosen;
      try { chosen = await createState(dialog, { recent: recent.paths, home: app.getPath('home') }); }
      catch (error) { return { code: error.code ?? 'PROJECT_CREATE_FAILED' }; }
      if (chosen === undefined) return { created: false };
      void changeState({ chosen });
      return { created: true };
    };
    open = async () => {
      if (attaching) return { code: 'ATTACHING' };
      const chosen = await chooseState(dialog);
      if (chosen === undefined) return { opened: false };
      if (chosen === state) void sameState('start-daemon', { start: true });
      else void changeState({ chosen });
      return { opened: true };
    };
    const act = action => {
      const name = JSON.stringify(action);
      return window.webContents.executeJavaScript(
        `Boolean(window.Product?.actions?.[${name}]) && (window.Product.actions[${name}](), true)`).catch(() => false);
    };
    async function sameState(action, options = { start: false }) {
      if (!state) return;
      if (!(await act(action))) await changeState(options);
    }
    function installMenu() {
      const project = Boolean(state);
      Menu.setApplicationMenu(Menu.buildFromTemplate([
        { role: 'appMenu' },
        { label: 'File', submenu: [
          { label: 'Reconnect', enabled: project, click: () => sameState('connection') },
          { label: 'Start Daemon', enabled: project, click: () => sameState('start-daemon', { start: true }) },
          { label: 'Project Settings…', click: () => act('settings') },
          { type: 'separator' },
          { role: 'close' },
        ] },
        { label: 'Edit', submenu: [
          { label: 'Undo', accelerator: 'CmdOrCtrl+Z', enabled: project, click: (_item, focused, event) =>
            event?.triggeredByAccelerator ? focused?.webContents.undo() : act('undo') },
          { label: 'Redo', accelerator: 'Shift+CmdOrCtrl+Z', enabled: project, click: (_item, focused, event) =>
            event?.triggeredByAccelerator ? focused?.webContents.redo() : act('redo') },
          { type: 'separator' },
          { role: 'cut' }, { role: 'copy' }, { role: 'paste' }, { role: 'selectAll' },
        ] },
        { label: 'View', submenu: [
          { role: 'togglefullscreen' },
        ] },
        { role: 'windowMenu' },
        { role: 'help', submenu: [
          { label: 'Getting Started', click: async () => {
            if (await act('guide')) return;
            const answer = await openGuide();
            if (answer.code) {
              console.error(answer.code);
              dialog.showErrorBox('Getting Started Guide', reasonText(answer.code));
            }
          } },
        ] },
      ]));
    }
    async function reattachSession({ start = false } = {}) {
      if (attaching || !state) return;
      attaching = true;
      try { await sockets.attach(start); }
      finally { attaching = false; }
    }
    reattach = reattachSession;
    installMenu();
    if (!state) {
      await loadCanvas();
    } else await changeState({ pipeline: value('--pipeline') });
    if (!shot) window.show();
    if (shot) {
      try {
        const ready = await window.webContents.executeJavaScript('window.floatReady');
        if (ready !== true) throw new Error('Capture failed because the pipeline did not load');
        await window.webContents.executeJavaScript(`(async () => {
          await document.fonts.ready;
          await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
        })()`);
        await fs.mkdir(path.dirname(path.resolve(shot)), { recursive: true });
        await fs.writeFile(path.resolve(shot), (await window.webContents.capturePage()).toPNG());
        console.log(`capture: ${path.resolve(shot)}`);
      } catch (error) { console.error(error); process.exitCode = 1; }
      window.close();
    }
  }
}
