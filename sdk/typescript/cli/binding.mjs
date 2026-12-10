import { EXIT, UsageError, refusalLine } from './common.mjs';

/** The session's codes for a binding request that may have reached the daemon without an answer. */
const UNANSWERED = new Set(['SESSION_CLOSED', 'REQUEST_TIMED_OUT', 'TRANSPORT_FAILED']);

/** Repeated --setting arguments share one spelling for harness and terminal bindings. */
export function parseSettings(argv) {
  const settings = Object.create(null), remaining = [];
  for (let index = 0; index < argv.length; index += 1) {
    if (argv[index] !== '--setting') { remaining.push(argv[index]); continue; }
    const value = argv[++index];
    const equal = value?.indexOf('=') ?? -1;
    if (equal < 1 || /[\x00-\x1f\x7f]/.test(value)) throw new UsageError('--setting requires key=value without control characters');
    const key = value.slice(0, equal);
    if (Object.hasOwn(settings, key)) throw new UsageError(`duplicate setting: ${key}`);
    settings[key] = value.slice(equal + 1);
  }
  return { settings, remaining };
}

/** Only a request timeout proves that the command was sent. */
export function bindingAnswerLost(command, error, settings) {
  if (!UNANSWERED.has(error?.code)) throw error;
  const sent = error.code === 'REQUEST_TIMED_OUT'
    ? `was sent, but no reply arrived (${error.message})`
    : `received no reply (${error.message}). Delivery could not be confirmed`;
  return Object.assign(new Error(`${command} ${sent}. `
    + 'It is unclear whether the daemon saved or refused the request.'), { answerLost: true, cause: error, settings });
}

export function settingsMatch(sent, saved) {
  return saved !== undefined && Object.keys(saved).length === Object.keys(sent).length
    && Object.entries(sent).every(([key, value]) => Object.hasOwn(saved, key) && saved[key] === value);
}

export function bindingResultText(kind, name, program, { changed, confirmedBy }) {
  if (confirmedBy) {
    return program === null
      ? `No reply. ${confirmedBy} lists no saved ${kind} binding for ${name}`
      : `No reply. ${confirmedBy} lists ${name} as ${program} with the requested settings`;
  }
  if (program === null) {
    return changed ? `removed the saved ${kind} binding for ${name}` : `no saved ${kind} binding for ${name} to remove`;
  }
  return changed ? `saved ${name} as ${program}` : `${name} is already saved as ${program}`;
}

export function formatBindingTable(header, rows) {
  const table = [header, ...rows];
  const widths = header.slice(0, -1).map((_, i) => Math.max(...table.map(row => row[i].length)));
  return table.map(row => row.map((cell, i) => i < widths.length ? cell.padEnd(widths[i]) : cell).join('  ') + '\n').join('');
}

/** After a lost answer, read the saved binding on a fresh session before reporting success. */
export async function applyBinding({ kind, command, queryName, state, name, program, declaration, io, set, readSaved }, report) {
  let receipt, settings, binding;
  try {
    const result = await set();
    if (result.answer[0] !== 1n) throw refusalLine(command, result.answer[1], 'LedgerTransition');
    settings = result.settings;
    receipt = { changed: result.answer[1].changed };
  } catch (error) {
    if (!error?.answerLost) throw error;
    settings = error.settings;
    let problem;
    try {
      binding = await readSaved();
      if ((binding?.program ?? null) !== program || (program !== null && !settingsMatch(settings, binding?.settings))) {
        problem = `does not show ${program === null ? `${name} removed` : `${name} saved as ${program}`} yet`;
      } else if (declaration !== undefined) {
        problem = 'does not report the saved declaration';
      }
    } catch { problem = 'could not be read'; }
    if (problem) {
      const verb = program === null ? 'unbind' : 'bind';
      io.stderr.write(`circular ${kind}: ${error.message} ${queryName} ${problem}; `
        + `check with circular ${kind} list --state ${state}. You can repeat ${verb} because ${verb} is idempotent.\n`);
      return EXIT.WAIT;
    }
    receipt = { confirmedBy: queryName };
  }
  await report({ receipt, settings, binding });
  return EXIT.OK;
}
