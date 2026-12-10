/**
 * The one reader of a rejected result body `{code, message, hint?, at?}`. The Declaration
 * `CommandResult` and the Lifecycle `LifecycleResult` share it (`lifecycle_payload.rs`
 * reuses `declaration_payload::Rejected`), so there is one TypeScript reader too.
 */
import { RejectionReason } from "../tables.generated.js";

function fail(code, message) {
  const error = new TypeError(`${code}: ${message}`);
  error.code = code;
  throw error;
}

export function rejectionFromValue(value, partition) {
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    fail("REJECTION_SHAPE", "a rejection is an object");
  }
  if (typeof value.code !== "bigint" || typeof value.message !== "string") {
    fail("REJECTION_SHAPE", "a rejection carries Int code and String message");
  }
  return Object.freeze({
    status: "rejected",
    reason: RejectionReason.find(({ codes }) => {
      const number = codes[partition];
      return number !== undefined && BigInt(number) === value.code;
    })?.name ?? "Invalid",
    diagnostics: Object.freeze([Object.freeze({
      code: Number(value.code),
      message: value.message,
      hint: value.hint ?? null,
      at: value.at ?? null,
    })]),
  });
}

export function commandResultFromValue(value, readMetadata) {
  let fact;
  if (value === 1n) fact = undefined;
  else if (Array.isArray(value) && value.length === 2 && value[0] === 1n) fact = value[1];
  else if (Array.isArray(value) && value.length === 2 && value[0] === 2n) {
    return rejectionFromValue(value[1], "Declaration");
  } else {
    fail("COMMAND_RESULT_SHAPE", "CommandResult is Accepted or Rejected");
  }
  const accepted = readMetadata ? Object.freeze({ metadata: readMetadata(fact) }) : fact;
  return Object.freeze({ status: "accepted", value: accepted });
}
