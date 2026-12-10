import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { setupWalk } from '../float/walk.mjs';
import { author } from '../float/author.mjs';
import { forgetReading, harnessNeeds } from '../renderer/harness-binding.mjs';
import { applicationOf, applicationCodes } from '../renderer/authoring-forms.mjs';
import { runWords, setupWords } from '../renderer/record-words.mjs';
import { reasonText, systemOutcomeReason, deadLetterReasonParts, detailText, healthIssueCode, pauseLabel, forcePauseLabel } from '../renderer/reasons.mjs';
import { identity } from '../renderer/query.mjs';
import { setupState } from '../bridge/desktop.mjs';
import { units } from './source-unit.mjs';

function mockDocument() {
  const makeElement = tag => {
    const attrs = new Map();
    const listeners = [];
    let html = '';
    const el = {
      tagName: tag.toUpperCase(),
      className: '',
      tabIndex: 0,
      isConnected: true,
      dataset: {},
      setAttribute(name, value) { attrs.set(name, String(value)); },
      getAttribute(name) { return attrs.get(name) ?? null; },
      contains() { return false; },
      focus() {},
      addEventListener(type, fn) { listeners.push({ type, fn }); },
      get innerHTML() { return html; },
      set innerHTML(value) { html = String(value); },
      get buttons() {
        return [...html.matchAll(/<button\b([^>]*)>/g)].map(([, raw]) => {
          const action = /\bdata-action="([^"]+)"/.exec(raw)?.[1];
          const name = /\bdata-name="([^"]+)"/.exec(raw)?.[1];
          const disabled = /\bdisabled\b/.test(raw);
          return {
            disabled,
            dataset: { ...(action ? { action } : {}), ...(name ? { name } : {}) },
            hasAttribute: attr => (attr === 'data-name' && name !== undefined) || (attr === 'data-action' && action !== undefined),
            focus() {},
            async click() {
              for (const listener of listeners) {
                if (listener.type === 'click') await listener.fn({ target: { closest: () => this } });
              }
            },
          };
        });
      },
      querySelector(selector) {
        const actionMatch = /^button\[data-action="([^"]+)"\]$/.exec(selector);
        if (actionMatch) return el.buttons.find(b => b.dataset.action === actionMatch[1]) ?? null;
        return null;
      },
      querySelectorAll(selector) {
        if (selector === 'button:not(:disabled)') return el.buttons.filter(b => !b.disabled);
        return [];
      },
    };
    return el;
  };
  return {
    activeElement: null,
    createElement: makeElement,
  };
}

function makeSessions({ harnessPath = null, candidates = [], bound = [], onRefreshPath = () => {} } = {}) {
  const holdQuery = resolvePage => () => {
    let sentName;
    return {
      async send(_partition, _verb, payload) { sentName = payload.name; },
      async next() {
        return { kind: { partition: 'Query', verb: 'QueryResult' }, payload: [1n, resolvePage(sentName)] };
      },
      release() {},
    };
  };
  const daemon = {
    established: { target: { kind: 'Daemon' } },
    hold: holdQuery(name => {
      if (name === 'daemon.harnesses') return { anchor: { harness_path: harnessPath }, items: [], terminal: 2n };
      if (name === 'agent.harness-candidates') return { anchor: null, items: candidates, terminal: 2n };
      throw new Error(`unexpected daemon query ${name}`);
    }),
    async exchange(partition, verb, payload) {
      assert.equal(partition, 'LedgerTransition');
      assert.equal(verb, 'SetAgentHarness');
      if (payload.harness_path) {
        onRefreshPath(payload);
        harnessPath = '/opt/homebrew/bin:/usr/bin';
      }
      return { kind: { partition, verb: 'TransitionResult' }, payload: [1n, { at: null, changed: true }] };
    },
  };
  const pipeline = {
    established: { target: { kind: 'Pipeline' } },
    hold: holdQuery(name => {
      assert.equal(name, 'agent.harnesses');
      return { anchor: bound, items: bound, terminal: 2n };
    }),
  };
  return { daemon, pipeline };
}

