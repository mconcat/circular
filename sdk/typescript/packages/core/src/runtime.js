import { authoredPortName } from '../../protocol/src/internal/authored-port-name.js';
import { configReference, lowerConfig } from "./form-config.js";
import { validateViewConfig } from "./view-config.js";
import {
  allocateReference,
  circularError,
  actorSubject,
  guardHandle,
  emitDeclaration,
  endpointOf,
  getExecutionContext,
  metadataOf,
  actorOf,
  registerEndpoint,
  registerActorHandle,
  resolveActor,
} from "./internal.js";

import { COMBINATOR_NAMES } from "./combinators.js";
import { DOWNSTREAM_NAMES, WRITABLE_SPELLINGS } from "./surface.generated.js";
import { constructorSyntax, expressionConfig } from './constructor-syntax.js';

function layoutCoord(value, name, least = -Infinity) {
  if (!Number.isInteger(value) || value < least) {
    const kind = least === 0 ? "a non-negative integer" : "an integer";
    throw circularError("CIRCULAR_LAYOUT_COORD_UNREPRESENTABLE", `${name} = ${String(value)} must be ${kind} in layout units`);
  }
  return value;
}

function authoredPoint(point) {
  if (point === null || typeof point !== "object") throw circularError("authoring.presentation.value-invalid", "Presentation.fixed is { x, y } in layout units");
  return { x: layoutCoord(point.x, "x"), y: layoutCoord(point.y, "y") };
}

function authoredSize(size) {
  if (size === null || typeof size !== "object") throw circularError("authoring.presentation.value-invalid", "Presentation.size is { w, h } in layout units");
  return { w: layoutCoord(size.w, "w", 0), h: layoutCoord(size.h, "h", 0) };
}

function authoredBoard(board) {
  if (board === null || typeof board !== "object") {
    throw circularError("authoring.presentation.value-invalid", "Presentation.board is { col, row, w, h }");
  }
  const placement = {};
  for (const name of ["col", "row", "w", "h"]) {
    const value = board[name];
    if (!Number.isInteger(value) || value < 0) {
      throw circularError("CIRCULAR_BOARD_PLACEMENT_UNREPRESENTABLE", `${name} = ${String(value)} must be a non-negative integer in board units`);
    }
    placement[name] = value;
  }
  return placement;
}

export function constructorConfig(spelling, args) {
  const syntax = constructorSyntax(spelling);
  if (syntax.expressionKey && typeof args[0] === "function") {
    throw circularError("authoring.prepass.config-not-literal", "callback expressions require semanticPrepass on the source bundle. Pass a CEL string when calling the runtime directly.");
  }
  if (syntax.configCount === 0) {
    if (args.length !== 0) throw circularError("authoring.constructor.arguments-invalid", `${spelling}() does not accept configuration`);
    return { config: COMBINATOR_NAMES.includes(spelling) ? {} : null, configRefs: [] };
  }
  if (!syntax.expressionKey && args.length !== 1) throw circularError("authoring.constructor.arguments-invalid", `${publicName(spelling)}() requires one configuration value`);
  const configRefs = [];
  const config = lowerConfig(spelling, syntax.expressionKey ? expressionConfig(syntax, spelling, args) : args[0], configRefs);
  return { config, configRefs };
}

/** A config value follows the last emission of this explicit outlet. */
export function ref(outlet, literal) {
  const actor = metadataOf(outlet);
  if (actor) {
    const address = actor.actor?.value ?? actor.actor;
    throw circularError("CIRCULAR_NOT_AN_ENDPOINT",
      `ref expects an explicit outlet of ${address?.local ?? actor.spelling}; allowed: ${actor.ports.outputs.map(p => `out.${authoredPortName(p)}`).join(", ")}`);
  }
  try { return configReference(endpointOf(outlet, "source"), literal); }
  catch (error) {
    let received;
    try {
      const endpoint = endpointOf(outlet, "target"), address = endpoint.actor?.value ?? endpoint.actor;
      received = `${address?.local ?? address}.in.${endpoint.port}`;
    } catch { received = outlet === null || typeof outlet !== "object" ? String(outlet) : "object"; }
    throw circularError(error.code, `ref(${received}) requires an outlet; use handle.out.<port>. ${error.message}`);
  }
}

