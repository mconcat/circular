import { esc } from '../renderer/authoring-forms.mjs';
import { boundProgram, forgetReading, loginReading, loginRows, versionOf } from '../renderer/harness-binding.mjs';
import { codeText, inSpace, loginReasons, reasonText, refusalCode } from '../renderer/reasons.mjs';
import { runWords, settingText, setupWords as words } from '../renderer/record-words.mjs';
import { refreshHarnessPath } from '../renderer/edit.mjs';
import { transitionAnswer } from '../renderer/session.mjs';
import { evidenceCause } from '../renderer/connection-evidence.mjs';

export function shellAnswerCode(answer) {
  const pathCode = answer.evidence?.step === 'harness-path' ? answer.evidence.error?.code : undefined;
  return inSpace('LedgerTransition', pathCode) ?? refusalCode(answer);
}

export function failure(refusal) {
  const code = shellAnswerCode(refusal);
  return [reasonText(code), refusal.message, ...evidenceCause(refusal.evidence).split('\n').filter(line => line.trim())]
    .filter(Boolean).map(line => `<p class="said" data-reason="${esc(codeText(code))}">${esc(line)}</p>`).join('');
}

const loginText = ({ reason, status, account }) => (status === 'not_logged_in' ? '× ' : '')
  + (loginReasons[reason] ?? reason) + (account == null ? '' : ` (${account})`);

export function harnessList(redraw, pathRead = {}) {
  let facts, login;
  function project(next) {
    const reading = loginReading(next.sessions);
    const changed = reading !== login || facts.found !== next.found || facts.bound !== next.bound
      || facts.foundError !== next.foundError || facts.boundError !== next.boundError;
    facts = next;
    if (reading !== login) {
      login = reading;
      reading.done.then(() => { if (login === reading) redraw(); });
    }
    return changed;
  }
  function rows(programs) {
    return (facts.found ?? []).map(({ name, found, settings, version: candidateVersion }) => {
      const binding = facts.bound?.find(row => row.name === name && boundProgram(row) != null);
      const detected = binding?.program ?? found;
      const program = programs?.get(name) ?? detected;
      const chosen = program !== detected;
      const answer = binding ? login.boundValue : login.candidatesValue;
      const values = binding?.savedSettings;
      const choices = settings.map(setting => ({
        ...setting, selected: values && Object.hasOwn(values, setting.name) ? values[setting.name] : setting.default,
      }));
      const measured = chosen ? [] : loginRows(login, name, { binding, found });
      const measuredVersion = versionOf(login, facts.found, name, { binding, found });
      const version = chosen ? { status: 'unknown', installed: null,
        minimum: measuredVersion?.minimum ?? candidateVersion?.minimum,
        update: measuredVersion?.update ?? candidateVersion?.update } : measuredVersion;
      const unsupported = version?.status === 'unsupported';
      const versionLine = unsupported ? runWords.versionUnsupported(version.installed, version.minimum)
        : version?.status === 'unknown' ? runWords.versionUnknown(version.minimum)
        : version?.installed ? runWords.installedVersion(version.installed) : '';
      const checking = Boolean(program && !chosen && !answer);
      const signed = measured.length > 0 && measured.every(row => row.status === 'logged_in');
      const unsigned = measured.some(row => row.status === 'not_logged_in');
      const text = measured.map(loginText).join('\n');
      const signinStatus = checking ? words.checking : text || loginReasons.not_checked;
      const status = unsupported ? versionLine : [versionLine, signinStatus].filter(Boolean).join('\n');
      return { name, program, binding, choices, measured, version, unsupported, versionLine, checking, signed, unsigned, status };
    });
  }
  function forget() {
    forgetReading();
    project(facts);
  }
  return {
    project, rows, forget,
    get facts() { return facts; },
    get errors() {
      const held = [facts.foundError, facts.boundError].filter(code => code != null);
      const checks = [login.candidatesValue?.error, login.boundValue?.error].filter(code => code != null);
      return { held, shown: [...new Set([...held, ...checks])] };
    },
    async refresh() {
      const { sessions, reread } = facts;
      let refusal;
      try { refusal = transitionAnswer(await refreshHarnessPath(sessions.daemon)).refusal; }
      catch (error) { refusal = { code: error.code ?? 'EDIT_UNAVAILABLE', message: error.message, evidence: error.evidence }; }
      if (facts.sessions !== sessions) return;
      pathRead.pathRefusal = refusal;
      forget();
      redraw();
      await Promise.all([reread(), login.done]);
    },
    readFailures() {
      return (pathRead.pathRefusal ? failure(pathRead.pathRefusal) : '') + this.errors.shown.map(code => failure({ code })).join('');
    },
  };
}