test('setupWalk auto-refreshes unsaved harness_path and guides updating an unsupported harness', async () => {
  const prevDoc = globalThis.document;
  globalThis.document = mockDocument();
  try {
    forgetReading();
    let refreshed = 0;
    const candidates = [
      {
        name: 'claude',
        found: '/opt/bin/claude',
        transports: ['pty'],
        config_keys: [],
        settings: [],
        login: [{ account: null, home: '/home/user', status: 'logged_in', reason: 'confirmed', sign_in: 'claude' }],
        version: { status: 'unsupported', installed: '2.1.200', minimum: '2.1.258', update: 'claude update' },
      },
    ];
    const sessions = makeSessions({
      harnessPath: null,
      candidates,
      onRefreshPath: () => { refreshed += 1; },
    });
    let rereads = 0;
    const walk = setupWalk({
      connect: async () => ({ setup: true, actors: [] }),
      choose: async () => '/opt/bin/claude-new',
      pipeline: '0'.repeat(64),
      projected: () => true,
      finished: () => {},
    });
    walk.project({ kind: 'Absent' }, {
      sessions,
      reread: async () => { rereads += 1; },
      found: candidates,
      bound: [],
      foundError: null,
      boundError: null,
    });
    await new Promise(resolve => setTimeout(resolve, 25));
    assert.equal(refreshed, 1, 'initial onboarding open refreshes login-shell PATH when harness_path is null');
    assert.equal(rereads, 1);
    assert.match(walk.root.innerHTML, /v2\.1\.200 installed · requires v2\.1\.258\+/);
    assert.match(walk.root.innerHTML, /claude update/);
    const startBtn = walk.root.querySelector('button[data-action="start"]');
    const chooseBtn = walk.root.querySelector('button[data-action="choose"]');
    const refreshBtn = walk.root.querySelector('button[data-action="refresh"]');
    assert.ok(startBtn?.disabled, 'Start is disabled while the selected binary is unsupported');
    assert.ok(chooseBtn && !chooseBtn.disabled, 'Choose… remains available for an unsupported candidate');
    assert.ok(refreshBtn && !refreshBtn.disabled, 'Refresh remains available for an unsupported candidate');
  } finally {
    globalThis.document = prevDoc;
  }
});

test('switching harnesses after a refused manual path binds the new choice first, then compatible discoveries', async t => {
  const prior = globalThis.document;
  globalThis.document = mockDocument();
  t.after(() => { globalThis.document = prior; forgetReading(); });
  const state = '/project/state', pipeline = 'a'.repeat(64);
  const candidates = [
    { name: 'claude', found: '/opt/bin/claude', version: { status: 'compatible', installed: '1.2.3' } },
    { name: 'old', found: '/opt/bin/old', version: { status: 'unsupported', installed: '0.1.0' } },
    { name: 'codex', found: '/opt/bin/codex', version: { status: 'compatible', installed: '1.2.3' } },
  ].map(row => ({ ...row, version: { ...row.version, minimum: '1.0.0', update: null },
    transports: ['pty'], config_keys: [], settings: [], login: [] }));
  const calls = [];
  const run = async (_cli, args) => {
    calls.push(args);
    let answer;
    if (args[1] === 'path') answer = { state, changed: false };
    else if (args[1] === 'list') answer = { state, bindings: [], candidates };
    else if (args[1] === 'bind') {
      if (args[4] === '/chosen/outdated') return { code: 1, stdout: '', stderr: 'Unsupported version' };
      answer = { state, bound: args[2] };
    } else if (args[1] === 'deploy') answer = { committed: true, actors: [] };
    else throw new Error(`unexpected command ${args.join(' ')}`);
    return { code: 0, stdout: JSON.stringify(answer), stderr: '' };
  };
  const walk = setupWalk({
    connect: ({ setup }) => setupState({ state, cli: 'circular', setup, run }),
    choose: async () => '/chosen/outdated', pipeline, projected: () => true, finished: () => {},
  });
  walk.project({ kind: 'Absent' }, { found: candidates, bound: [], sessions: makeSessions({ candidates, harnessPath: '/opt/bin' }) });
  await new Promise(resolve => setImmediate(resolve));
  const button = action => walk.root.querySelector(`button[data-action="${action}"]`);
  await button('choose').click();
  await button('start').click();
  assert.match(walk.root.innerHTML, /Unsupported version/);
  assert.deepEqual(calls.filter(args => args[1] === 'bind').map(args => args[4]), ['/chosen/outdated']);
  assert.equal(calls.some(args => args[0] === 'template'), false);

  calls.length = 0;
  await walk.root.buttons.find(button => button.dataset.name === 'codex').click();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(button('start').disabled, false);
  await button('start').click();
  assert.deepEqual(calls.filter(args => args[1] === 'bind').map(args => args[4]), ['/opt/bin/codex', '/opt/bin/claude']);
  assert.deepEqual(calls.slice(-2).map(args => args.slice(0, 3)), [
    ['template', 'deploy', 'terminal-agent'], ['template', 'deploy', 'getting-started'],
  ]);
});

