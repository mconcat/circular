#!/usr/bin/env node

import process from 'node:process';

const tree = [
  ['edit', 'open a session to review and apply one SDK change program'],
  ['daemon', 'start, stop, restart, inspect or register the daemon for a state directory, or read its logs'],
  ['doctor', 'check the installation, state directory and harness sign-in status. The sign-in check may write to the harness\'s own files'],
  ['bugreport', 'write a local bug report without uploading it'],
  ['version', 'show the CLI version and, with --state, the installed daemon\'s version'],
  ['harness', 'list harness bindings for a state directory and programs the daemon found, or bind or unbind a harness'],
  ['terminal', 'list terminal bindings and their destinations for a state directory, or bind or unbind a terminal'],
  ['pipeline', 'list the pipelines the daemon holds, or create, rename, retire, pause or resume one'],
  ['journal', 'read recorded actor events or rejected inputs from a pipeline journal'],
  ['secret', 'list, set or delete secret entries in a state directory\'s 0600 vault'],
  ['template', 'list the templates this installation ships, or deploy one'],
];

const help = `usage: circular <command> [options]

${tree.map(([verb, summary]) => `       circular ${verb.padEnd(10)} ${summary}`).join('\n')}

Use --version to print the same version as circular version.
Use circular <command> --help for that command's options.

For commands that use a state directory, specify it with --state <absolute directory>.
Options come only from arguments. No environment variable configures this command line.
Exit codes: 0 done, 1 the target failed, 2 the request was malformed, 3 the registrar refused
the state location (daemon install|uninstall pass its code through), 4 the daemon has not
answered yet, or a commit or binding got no answer that could be read (the message
says what became of it) and the record (the commit record, daemon.harnesses or agent.terminals)
does not show it. Follow the command’s instructions before retrying.
`;

const modules = {
  '__edit-evaluate': './edit/evaluate.mjs',
  edit: './edit/cli.mjs',
  daemon: './cli/daemon.mjs',
  doctor: './cli/doctor.mjs',
  bugreport: './cli/bugreport.mjs',
  version: './cli/version.mjs',
  harness: './cli/harness.mjs',
  terminal: './cli/terminal.mjs',
  template: './cli/template.mjs',
  pipeline: './cli/pipeline.mjs',
  journal: './cli/journal.mjs',
  secret: './cli/secret.mjs',
};

const [verb, ...rest] = process.argv.slice(2);
if (verb === '--version' || verb === '-v') {
  const { cliIdentity } = await import('./cli/common.mjs');
  const identity = await cliIdentity();
  process.stdout.write(`circular ${identity.version} (${identity.commit})\n`);
} else if (verb === '--help' || verb === '-h') {
  process.stdout.write(help);
} else if (Object.hasOwn(modules, verb)) {
  const { main } = await import(modules[verb]);
  process.exitCode = await main(rest);
} else {
  process.stderr.write(`${verb === undefined ? '' : `circular: unknown command ${JSON.stringify(verb)}\n`}${help}`);
  process.exitCode = 2;
}
