import { PORT_BASE_SHAPES, encodePortFlow } from "../../protocol/src/port-type.js";

const plain = value => value !== null && typeof value === "object"
  && [Object.prototype, null].includes(Object.getPrototypeOf(value));
const references = new WeakMap();
export const isConfigReference = value => references.has(value);
export function configReference(from, literal) {
  const value = Object.freeze(Object.create(null));
  references.set(value, { from, literal });
  return value;
}

function lowerReferences(value, configRefs, slot = []) {
  if (isConfigReference(value)) {
    const { from, literal } = references.get(value);
    configRefs.push({ slot, from });
    return literal;
  }
  if (plain(value)) return Object.fromEntries(Object.entries(value).flatMap(([key, item]) => {
    const lowered = lowerReferences(item, configRefs, [...slot, key]);
    return lowered === undefined && isConfigReference(item) ? [] : [[key, lowered]];
  }));
  if (Array.isArray(value)) return value.map(item => {
    const before = configRefs.length;
    const lowered = lowerReferences(item, configRefs, slot);
    if (configRefs.length !== before) throw Object.assign(
      new TypeError(`ref at ${slot.join(".")} requires an object field; FieldPath does not index arrays`),
      { code: "authoring.prepass.config-not-literal" });
    return lowered;
  });
  return value;
}
const base = name => ({ kind: "Base", base: name });
const stream = item => {
  try { return encodePortFlow({ kind: "Stream", item }); }
  catch (error) { throw Object.assign(new TypeError(error.message), { code: "authoring.prepass.config-not-literal" }); }
};

function lowerFormConfig(config) {
  if (!plain(config) || (!Array.isArray(config.fields) && !plain(config.fields))) {
    throw Object.assign(new TypeError("form.fields requires a name-to-BaseShape map or canonical array"),
      { code: "authoring.prepass.config-not-literal" });
  }
  if (Array.isArray(config.fields)) return config;
  const fields = Reflect.ownKeys(config.fields).map(name => {
    const field = Object.getOwnPropertyDescriptor(config.fields, name);
    if (typeof name !== "string" || !field.enumerable || !("value" in field)
      || !PORT_BASE_SHAPES.includes(field.value)) {
      throw Object.assign(new TypeError("form.fields entries require string names and a published BaseShape"),
        { code: "authoring.prepass.config-not-literal" });
    }
    return { name, shape: base(field.value) };
  });
  return { ...config, fields: stream({ kind: "Object", fields, open: false }) };
}

function lowerInputConfig(config) {
  if (!plain(config) || !Object.hasOwn(config, "shape")) return config;
  if (!PORT_BASE_SHAPES.includes(config.shape)) {
    throw Object.assign(new TypeError("input.shape requires a published BaseShape"),
      { code: "authoring.prepass.config-not-literal" });
  }
  return { ...config, shape: stream(base(config.shape)) };
}

const boundary = (name, keys, lower) => config => {
  if (!plain(config) || typeof config.topic !== "string" || !config.topic.length
    || Object.keys(config).some(key => !keys.includes(key))) {
    throw Object.assign(new TypeError(`${name} accepts ${keys.join(" and ")}. The topic field must be a non-empty string.`),
      { code: "authoring.prepass.boundary-field-not-carried" });
  }
  const { topic, ...declared } = config;
  return lower({ label: topic, ...declared });
};

export const boundaryActorTypes = Object.freeze({
  project_input: 'input', project_output: 'output', primary_output: 'output',
});
const outputBoundary = (name, primary = false) =>
  boundary(name, ["topic"], config => primary ? { ...config, primary } : config);
const LOWERINGS = Object.freeze({ form: lowerFormConfig, input: lowerInputConfig,
  project_input: boundary("projectInput", ["topic", "shape"], lowerInputConfig),
  project_output: outputBoundary("projectOutput"), primary_output: outputBoundary("primaryOutput", true) });
export function lowerConfig(spelling, config, configRefs = []) {
  config = lowerReferences(config, configRefs);
  return Object.hasOwn(LOWERINGS, spelling) ? LOWERINGS[spelling](config) : config;
}
