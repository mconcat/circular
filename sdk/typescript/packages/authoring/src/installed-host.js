import { armName, CreateAdmission, CreateInputState } from '../../protocol/src/internal/closed-tables.js';
import { WireError, tagsFor } from '../../protocol/src/wire.js';
import { ValueBetaError } from '../../protocol/src/value.js';
import { DeclarationValueError } from '../../protocol/src/declaration-values.js';
import { circularError, exportMountName, guardHandle, runWithExecutionContext } from '@circular/core/internal';
import { compactTemplateCommands, makeDiagnostic, orderDiagnostics } from '@circular/generator/internal';
import ts from 'typescript';
import vm from 'node:vm';
import { Console } from 'node:console';
import { createExportCollector } from './export-surfaces.js';
import { generateProgramDeclarations } from './program-declarations.js';
import { isDeepStrictEqual } from 'node:util';
import * as core from '@circular/core';
import * as exportsRuntime from '@circular/exports';
import { deriveBoundaryPortId, sameValue } from '@circular/protocol';
import { declarationRow } from '@circular/protocol/internal/declaration-rows';
import { SCOPE_ROLES } from '@circular/core';
import { emitDeclaration, createCurrentActorHandle } from '@circular/core/internal';
import { actorCatalog, actorCreateAdmission, authoringEditAdmission, edit } from '@circular/client';
import { currentBaselineRejection, commitCommands, protocolExecutionRejected } from './lowering.js';
import { DEFAULT_EDGE_ATTRS, declarationAddressValue, edgeKeyFromDeclaration } from '@circular/protocol/declaration';
import { semanticPrepass, isPreparedProgram, authoringError } from './prepass.js';
import { resolvedPorts } from './actor-ports.js';
import { candidatePorts, resolveCandidatePorts } from './candidate-ports.js';
import { runWithCurrentNamespace } from './current-context.js';
import { hydrateCurrentProject } from './current-module.js';
import { exceptionDiagnostic } from './exception-diagnostic.js';
import { thrownSourceSpan } from './source-span.js';
import { declarationCommandFromValue, declarationPayloadValue } from '@circular/protocol/declaration';

const programConsole = new Console({ stdout: process.stderr, stderr: process.stderr });

/** A thrown program value keeps its code through the shared exception key rule. */
function programThrew(error, primary = null) {
  const wrapped = new Error(String(error?.message ?? error), { cause: error });
  wrapped.circularDiagnostics = [exceptionDiagnostic(makeDiagnostic('Host', 'authoring.execution-program-threw', primary), error)];
  return wrapped;
}
/** Whether `edit` threw because a codec refused a value before anything was sent. */
const refusedValue = error => error instanceof TypeError || error instanceof ValueBetaError || error instanceof WireError || error instanceof DeclarationValueError;
/** The key an origin is filed under: the command's own address, as its declaration row names it. */
function commandKey(command) {
  const row = declarationRow(command.kind);
  if (!row) return undefined;
  const key = declarationPayloadValue(command)[row.field];
  return Array.isArray(key) ? key[1] : key;
}
/**
 * Wire values decode as null-prototype objects (hostile-key safety) while authored literals are plain
 * objects; `isDeepStrictEqual` treats that prototype difference as inequality (measured live: map's
 * admitted config and authored_actor came back "unequal" while byte-identical). Compare structure only.
 */
