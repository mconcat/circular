import { TIMELINE_MAX_BINS } from '@circular/protocol';

export function binsRequest(range, width) {
  const from = Math.max(0, Math.floor(range[0] * 1000)), to = Math.ceil(range[1] * 1000);
  const pixels = Math.max(1, Math.min(Number(TIMELINE_MAX_BINS) - 2, Math.floor(width)));
  if (!(to > from) || !Number.isFinite(to)) return null;
  const bin = Math.max(1, Math.ceil((to - from) / pixels));
  const first = Math.floor(from / bin), bins = Math.floor(to / bin) - first + 1;
  return { args: { from_ms: BigInt(first * bin), to_ms: BigInt((first + bins) * bin), bins: BigInt(bins) },
    key: `${first * bin}:${bin}:${bins}` };
}