test('a failed start lets the user choose a new path, and a failed guide retries only the guide', async t => {
  const prior = globalThis.document;
  globalThis.document = mockDocument();
  t.after(() => { globalThis.document = prior; forgetReading(); });
  const pipeline = 'a'.repeat(64);
  const candidates = [{ name: 'agent', found: '/opt/bin/agent', transports: ['pty'], config_keys: [], settings: [], login: [],
    version: { status: 'unknown', installed: null, minimum: '1.2.3', update: 'agent update' } }];
  const facts = { found: candidates, bound: [], sessions: makeSessions({ candidates, harnessPath: '/opt/bin' }), reread: async () => {} };
  const calls = [];
  const replies = [
    { code: 'CLI_SETUP_FAILED', evidence: { step: 'deploy' } },
    { code: 'CLI_SETUP_FAILED', evidence: { step: 'deploy-guide' } },
    { actors: [{ scope: [], local: 'note' }] },
  ];
  let finished = false;
  const walk = setupWalk({
    connect: async request => { calls.push(request); return replies.shift(); },
    choose: async () => '/chosen/agent', pipeline, projected: () => true, finished: () => { finished = true; },
  });
  walk.project({ kind: 'Absent' }, facts);
  await new Promise(resolve => setImmediate(resolve));
  assert.match(walk.root.innerHTML, /Installed version unknown · requires v1\.2\.3\+/);
  assert.match(walk.root.innerHTML, /agent update/);
  const button = action => walk.root.querySelector(`button[data-action="${action}"]`);
  await button('start').click();
  const version = { ...candidates[0].version, installed: '1.3.0', status: 'compatible' };
  const bound = [{ name: 'agent', program: '/opt/bin/agent', saved: '/opt/bin/agent', version }];
  walk.project({ kind: 'Absent' }, { ...facts, bound });
  assert.match(walk.root.innerHTML, /v1\.3\.0/);
  await button('choose').click();
  assert.match(walk.root.innerHTML, /\/chosen\/agent/);
  assert.doesNotMatch(walk.root.innerHTML, /v1\.3\.0/);
  assert.match(walk.root.innerHTML, /Installed version unknown · requires v1\.2\.3\+/);
  assert.match(walk.root.innerHTML, /agent update/);
  await button('start').click();
  walk.project({ kind: 'At' }, facts);
  assert.match(walk.root.innerHTML, /Retry guide/);
  await button('start').click();
  assert.deepEqual(calls, [
    { setup: { pipeline, harness: 'agent', programs: {} } },
    { setup: { pipeline, harness: 'agent', programs: { agent: '/chosen/agent' } } },
    { reveal: 'guide', pipeline },
  ]);
  assert.equal(finished, true);
});

const appRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const sourceScript = fs.readFileSync(path.join(appRoot, 'float/source.mjs'), 'utf8');
const windowScript = fs.readFileSync(path.join(appRoot, 'float/parts/window.mjs'), 'utf8');
const sheetScript = fs.readFileSync(path.join(appRoot, 'float/parts/sheet.mjs'), 'utf8');

function buildHarnessProjector(graph) {
  const structural = () => false;
  const code = `${units(sourceScript, '  function nodeHarnessNames(', '  function usersByHarness(', '  function harnessOf(')}\nreturn { nodeHarnessNames, usersByHarness, harnessOf };`;
  return new Function('graph', 'harnessNeeds', 'structural', 'applicationOf', code)(graph, harnessNeeds, structural, applicationOf);
}

