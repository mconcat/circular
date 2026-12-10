import { authoredPortName } from '../../protocol/src/internal/authored-port-name.js';
import {
  publicName,
  createCurrentEdgeHandleFromDescriptor,
  createCurrentActorHandleFromDescriptor,
} from "./runtime.js";

const CONTEXT_STACK = [];
const HANDLE_METADATA = new WeakMap();
const ENDPOINT_METADATA = new WeakMap();
const REFERENCE_KINDS = new Set(["actor", "edge", "scope", "export", "annotation"]);

export function circularError(code, message) {
  const error = new Error(message);
  error.code = code;
  return error;
}

/** The actor subject used by both port and member refusals. */
export function actorSubject(spelling, actor) {
  const address = actor?.value ?? actor;
  return typeof address?.local === "string"
    ? `actor \`${[...(address.scope ?? []).map(segment => segment.name), address.local].join("/")}\` (${publicName(spelling)})`
    : publicName(spelling);
}

/** The handle itself owns its members; no separate vocabulary is consulted. */
export function guardHandle(handle, subject) {
  return new Proxy(handle, {
    get(target, name, receiver) {
      if (typeof name === "symbol" || name in target || name === "then" || name === "toJSON") {
        return Reflect.get(target, name, receiver);
      }
      const names = Object.getOwnPropertyNames(target);
      throw circularError("authoring.handle.member-unknown", `${subject} has no member \`${name}\`; `
        + (names.length ? `allowed: ${names.join(", ")}` : "it has no members"));
    },
  });
}

/** Runs a strictly synchronous authored callback inside one nested-safe execution context. */
export function runWithExecutionContext(context, callback) {
  if (!context || typeof context !== "object") throw new TypeError("Circular execution context is required");
  if (typeof context.allocateReference !== "function") throw new TypeError("context.allocateReference(kind) is required");
  if (typeof context.emit !== "function") throw new TypeError("context.emit(command) is required");
  if (typeof context.resolveActor !== "function") throw new TypeError("context.resolveActor(spelling, config) is required");
  if (typeof context.resolveEdge !== "function") throw new TypeError("context.resolveEdge(from, to, options) is required");
  if (typeof callback !== "function") throw new TypeError("Circular execution callback must be a function");
  CONTEXT_STACK.push(context);
  try {
    const result = callback();
    if (result && typeof result.then === "function") {
      throw circularError(
        "CIRCULAR_ASYNC_AUTHORED_CALLBACK",
        "The core execution context is synchronous. The host must await asynchronous work outside authored SDK evaluation.",
      );
    }
    return result;
  } finally {
    if (CONTEXT_STACK.pop() !== context) {
      CONTEXT_STACK.length = 0;
      throw circularError("CIRCULAR_CONTEXT_STACK_CORRUPTED", "Circular execution context stack was corrupted");
    }
  }
}

/** Returns the active context or fails before a partial command can be emitted. */
export function getExecutionContext() {
  const context = CONTEXT_STACK.at(-1);
  if (!context) {
    throw circularError(
      "CIRCULAR_NO_EXECUTION_CONTEXT",
      "Circular constructors may only run while an authoring program is evaluated",
    );
  }
  return context;
}

/** Synchronously forwards one existing protocol content command to the active host sink. */
export function emitDeclaration(command) {
  if (!command || typeof command !== "object" || typeof command.kind !== "string") {
    throw new TypeError("emitDeclaration requires a protocol declaration command");
  }
  const result = getExecutionContext().emit(command);
  if (result && typeof result.then === "function") {
    throw circularError(
      "CIRCULAR_ASYNC_COMMAND_SINK",
      "context.emit(command) must enqueue synchronously and return void",
    );
  }
}

/** Asks the active execution context for the absolute address of one declaration; any other answer is refused. */
export function allocateReference(kind, declaration) {
  if (!REFERENCE_KINDS.has(kind)) throw new TypeError(`Unknown Circular reference kind: ${String(kind)}`);
  const reference = getExecutionContext().allocateReference(kind, declaration);
  if (!(reference && reference.arm === "absolute" && reference.value)) {
    throw new TypeError(`context.allocateReference(${kind}) must return an absolute declaration address`);
  }
  return reference;
}

/** Resolves one public constructor through the host's pinned provider/spec environment. */
export function resolveActor(spelling, config) {
  const resolved = getExecutionContext().resolveActor(spelling, config);
  if (!resolved || typeof resolved !== "object" || !resolved.declaration || !resolved.ports) {
    throw circularError(
      "CIRCULAR_ACTOR_RESOLUTION_INVALID",
      `resolveActor(${String(spelling)}) must return { declaration, ports }`,
    );
  }
  return resolved;
}