function plain(value) {
  if (Array.isArray(value)) return value.map(plain);
  if (value instanceof Uint8Array || value === null || typeof value !== 'object') return value;
  return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, plain(item)]));
}
export function wireDeepEqual(left, right) { return isDeepStrictEqual(plain(left), plain(right)); }
function withSource(detail, span) {
  return detail.primary === null && span ? makeDiagnostic(detail.phase, detail.message, { kind: 'Source', span }, detail) : detail;
}
function atSource(span, action) {
  try { return action(); }
  catch (error) {
    if (Array.isArray(error?.circularDiagnostics)) {
      throw Object.assign(new Error(error.message, { cause: error }), {
        circularDiagnostics: error.circularDiagnostics.map(detail => withSource(detail, span)) });
    }
    throw programThrew(error, span ? { kind: 'Source', span } : null);
  }
}
async function admit(session, program, scope) {
  const table = new Map(), pairs = [], diagnostics = [];
  const refuse = details => {
    const error = new Error('authoring admission rejected');
    error.circularDiagnostics = orderDiagnostics(details, program.source.entry);
    throw error;
  };
  const catalog = await actorCatalog(session);
  if (catalog.status === 'rejected') refuse(protocolExecutionRejected(catalog).diagnostics);
  const templateModule = module => Boolean(program.templates?.some(template => template.module === module));
  const placedBoundaries = new Set(program.scopePlan
    .filter(plan => plan.container !== null)
    .flatMap(plan => plan.boundaries.map(boundary => boundary.call)));
  const placed = [];
  for (const call of program.calls.filter(c => c.spelling)) {
    try {
      const row = catalog.value.items.find(x => x.actor_type === call.actorType);
      if (!row) throw authoringError(call.actorType === 'match' ? 'authoring.match.engine-capture-pending' : 'authoring.actor.not-published', call.origin);
      let value;
      let needsCandidatePorts = false;
      if (call.childModule) {
        needsCandidatePorts = !templateModule(call.module);
        if (!call.templateName && call.config !== null) throw authoringError('authoring.actor.config-not-empty', call.origin);
        value = { ...row, config: call.templateName ? call.config : row.template_config };
      } else if (call.hasConfigRefs && row.ports_unavailable_reason == null) {
        value = { ...row, config: call.config };
      } else if (armName(CreateInputState, row.config_schema) === 'NotRequired') {
        if (!row.creatable) throw authoringError('authoring.actor.not-creatable', call.origin, 'Admission', { protocol: { code: 0, message: row.unavailable_reason } });
        value = { ...row, config: call.config };
      } else {
        const key = { scope: templateModule(call.module) ? [] : [...scope, ...call.scope], local: call.binding };
        const result = await actorCreateAdmission(session, call.actorType, call.config, key);
        if (result.status === 'rejected') refuse(protocolExecutionRejected(result).diagnostics);
        const admission = result.value.items[0];
        const expectedKey = declarationAddressValue({ arm: 'absolute', value: key }, 'actor', 'mutation')[1];
        if (result.value.items.length !== 1 || result.value.anchor !== call.actorType || admission[1].actor_type !== call.actorType
          || !wireDeepEqual(admission[1].authored_actor, expectedKey)) throw authoringError('authoring.actor.admission-identity-mismatch', call.origin);
        value = admission[1];
        if (armName(CreateAdmission, admission[0]) === 'Missing') {
          throw authoringError('authoring.actor.missing-inputs', call.configOrigin, 'Admission', { args: value.missing });
        }
        pairs.push({ module: call.module, binding: call.binding, actorType: call.actorType,
          authored: call.config, admitted: value.config, equal: wireDeepEqual(call.config, value.config),
          ...(call.actorType === 'replicator' ? { admissionPath: 'actor.create-admission' } : {}) });
        needsCandidatePorts = placedBoundaries.has(call.id);
      }
      if ((call.childModule || call.authoredConfig) && !wireDeepEqual(call.config, value.config)) {
        throw authoringError('authoring.actor.boundary-admission-mismatch', call.origin);
      }
      let ports;
      if (needsCandidatePorts) {
        placed.push(call);
        ports = candidatePorts(call, row.in_ports);
      } else if (call.templateName) {
        const child = program.scopePlan.find(plan => plan.module === call.childModule);
        const boundaries = direction => child.boundaries.filter(b => b.direction === direction).map(b => ({
          id: deriveBoundaryPortId(direction === 'in' ? 'inlet' : 'outlet',
            { scope: [], local: program.calls[b.call].binding }, 0n), label: b.topic, primary: false,
        }));
        ports = resolvedPorts(call.actorType === 'replicator' ? row.in_ports : boundaries('in'), boundaries('out'));
      } else ports = resolvedPorts(value.in_ports, value.out_ports);
      table.set(call.id, { declaration: { actorType: call.actorType, config: value.config }, ports });
    } catch (error) {
      if (!Array.isArray(error?.circularDiagnostics)) throw error;
      diagnostics.push(...error.circularDiagnostics.map(detail => withSource(detail, call.configOrigin ?? call.origin)));
    }
  }
  if (diagnostics.length) refuse(diagnostics);
  return { table, pairs, placed, reservations: new Map() };
}
function preparedEvaluator(program, table, scope, currentModule, entry, origins) {
  let binding = null, call = null, allocations = 0, activeModule = entry, activeScope = [];
  const frames = [];
  const failExport = (message, name, origin = call?.origin ?? null) => {
    throw authoringError(message, origin, 'Host', { args: name === undefined ? [] : [name] });
  };
  const mounts = createExportCollector(scope, failExport, origins);
  const actorKey = name => ({ arm: 'absolute', value: { scope: [...scope, ...activeScope], local: name } });
  const edgeDeclaration = declaration => ({
    ...declaration,
    from: { ...declaration.from, actor: declaration.from.actor.value },
    to: { ...declaration.to, actor: declaration.to.actor.value },
  });
  const instrumentation = {
    surface(id) {
      const entry = program.surfaces[id];
      if (entry.module !== activeModule) throw authoringError('authoring.prepass.required', null);
      let name;
      try { name = exportMountName(entry.name); }
      catch (error) { failExport(error.code, entry.name, entry.origin); }
      mounts.surface(activeScope, name, entry.value, entry.origin);
    },
    bind(name, callback) {
      const previous = [binding, allocations]; binding = name; allocations = 0;
      try { return callback(); } finally { [binding, allocations] = previous; }
    },
    call(id, callback) {
      const previous = call; call = program.calls[id];
      try {
        return atSource(call.origin, () => {
          const handle = callback();
          if (call.childModule && !call.templateName) {
            const framed = openScope(call.binding);
            try {
              emitDeclaration({ kind: 'UpsertScope', scope: framed.scope,
                declaration: { role: SCOPE_ROLES.concrete } });
              const children = evaluateModule(call.childModule);
              Object.defineProperty(handle, 'actors', { value: Object.freeze(Object.assign(Object.create(null), children)), enumerable: true });
            } finally { closeScope(); }
          }
          return handle;
        });
      } finally { call = previous; }
    },
    forward(name) {
      const entry = program.bindings.find(b => b.module === activeModule && b.name === name);
      const resolved = table.get(entry?.call);
      if (!resolved) throw authoringError('authoring.prepass.forward-reference-unresolved', call?.origin ?? null);
      return createCurrentActorHandle({ ...resolved, actor: actorKey(name), spelling: program.calls[entry.call].spelling });
    },
  };
  function openScope(name) {
    const container = actorKey(name);
    frames.push(activeScope);
    activeScope = [...activeScope, { name }];
    return { scope: { arm: 'absolute', value: [...scope, ...activeScope] }, container };
  }
  function closeScope() {
    if (!frames.length) throw authoringError('authoring.scope.frame-underflow', null);
    activeScope = frames.pop();
  }
  function evaluateModule(path) {
    const previous = activeModule; activeModule = path;
    try {
      const text = new TextDecoder().decode(program.executable.modules.get(path));
      const compiled = ts.transpileModule(text, { compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS, sourceMap: true }, fileName: path });
      const load = specifier => {
        if (specifier === '@circular/core') return core;
        if (specifier === '@circular/exports') return exportsRuntime;
        if (specifier === 'circular:current' && currentModule) {
          let local = currentModule.exports;
          for (const segment of activeScope) {
            const handle = Object.hasOwn(local, segment.name) ? local[segment.name] : undefined;
            local = handle && Object.hasOwn(handle, 'actors') ? handle.actors : undefined;
            if (!local) throw authoringError('authoring.current.scope-missing', call?.origin ?? null);
          }
          for (const { name, origin } of program.imports.filter(entry => entry.module === path).flatMap(entry => entry.names ?? [])) {
            if (Object.hasOwn(local, name)) continue;
            const named = [...scope, ...activeScope];
            const where = named.length ? `scope \`${named.map(segment => segment.name ?? segment.of).join('/')}\`` : 'the root scope';
            const names = Object.keys(local).filter(key => key !== 'current' && key !== 'default');
            throw authoringError('authoring.current.lookup-missing', origin, 'Host', { args: [
              `circular:current has no actor \`${name}\` in ${where}; ${names.length ? `allowed: ${names.join(', ')}` : `${where} has no actors`}`] });
          }
          return activeScope.length ? guardHandle(Object.assign(Object.create(null), local,
            { current: currentModule.current, default: currentModule.current }), 'circular:current') : local;
        }
        throw authoringError('authoring.prepass.import-provenance', null);
      };
      const module = { exports: Object.create(null) };
      const filename = `circular-authoring:${path}`;
      const body = compiled.outputText.replace(/\n\/\/# sourceMappingURL=[^\n]*\s*$/, '\n');
      const run = vm.compileFunction(body, ['require', 'module', 'exports', '__circular', 'console'], { filename });
      try { run(load, module, module.exports, instrumentation, programConsole); }
      catch (error) {
        if (Array.isArray(error?.circularDiagnostics)) throw error;
        const span = thrownSourceSpan(error, { filename, path, transpiledSourceMap: compiled.sourceMapText, sourceMap: program.sourceMap });
        throw span === null ? error : programThrew(error, { kind: 'Source', span });
      }
      return module.exports;
    } finally { activeModule = previous; }
  }
  function lowerCommand(command) {
    if (command.kind === 'UpsertActor' && command.declaration.configRefs?.length) {
      return { ...command, declaration: { ...command.declaration,
        configRefs: command.declaration.configRefs.map(reference => ({ ...reference,
          from: { ...reference.from, actor: reference.from.actor.arm ? reference.from.actor.value : reference.from.actor },
        })),
      } };
    }
    if (command.kind === 'SetPresentation' && command.presentation.anchor?.target?.arm) {
      const anchor = command.presentation.anchor;
      const target = anchor.target.value;
      return { ...command, presentation: { ...command.presentation, anchor: { ...anchor, target } } };
    }
    if (command.kind === 'UpsertAnnotation') {
      const owner = command.annotation.value, refs = command.declaration.refs.map(ref => ref.value);
      if (refs.some(ref => !isDeepStrictEqual(ref.scope, owner.scope))) throw authoringError('authoring.prepass.note-ref-unresolved', call?.origin ?? null);
      const lowered = { ...command, declaration: { ...command.declaration, refs } };
      return declarationCommandFromValue(lowered.kind, declarationPayloadValue(lowered));
    }
    if (command.kind === 'UpsertEdge') return { ...command, declaration: edgeDeclaration(command.declaration) };
    return command;
  }
  return {
    openScope, closeScope,
    declareExportSurface({ name, surface }) { mounts.surface(activeScope, name, surface); },
    declareExportMount({ name, role, endpoint }) {
      mounts.role(activeScope, name, role, { actor: endpoint.actor.value, port: endpoint.port }, call?.origin);
    },
    resolve(spelling, config) {
      if (!call?.spelling || call.spelling !== spelling || call.binding !== binding) throw authoringError('authoring.prepass.unbound-actor', call?.origin ?? null);
      if (!isDeepStrictEqual(config, call.authoredConfig ?? call.config)) throw authoringError('authoring.prepass.config-not-literal', call.origin);
      return table.get(call.id);
    },
    allocateReference(kind, declaration) {
      if (kind === 'edge') return { arm: 'absolute', value: edgeKeyFromDeclaration(edgeDeclaration(declaration)) };
      if (kind === 'annotation' && call?.annotation && binding && ++allocations === 1) return actorKey(declaration ?? binding);
      if (kind !== 'actor' || binding === null || ++allocations !== 1) throw authoringError('authoring.prepass.unbound-actor', call?.origin ?? null);
      return actorKey(binding);
    },
    lowerCommand(command) {
      const lowered = lowerCommand(command);
      if (call) origins.set(lowered, call.origin);
      return lowered;
    },
    evaluate() {
      evaluateModule(entry);
      for (const command of mounts.commands()) emitDeclaration(command);
    },
  };
}
/** The direct template collector and both installed host operations share one evaluation and admission path. */
export async function collectTemplateProgram(session, program, options, edgeFactory, currentModule = null, policies = defaultEdgePolicies()) {
  if (!program.templates) throw authoringError('authoring.prepass.required', null);
  return collectProgram(session, program, options, edgeFactory, currentModule, policies, new Map(), () => {});
}
async function collectProgram(session, program, options, edgeFactory, currentModule, policies, origins, keep) {
  if (!isPreparedProgram(program)) throw authoringError('authoring.prepass.required', null);
  const admitted = await admit(session, program, options.targetScope);
  if (!isPreparedProgram(program)) throw authoringError('authoring.prepass.bundle-digest-mismatch', null, 'Prepass');
  const collect = (module, relative) => {
    const evaluator = preparedEvaluator(program, admitted.table, relative ? [] : options.targetScope, currentModule, module, origins);
    let reserve;
    const schedule = !relative && admitted.placed.length ? action => { reserve = action; } : undefined;
    const edges = edgeFactory({ policies }).create(options, schedule), commands = [];
    const evaluate = () => runWithExecutionContext({
      allocateReference: evaluator.allocateReference, resolveActor: evaluator.resolve,
      resolveEdge: edges.resolve, declareExportMount: evaluator.declareExportMount,
      declareExportSurface: evaluator.declareExportSurface,
      emit: command => {
        if (command.kind === 'RetireEdge') edges.release?.(command.edge);
        const lowered = evaluator.lowerCommand(command);
        commands.push(lowered);
        if (reserve) {
          admitted.reservations.set(lowered, reserve);
          reserve = undefined;
        }
      },
    }, evaluator.evaluate);
    if (currentModule) runWithCurrentNamespace(currentModule.current, evaluate);
    else evaluate();
    return relative ? compactTemplateCommands(commands) : commands;
  };
  const templates = new Map();
  for (const plan of program.scopePlan.filter(plan => plan.role === 'Template')
    .sort((a, b) => Buffer.compare(Buffer.from(a.name), Buffer.from(b.name)))) {
    const commands = collect(plan.module, true);
    if (templates.has(plan.name) && !wireDeepEqual(templates.get(plan.name).commands, commands)) {
      throw authoringError('authoring.template.name-conflict', null);
    }
    const command = { kind: 'UpsertTemplate', name: plan.name, commands };
    origins.set(command, program.templates.find(template => template.module === plan.module).origin);
    templates.set(plan.name, command);
  }
  let commands = await resolveCandidatePorts(session, options.targetScope,
    [...templates.values(), ...collect(program.executable.entry, false)], admitted, program, origins, keep, atSource);
  const authoredOrderEntry = Boolean(currentModule) || program.scopePlan.some(plan => plan.container !== null);
  if (program.templates && options.targetScope.length === 0 && !authoredOrderEntry) {
    const entry = commands.slice(templates.size).map(command => ({ ...command, origin: origins.get(command) }));
    const compacted = compactTemplateCommands(entry, false).map(({ origin, ...command }) => {
      if (origin) origins.set(command, origin);
      return command;
    });
    commands = [...templates.values(), ...compacted];
  }
  return { commands: Object.freeze(commands), admissionPairs: admitted.pairs, declarations: generateProgramDeclarations(program, admitted.table) };
}

