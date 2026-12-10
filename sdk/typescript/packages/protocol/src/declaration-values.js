import { diagnosticValue } from "./internal/diagnostic-value.js";
import { AnnotationKind, Axis, DEFAULT_WIRE_CAPACITY, PreprocessKind, Relation } from "./internal/closed-tables.js";

import {
  canonicalValueSequence,
  actorIdentityFromValue,
  actorIdentityValue,
} from "./establishment.js";

/**
 * `CurrentAuthoringRevision = Absent | At(AuthoringRevision)`.
 *
 * A closed sum: `Absent` takes no argument and is therefore the tag itself, and `At` carries the
 * revision and is a sequence headed by its tag.
 */
export const CURRENT_AUTHORING_REVISION_ARMS = Object.freeze({ Absent: 1, At: 2 });

export class DeclarationValueError extends Error {
  constructor(code, message) {
    super(`${code}: ${message}`);
    this.code = code;
  }
}

function fail(code, message) {
  throw new DeclarationValueError(code, message);
}

/**
 * The value of a `CurrentAuthoringRevision`.
 *
 * `Absent` is a real answer rather than a missing one — a genesis canvas legitimately has no
 * prior revision, and an `Edit` whose `expected_revision` is `Absent` expects exactly that. So it is an arm of the sum, not an omitted key.
 */
export function currentAuthoringRevisionValue(revision) {
  if (revision === undefined) {
    fail("REVISION_NOT_SUPPLIED", "use null for the Absent arm. An undefined revision counts as a missing field.");
  }
  if (revision === null) return BigInt(CURRENT_AUTHORING_REVISION_ARMS.Absent);
  if (!(revision instanceof Uint8Array)) {
    fail("REVISION_NOT_BYTES", "an AuthoringRevision digest must be encoded as Bytes");
  }
  return [BigInt(CURRENT_AUTHORING_REVISION_ARMS.At), revision];
}

/** Reads a `CurrentAuthoringRevision` back. `Absent` returns `null`, which is what selects it. */
export function currentAuthoringRevisionFromValue(value) {
  if (value === BigInt(CURRENT_AUTHORING_REVISION_ARMS.Absent)) return null;
  if (!Array.isArray(value) || value.length !== 2
    || value[0] !== BigInt(CURRENT_AUTHORING_REVISION_ARMS.At)) {
    fail("REVISION_ARM_UNKNOWN", "a CurrentAuthoringRevision is the Absent tag or [At, revision]");
  }
  if (!(value[1] instanceof Uint8Array)) {
    fail("REVISION_NOT_BYTES", "an AuthoringRevision digest must be encoded as Bytes");
  }
  return value[1];
}

/**
 * `AuthoringEnvironment { declaration_schema, spec_set }`.
 *
 * The two members form one value so the conditions for interpreting and executing accepted
 * state stay atomic within an authoring revision.
 *
 * **Both are Bytes.** They are opaque published identities, not names, so neither belongs to a
 * character grammar or a normalization form. A String is refused rather than passed through so
 * the wire carries Bytes regardless of the call site.
 */
export function authoringEnvironmentValue(environment) {
  if (environment === null || typeof environment !== "object") {
    fail("ENVIRONMENT_SHAPE", "AuthoringEnvironment must be an object with two fields");
  }
  const { declarationSchema, specSet } = environment;
  for (const [name, value] of [
    ["declarationSchema", declarationSchema],
    ["specSet", specSet],
  ]) {
    if (value === undefined) fail("ENVIRONMENT_MEMBER_MISSING", `AuthoringEnvironment requires the field ${name}`);
    if (!(value instanceof Uint8Array)) {
      fail("ENVIRONMENT_MEMBER_KIND", `AuthoringEnvironment requires Bytes for the ${name} identity. Text is invalid.`);
    }
  }
  return {
    declaration_schema: declarationSchema,
    spec_set: specSet,
  };
}

/** Reads an `AuthoringEnvironment` back into its two named axes. */
export function authoringEnvironmentFromValue(value) {
  if (value === null || typeof value !== "object" || Array.isArray(value) || value instanceof Uint8Array) {
    fail("ENVIRONMENT_SHAPE", "AuthoringEnvironment must be an object with two fields");
  }
  for (const name of ["declaration_schema", "spec_set"]) {
    if (!(name in value)) fail("ENVIRONMENT_MEMBER_MISSING", `AuthoringEnvironment requires the field ${name}`);
    if (!(value[name] instanceof Uint8Array)) {
      fail("ENVIRONMENT_MEMBER_KIND", `the ${name} field in AuthoringEnvironment must decode from Bytes`);
    }
  }
  return {
    declarationSchema: value.declaration_schema,
    specSet: value.spec_set,
  };
}

function invalidActorDeclaration() {
  fail("ACTOR_DECLARATION_SHAPE", "actor declaration must be an object");
}