const tone = row => row.unsupported || row.unsigned ? 'negative' : row.signed ? '' : 'quiet';
const factHTML = (label, content, style) =>
  `<div class="fact r"><span class="k">${esc(label)}</span><span class="value v ${style}">${content}</span></div>`;
export const fact = (label, value, style = '') => factHTML(label, esc(value), style);
export const signInCommand = line => line.status !== 'logged_in' && line.sign_in != null
  ? fact(words.signInCommand, line.sign_in, 'path command') : '';
export const updateCommand = row => (row?.unsupported || row?.version?.status === 'unknown') && row.version.update != null
  ? fact(words.updateCommand, row.version.update, 'path command') : '';

export function versionFacts(row) {
  if (!row?.versionLine) return '';
  return fact(words.version, row.versionLine, row.unsupported ? 'negative' : '') + updateCommand(row);
}

export function signInFacts(row) {
  if (!row.measured.length) return fact(words.check, row.status, tone(row));
  return row.measured.map(line => {
    const unsigned = line.status === 'not_logged_in';
    const status = fact(words.check, loginText(line), tone({ unsigned, signed: line.status === 'logged_in' }));
    return status + signInCommand(line);
  }).join('');
}

function settingRows(row, editable) {
  const declared = row.choices.map(({ name, selected, choices }) => {
    const options = choices.map(({ value }) => {
      const on = value === selected;
      const style = `class="fm-op${on ? ' on' : ''}"`;
      return editable
        ? `<button type="button" ${style} data-name="${esc(row.name)}" data-setting="${esc(name)}" data-value="${esc(value)}" aria-pressed="${on}">${esc(value)}</button>`
        : `<span ${style}>${esc(value)}</span>`;
    });
    const path = choices.find(choice => choice.value === selected)?.path;
    if (path != null) options.push(`<span class="choice-path">${esc(path)}</span>`);
    return factHTML(settingText(name), options.join(''), 'ins setting-choices');
  });
  const other = Object.entries(row.binding?.savedSettings ?? {})
    .filter(([key]) => !row.choices.some(setting => setting.name === key))
    .map(([key, value]) => fact(settingText(key), value, 'path'));
  return [...declared, ...other].join('');
}

export function candidate(row, { selected, pending, refusal, manual } = {}) {
  const selectable = selected !== undefined;
  const name = esc(row.name);
  const missing = runWords.programNotFound(row.name);
  const path = row.program ?? (selectable ? '' : missing);
  const saved = selectable ? Object.entries(row.binding?.savedSettings ?? {})
    .map(([key, value]) => `<small>${esc(key)}=${esc(value)}</small>`).join('') : '';
  const content = `<b>${name}</b><span class="path" title="${esc(path)}">${esc(path)}${saved}</span>`;
  if (selectable) return `<button type="button" class="candidate" data-name="${name}" aria-pressed="${Boolean(selected)}"`
    + `${pending ? ' disabled' : ''}>${content}<span class="status ${tone(row)}">${esc(row.program ? row.status : missing)}</span></button>`;
  const manualForm = manual === undefined ? ''
    : `<form class="manual-path" data-name="${name}"><input type="text" value="${esc(manual)}" placeholder="/path/to/${name}" aria-label="${name} program path" spellcheck="false" autocomplete="off"${pending ? ' disabled' : ''} /><button type="submit"${pending ? ' disabled' : ''}>${esc(runWords.bind)}</button><button type="button" data-cancel="${name}"${pending ? ' disabled' : ''}>×</button></form>`;
  return `<div class="candidate" role="group" aria-label="${name}">${content}<button type="button" data-name="${name}"${pending ? ' disabled' : ''}>${esc(words.choose)}</button>`
    + manualForm + settingRows(row, Boolean(row.binding) && !pending) + versionFacts(row) + signInFacts(row)
    + (refusal ? failure(refusal) : '') + '</div>';
}