function assertPresentationFieldNames(value) {
  for (const [field, aliases] of [['size', ['width', 'height']], ['board', ['column', 'width', 'height']]]) {
    if (value[field] !== null && typeof value[field] === "object" && aliases.some(key => key in value[field])) {
      throw circularError("authoring.presentation.value-invalid", `Presentation.${field} uses only ${field === 'size' ? 'w, h' : 'col, row, w, h'}`);
    }
  }
}

function normalizePublicPresentation(value) {
  if (!value || typeof value !== "object") throw circularError("authoring.presentation.value-invalid", "Presentation must be an object");
  assertPresentationFieldNames(value);
  const normalized = {};
  if (value.label !== undefined) normalized.label = value.label;
  if (value.group !== undefined) normalized.group = value.group;
  if (value.fixed !== undefined) normalized.fixed = value.fixed === null ? null : authoredPoint(value.fixed);
  if (value.size !== undefined) normalized.size = value.size === null ? null : authoredSize(value.size);
  if (value.board !== undefined) {
    normalized.board = value.board === null ? null : authoredBoard(value.board);
  }
  if (value.view !== undefined) {
    if (value.view !== null && (typeof value.view !== "object" || typeof value.view.kind !== "string")) {
      throw circularError("authoring.presentation.value-invalid", "a view has the form { kind, config }. This check requires a string for kind and does not interpret its value.");
    }
    if (value.view !== null) validateViewConfig(value.view.config);
    normalized.view = value.view;
  }
  if (value.collapsed !== undefined) normalized.collapsed = value.collapsed;
  if (value.anchor === null) normalized.anchor = null;
  if (value.anchor !== undefined && value.anchor !== null) {
    const anchor = value.anchor;
    if (anchor.gap !== undefined) {
      throw circularError(
        "CIRCULAR_UNSUPPORTED_LAYOUT_GAP",
        "gap is not part of the canonical layout hints",
      );
    }
    normalized.anchor = anchor.kind === "relative"
      ? {
          kind: "Relative",
          target: actorOf(anchor.target),
          relation: {
            after: "After",
            before: "Before",
          }[anchor.relation],
        }
      : { kind: "Align", target: actorOf(anchor.target), axis: {
          "align-horizontal": "Horizontal",
          "align-vertical": "Vertical",
        }[anchor.relation] };
  }
  return normalized;
}

function emitPresentation(metadata, presentation) {
  emitDeclaration({ kind: "SetPresentation", owner: metadata.owner ?? { actor: metadata.actor },
    presentation: Object.freeze(presentation) });
}

function updatePresentation(handle, update, metadata = metadataOf(handle)) {
  emitPresentation(metadata, update);
  return handle;
}

function edgeDeclaration(from, to, options = {}, existingOrdinal) {
  if (options.ordinal !== undefined && (!Number.isSafeInteger(options.ordinal) || options.ordinal < 0)) {
    throw circularError("authoring.edge.ordinal-invalid", "wire ordinal must be a non-negative safe integer");
  }
  const context = getExecutionContext();
  const resolved = context.resolveEdge(from, to, options, existingOrdinal);
  if (!resolved || !Number.isSafeInteger(resolved.ordinal) || resolved.ordinal < 0 || !resolved.attrs) {
    throw circularError("CIRCULAR_EDGE_RESOLUTION_INVALID", "context.resolveEdge must return { ordinal, attrs }");
  }
  return Object.freeze({ from, to, ordinal: resolved.ordinal, attrs: options.preprocess?.length ? { ...resolved.attrs, preprocess: options.preprocess } : resolved.attrs });
}

function refusePreprocessOption(options) {
  if (options !== null && typeof options === "object" && Object.hasOwn(options, "preprocess")) {
    throw circularError("CIRCULAR_EDGE_PREPROCESS_REPLACEMENT",
      "replaceOptions() cannot change preprocess. To change the preprocessing steps, redeclare the wire with a call such as source.map(…).into(target, { ordinal }).");
  }
}

function createNewEdge(from, to, options) {
  let declaration = edgeDeclaration(from, to, options);
  const edge = allocateReference("edge", declaration);
  emitDeclaration({ kind: "UpsertEdge", edge, declaration });
  const handle = guardHandle({}, "edge");
  Object.defineProperty(handle, "replaceOptions", {
    enumerable: false,
    value(next) {
      refusePreprocessOption(next);
      declaration = edgeDeclaration(from, to, { ...next, preprocess: declaration.attrs.preprocess }, declaration.ordinal);
      emitDeclaration({ kind: "UpsertEdge", edge, declaration });
      return handle;
    },
  });
  return handle;
}