/** UpsertActor carries domain only; live switches are SetFlags commands. */
export function actorDeclarationValue(declaration) {
  if (declaration === null || typeof declaration !== "object") {
    invalidActorDeclaration();
  }
  const { actorType, config, configRefs = [] } = declaration;
  if ("flags" in declaration) fail("ACTOR_DECLARATION_SHAPE", "set flags with SetFlags");
  if (typeof actorType !== "string") fail("ACTOR_TYPE_NOT_STRING", "actor_type is carried as a String");
  if (config === undefined) fail("CONFIG_MISSING", "ActorDecl requires config");
  if (!Array.isArray(configRefs)) fail("ACTOR_DECLARATION_SHAPE", "configRefs is an array");
  return {
    domain: { config, actor_type: actorType },
    ...(configRefs.length === 0 ? {} : { config_refs: configRefs.map(reference => ({
      slot: referenceSlot(reference.slot), from: endpointValue(reference.from, "from"),
    })) }),
  };
}

/** `ActorFlags { bypass, mute, pause }`, closed to exactly these three. */
export function actorFlagsValue(flags) {
  if (flags === null || typeof flags !== "object") fail("FLAGS_SHAPE", "ActorFlags is an object");
  const value = {};
  for (const name of ["bypass", "mute", "pause"]) {
    if (typeof flags[name] !== "boolean") fail("FLAG_NOT_BOOL", `${name} is a Bool`);
    value[name] = flags[name];
  }
  for (const name of Object.keys(flags)) {
    if (!["bypass", "mute", "pause"].includes(name)) {
      fail("FLAG_UNKNOWN", `ActorFlags has no field named ${name}`);
    }
  }
  return value;
}

/** Reads a `ActorDecl` back into the flat shape `actorDeclarationValue` was given. */
export function actorDeclarationFromValue(value) {
  if (value === null || typeof value !== "object" || Array.isArray(value) || value instanceof Uint8Array) {
    invalidActorDeclaration();
  }
  const { domain } = value;
  if (Object.keys(value).some(key => key !== "domain" && key !== "config_refs")) fail("ACTOR_DECLARATION_SHAPE", "unknown actor declaration key");
  if (domain === null || typeof domain !== "object" || Array.isArray(domain)) {
    fail("ACTOR_DECLARATION_SHAPE", "the domain field of ActorDecl must be an object with config and actor_type");
  }
  if (typeof domain.actor_type !== "string") fail("ACTOR_TYPE_NOT_STRING", "actor_type is carried as a String");
  if (!("config" in domain)) fail("CONFIG_MISSING", "ActorDecl requires config");
  if (value.config_refs !== undefined && !Array.isArray(value.config_refs)) {
    fail("ACTOR_DECLARATION_SHAPE", "config_refs is an array");
  }
  return { actorType: domain.actor_type, config: domain.config,
    ...(value.config_refs === undefined || value.config_refs.length === 0 ? {} : {
      configRefs: value.config_refs.map(reference => ({
        slot: referenceSlot(reference.slot), from: endpointFromValue(reference.from, "from"),
      })),
    }),
  };
}

function referenceSlot(slot) {
  if (!Array.isArray(slot) || !slot.every(key => typeof key === "string")) {
    fail("ACTOR_DECLARATION_SHAPE", "a config reference slot is a field path");
  }
  return [...slot];
}

export const DELIVERY_ARMS = Object.freeze({ BestEffort: 1, Lossless: 2, Durable: 3 });

export const DEFAULT_EDGE_ATTRS = Object.freeze({
  delay: Object.freeze({ num: 1n, den: 5n }),
  policy: Object.freeze({ delivery: "Lossless", capacity: BigInt(DEFAULT_WIRE_CAPACITY) }),
});
export const SHED_ARMS = Object.freeze({ DropNewest: 1, DropOldest: 2 });

/**
 * `EdgeDecl { from: (PlanActorKey, PortId), to: (PlanActorKey, PortId), ordinal: u16, attrs }`.
 *
 * An endpoint is always a port pair, and that is what the tuple shape records. A tuple's order is part of its
 * identity, so the pair is a sequence and is not sorted.
 *
 * **`attrs` is required, and so are both of its members.** The delay's value space is
 * `NonNegativeSeconds { num: u64, den: NonZero }`: the rational is two integers and
 * irreducibility is what makes it canonical. An optional `attrs` would be wrong on its own
 * terms, since `UpsertEdge` commits a full normalized `EdgeAttrs`.
 */
export function edgeDeclarationValue(declaration) {
  if (declaration === null || typeof declaration !== "object") {
    fail("EDGE_DECLARATION_SHAPE", "an EdgeDecl is an object");
  }
  const { from, to, ordinal, attrs } = declaration;
  if (!Number.isSafeInteger(ordinal) || ordinal < 0 || ordinal > 0xffff) {
    fail("ORDINAL_WIDTH", "an ordinal is a u16");
  }
  if (attrs === undefined) {
    fail("EDGE_ATTRS_MISSING", "UpsertEdge requires the complete normalized EdgeAttrs");
  }
  return {
    attrs: edgeAttributesValue(attrs),
    from: endpointValue(from, "from"),
    ordinal: BigInt(ordinal),
    to: endpointValue(to, "to"),
  };
}