const buildPlateOf = new Function(
  'runWords',
  'reasonText',
  'deadLetterReasonParts',
  'forcePauseLabel',
  'pauseLabel',
  `${units(windowScript, 'const RESTING =', 'const droppedSub =', 'const PLATES =', 'function plateOf(')}\nreturn plateOf;`,
);

const buildRowsOf = new Function(
  'applicationCodes',
  'systemOutcomeReason',
  'reasonText',
  'runWords',
  'setupWords',
  'detailText',
  'healthIssueCode',
  'deadLetterReasonParts',
  'identity',
  'full',
  'alwaysAllow',
  'moreText',
  `${units(sheetScript, '  function rowsOf(')}\nreturn rowsOf;`,
);

test('agent resolves declared harness from config when access requirements are empty and renders Bind / Refresh / Choose… across waiting states', () => {
  const agentNode = {
    id: 'peer-agent',
    title: 'Worker Agent',
    declaration: {
      actorType: 'agent',
      config: {
        harness: 'claude',
      },
    },
  };
  const plateOf = buildPlateOf(runWords, reasonText, deadLetterReasonParts, forcePauseLabel, pauseLabel);
  const rowsOf = buildRowsOf(
    applicationCodes,
    systemOutcomeReason,
    reasonText,
    runWords,
    setupWords,
    detailText,
    healthIssueCode,
    deadLetterReasonParts,
    identity,
    new Set(),
    new Set(),
    () => '',
  );

  {
    const graph = {
      nodes: [agentNode],
      access: { items: [] },
      bindings: [{ name: 'claude', program: null, saved: false, application: null, version: null }],
      found: [{ name: 'claude', found: '/opt/bin/claude', version: { status: 'compatible', installed: '2.1.326', minimum: '2.1.258' } }],
    };
    const { usersByHarness, harnessOf } = buildHarnessProjector(graph);
    const harness = harnessOf(agentNode, usersByHarness());
    assert.equal(harness?.name, 'claude');
    const state = { state: 'waiting', reasons: ['harness_unbound'], harness, issue: { code: 'harness_unbound', detail: null } };
    const plate = plateOf(state);
    assert.equal(plate.kind, 'binding');
    const rows = rowsOf(state, plate);
    const handLabels = rows.flatMap(r => r.hands?.map(h => h.label) ?? []);
    assert.deepEqual(handLabels, [runWords.bind]);
  }

  {
    const graph = {
      nodes: [agentNode],
      access: { items: [] },
      bindings: [{
        name: 'claude',
        program: '/usr/local/bin/claude',
        saved: true,
        application: null,
        version: { status: 'unsupported', installed: '2.1.200', minimum: '2.1.258', update: 'claude update' },
      }],
      found: [{
        name: 'claude',
        found: '/usr/local/bin/claude',
        version: { status: 'unsupported', installed: '2.1.200', minimum: '2.1.258', update: 'claude update' },
      }],
    };
    const { usersByHarness, harnessOf } = buildHarnessProjector(graph);
    const harness = harnessOf(agentNode, usersByHarness());
    assert.equal(harness?.name, 'claude');
    const state = { state: 'waiting', reasons: ['harness_version_unsupported'], harness, issue: { code: 'harness_version_unsupported', detail: null } };
    const plate = plateOf(state);
    assert.equal(plate.kind, 'updateHarness');
    const rows = rowsOf(state, plate);
    const handLabels = rows.flatMap(r => r.hands?.map(h => h.label) ?? []);
    assert.deepEqual(handLabels, [setupWords.refresh, setupWords.choose]);
  }
});