const pendingEndpoints = new WeakMap();
function connectValues(source, target, options) {
  const pending = pendingEndpoints.get(source);
  return createNewEdge(endpointOf(pending?.upstream ?? source, "source"), endpointOf(target, "target"),
    pending ? { ...options, preprocess: structuredClone(pending.preprocess) } : options);
}
export function combinatorConfig(kind, args) {
  const resolved = constructorConfig(kind, args);
  const { config, configRefs } = resolved;
  if (configRefs.length) throw circularError("authoring.prepass.config-not-literal",
    "use ref in actor config. Wire preprocessing has no config reference slots.");
  if (!config || typeof config !== "object" || Array.isArray(config) || config instanceof Uint8Array) {
    throw circularError("authoring.constructor.arguments-invalid", `${kind}() requires a configuration object`);
  }
  return resolved;
}

function appendCombinator(upstream, kind, args) {
  requireEndpoint(upstream, "source");
  const { config } = combinatorConfig(kind, args);
  const previous = pendingEndpoints.get(upstream);
  const value = guardHandle({}, publicName(kind));
  pendingEndpoints.set(value, { upstream: previous?.upstream ?? upstream,
    preprocess: [...(previous?.preprocess ?? []), { kind, config: structuredClone(config) }] });
  attachSourceSurface(value, false);
  return Object.freeze(value);
}

export function exportMountName(nameInput) {
  if (typeof nameInput !== "string") throw circularError("authoring.export.mount-name-invalid", "export mount name must be a string");
  const name = nameInput.normalize("NFC");
  if (!name.length || /[\u0000-\u001f\u007f]/u.test(name)) {
    throw circularError("authoring.export.mount-name-invalid", "export mount name must be a non-empty canonical text value");
  }
  return name;
}

function attachMountMethod(value, direction, injectable = false) {
  Object.defineProperty(value, "mount", {
    enumerable: false,
    value(nameInput, role) {
      if (arguments.length < 1 || arguments.length > 2) {
        throw circularError("authoring.export.mount-arguments-invalid", "mount() requires a name and an optional role");
      }
      const name = exportMountName(nameInput);
      const writable = direction === "source" && metadataOf(value)?.writable === true;
      if (role === undefined) role = writable ? "request" : "result";
      if (!["request", "progress", "result", "error"].includes(role)) throw circularError("authoring.export.role-unknown", "Unknown export role");
      if (role === "request" ? !writable && !injectable : writable) {
        throw circularError("authoring.export.role-direction", "authoring.export.role-direction");
      }
      const endpoint = endpointOf(value, writable ? "writable" : direction);
      let context;
      try { context = getExecutionContext(); }
      catch (error) {
        if (error.code !== "CIRCULAR_NO_EXECUTION_CONTEXT") throw error;
      }
      if (typeof context?.declareExportMount !== "function") {
        throw circularError("CIRCULAR_EXPORT_MOUNT_HOST_MISSING",
          "This execution host does not support export mounts. Use the installed SDK authoring host.");
      }
      context.declareExportMount({ name, role, endpoint });
      return value;
    },
  });
}

function attachSourceSurface(value, observable = true) {
  if (observable) attachMountMethod(value, "source");
  Object.defineProperty(value, "into", {
    enumerable: false,
    value(target, options) {
      if (typeof target === "string") throw circularError("CIRCULAR_NOT_AN_ENDPOINT", 'into(inlet) was removed; pass target.in.<inlet>');
      requireEndpoint(target, "target");
      connectValues(value, target, options);
      return value;
    },
  });
  attachDownstreamMethods(value);
  return value;
}

function requireEndpoint(value, direction) {
  return endpointOf(direction === "source" ? pendingEndpoints.get(value)?.upstream ?? value : value, direction);
}

function validatePortLists(ports) {
  for (const side of ["inputs", "outputs"]) {
    const list = ports?.[side];
    if (!Array.isArray(list) || list.some(p => !p || typeof p.id !== "string" || !p.id || typeof p.primary !== "boolean")
      || new Set(list.map(authoredPortName)).size !== list.length) {
      throw circularError("CIRCULAR_ACTOR_RESOLUTION_INVALID", "resolveActor inputs and outputs must each be a port array with unique authored names, nonempty string ids and boolean primary flags");
    }
  }
}