/** Presentation patches omit unchanged axes and clear optional axes with null. */
const ANCHOR_ARMS = Object.freeze({ Flow: 1, Relative: 2, Align: 3 });
const RELATION_ARMS = new Map(Relation.map(({ name, tag }) => [name, tag]));
const AXIS_ARMS = new Map(Axis.map(({ name, tag }) => [name, tag]));

function anchorValue(anchor) {
  if (anchor === "Flow") return BigInt(ANCHOR_ARMS.Flow);
  if (anchor === null || typeof anchor !== "object") fail("ANCHOR_SHAPE", "an anchor is Flow or an arm object");
  if (anchor.kind === "Relative") {
    const relation = RELATION_ARMS.get(anchor.relation);
    if (relation === undefined) fail("RELATION_UNKNOWN", `${diagnosticValue(anchor.relation)} is not a relation`);
    return [BigInt(ANCHOR_ARMS.Relative), actorIdentityValue(anchor.target), BigInt(relation)];
  }
  if (anchor.kind === "Align") {
    const axis = AXIS_ARMS.get(anchor.axis);
    if (axis === undefined) fail("AXIS_UNKNOWN", `${diagnosticValue(anchor.axis)} is not an axis`);
    return [BigInt(ANCHOR_ARMS.Align), actorIdentityValue(anchor.target), BigInt(axis)];
  }
  return fail("ANCHOR_ARM_UNKNOWN", `${diagnosticValue(anchor.kind)} is not an anchor arm`);
}

function anchorFromValue(value) {
  if (typeof value === "bigint") {
    if (value !== BigInt(ANCHOR_ARMS.Flow)) fail("ANCHOR_ARM_UNKNOWN", `anchor tag ${value} takes an argument`);
    return "Flow";
  }
  if (!Array.isArray(value) || value.length !== 3) fail("ANCHOR_SHAPE", "an anchor arm is a three-part sequence");
  const target = actorIdentityFromValue(value[1]);
  const nameFor = (table, tag) => [...table].find(([, value]) => BigInt(value) === tag)?.[0];
  if (value[0] === BigInt(ANCHOR_ARMS.Relative)) {
    const relation = nameFor(RELATION_ARMS, value[2]);
    if (relation === undefined) fail("RELATION_UNKNOWN", `relation tag ${diagnosticValue(value[2])} is unassigned`);
    return { kind: "Relative", target, relation };
  }
  if (value[0] === BigInt(ANCHOR_ARMS.Align)) {
    const axis = nameFor(AXIS_ARMS, value[2]);
    if (axis === undefined) fail("AXIS_UNKNOWN", `axis tag ${diagnosticValue(value[2])} is unassigned`);
    return { kind: "Align", target, axis };
  }
  return fail("ANCHOR_ARM_UNKNOWN", `anchor tag ${diagnosticValue(value[0])} is unassigned`);
}

function integer(value, key) {
  if (typeof value !== "bigint" && !Number.isSafeInteger(value)) {
    fail("NOT_INTEGER", `${key} must be a bigint or a safe integer`);
  }
  return typeof value === "bigint" ? value : BigInt(value);
}

function signed32(value, key) {
  const number = integer(value, key);
  if (number < -(2n ** 31n) || number > 2n ** 31n - 1n) fail("OUT_OF_RANGE", `${key} does not fit an i32`);
  return number;
}

function unsigned32(value, key) {
  const number = integer(value, key);
  if (number < 0n || number > 2n ** 32n - 1n) fail("OUT_OF_RANGE", `${key} does not fit a u32`);
  return number;
}

/** Encodes only the supplied axes; null clears an optional axis. */
export function presentationValue(presentation) {
  if (presentation === null || typeof presentation !== "object") {
    fail("PRESENTATION_SHAPE", "a Presentation is an object");
  }
  const known = ["label", "group", "anchor", "fixed", "size", "board", "view", "collapsed"];
  for (const name of Object.keys(presentation)) {
    if (!known.includes(name)) fail("PRESENTATION_UNEXPECTED", `a Presentation carries no \`${name}\``);
  }
  if (presentation.collapsed !== undefined && typeof presentation.collapsed !== "boolean") {
    fail("PRESENTATION_COLLAPSED", "collapsed, when supplied, is a boolean");
  }
  const value = Object.fromEntries(Object.entries(presentation).filter(([, axis]) => axis === null));
  if (presentation.collapsed !== undefined) value.collapsed = presentation.collapsed;
  const present = (name) => presentation[name] !== undefined && presentation[name] !== null;
  if (present("anchor")) value.anchor = anchorValue(presentation.anchor);
  if (present("board")) {
    const board = presentation.board;
    value.board = {
      col: unsigned32(board.col, "col"),
      h: unsigned32(board.h, "h"),
      row: unsigned32(board.row, "row"),
      w: unsigned32(board.w, "w"),
    };
  }
  if (present("fixed")) {
    value.fixed = { x: signed32(presentation.fixed.x, "x"), y: signed32(presentation.fixed.y, "y") };
  }
  if (present("group")) value.group = presentation.group;
  if (present("label")) value.label = presentation.label;
  if (present("size")) {
    value.size = { h: unsigned32(presentation.size.h, "h"), w: unsigned32(presentation.size.w, "w") };
  }
  if (present("view")) {
    const view = presentation.view;
    if (typeof view.kind !== "string" || view.kind.length === 0) {
      fail("VIEW_KIND", "a view kind is a non-empty String");
    }
    value.view = { config: view.config === undefined ? null : view.config, kind: view.kind };
  }
  return value;
}