test('updateHarness Refresh uses fresh graph state and binds newly discovered compatible candidate', async () => {
  const transitions = [];
  let currentGraph = {
    declared: { root: [] },
    nodes: [],
    edges: [],
    bindings: [{
      name: 'claude',
      program: '/usr/local/bin/claude',
      saved: true,
      version: { status: 'unsupported', installed: '2.1.200', minimum: '2.1.258' },
    }],
    found: [{
      name: 'claude',
      found: '/usr/local/bin/claude',
      version: { status: 'unsupported', installed: '2.1.200', minimum: '2.1.258' },
    }],
  };
  let nextCandidateAfterRefresh = {
    name: 'claude',
    found: '/opt/homebrew/bin/claude',
    version: { status: 'compatible', installed: '2.1.326', minimum: '2.1.258' },
  };
  let nextBindingAfterRefresh = currentGraph.bindings[0];

  const daemon = {
    established: { target: { kind: 'Daemon' } },
    hold(target) {
      let queryName;
      return {
        async send(_p, _v, payload) { queryName = payload?.name ?? target; },
        async next() {
          if (queryName === 'daemon.harnesses') {
            const saved = currentGraph.bindings[0]?.program;
            return {
              kind: { partition: 'Query', verb: 'QueryResult' },
              payload: [1n, {
                anchor: { harness_path: '/opt/homebrew/bin:/usr/bin' },
                items: saved ? [{ name: 'claude', saved, saved_settings: {}, saved_pool: null, saved_login: [] }] : [],
                terminal: 2n,
              }],
            };
          }
          throw new Error(`unexpected hold ${queryName}`);
        },
        release() {},
      };
    },
    async exchange(partition, verb, payload) {
      transitions.push(payload);
      return { kind: { partition, verb: 'TransitionResult' }, payload: [1n, { at: null, changed: true }] };
    },
  };

  const hand = author({
    session: {},
    daemon,
    writer: {},
    graph: () => currentGraph,
    ended: () => null,
    laid: n => n,
    place: () => {},
    draw: () => {},
    inputs: () => undefined,
    measure: () => ({ size: () => ({ w: 0, h: 0 }), print: () => {} }),
    rebound: async () => {
      currentGraph = {
        ...currentGraph,
        bindings: [nextBindingAfterRefresh],
        found: [nextCandidateAfterRefresh],
      };
    },
    reread: async () => {},
  });

  const staleHarness = {
    name: 'claude',
    program: '/usr/local/bin/claude',
    found: { path: '/usr/local/bin/claude', version: { status: 'unsupported', installed: '2.1.200', minimum: '2.1.258' } },
    version: { status: 'unsupported', installed: '2.1.200', minimum: '2.1.258' },
    users: ['Peer Endpoint'],
  };
  const rowsOf = buildRowsOf(
    applicationCodes,
    systemOutcomeReason,
    reasonText,
    runWords,
    setupWords,
    detailText,
    healthIssueCode,
    deadLetterReasonParts,
    identity,
    new Set(),
    new Set(),
    () => '',
  );
  const rows = rowsOf(
    { state: 'waiting', reasons: ['harness_version_unsupported'], harness: staleHarness, issue: { code: 'harness_version_unsupported', detail: null } },
    { kind: 'updateHarness' },
  );
  const refreshHand = rows.flatMap(r => r.hands ?? []).find(h => h.label === setupWords.refresh);
  assert.ok(refreshHand);

  const prevPath = process.env.PATH;
  process.env.PATH = '/opt/homebrew/bin:/usr/bin';
  try {
    const res1 = await refreshHand.send(hand);
    assert.equal(res1, true);
    const bindCalls = transitions.filter(p => Object.hasOwn(p, 'program'));
    assert.equal(bindCalls.length, 1);
    assert.equal(bindCalls[0].name, 'claude');
    assert.equal(bindCalls[0].program, '/opt/homebrew/bin/claude');

    transitions.length = 0;
    nextBindingAfterRefresh = {
      name: 'claude',
      program: '/usr/local/bin/claude',
      saved: true,
      version: { status: 'compatible', installed: '2.1.330', minimum: '2.1.258' },
    };
    const res2 = await refreshHand.send(hand);
    assert.equal(res2, true);
    const inPlaceBinds = transitions.filter(p => Object.hasOwn(p, 'program'));
    assert.equal(inPlaceBinds.length, 1);
    assert.equal(inPlaceBinds[0].name, 'claude');
    assert.equal(inPlaceBinds[0].program, '/usr/local/bin/claude');

    transitions.length = 0;
    nextBindingAfterRefresh = {
      name: 'claude',
      program: null,
      saved: false,
      version: null,
    };
    nextCandidateAfterRefresh = {
      name: 'claude',
      found: '/opt/homebrew/bin/claude',
      version: { status: 'compatible', installed: '2.1.330', minimum: '2.1.258' },
    };
    const res3 = await refreshHand.send(hand);
    assert.equal(res3, true);
    const unboundBinds = transitions.filter(p => Object.hasOwn(p, 'program'));
    assert.equal(unboundBinds.length, 1);
    assert.equal(unboundBinds[0].program, '/opt/homebrew/bin/claude');

    transitions.length = 0;
    nextBindingAfterRefresh = {
      name: 'claude',
      program: '/usr/local/bin/claude',
      saved: true,
      version: { status: 'unsupported', installed: '2.1.200', minimum: '2.1.258' },
    };
    nextCandidateAfterRefresh = {
      name: 'claude',
      found: '/usr/local/bin/claude',
      version: { status: 'unsupported', installed: '2.1.200', minimum: '2.1.258' },
    };
    const res4 = await refreshHand.send(hand);
    assert.equal(res4, true);
    assert.equal(transitions.filter(p => Object.hasOwn(p, 'program')).length, 0);
  } finally {
    process.env.PATH = prevPath;
  }
});

