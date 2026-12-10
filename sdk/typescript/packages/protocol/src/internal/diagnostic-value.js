export function diagnosticValue(value) {
  const kind = typeof value;
  if (kind === "string" || kind === "number" || kind === "bigint" || kind === "boolean") {
    return String(value);
  }
  return value === null ? "null" : kind;
}
