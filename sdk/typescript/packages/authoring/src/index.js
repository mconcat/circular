import { circularError, guardHandle } from "@circular/core/internal";
import { edgeLookup } from "./current-module.js";
import { installCodeExecutionHost } from "./installed-host.js";
export { defaultEdgePolicies } from "./installed-host.js";
import { lowerProgram, makeDiagnostic, commitCommands, sameRevision } from "./lowering.js";
/** Client-side authoring orchestration. The engine never imports this module. */

function rejected(phase, message, primary = null) {
  return Object.freeze({
    status: "rejected",
    diagnostics: Object.freeze([makeDiagnostic(phase, message, primary)]),
  });
}

export { semanticPrepass } from "./prepass.js";

function cloneLookup(source, name) {
  if (source === null || typeof source?.[Symbol.iterator] !== "function") {
    throw new TypeError(`current snapshot index ${name} must be a ReadonlyMap`);
  }
  return new Map(source);
}

function exactLookup(table, key, kind) {
  const normalized = String(key);
  const handle = table.get(normalized);
  if (handle === undefined) {
    throw circularError("authoring.current.lookup-missing", `No ${kind} named ${JSON.stringify(normalized)} exists at this snapshot anchor`);
  }
  return handle;
}

function sameSnapshotAnchor(left, right) {
  return left?.scope === right?.scope
    && sameRevision(left?.authoringRevision, right?.authoringRevision)
    && sameRevision(left?.topologyRevision, right?.topologyRevision)
    && left?.cursor === right?.cursor
    && left?.environment === right?.environment;
}

/** Creates a resolver that eagerly builds an immutable local index before evaluation. */
export function createCurrentProjectResolver(indexer) {
  if (indexer === null || typeof indexer !== "object" || typeof indexer.index !== "function") {
    throw new TypeError("createCurrentProjectResolver requires a CurrentSnapshotIndexer");
  }

  return Object.freeze({
    resolve(request) {
      if (request?.specifier !== "circular:current") {
        return rejected("Host", "authoring.current.invalid-module-specifier");
      }

      let indexed;
      try {
        indexed = indexer.index(request.snapshot);
      } catch {
        return rejected("Host", "authoring.current.indexer-threw");
      }
      if (indexed.status === "rejected") return indexed;
      if (!sameSnapshotAnchor(indexed.value.anchor, request.snapshot.anchor)) {
        return rejected("Host", "authoring.current.anchor-mismatch");
      }

      let actors;
      let edges;
      let scopes;
      let exports;
      let annotations;
      try {
        actors = cloneLookup(indexed.value.actors, "actors");
        edges = cloneLookup(indexed.value.edges, "edges");
        scopes = cloneLookup(indexed.value.scopes, "scopes");
        exports = cloneLookup(indexed.value.exports, "exports");
        annotations = cloneLookup(indexed.value.annotations, "annotations");
      } catch {
        return rejected("Host", "authoring.current.invalid-complete-index");
      }

      const current = Object.freeze(guardHandle({
        actor: (binding) => exactLookup(actors, binding, "actor"),
        edge: edgeLookup(edges, (map, name) => exactLookup(map, name, "edge"), request.snapshot.anchor.scope),
        scope: (id) => exactLookup(scopes, id, "scope"),
        export: (name) => exactLookup(exports, name, "export"),
        annotation: (id) => exactLookup(annotations, id, "annotation"),
      }, "circular:current"));

      return Object.freeze({
        status: "complete",
        value: Object.freeze({ anchor: request.snapshot.anchor, current }),
        diagnostics: Object.freeze([]),
      });
    },
  });
}

function actorIdentity(actor) {
  return actor && typeof actor === "object" && !Array.isArray(actor) && "arm" in actor && "value" in actor
    ? actor.value : actor;
}

function edgePairKey(from, to) {
  return JSON.stringify([actorIdentity(from.actor), from.port, actorIdentity(to.actor), to.port], (_key, value) => {
    if (value && typeof value === "object" && !Array.isArray(value)) {
      return Object.fromEntries(Object.keys(value).sort().map(key => [key, value[key]]));
    }
    return value;
  });
}

export function createAuthoringEdgeResolverFactory(options) {
  if (typeof options?.policies?.resolve !== "function") {
    throw new TypeError("createAuthoringEdgeResolverFactory requires a pinned policy resolver");
  }

  return Object.freeze({
    create(_options, schedule = (action, from, to) => action(from, to)) {
      const reservations = new Map();
      const usedFor = (from, to) => {
        const key = edgePairKey(from, to);
        let used = reservations.get(key);
        if (used === undefined) reservations.set(key, used = new Set());
        return used;
      };

      return Object.freeze({
        resolve(from, to, authoredOptions = {}, existingOrdinal) {
          const ordinal = authoredOptions.ordinal ?? existingOrdinal ?? 0;
          schedule((source, target) => {
            const used = usedFor(source, target);
            if (used.has(ordinal) && ordinal !== existingOrdinal) {
              const error = new Error(`Another line in this program already declares a wire between these endpoints with ordinal ${ordinal}. To declare a parallel wire, specify an unused { ordinal }.`);
              error.code = "CIRCULAR_EDGE_ORDINAL_CONFLICT";
              throw error;
            }
            used.add(ordinal);
          }, from, to);
          const attrs = options.policies.resolve(authoredOptions);
          if (attrs === null || typeof attrs !== "object") {
            throw new TypeError("the wire policy resolver must return complete EdgeAttributes");
          }
          return Object.freeze({ ordinal, attrs });
        },
        release(edge) {
          const key = actorIdentity(edge);
          if (!key?.from || !key?.to || !Number.isSafeInteger(key.ordinal)) return;
          schedule((source, target) => reservations.get(edgePairKey(source, target))?.delete(key.ordinal), key.from, key.to);
        },
      });
    },
  });
}

/** Creates the outer host adapter that executes one program and sends what it emitted as one edit. */
export function createCodeExecutionHost(dependencies) {
  if (dependencies === null || typeof dependencies !== "object") {
    throw new TypeError("createCodeExecutionHost requires dependencies");
  }
  if (dependencies.session?.exchange && dependencies.evaluator === undefined) {
    return installCodeExecutionHost(dependencies, createAuthoringEdgeResolverFactory);
  }
  if (typeof dependencies.session?.edit !== "function") {
    throw new TypeError("CodeExecutionHost requires an edit session");
  }
  if (typeof dependencies.currentProjectResolver?.resolve !== "function") {
    throw new TypeError("CodeExecutionHost requires a current project resolver");
  }
  if (typeof dependencies.actors?.resolve !== "function") {
    throw new TypeError("CodeExecutionHost requires a pinned actor resolver");
  }
  if (typeof dependencies.edges?.create !== "function") {
    throw new TypeError("CodeExecutionHost requires a wire resolver factory for each execution");
  }
  if (typeof dependencies.evaluator?.evaluate !== "function") {
    throw new TypeError("CodeExecutionHost requires a synchronous program evaluator");
  }
  if (typeof dependencies.evaluator.allocateReference !== "function") {
    throw new TypeError("CodeExecutionHost requires an evaluator that allocates each declaration's absolute address");
  }

  return Object.freeze({
    async execute(program, options) {
      const lowered = lowerProgram(dependencies, program, options);
      if (lowered.status !== "lowered") return lowered;

      return commitCommands(request => dependencies.session.edit(request), lowered.commands, options);
    },
  });
}

export { generateCurrentModule } from "./current-module.js";