function portProperties(handle, direction) {
  const list = metadataOf(handle).ports[direction === "source" ? "outputs" : "inputs"];
  const ports = Object.create(null);
  for (const row of list) {
    const name = authoredPortName(row);
    ports[name] = namedEndpoint(handle, direction, name);
  }
  Object.freeze(ports);
  return new Proxy(ports, {
    get: (target, name) => typeof name === "symbol" || Object.hasOwn(target, name) ? target[name] : namedEndpoint(handle, direction, name),
  });
}

function createInputBindingSet(initialBindings) {
  const bindings = [...initialBindings];
  const set = guardHandle({}, "input binding set");
  bindingMetadata.set(set, bindings);
  Object.defineProperty(set, "and", {
    enumerable: false,
    value(...others) {
      const combined = [...bindings];
      for (const other of others) {
        const otherBindings = bindingMetadata.get(other);
        if (!otherBindings) throw circularError("authoring.constructor.wiring-invalid", "and() accepts only Circular input binding sets");
        combined.push(...otherBindings);
      }
      const names = new Set();
      for (const binding of combined) {
        if (names.has(binding.inlet)) throw circularError("CIRCULAR_INPUT_BINDING_DUPLICATE", `Duplicate input binding ${binding.inlet}`);
        names.add(binding.inlet);
      }
      return createInputBindingSet(combined);
    },
  });
  attachDownstreamMethods(set);
  return set;
}

const bindingMetadata = new WeakMap();
const portSide = direction => direction === "source" ? "output" : "input";

function unknownPort(spelling, actor, direction, name, ports) {
  const side = portSide(direction);
  const subject = actorSubject(spelling, actor);
  const names = ports.map(authoredPortName);
  const error = new TypeError(`${subject} has no ${side} port \`${String(name)}\`; `
    + (names.length ? `allowed: ${names.join(", ")}` : `it has no ${side} ports`));
  error.code = "authoring.port.unknown";
  return error;
}

function selectedPort(rows, resolve, name) {
  return typeof resolve === "function" ? resolve(name) : rows?.find(row => authoredPortName(row) === name)?.id;
}

function namedEndpoint(handle, direction, name) {
  const metadata = metadataOf(handle);
  const ports = metadata.ports;
  const resolver = direction === "source" ? ports.output : ports.input;
  const table = direction === "source" ? ports.outputs : ports.inputs;
  const port = selectedPort(table, resolver, name);
  if (port === undefined || port === null) throw unknownPort(metadata.spelling, metadata.actor, direction, name, table ?? []);
  const endpoint = guardHandle({}, `${actorSubject(metadata.spelling, metadata.actor)} ${portSide(direction)} port \`${String(name)}\``);
  registerEndpoint(endpoint, {
    actor: metadata.actor,
    port,
    name,
    direction,
    ports: metadata.ports,
    writable: direction === "source" && metadata.writable,
  });
  if (direction === "source") attachSourceSurface(endpoint);
  else attachMountMethod(endpoint, "target", table?.find(p => authoredPortName(p) === name)?.injectable === true);
  return Object.freeze(endpoint);
}