/** Reads a presentation back into the shape it was built from. */
export function presentationFromValue(value) {
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    fail("PRESENTATION_SHAPE", "a Presentation is an object");
  }
  if (value.collapsed !== undefined && typeof value.collapsed !== "boolean") fail("PRESENTATION_COLLAPSED", "collapsed, when supplied, is a boolean");
  const out = Object.fromEntries(["label", "group", "anchor", "fixed", "size", "board", "view"].filter(name => value[name] === null).map(name => [name, null]));
  if (value.collapsed !== undefined) out.collapsed = value.collapsed;
  if (value.anchor != null) out.anchor = anchorFromValue(value.anchor);
  if (value.board != null) out.board = { ...value.board };
  if (value.fixed != null) out.fixed = { x: value.fixed.x, y: value.fixed.y };
  if (value.group !== undefined) out.group = value.group;
  if (value.label !== undefined) out.label = value.label;
  if (value.size != null) out.size = { h: value.size.h, w: value.size.w };
  if (value.view != null) out.view = { kind: value.view.kind, config: value.view.config };
  return out;
}

/**
 * The two scope roles, as the closed sum they are.
 *
 * An arm that takes no argument **is** its tag, so these encode as bare
 * integers rather than as a one-element sequence.
 */
const SCOPE_ROLE_TAGS = Object.freeze({ Concrete: 1n, Template: 2n });

/** Lexicographic order on two byte strings, so the rule is about the bytes themselves. */
function compareBytes(left, right) {
  for (let index = 0; index < Math.min(left.length, right.length); index += 1) {
    if (left[index] !== right[index]) return left[index] - right[index];
  }
  return left.length - right.length;
}

/** What UpsertScope carries; the daemon derives ports from the child actors. */
export function scopeDeclarationValue(declaration) {
  if (declaration === null || typeof declaration !== "object") {
    fail("SCOPE_DECLARATION_SHAPE", "a ScopeDeclaration is an object");
  }
  for (const name of Object.keys(declaration)) {
    if (name !== "role") fail("SCOPE_DECLARATION_UNEXPECTED", `a ScopeDeclaration carries no \`${name}\``);
  }
  const tag = SCOPE_ROLE_TAGS[declaration.role];
  if (tag === undefined) fail("SCOPE_ROLE_UNKNOWN", `unknown scope role ${diagnosticValue(declaration.role)}`);
  return { role: tag };
}

/** Reads the role without accepting additional declaration fields. */
export function scopeDeclarationFromValue(value) {
  if (value === null || typeof value !== "object") {
    fail("SCOPE_DECLARATION_SHAPE", "a ScopeDeclaration is an object");
  }
  for (const name of Object.keys(value)) {
    if (name !== "role") fail("SCOPE_DECLARATION_UNEXPECTED", `a ScopeDeclaration carries no \`${name}\``);
  }
  const role = Object.keys(SCOPE_ROLE_TAGS).find(name => SCOPE_ROLE_TAGS[name] === value.role);
  if (role === undefined) fail("SCOPE_ROLE_UNKNOWN", `scope role tag ${diagnosticValue(value.role)} is unassigned`);
  return { role };
}

/**
 * The edge key an edge declaration is placed at — `EdgeKey { from, to, ordinal }`.
 *
 * **A projection, not a second statement.** The key is the declaration's three identity members
 * and nothing else: `attrs` is not in the key, so changing an attribute leaves the same edge.
 * Supplying the key and the declaration separately would state the same three things twice, so
 * this derives the key and the codec checks any supplied key against it.
 */
/**
 * `Export { roles, operations, surface }` — what `UpsertExportMount` carries.
 *
 * **`roles` is a typed partial record, not a tag map.** The four roles are a closed set, where
 * each is a position and an unbound role is that position's absence.
 *
 * **An absent role is a value, not "leave it alone".** The mutation carries a complete `Export`,
 * unlike `SetPresentation`, where an omitted axis leaves the stored value unchanged.
 *
 * All four positions carry the same endpoint `UpsertEdge` publishes: `request` takes a live
 * child `input` boundary ref and the other three take read-only observation refs, enforced by
 * plan validation rather than a separate endpoint carrier.
 */
const EXPORT_ROLES = Object.freeze(["error", "progress", "request", "result"]);

