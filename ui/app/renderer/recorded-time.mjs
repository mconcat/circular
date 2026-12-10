const readings = new WeakMap();
const empty = [];
export function timeRows(rows = empty) {
  let held = readings.get(rows);
  if (held) return held;
  const ordered = rows.map((row, order) => ({ row, at:row.at ?? Infinity, order }))
    .sort((a, b) => a.at - b.at || a.order - b.order);
  const times = ordered.map(entry => entry.at), values = ordered.map(entry => entry.row);
  const upper = t => {
    let lo = 0, hi = times.length;
    while (lo < hi) {
      const mid = (lo + hi) >>> 1;
      if (times[mid] <= t) lo = mid + 1; else hi = mid;
    }
    return lo;
  };
  let selected;
  held = {
    latest(t = Infinity) { return values[upper(t) - 1] ?? null; },
    inOrder(t = Infinity) {
      const end = upper(t);
      if (selected?.end !== end) selected = {end, rows:ordered.slice(0, end)
        .sort((a, b) => a.order - b.order).map(entry => entry.row)};
      return selected.rows;
    },
    through(t = Infinity) { return values.slice(0, upper(t)); },
  };
  readings.set(rows, held);
  return held;
}

export const latestAt = (rows, t = Infinity) => timeRows(rows).latest(t);