function attachPresentationSurface(handle, metadata = metadataOf(handle)) {
  const update = value => updatePresentation(handle, value, metadata);
  const methods = {
    setPresentation(presentation) {
      emitPresentation(metadata, normalizePublicPresentation(presentation));
    },
    label(text) {
      if (typeof text !== "string") throw circularError("authoring.presentation.value-invalid", "label() requires a string");
      return update({ label: text.normalize("NFC") });
    },
    at(x, y) {
      return update({ fixed: authoredPoint({ x, y }) });
    },
    size(width, height) {
      return update({ size: { w: layoutCoord(width, "width", 0), h: layoutCoord(height, "height", 0) } });
    },
    board(column, row, width, height) {
      return update({ board: authoredBoard({ col: column, row, w: width, h: height }) });
    },
    group(name) {
      if (typeof name !== "string" || name.length === 0) throw circularError("authoring.presentation.value-invalid", "group() requires a non-empty name");
      return update({ group: name.normalize("NFC") });
    },
    view(kind, config) {
      if (typeof kind !== "string" || kind.length === 0) {
        throw circularError("authoring.presentation.value-invalid", "view() requires a non-empty kind");
      }
      validateViewConfig(config);
      return update({ view: { kind, config: config ?? null } });
    },
    collapsed(value) {
      if (typeof value !== "boolean") throw circularError("authoring.presentation.value-invalid", "collapsed() requires a boolean");
      return update({ collapsed: value });
    },
    before(target, gap) {
      return relative("Before", target, gap);
    },
    after(target, gap) {
      return relative("After", target, gap);
    },
    alignHorizontal(target) {
      return align("Horizontal", target);
    },
    alignVertical(target) {
      return align("Vertical", target);
    },
    setFlags(flags) {
      if (!flags || [flags.bypass, flags.mute, flags.pause].some((value) => typeof value !== "boolean")) {
        throw circularError("authoring.flags.value-invalid", "setFlags() requires all three boolean fields, bypass, mute, and pause");
      }
      const metadata = metadataOf(handle);
      emitDeclaration({ kind: "SetFlags", actor: metadata.actor, flags: { ...flags } });
      return handle;
    },
  };
  function relative(relation, target, gap) {
    if (gap !== undefined) {
      throw circularError(
        "CIRCULAR_UNSUPPORTED_LAYOUT_GAP",
        "gap is not part of the canonical layout hints",
      );
    }
    return update({ anchor: { kind: "Relative", target: actorOf(target), relation } });
  }
  function align(axis, target) {
    return update({ anchor: { kind: "Align", target: actorOf(target), axis } });
  }
  for (const [name, method] of Object.entries(methods)) {
    if (name === "setFlags" && metadata.owner?.annotation) continue;
    Object.defineProperty(handle, name, { enumerable: false, value: method });
  }
}

function attachActorSurface(handle, metadata) {
  if (metadata.spelling === "match") {
    Object.defineProperties(handle, {
      ok: { enumerable: true, get: () => handle.out.ok },
      err: { enumerable: true, get: () => handle.out.err },
    });
  }
  Object.defineProperties(handle, {
    actorType: { enumerable: true, value: metadata.spelling },
    mode: { enumerable: true, value: metadata.mode },
    in: { enumerable: false, value: portProperties(handle, "target") },
    out: { enumerable: false, value: portProperties(handle, "source") },
    replaceConfig: {
      enumerable: false,
      value(config) {
        const { configRefs: previous = [], ...declaration } = metadata.declaration;
        const configRefs = previous.filter(({ slot }) => slot.reduce((value, key) => value?.[key], config) === undefined);
        const lowered = lowerConfig(metadata.spelling, config, configRefs);
        metadata.declaration = { ...declaration, config: lowered, ...(configRefs.length ? { configRefs } : {}) };
        emitDeclaration({ kind: "UpsertActor", actor: metadata.actor, declaration: metadata.declaration });
      },
    },
    remove: {
      enumerable: false,
      value() {
        emitDeclaration({ kind: "RetireActor", actor: metadata.actor });
      },
    },
    export: {
      enumerable: false,
      value(role) {
        if (!["request", "progress", "result", "error"].includes(role)) {
          throw circularError("authoring.export.role-unknown", `Unknown fixed export role: ${String(role)}`);
        }
        const context = getExecutionContext();
        if (typeof context.claimFixedExportRole !== "function") {
          throw circularError(
            "CIRCULAR_UNBOUND_EXPORT_ROLE",
            "export(role) does not identify a mount. No binding associates the role with a mount, and the daemon provides no export, mount, or role information that the prepass can use to infer its name. Specify the mount with handle.mount(name, role).",
          );
        }
        const endpoint = endpointOf(handle, role === "request" ? "writable" : "source");
        const commands = context.claimFixedExportRole({ role, endpoint, actor: metadata.actor });
        const sequence = Array.isArray(commands) ? commands : [commands];
        if (sequence.length === 0 || sequence.some((command) => !command)) {
          throw circularError(
            "CIRCULAR_EXPORT_ROLE_RESOLUTION_INVALID",
            "claimFixedExportRole must return one or more existing declaration commands",
          );
        }
        for (const command of sequence) emitDeclaration(command);
        return handle;
      },
    },
  });
  attachPresentationSurface(handle);
  if (metadata.ports.defaultOutput !== undefined && metadata.ports.defaultOutput !== null) {
    attachSourceSurface(handle);
  }
  return handle;
}

function constructorArguments(spelling, args) {
  const count = constructorSyntax(spelling).configCount;
  return { configArgs: args.slice(0, count), wiring: args[count], extra: args.length > count + 1 };
}