export function exportDeclarationValue(declaration) {
  if (declaration === null || typeof declaration !== "object") {
    fail("EXPORT_DECLARATION_SHAPE", "an Export is an object of roles, operations and surface");
  }
  for (const name of Object.keys(declaration)) {
    if (name !== "roles" && name !== "operations" && name !== "surface") {
      fail("EXPORT_DECLARATION_UNEXPECTED", `Export accepts only roles, operations and surface. Unknown field \`${name}\`.`);
    }
  }
  const roles = declaration.roles;
  if (roles === null || typeof roles !== "object" || Array.isArray(roles)) {
    fail("EXPORT_ROLES_SHAPE", "roles is a typed partial record");
  }
  const built = {};
  for (const name of Object.keys(roles)) {
    if (!EXPORT_ROLES.includes(name)) fail("EXPORT_ROLE_UNKNOWN", `${name} is not one of the four export roles`);
  }
  for (const name of EXPORT_ROLES) {
    if (roles[name] !== undefined) built[name] = endpointValue(roles[name], `roles.${name}`);
  }
  const value = { roles: built };
  if (declaration.operations !== undefined) value.operations = declaration.operations;
  if (declaration.surface !== undefined) value.surface = declaration.surface;
  return value;
}

/** Reads an export declaration back into the shape it was built from. */
export function exportDeclarationFromValue(value) {
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    fail("EXPORT_DECLARATION_SHAPE", "an Export is an object of roles, operations and surface");
  }
  for (const name of Object.keys(value)) {
    if (!["roles", "operations", "surface"].includes(name)) fail("EXPORT_DECLARATION_UNEXPECTED", `Export carries no \`${name}\``);
  }
  const roles = value.roles;
  if (roles === null || typeof roles !== "object" || Array.isArray(roles)) {
    fail("EXPORT_ROLES_SHAPE", "roles is a typed partial record");
  }
  const read = {};
  for (const name of Object.keys(roles)) {
    if (!EXPORT_ROLES.includes(name)) fail("EXPORT_ROLE_UNKNOWN", `${name} is not one of the four export roles`);
    read[name] = endpointFromValue(roles[name], `roles.${name}`);
  }
  const declaration = { roles: read };
  if (value.operations !== undefined) declaration.operations = value.operations;
  if (value.surface !== undefined) declaration.surface = value.surface;
  return declaration;
}

/**
 * `Annotation { kind, refs, body }` — what `UpsertAnnotation` carries.
 *
 * `Annotation` carries no `placement` axis, and a body carrying a `placement` key is refused as
 * an unpublished key.
 *
 * `refs` is a set, so its canonical order is the elements' encoded bytes and a
 * repeated ref is a caller's mistake rather than something to collapse.
 */
const ANNOTATION_KINDS = new Map(AnnotationKind.map(({ name, tag }) => [name, tag]));

/**
 * The ceilings the ref ordering is derived under, when a caller supplies none.
 *
 * **The order does not depend on them.** Ceilings bound what may be encoded; they never change
 * what a given value encodes *to*, so two peers with different limits either agree on the order
 * or one of them refuses outright. The far end hardcodes its provisional ceilings at exactly this
 * position for the same reason. The parameter exists only so a caller's own limit is honoured
 * where one is at hand, not because the answer varies with it.
 */
const ORDERING_CEILINGS = Object.freeze({
  maximumBytes: 1 << 24,
  maximumDepth: 64,
  maximumContainerEntries: 4096,
  maximumStringBytes: 1 << 16,
});

export function annotationDeclarationValue(declaration, resourceCeilings = ORDERING_CEILINGS) {
  if (declaration === null || typeof declaration !== "object") {
    fail("ANNOTATION_DECLARATION_SHAPE", "an Annotation is an object of kind, refs and body");
  }
  for (const name of Object.keys(declaration)) {
    if (name !== "kind" && name !== "refs" && name !== "body") {
      fail("ANNOTATION_DECLARATION_UNEXPECTED", `Annotation has no field named \`${name}\`. Placement is not a published Annotation field.`);
    }
  }
  const tag = ANNOTATION_KINDS.get(declaration.kind);
  if (tag === undefined) fail("ANNOTATION_KIND_UNKNOWN", `${diagnosticValue(declaration.kind)} is not an annotation kind`);
  if (typeof declaration.body !== "string") fail("ANNOTATION_BODY", "an annotation body is text");
  if (!Array.isArray(declaration.refs)) fail("ANNOTATION_REFS_SHAPE", "refs is a set of plan actor keys");
  return {
    body: declaration.body,
    kind: BigInt(tag),
    refs: canonicalValueSequence(declaration.refs.map((ref) => actorIdentityValue(ref)), resourceCeilings),
  };
}

/** Reads an annotation declaration back into the shape it was built from. */
export function annotationDeclarationFromValue(value) {
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    fail("ANNOTATION_DECLARATION_SHAPE", "an Annotation is an object of kind, refs and body");
  }
  const kind = [...ANNOTATION_KINDS].find(([, tag]) => BigInt(tag) === value.kind)?.[0];
  if (kind === undefined) fail("ANNOTATION_KIND_UNKNOWN", `annotation kind tag ${diagnosticValue(value.kind)} is unassigned`);
  if (typeof value.body !== "string") fail("ANNOTATION_BODY", "an annotation body is text");
  if (!Array.isArray(value.refs)) fail("ANNOTATION_REFS_SHAPE", "refs is a set of plan actor keys");
  return { kind, refs: value.refs.map((ref) => actorIdentityFromValue(ref)), body: value.body };
}