/**
 * The product edge policy: omitted options mean `DEFAULT_EDGE_ATTRS`; an explicit
 * `policy` (a complete protocol WirePolicy) or `delay` (protocol rational seconds)
 * overrides the corresponding member. No other vocabulary is interpreted here.
 */
export function defaultEdgePolicies() {
  return Object.freeze({
    resolve(options = {}) {
      const delay = options.delay === undefined ? DEFAULT_EDGE_ATTRS.delay : options.delay;
      if (!delay || typeof delay.num !== 'bigint' || typeof delay.den !== 'bigint'
        || delay.num < 0n || delay.den <= 0n) throw circularError('authoring.edge.delay-invalid', 'authoring.edge.delay-invalid');
      return Object.freeze({
        delay: Object.freeze({ num: delay.num, den: delay.den }),
        policy: options.policy ?? DEFAULT_EDGE_ATTRS.policy,
      });
    },
  });
}
/** Admit and evaluate the source before submitting the resulting commands. */
export function installCodeExecutionHost(dependencies, edgeFactory, prepareOnly = false) {
  const policies = dependencies.policies ?? defaultEdgePolicies();
  const programsOwn = error => { throw refusedValue(error) ? programThrew(error, null) : error; };
  const commit = (commands, options) => commitCommands(request =>
    edit(dependencies.session, request, { openSession: dependencies.openSession }).catch(programsOwn), commands, options);
  const prepare = (commands, options) => {
    try {
      return { status: 'prepared', body: declarationPayloadValue({ kind: 'Edit',
        scope: options.targetScope, commitId: options.commitId,
        expectedRevision: options.expectedRevision, expectedEnvironment: options.expectedEnvironment,
        commands }), diagnostics: [] };
    } catch (error) { programsOwn(error); }
  };
  const judge = async (commands, options) => {
    let answer;
    try { answer = await authoringEditAdmission(dependencies.session, options.targetScope, commands); }
    catch (error) { programsOwn(error); }
    if (answer.status === 'rejected') return protocolExecutionRejected(answer);
    return Object.freeze({ status: 'admitted', commands, diagnostics: Object.freeze([]) });
  };
  /** Hand the same completed command sequence to execute, prepare or judge. */
  async function run(source, options, finish) {
    let pairs = [], declarations, sent;
    const keep = commands => { sent = commands; };
    const origins = new Map();
    const entry = source?.source?.entry ?? source?.entry;
    const locate = result => ({ ...result, diagnostics: result.diagnostics.map(detail => {
      const place = detail.protocol?.at, command = sent?.[typeof place?.command === 'bigint' ? Number(place.command) : -1];
      const origin = command ? origins.get(command) : place?.at === undefined ? undefined
        : origins.get(sent?.findLast(item => sameValue(commandKey(item), place.at)));
      if (origin) return withSource(detail, origin);
      return !detail.primary && sent && !declarations && detail.phase === 'Admission' && detail.protocol && entry
        ? makeDiagnostic(detail.phase, detail.message, { kind: 'Bundle', module: entry, specifier: null }, detail) : detail;
    }) });
    try {
      if (source?.executable && !isPreparedProgram(source)) throw authoringError('authoring.prepass.required', null);
      const prepared = isPreparedProgram(source) ? { status: 'complete', value: source }
        : semanticPrepass(source, dependencies.profile, {});
      if (prepared.status === 'rejected') return { ...prepared, protocol: null };
      const program = prepared.value;
      if (program.templates) {
        try { tagsFor('Declaration', 'UpsertTemplate'); tagsFor('Declaration', 'RetireTemplate'); }
        catch { throw authoringError('authoring.template.engine-capture-pending', null); }
      }
      let currentModule = null, snapshot = options.currentSnapshot ?? null;
      if (program.imports.some(x => x.specifier === 'circular:current')) {
        const hydrated = await hydrateCurrentProject(dependencies.session, options.targetScope, dependencies.pageLimit ?? 64, snapshot);
        currentModule = hydrated.module; snapshot = hydrated.snapshot;
      }
      const baselineFailure = currentBaselineRejection(snapshot, options);
      if (baselineFailure) return { ...baselineFailure, admissionPairs: pairs };
      const collected = await collectProgram(dependencies.session, program, options, edgeFactory, currentModule, policies, origins, keep);
      pairs = collected.admissionPairs;
      declarations = collected.declarations;
      keep(collected.commands);
      return { ...locate(await finish(collected.commands, options)), admissionPairs: pairs, declarations };
    } catch (error) {
      return locate({ status: 'rejected', protocol: error?.protocol ?? null, admissionPairs: pairs, ...(declarations ? { declarations } : {}),
        diagnostics: error?.circularDiagnostics ?? [exceptionDiagnostic(makeDiagnostic('Host', 'authoring.host.adapter-failed'), error)] });
    }
  }
  return Object.freeze({
    execute: (source, options) => run(source, options, prepareOnly ? prepare : commit),
    judge: (source, options) => run(source, options, judge),
  });
}
