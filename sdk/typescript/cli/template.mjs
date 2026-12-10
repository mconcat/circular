/** Shipped SDK programs are prepared locally and applied by the edit host. */
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { EXIT, TargetError, UsageError, failure, packageRoot, parseFlags, requirePipeline, requireState, writeJson } from './common.mjs';
import { approveProgram, EDIT_DIRECTORY } from '../edit/workflow.mjs';
import { copyProgram } from '../edit/current.mjs';
import { executeProgram } from '../edit/execution.mjs';
import { deltaLine } from './commit-delta.mjs';

export const usage = `usage: circular template list [--json]
       circular template deploy <name> --state <dir> --pipeline <hex> [template options...]

list    shows each installed template and its first nonblank README line, if any.
deploy  prepares the template's SDK source in the edit directory under the state directory and
        applies it through the same host as circular edit --approve. The result lists the saved
        program, current reconstruction, commit delta, actors ({scope, local}) and declared
        webhook listeners. The command exits 4 if the daemon does not respond or the commit outcome
        is unknown.
        --if-unauthored checks the root scope. If already authored, it skips the commit and returns { committed: false, authoringRevision: "At" }.

Read templates/<name>/README.md for what each one declares and what it needs installed.
`;

export const templatesRoot = path.join(packageRoot, 'templates');

export function listTemplates(root = templatesRoot) {
  if (!fs.existsSync(root)) return [];
  return fs.readdirSync(root, { withFileTypes: true })
    .filter(entry => entry.isDirectory() && fs.existsSync(path.join(root, entry.name, 'prepare.mjs')))
    .map(entry => {
      const readme = path.join(root, entry.name, 'README.md');
      const summary = fs.existsSync(readme)
        ? (fs.readFileSync(readme, 'utf8').split('\n').find(line => line.trim().length > 0) ?? '').replace(/^#+\s*/, '').trim()
        : null;
      return { name: entry.name, directory: path.join(root, entry.name), summary };
    })
    .sort((left, right) => (left.name < right.name ? -1 : 1));
}

export async function main(argv, io = process, dependencies = {}) {
  const action = argv[0];
  const templateHelp = action === 'deploy' && argv[1] && !argv[1].startsWith('-');
  const help = argv.includes('--help') || argv.includes('-h');
  if (help && !templateHelp) {
    io.stdout.write(usage);
    return EXIT.OK;
  }
  if (action !== 'list' && action !== 'deploy') {
    io.stderr.write(`circular template: choose list or deploy\n${usage}`);
    return EXIT.USAGE;
  }
  let state;
  try {
    if (action === 'list') {
      const options = parseFlags(argv.slice(1), { flags: { '--json': 'json' } });
      if (options.positional.length) throw new UsageError('list takes no positional arguments');
      const templates = listTemplates();
      if (options.json) writeJson(io, { root: templatesRoot, templates });
      else if (templates.length === 0) io.stdout.write(`no templates are installed in ${templatesRoot}\n`);
      else for (const template of templates) io.stdout.write(`${template.name}\t${template.summary ?? '(no README)'}\n`);
      return EXIT.OK;
    }
    const name = argv[1];
    if (name === undefined || name.startsWith('-')) throw new UsageError('give the template name immediately after deploy');
    const template = listTemplates().find(entry => entry.name === name);
    if (!template) {
      throw new TargetError(`no template named ${name}; this installation ships ${listTemplates().map(entry => entry.name).join(', ') || '(none)'}`);
    }
    const preparation = await import(pathToFileURL(path.join(template.directory, 'prepare.mjs')).href);
    if (help) { io.stdout.write(`${preparation.usage}\n`); return EXIT.OK; }
    const args = argv.slice(2);
    const flag = args.indexOf('--if-unauthored');
    const ifUnauthored = flag !== -1;
    if (ifUnauthored) args.splice(flag, 1);
    const options = preparation.parseArguments(args);
    const pipeline = requirePipeline(options);
    state = requireState(options);
    let execution, directory;
    const prepare = async () => {
      const program = await preparation.prepare(options);
      const edit = path.join(state, EDIT_DIRECTORY);
      fs.mkdirSync(edit, { recursive: true, mode: 0o700 });
      directory = fs.mkdtempSync(path.join(edit, 'template-'));
      const file = copyProgram(program, path.join(directory, 'program'), 'main.ts');
      return { directory, file };
    };
    const target = ifUnauthored ? { prepare } : await prepare();
    const result = await approveProgram({ state, pipeline, approve: true, ifUnauthored, ...target }, {
      openSession: dependencies.openSession,
      executeProgram: async (...args) => {
        execution = await executeProgram(...args);
        return execution;
      },
    });
    if (result.committed === false) {
      writeJson(io, result);
      return EXIT.OK;
    }
    const webhooks = execution.commands
      .filter(command => command.kind === 'UpsertActor' && command.declaration.actorType === 'webhook')
      .map(command => ({
        actor: command.actor.value,
        listen: command.declaration.config.listen,
        path: command.declaration.config.path ?? '/',
      }));
    const actors = execution.commands.filter(command => command.kind === 'UpsertActor')
      .map(command => command.actor.value);
    writeJson(io, { ...result, session: directory, actors, webhooks });
    io.stderr.write(`circular template: deployed ${name}: ${deltaLine(result.delta)}`
      + (webhooks.length ? `; webhook ${webhooks.map(entry => `http://${entry.listen}${entry.path}`).join(', ')}` : '') + '\n');
    return EXIT.OK;
  } catch (error) {
    if (error instanceof UsageError) { io.stderr.write(`circular template: ${error.message}\n${usage}`); return EXIT.USAGE; }
    return failure(io, 'circular template', error, { state, argv });
  }
}