export function edgeKeyFromDeclaration(declaration) {
  if (declaration === null || typeof declaration !== "object") {
    fail("EDGE_DECLARATION_SHAPE", "an EdgeDecl is an object");
  }
  const { from, to, ordinal } = declaration;
  return { from, to, ordinal };
}

/** The value of an edge key: the same three members, in the same carriers as the declaration. */
export function edgeKeyValue(key) {
  if (key === null || typeof key !== "object") fail("EDGE_KEY_SHAPE", "an EdgeKey is an object");
  const { from, to, ordinal } = key;
  for (const name of Object.keys(key)) {
    if (!["from", "to", "ordinal"].includes(name)) {
      fail("EDGE_KEY_UNEXPECTED", `EdgeKey has no field named \`${name}\`. In particular, attrs is not part of the key.`);
    }
  }
  if (!Number.isSafeInteger(ordinal) || ordinal < 0 || ordinal > 0xffff) {
    fail("ORDINAL_WIDTH", "an ordinal is a u16");
  }
  return [1n, identityEndpointValue(from, "from"), identityEndpointValue(to, "to"), BigInt(ordinal)];
}

/** Reads an edge key back. */
export function edgeKeyFromValue(value) {
  if (!Array.isArray(value)) fail("EDGE_KEY_SHAPE", "an EdgeKey is a tagged sequence");
  if (value[0] === 2n) fail("EDGE_KEY_ARM", "an authored wire address cannot use the Outcome arm");
  if (value[0] !== 1n || value.length !== 4) {
    fail("EDGE_KEY_SHAPE", "an EdgeKey is a tagged sequence");
  }
  return {
    from: identityEndpointFromValue(value[1], "from"),
    to: identityEndpointFromValue(value[2], "to"),
    ordinal: readOrdinal(value[3]),
  };
}

export function isWireOrdinal(raw) {
  return typeof raw === "bigint" && raw >= 0n && raw <= 0xffffn;
}

function readOrdinal(raw) {
  if (!isWireOrdinal(raw)) fail("ORDINAL_WIDTH", "an ordinal is a u16");
  return Number(raw);
}

/**
 * One endpoint: the `(PlanActorKey, PortId)` pair, in that order, never sorted.
 *
 * **The actor is the plan key, with no arm tag in front of it.** The pair is defined over
 * `PlanActorKey` rather than over an address, so an endpoint names an actor directly.
 * That costs nothing: a plan actor key is author-chosen (`{local, scope}`), so an actor declared
 * earlier in the same edit already has its key and is named by it like any other.
 */
function endpointValue(endpoint, label) {
  if (endpoint === null || typeof endpoint !== "object") fail("ENDPOINT_SHAPE", `${label} is a port pair`);
  const { actor, port } = endpoint;
  if (typeof port !== "string") fail("ENDPOINT_PORT", `${label}.port is carried as a String`);
  return [actorIdentityValue(actor), port];
}

function endpointFromValue(value, label) {
  if (!Array.isArray(value) || value.length !== 2) fail("ENDPOINT_SHAPE", `${label} is a port pair`);
  if (typeof value[1] !== "string") fail("ENDPOINT_PORT", `${label}.port is carried as a String`);
  return { actor: actorIdentityFromValue(value[0]), port: value[1] };
}

function identityEndpointValue(endpoint, label) {
  if (endpoint === null || typeof endpoint !== "object") fail("ENDPOINT_SHAPE", `${label} is a port pair`);
  const { actor, port } = endpoint;
  if (typeof port !== "string") fail("ENDPOINT_PORT", `${label}.port is carried as a String`);
  return { actor: actorIdentityValue(actor), port };
}

function identityEndpointFromValue(value, label) {
  if (value === null || typeof value !== "object" || Array.isArray(value) || value instanceof Uint8Array) {
    fail("ENDPOINT_SHAPE", `${label} is a port pair`);
  }
  if (typeof value.port !== "string") fail("ENDPOINT_PORT", `${label}.port is carried as a String`);
  return { actor: actorIdentityFromValue(value.actor), port: value.port };
}

export const PREPROCESS_KINDS = PreprocessKind;

