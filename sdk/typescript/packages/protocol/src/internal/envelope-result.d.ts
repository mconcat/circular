import type { CircularUInt } from '../value.js';
import type { DeadLetterReason } from '../index.js';
export { DEAD_LETTER_REASONS, deadLetterReasonFromValue, deadLetterTargetFromValue, preprocessFailurePoint } from '../index.js';
export type EnvelopeResult = readonly [CircularUInt] | readonly [CircularUInt, DeadLetterReason];
export declare function envelopeResultFromValue(value: unknown): EnvelopeResult;
export { envelopeResultReason } from '../index.js';
