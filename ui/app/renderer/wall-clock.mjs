const millis = carrier => {
  const value = carrier && typeof carrier === 'object' && 'value' in carrier ? carrier.value : carrier;
  return typeof value === 'bigint' ? Number(value) : null;
};

export function wallClockOf(anchor) {
  return (anchor?.wall_clocks ?? []).flatMap(pair => {
    const atMs = millis(pair.at_ms), wallMs = millis(pair.wall_ms);
    return atMs === null || wallMs === null ? [] : [Object.freeze({ atMs, wallMs })];
  });
}

export function wallClocks() {
  const pairs = [];
  return {
    observe(pair) {
      if (!pair) return false;
      const index = pairs.findIndex(held => held.atMs === pair.atMs);
      if (index >= 0 && pairs[index].wallMs === pair.wallMs) return false;
      if (index >= 0) pairs[index] = pair;
      else { pairs.push(pair); pairs.sort((a, b) => a.atMs - b.atMs); }
      return true;
    },
    at(ms = Infinity) { return pairs.findLast(pair => pair.atMs <= ms) ?? null; },
  };
}