function preprocessSteps(value) {
  if (!Array.isArray(value)) fail("EDGE_PREPROCESS_SHAPE", "preprocess must be an array");
  return value.map(step => {
    if (!step || typeof step !== "object" || Array.isArray(step)
      || Object.keys(step).length !== 2 || !Object.hasOwn(step, "kind") || !Object.hasOwn(step, "config")) {
      fail("EDGE_PREPROCESS_STEP", "each preprocessing step in preprocess requires kind and config");
    }
    if (!PREPROCESS_KINDS.includes(step.kind)) {
      fail("EDGE_PREPROCESS_STEP", `unknown preprocess kind ${diagnosticValue(step.kind)}`);
    }
    if (!step.config || typeof step.config !== "object" || Array.isArray(step.config) || step.config instanceof Uint8Array) {
      fail("EDGE_PREPROCESS_CONFIG", "preprocess config must be an object");
    }
    return { config: step.config, kind: step.kind };
  });
}
function edgeAttributeKeys(attrs) {
  if (!attrs || typeof attrs !== "object" || Array.isArray(attrs) || attrs instanceof Uint8Array) fail("EDGE_ATTRS_SHAPE", "EdgeAttrs is an object");
  for (const name of Object.keys(attrs)) if (!["delay", "policy", "preprocess"].includes(name)) {
    fail("EDGE_ATTRS_UNEXPECTED", `EdgeAttrs has no field named ${name}`);
  }
}
function edgeAttributesValue(attrs) {
  edgeAttributeKeys(attrs);
  const preprocess = Object.hasOwn(attrs, "preprocess") ? preprocessSteps(attrs.preprocess) : [];
  return { delay: delayValue(attrs.delay), policy: policyValue(attrs.policy), ...(preprocess.length ? { preprocess } : {}) };
}
function edgeAttributesFromValue(value) {
  edgeAttributeKeys(value);
  const preprocess = Object.hasOwn(value, "preprocess") ? preprocessSteps(value.preprocess) : [];
  return { delay: delayFromValue(value.delay), policy: policyFromValue(value.policy), preprocess };
}

/**
 * `NonNegativeSeconds { num: u64, den: NonZero }`, irreducible.
 *
 * **Irreducibility is refused, not normalized.** The reason is a byte reason rather than an
 * equality one: `UpsertEdge` commits a *full normalized*
 * `EdgeAttrs`, so if `1/2` and `2/4` encoded differently that word would be false. Reducing
 * silently would also mean the value a caller sent and the value the wire carries differ, which
 * is the thing normalization is supposed to prevent.
 *
 * `num = 0` is allowed — a zero-delay edge is the ordinary case — and then only `den = 1` is
 * irreducible, since every other denominator names the same duration.
 */
/**
 * A reduced non-negative rational: `{ num: u64, den: NonZero }`.
 *
 * **Exported because the wire has one such carrier, not one per position.** The edge delay and
 * the replay multiplier are the same `NonNegativeSeconds`-shaped pair with the same canonical
 * form, and the far end reads both through one `decode_ratio`. Two copies here would let the two
 * positions drift while both files' comments went on claiming they were the same carrier — the
 * kind of agreement that holds right up until one side is edited.
 *
 * `key` names the position only so a rejection says which one reduced.
 */
export function reducedRatioValue(ratio, key) {
  if (ratio === null || typeof ratio !== "object") {
    fail("RATIO_SHAPE", `${key} is a ratio { num, den }`);
  }
  const num = readUnsigned(ratio.num, "num");
  const den = readUnsigned(ratio.den, "den");
  if (den === 0n) fail("RATIO_DENOMINATOR_ZERO", `${key} requires a nonzero denominator (den is NonZero)`);
  const divisor = num === 0n ? den : greatestCommonDivisor(num, den);
  if (divisor !== 1n) {
    fail("RATIO_NOT_IRREDUCIBLE", `${num}/${den} must be in lowest terms so that each ${key} has a single byte encoding`);
  }
  return { den, num };
}

function delayValue(delay) {
  if (delay === null || typeof delay !== "object") {
    fail("DELAY_SHAPE", "a declared delay is NonNegativeSeconds { num, den }");
  }
  return reducedRatioValue(delay, "delay");
}

function delayFromValue(value) {
  if (value === null || typeof value !== "object" || Array.isArray(value) || value instanceof Uint8Array) {
    fail("DELAY_SHAPE", "a declared delay is NonNegativeSeconds { num, den }");
  }
  return delayValue({ num: value.num, den: value.den });
}

function greatestCommonDivisor(left, right) {
  let a = left;
  let b = right;
  while (b !== 0n) {
    const next = a % b;
    a = b;
    b = next;
  }
  return a;
}

function readUnsigned(raw, label) {
  if (typeof raw !== "bigint" || raw < 0n) fail("DELAY_MEMBER_KIND", `${label} is a non-negative Int`);
  return raw;
}

/**
 * `WirePolicy { delivery, capacity: Option<PositiveCapacity> }`.
 *
 * An omitted capacity leaves the key absent on the wire. Its effective limit is 64.
 * A capacity is positive — `PositiveCapacity` has no zero constructor — so a zero is refused rather
 * than read as "none".
 */
function policyValue(policy) {
  if (policy === null || typeof policy !== "object") fail("POLICY_SHAPE", "a WirePolicy is an object");
  for (const name of Object.keys(policy)) {
    if (name !== "delivery" && name !== "capacity") {
      fail("POLICY_UNEXPECTED", `unknown WirePolicy field \`${name}\`. WirePolicy accepts only delivery and capacity.`);
    }
  }
  const value = {};
  if (policy.capacity !== undefined && policy.capacity !== null) {
    const capacity = readUnsigned(policy.capacity, "capacity");
    if (capacity === 0n) {
      fail("CAPACITY_NOT_POSITIVE", "PositiveCapacity has no zero constructor; an absent capacity is an absent key");
    }
    value.capacity = capacity;
  }
  value.delivery = deliveryValue(policy.delivery);
  return value;
}