/** Registers opaque actor metadata for other Circular package runtimes. */
export function registerActorHandle(handle, metadata) {
  HANDLE_METADATA.set(handle, metadata);
  return handle;
}

/** Registers opaque endpoint metadata for other Circular package runtimes. */
export function registerEndpoint(endpoint, metadata) {
  ENDPOINT_METADATA.set(endpoint, metadata);
  return endpoint;
}

/** Returns internal actor metadata to package runtimes without exposing it on authored values. */
export function metadataOf(handle) {
  return HANDLE_METADATA.get(handle);
}

function portFrom(metadata, direction) {
  const ports = metadata.ports;
  const selected = direction === "source" ? ports.defaultOutput : ports.defaultInput;
  if (selected === undefined || selected === null) {
    const side = direction === "source" ? "output" : "input";
    const names = ports[direction === "source" ? "outputs" : "inputs"].map(authoredPortName);
    throw circularError(
      direction === "source" ? "CIRCULAR_NO_DEFAULT_OUTPUT" : "CIRCULAR_NO_DEFAULT_INPUT",
      `${metadata.spelling} has no unambiguous default ${side}; `
        + (names.length ? `allowed: ${names.join(", ")}` : `it has no ${side} ports`),
    );
  }
  return selected;
}

/**
 * Converts a core handle/endpoint to the exact protocol endpoint shape.
 * Structural view/export packages use this instead of inspecting authored objects.
 */
export function endpointOf(value, direction = "source") {
  if (!["source", "target", "writable"].includes(direction)) {
    throw new TypeError(`Unknown endpoint direction: ${String(direction)}`);
  }
  const endpoint = ENDPOINT_METADATA.get(value);
  if (endpoint) {
    if (direction === "writable" && !endpoint.writable) {
      throw circularError("CIRCULAR_ENDPOINT_NOT_WRITABLE", "Only injection boundaries are writable export endpoints");
    }
    if (direction !== "writable" && endpoint.direction !== direction) {
      const address = endpoint.actor?.value ?? endpoint.actor;
      const names = endpoint.ports?.[direction === "source" ? "outputs" : "inputs"]?.map(authoredPortName);
      const detail = names ? `; received ${address?.local ?? address}.${endpoint.direction === "source" ? "out" : "in"}.${endpoint.name}; allowed: ${names.join(", ")}` : "";
      throw circularError("CIRCULAR_ENDPOINT_DIRECTION", `Expected a ${direction} endpoint${detail}`);
    }
    return Object.freeze({ actor: endpoint.actor, port: endpoint.port });
  }
  const actor = HANDLE_METADATA.get(value);
  if (!actor) throw circularError("CIRCULAR_NOT_AN_ENDPOINT", "Value is not a Circular actor or endpoint handle");
  if (direction === "writable" && !actor.writable) {
    throw circularError("CIRCULAR_ENDPOINT_NOT_WRITABLE", "Only injection boundaries are writable export endpoints");
  }
  const port = portFrom(actor, direction === "target" ? "target" : "source");
  return Object.freeze({ actor: actor.actor, port });
}

/** Returns the absolute protocol actor address represented by a handle. */
export function actorOf(handle) {
  const metadata = HANDLE_METADATA.get(handle);
  if (!metadata) throw circularError("CIRCULAR_NOT_A_ACTOR", "Value is not a Circular actor handle");
  return metadata.actor;
}

/** Creates an anchored current actor handle using host-resolved snapshot metadata. */
export function createCurrentActorHandle(address, spelling) {
  const descriptor = address && typeof address === "object" && address.actor
    ? address
    : getExecutionContext().resolveCurrentActor?.(address, spelling);
  if (!descriptor) {
    throw circularError(
      "CIRCULAR_CURRENT_ACTOR_UNRESOLVED",
      "The active context cannot resolve this current actor address",
    );
  }
  return createCurrentActorHandleFromDescriptor(descriptor, spelling);
}

/** Creates an anchored current edge handle using host-resolved snapshot metadata. */
export function createCurrentEdgeHandle(address) {
  const descriptor = address && typeof address === "object" && address.edge
    ? address
    : getExecutionContext().resolveCurrentEdge?.(address);
  if (!descriptor) {
    throw circularError(
      "CIRCULAR_CURRENT_EDGE_UNRESOLVED",
      "The active context cannot resolve the address of this current wire",
    );
  }
  return createCurrentEdgeHandleFromDescriptor(descriptor);
}

export { COMBINATOR_NAMES } from "./combinators.js";
export { constructorSpelling, publicName, constructorConfig, combinatorConfig, exportMountName } from "./runtime.js";
export { constructorSyntax, isContainerSpelling } from "./constructor-syntax.js";
export { declarationRow } from "../../protocol/src/internal/declaration-rows.js";