test('Start revalidates a saved executable downgraded after the chooser opened', async t => {
  const prior = globalThis.document;
  globalThis.document = mockDocument();
  t.after(() => { globalThis.document = prior; forgetReading(); });
  const state = '/project/state', saved = '/chosen/agent';
  const version = { status: 'compatible', installed: '2.0.0', minimum: '2.0.0', update: null };
  const candidate = { name: 'agent', found: '/opt/bin/agent', version,
    transports: ['pty'], config_keys: [], settings: [], login: [] };
  const bound = { name: candidate.name, program: saved, saved, version };
  const calls = [];
  const run = async (_cli, args) => {
    calls.push(args);
    if (args[1] === 'bind') return { code: 1, stdout: '', stderr: 'Unsupported installed version' };
    const reply = args[1] === 'list' ? { state, candidates: [candidate],
      bindings: [{ name: candidate.name, saved, version: { ...version, status: 'unsupported' } }] }
      : args[1] === 'path' ? { state, changed: false } : { committed: true, actors: [] };
    return { code: 0, stdout: JSON.stringify(reply), stderr: '' };
  };
  const walk = setupWalk({ pipeline: 'a'.repeat(64), projected: () => true, finished: () => assert.fail('setup completed'),
    choose: async () => saved, connect: ({ setup }) => setupState({ state, cli: 'circular', setup, run }) });
  walk.project({ kind: 'Absent' }, { found: [candidate], bound: [bound],
    sessions: makeSessions({ candidates: [candidate], harnessPath: '/opt/bin' }) });
  await new Promise(resolve => setImmediate(resolve));
  const button = action => walk.root.querySelector(`button[data-action="${action}"]`);
  assert.equal(button('start').disabled, false);
  await button('start').click();
  assert.deepEqual(calls.map(args => args[1]), ['path', 'list', 'bind']);
  assert.equal(calls.at(-1)[4], saved);
  assert.match(walk.root.innerHTML, /Unsupported installed version/);
  assert.equal(button('choose').disabled, false);
});

test('setup refuses a successful bind receipt for an executable listed as unsupported', async () => {
  const state = '/project/state', harness = 'agent', saved = '/chosen/program';
  const run = async (_cli, [command, action]) => {
    assert.equal(command, 'harness');
    const replies = {
      path: { state, changed: false },
      list: { state, candidates: [], bindings: [{ name: harness, saved, version: { status: 'unsupported' } }] },
      bind: { state, bound: harness, program: saved, confirmedBy: 'daemon.harnesses' },
    };
    return { code: 0, stdout: JSON.stringify(replies[action]), stderr: '' };
  };
  await assert.rejects(setupState({ state, run, setup: { harness, pipeline: 'a'.repeat(64), programs: {} } }),
    error => {
      assert.equal(error.code, 'CLI_SETUP_FAILED');
      assert.equal(error.evidence.step, 'harness-bind');
      assert.equal(error.evidence.harness, harness);
      assert.match(error.evidence.stderr, /unsupported/);
      return true;
    });
});