function policyFromValue(value) {
  if (value === null || typeof value !== "object" || Array.isArray(value) || value instanceof Uint8Array) {
    fail("POLICY_SHAPE", "a WirePolicy is an object");
  }
  const policy = { delivery: deliveryFromValue(value.delivery) };
  if ("capacity" in value) policy.capacity = readUnsigned(value.capacity, "capacity");
  return policy;
}

/** One delivery mode: the tag alone, or `[BestEffort, shed]`. */
function deliveryValue(delivery) {
  if (typeof delivery === "string") {
    const tag = DELIVERY_ARMS[delivery];
    if (tag === undefined) fail("DELIVERY_ARM_UNKNOWN", `${delivery} is not a delivery mode`);
    if (delivery === "BestEffort") {
      fail("DELIVERY_SHED_MISSING", "BestEffort requires a Shed. The other two delivery modes take no Shed field.");
    }
    return BigInt(tag);
  }
  if (delivery === null || typeof delivery !== "object") {
    fail("DELIVERY_SHAPE", "a delivery mode is a name, or BestEffort with its Shed");
  }
  if (delivery.mode !== "BestEffort") {
    fail("DELIVERY_SHED_UNEXPECTED", "only BestEffort carries a Shed");
  }
  const shed = SHED_ARMS[delivery.onFull];
  if (shed === undefined) fail("SHED_ARM_UNKNOWN", `${diagnosticValue(delivery.onFull)} is not a Shed`);
  return [BigInt(DELIVERY_ARMS.BestEffort), BigInt(shed)];
}

function deliveryFromValue(value) {
  const nameFor = (table, tag) => Object.keys(table).find((name) => BigInt(table[name]) === tag);
  if (typeof value === "bigint") {
    const name = nameFor(DELIVERY_ARMS, value);
    if (name === undefined || name === "BestEffort") {
      fail("DELIVERY_ARM_UNKNOWN", `delivery tag ${value} is not an argument-free mode`);
    }
    return name;
  }
  if (!Array.isArray(value) || value.length !== 2) fail("DELIVERY_SHAPE", "a delivery mode is a tag or [tag, shed]");
  if (value[0] !== BigInt(DELIVERY_ARMS.BestEffort)) {
    fail("DELIVERY_SHED_UNEXPECTED", `delivery tag ${diagnosticValue(value[0])} carries no Shed`);
  }
  const onFull = nameFor(SHED_ARMS, value[1]);
  if (onFull === undefined) fail("SHED_ARM_UNKNOWN", `shed tag ${diagnosticValue(value[1])} is unassigned`);
  return { mode: "BestEffort", onFull };
}

/** Reads an `EdgeDecl` back into the shape `edgeDeclarationValue` was given. */
export function edgeDeclarationFromValue(value) {
  if (value === null || typeof value !== "object" || Array.isArray(value) || value instanceof Uint8Array) {
    fail("EDGE_DECLARATION_SHAPE", "an EdgeDecl is an object");
  }
  return {
    from: endpointFromValue(value.from, "from"),
    to: endpointFromValue(value.to, "to"),
    ordinal: readOrdinal(value.ordinal),
    attrs: edgeAttributesFromValue(value.attrs),
  };
}

/** Re-exported so a caller building a role or scope set uses one ordering, not two. */
export { canonicalValueSequence };

export const COMMAND_RESULT_ARMS = Object.freeze({ Accepted: 1, Rejected: 2 });

/** The fields a rejection carries. `reason` is deliberately not among them. */
const REJECTION_FIELDS = Object.freeze(["code", "message", "hint", "at"]);

/**
 * The value of an accepted result.
 *
 * `fact` is `undefined` for an acceptance that carries none, and then the value is the bare tag.
 */
export function acceptedResultValue(fact) {
  if (fact === undefined) return BigInt(COMMAND_RESULT_ARMS.Accepted);
  return [BigInt(COMMAND_RESULT_ARMS.Accepted), fact];
}

/**
 * The value of a rejected result.
 *
 * `reason` is refused rather than dropped: a caller that supplied one believes the wire carries
 * it, and silently discarding it would leave that belief intact.
 */
export function rejectedResultValue(rejection) {
  if (rejection === null || typeof rejection !== "object") {
    fail("REJECTION_SHAPE", "a rejection is an object with the published rejection fields");
  }
  if ("reason" in rejection) {
    fail(
      "REJECTION_CARRIES_REASON",
      "Omit reason. The decoder derives it from code.",
    );
  }
  if (rejection.code === undefined) fail("REJECTION_CODE_MISSING", "a rejection requires a code");

  const value = {};
  for (const field of REJECTION_FIELDS) {
    if (rejection[field] !== undefined) value[field] = rejection[field];
  }
  return [BigInt(COMMAND_RESULT_ARMS.Rejected), value];
}