function appendActor(upstream, spelling, args) {
  if (COMBINATOR_NAMES.includes(spelling)) return appendCombinator(upstream, spelling, args);
  const { configArgs, wiring, extra } = constructorArguments(spelling, args);
  if (extra) throw circularError("authoring.constructor.arguments-invalid", "Too many constructor arguments");
  if ((constructorSyntax(spelling).configCount === 0 && wiring !== undefined)
    || (wiring !== undefined && (!wiring || typeof wiring !== "object" || Array.isArray(wiring)
      || Object.keys(wiring).some(key => key !== "at")))) throw circularError("authoring.constructor.wiring-invalid", "chain constructors accept { at } only");
  requireEndpoint(upstream, "source");
  const resolution = resolveActor(spelling, constructorConfig(spelling, configArgs).config);
  validatePortLists(resolution.ports);
  if (wiring?.at !== undefined && selectedPort(resolution.ports.inputs, resolution.ports.input, wiring.at) == null) {
    throw unknownPort(spelling, null, "target", wiring.at, resolution.ports.inputs);
  }
  const handle = createActor(spelling, configArgs, {}, resolution);
  connectValues(upstream, wiring?.at === undefined ? handle : handle.in[wiring.at], undefined);
  return handle;
}

function detachedActor(spelling, args) {
  if (COMBINATOR_NAMES.includes(spelling)) throw circularError("authoring.prepass.detached-combinator", "a wire preprocessing step needs an upstream handle. Chain the step from that handle, as in source.map(...).");
  if (spelling === "match") {
    if (args.length > 1) throw circularError("authoring.constructor.arguments-invalid", "match() accepts one upstream wire");
    if (args.length) requireEndpoint(args[0], "source");
    const handle = createActor(spelling, []);
    if (args.length) connectValues(args[0], handle.in.event);
    return handle;
  }
  const { configArgs, wiring, extra } = constructorArguments(spelling, args);
  if (extra) throw circularError("authoring.constructor.arguments-invalid", "Too many constructor arguments");
  const resolution = resolveActor(spelling, constructorConfig(spelling, configArgs).config);
  validatePortLists(resolution.ports);
  const bindings = [];
  if (wiring !== undefined) {
    if (!wiring || typeof wiring !== "object" || Array.isArray(wiring)) {
      throw circularError("authoring.constructor.wiring-invalid", "The second constructor argument is an inlet map");
    }
    for (const [inlet, sources] of Object.entries(wiring)) {
      if (selectedPort(resolution.ports.inputs, resolution.ports.input, inlet) == null) throw unknownPort(spelling, null, "target", inlet, resolution.ports.inputs);
      for (const source of Array.isArray(sources) ? sources : [sources]) {
        requireEndpoint(source, "source");
        bindings.push({ source, inlet });
      }
    }
  }
  const handle = createActor(spelling, configArgs, {}, resolution);
  for (const binding of bindings) connectValues(binding.source, handle.in[binding.inlet]);
  return handle;
}

function attachDownstreamMethods(value) {
  for (const spelling of new Set(DOWNSTREAM_NAMES)) {
    if (Object.prototype.hasOwnProperty.call(value, publicName(spelling))) continue;
    Object.defineProperty(value, publicName(spelling), {
      enumerable: false,
      value(...args) {
        return appendActor(value, spelling, args);
      },
    });
  }
}

export function createActor(spelling, args, identity = {}, preparedResolution) {
  const { config, configRefs } = constructorConfig(spelling, args);
  const resolution = preparedResolution ?? resolveActor(spelling, config);
  validatePortLists(resolution.ports);
  const actor = identity.actor ?? allocateReference("actor");
  const declaration = { ...resolution.declaration, ...(configRefs.length ? { configRefs } : {}) };
  emitDeclaration({ kind: "UpsertActor", actor, declaration });
  const metadata = {
    actor,
    spelling,
    declaration,
    ports: resolution.ports,
    mode: Object.freeze({ kind: "new" }),
    writable: WRITABLE_SPELLINGS.has(spelling),
    scope: identity.scope,
  };
  const handle = registerActorHandle(guardHandle({}, actorSubject(metadata.spelling, metadata.actor)), metadata);
  return attachActorSurface(handle, metadata);
}

export function createCurrentActorHandleFromDescriptor(descriptor, spelling) {
  const resolvedSpelling = spelling ?? descriptor.spelling ?? descriptor.actorType;
  if (!resolvedSpelling || !descriptor.actor || !descriptor.declaration || !descriptor.ports) {
    throw new TypeError("Current actor descriptor requires actor, spelling, declaration, and ports");
  }
  validatePortLists(descriptor.ports);
  const metadata = {
    actor: descriptor.actor,
    spelling: resolvedSpelling,
    declaration: descriptor.declaration,
    ports: descriptor.ports,
    mode: Object.freeze({ kind: "current" }),
    writable: descriptor.writable ?? WRITABLE_SPELLINGS.has(resolvedSpelling),
  };
  const handle = registerActorHandle(guardHandle({}, actorSubject(metadata.spelling, metadata.actor)), metadata);
  attachActorSurface(handle, metadata);
  Object.defineProperties(handle, {
    actorId: { enumerable: true, value: descriptor.actor },
    revision: { enumerable: true, value: descriptor.revision },
  });
  return handle;
}

export function createCurrentEdgeHandleFromDescriptor(descriptor) {
  if (!descriptor.edge || !descriptor.declaration) {
    throw new TypeError("A current wire descriptor requires edge and declaration");
  }
  let declaration = descriptor.declaration;
  const handle = guardHandle({}, "current.edge");
  Object.defineProperties(handle, {
    edgeId: { enumerable: true, value: descriptor.edge },
    disconnect: {
      enumerable: false,
      value() {
        emitDeclaration({ kind: "RetireEdge", edge: descriptor.edge });
      },
    },
    replaceOptions: {
      enumerable: false,
      value(options) {
        refusePreprocessOption(options);
        declaration = edgeDeclaration(declaration["from"], declaration.to, { ...options, preprocess: declaration.attrs.preprocess }, declaration.ordinal);
        emitDeclaration({ kind: "UpsertEdge", edge: descriptor.edge, declaration });
      },
    },
  });
  return handle;
}

const constructorSpellings = new WeakMap();
export function constructorSpelling(value) { return typeof value === "function" ? constructorSpellings.get(value) : undefined; }
export function publicName(spelling) { return spelling.replace(/_([a-z0-9])/g, (_, letter) => letter.toUpperCase()); }
export function detached(spelling) {
  const constructor = (...args) => detachedActor(spelling, args);
  if (!COMBINATOR_NAMES.includes(spelling)) constructorSpellings.set(constructor, spelling);
  return constructor;
}

export function flowRow(actors, options = {}) {
  if (options.gap !== undefined) {
    throw circularError("CIRCULAR_UNSUPPORTED_LAYOUT_GAP", "gap is not part of the canonical layout hints");
  }
  for (let index = 1; index < actors.length; index += 1) actors[index].after(actors[index - 1]);
  return actors;
}

export function flowColumn(actors, options = {}) {
  if (options.gap !== undefined) {
    throw circularError("CIRCULAR_UNSUPPORTED_LAYOUT_GAP", "gap is not part of the canonical layout hints");
  }
  for (let index = 1; index < actors.length; index += 1) actors[index].after(actors[index - 1]);
  return actors;
}

export function flowGrid(rows, options = {}) {
  if (options.gap !== undefined || options.row_gap !== undefined || options.col_gap !== undefined) {
    throw circularError("CIRCULAR_UNSUPPORTED_LAYOUT_GAP", "gap is not part of the canonical layout hints");
  }
  for (const row of rows) flowRow(row);
  for (let row = 1; row < rows.length; row += 1) {
    for (let column = 0; column < Math.min(rows[row].length, rows[row - 1].length); column += 1) {
      rows[row][column].after(rows[row - 1][column]);
    }
  }
  return rows;
}

/** A note is an ordinary authored value with the same presentation methods as an actor. */
export function note(config) {
  if (!config || typeof config !== "object" || Array.isArray(config)
    || Object.keys(config).some(key => !["id", "refs", "text"].includes(key))
    || typeof config.text !== "string" || !Array.isArray(config.refs ?? [])
    || (config.id !== undefined && (typeof config.id !== "string" || !config.id))) {
    throw circularError("authoring.prepass.invalid-note", "note requires { refs, text } and an optional id");
  }
  const annotation = allocateReference("annotation", config.id);
  const refs = (config.refs ?? []).map(ref => actorOf(ref));
  emitDeclaration({ kind: "UpsertAnnotation", annotation,
    declaration: { kind: "Note", refs, body: config.text } });
  const handle = guardHandle({}, "note"), metadata = { owner: { annotation } };
  attachPresentationSurface(handle, metadata);
  return Object.freeze(handle);
}
