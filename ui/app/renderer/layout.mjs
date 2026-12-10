import { GRID, clear, place } from './placement.mjs';
import { chipRoom, chipBox, stepRoom } from './card-size.mjs';

export { GRID };

export const GAP = 113;
export const TRACK = 16;
export const channel = tracks => GAP + (Math.max(tracks, 1) - 1) * TRACK;
export const READ = Object.freeze({ w: 2050, h: 1240 });
const reach = (n, side) => (side === 'in' ? n.left : n.right) ?? 0;
const under = n => n.below ?? 0;
export const footprint = (n, { x, y } = n) =>
  ({ x, y, w: Number(n.width), h: Number(n.height), left: reach(n, 'in'), right: reach(n, 'out'), below: under(n) });

export const boxes = ({ nodes, notes = [], edges = [] }, metrics, at = n => n) => [
  ...nodes.map(n => footprint(n, at(n))), ...notes.map(n => footprint(n)),
  ...edges.flatMap(e => (e.combinators ?? []).map(c => chipBox(c, chipRoom(metrics)))),
];

const onGrid = value => Math.round(value / GRID) * GRID;
const upToGrid = value => Math.ceil(value / GRID) * GRID;
const mean = values => values.reduce((sum, value) => sum + value, 0) / values.length;

const groupBy = (values, of) => {
  const groups = new Map();
  for (const value of values) {
    const at = of(value);
    if (!groups.has(at)) groups.set(at, []);
    groups.get(at).push(value);
  }
  return groups;
};

function condense(nodes, leaving) {
  const seen = new Map(), low = new Map(), open = new Set(), stack = [], component = new Map();
  let count = 0;
  for (const root of nodes) {
    if (seen.has(root.id)) continue;
    const frames = [{ id: root.id, at: 0 }];
    while (frames.length) {
      const frame = frames[frames.length - 1], out = leaving.get(frame.id) ?? [];
      if (!seen.has(frame.id)) {
        seen.set(frame.id, seen.size); low.set(frame.id, seen.get(frame.id));
        stack.push(frame.id); open.add(frame.id);
      }
      if (frame.at < out.length) {
        const to = out[frame.at++].to;
        if (!seen.has(to)) frames.push({ id: to, at: 0 });
        else if (open.has(to)) low.set(frame.id, Math.min(low.get(frame.id), seen.get(to)));
        continue;
      }
      if (low.get(frame.id) === seen.get(frame.id)) {
        for (let member; member !== frame.id; ) {
          member = stack.pop();
          open.delete(member);
          component.set(member, count);
        }
        count++;
      }
      frames.pop();
      const parent = frames[frames.length - 1];
      if (parent) low.set(parent.id, Math.min(low.get(parent.id), low.get(frame.id)));
    }
  }
  return component;
}

function connected(nodes, wires) {
  const parent = new Map(nodes.map(n => [n.id, n.id]));
  const find = id => { while (parent.get(id) !== id) { parent.set(id, parent.get(parent.get(id))); id = parent.get(id); } return id; };
  for (const wire of wires) parent.set(find(wire.from), find(wire.to));
  const numbers = new Map(), group = new Map();
  for (const n of nodes) {
    const root = find(n.id);
    if (!numbers.has(root)) numbers.set(root, numbers.size);
    group.set(n.id, numbers.get(root));
  }
  return group;
}

function unitsOf(nodes, inner, seat) {
  const cycle = condense(nodes, groupBy(inner, wire => wire.from)), bySeat = (a, b) => seat.get(a) - seat.get(b);
  const unit = new Map();
  let next = nodes.length;
  for (const [, members] of [...groupBy(nodes, n => cycle.get(n.id))].sort(([a], [b]) => b - a)) {
    const held = new Set(members.map(n => n.id));
    const entered = inner.filter(wire => held.has(wire.to) && !held.has(wire.from)).map(wire => wire.to).sort(bySeat);
    const stack = [entered[0] ?? members[0].id];
    while (stack.length) {
      const id = stack.pop();
      if (unit.has(id)) continue;
      unit.set(id, --next);
      stack.push(...inner.filter(wire => wire.from === id && held.has(wire.to) && !unit.has(wire.to)).map(wire => wire.to).sort(bySeat).reverse());
    }
  }
  return unit;
}

function flowOf(nodes, wires) {
  const held = new Set(nodes.map(n => n.id)), seat = new Map(nodes.map((n, i) => [n.id, i]));
  const inner = wires.filter(wire => held.has(wire.from) && held.has(wire.to));
  const unit = unitsOf(nodes, inner, seat);
  const across = inner.filter(wire => unit.get(wire.from) > unit.get(wire.to));
  const inFlow = [...across].sort((a, b) => unit.get(b.from) - unit.get(a.from));
  const column = new Map();
  for (const wire of inFlow) column.set(wire.to, Math.max(column.get(wire.to) ?? 0, (column.get(wire.from) ?? 0) + 1));
  const steps = new Map();
  for (const wire of wires) if (held.has(wire.to))
    steps.set(wire.to, Math.max(steps.get(wire.to) ?? 0, wire.attributes?.preprocess?.length ?? 0));
  return { inner, across, inFlow, unit, group: connected(nodes, inner), steps, seat, columnOf: id => column.get(id) ?? 0 };
}

function latest(nodes, flow) {
  const { group, inFlow } = flow;
  const ahead = new Map();
  for (const wire of [...inFlow].reverse()) ahead.set(wire.from, Math.max(ahead.get(wire.from) ?? 0, (ahead.get(wire.to) ?? 0) + 1));
  const last = new Map();
  for (const n of nodes) last.set(group.get(n.id), Math.max(last.get(group.get(n.id)) ?? 0, flow.columnOf(n.id)));
  return id => last.get(group.get(id)) - (ahead.get(id) ?? 0);
}
function columnsNear(nodes, flow, current) {
  const { unit, group, across } = flow;
  const early = new Map(nodes.map(n => [n.id, flow.columnOf(n.id)]));
  const late = latest(nodes, flow);
  const anchors = new Map();
  for (const [id, column] of early) if (late(id) === column) {
    const key = `${group.get(id)}:${column}`;
    anchors.set(key, [...(anchors.get(key) ?? []), current.get(id).x]);
  }
  const leaving = groupBy(across, wire => wire.from);
  const chosen = new Map(), least = new Map();
  for (const { id } of [...nodes].sort((a, b) => unit.get(b.id) - unit.get(a.id))) {
    const low = Math.max(early.get(id), least.get(id) ?? 0), high = Math.max(late(id), low);
    const far = column => Math.abs(mean(anchors.get(`${group.get(id)}:${column}`)) - current.get(id).x);
    let best = low;
    for (let column = low + 1; column <= high; column++) if (far(column) < far(best)) best = column;
    chosen.set(id, best);
    for (const wire of leaving.get(id) ?? []) least.set(wire.to, Math.max(least.get(wire.to) ?? 0, best + 1));
  }
  return id => chosen.get(id);
}

const SWEEPS = 8;
function ordered(columns, flow, columnOf, current) {
  const { seat, inner } = flow;
  if (current) {
    for (const held of columns) held.sort((a, b) => current.get(a.id).y - current.get(b.id).y || current.get(a.id).x - current.get(b.id).x
      || seat.get(a.id) - seat.get(b.id));
    return columns;
  }
  const neighbours = new Map(columns.flat().map(n => [n.id, []]));
  for (const wire of inner) {
    if (!neighbours.has(wire.from) || columnOf(wire.from) === columnOf(wire.to)) continue;
    neighbours.get(wire.to).push(wire.from);
    neighbours.get(wire.from).push(wire.to);
  }
  const order = new Map(columns.flatMap(held => held.map((n, i) => [n.id, i])));
  for (let sweep = 0, moved = true; sweep < SWEEPS && moved; sweep++) {
    moved = false;
    for (const side of [-1, 1]) {
      for (const held of side < 0 ? columns.slice(1) : columns.slice(0, -1).reverse()) {
        const pull = new Map(held.map(n => {
          const near = neighbours.get(n.id).filter(id => Math.sign(columnOf(id) - columnOf(n.id)) === side);
          return [n.id, near.length ? mean(near.map(id => order.get(id))) : order.get(n.id)];
        }));
        const before = held.map(n => n.id);
        held.sort((a, b) => pull.get(a.id) - pull.get(b.id) || seat.get(a.id) - seat.get(b.id));
        for (const [i, n] of held.entries()) {
          order.set(n.id, i);
          if (before[i] !== n.id) moved = true;
        }
      }
    }
  }
  return columns;
}

const stack = held => held.reduce((h, n, i) => h + (i ? GAP : 0) + Number(n.height) + under(n), 0);
function gridOf(held) {
  if (held.length < 2 || stack(held) <= READ.h) return null;
  const wide = n => Number(n.width) + reach(n, 'out') + reach(n, 'in');
  let best = null;
  for (let k = 2; k <= held.length; k++) {
    const rows = Math.ceil(held.length / k);
    let width = 0, height = 0;
    for (let c = 0; c < k; c++) width += Math.max(0, ...held.filter((n, i) => i % k === c).map(wide)) + (c ? channel(rows) : 0);
    for (let r = 0; r < rows; r++) height += (r ? GAP : 0) + Math.max(...held.slice(r * k, r * k + k).map(n => Number(n.height) + under(n)));
    const off = Math.abs(Math.log(width / height / ASPECT));
    if (!best || off < best.off) best = { k, off };
  }
  return best.k;
}
function standing(columns, one) {
  const tallest = columns.reduce((a, b) => (stack(b) > stack(a) ? b : a), columns[0]);
  const out = [], grid = tallest && columns.every(held => held.length < 2 || held.every(one)) && gridOf(tallest);
  for (const held of columns) {
    const k = grid && held.length > 1 ? Math.min(grid, held.length) : null;
    if (!k) {
      const tops = [0];
      for (let i = 1; i < held.length; i++) tops.push(upToGrid(tops[i - 1] + Number(held[i - 1].height) + under(held[i - 1]) + GAP));
      out.push({ held, tops, height: tops[tops.length - 1] + Number(held[held.length - 1].height) + under(held[held.length - 1]) });
      continue;
    }
    const rows = Math.ceil(held.length / k), top = [0];
    for (let r = 0; r < rows; r++) {
      const tall = Math.max(...held.slice(r * k, r * k + k).map(n => Number(n.height) + under(n)));
      top.push(upToGrid(top[r] + tall + GAP));
    }
    const height = top[rows] - GAP;
    for (let c = 0; c < k; c++) {
      const mine = held.map((n, i) => [n, i]).filter(([, i]) => i % k === c);
      out.push({ held: mine.map(([n]) => n), tops: mine.map(([, i]) => top[Math.floor(i / k)]), height });
    }
  }
  return out;
}
function formOf(nodes, flow, columnOf, current, metrics) {
  const late = latest(nodes, flow);
  const laid = standing(ordered([...groupBy(nodes, n => columnOf(n.id))].sort(([a], [b]) => a - b).map(([, held]) => [...held]), flow, columnOf, current),
    n => late(n.id) === flow.columnOf(n.id));
  const columns = laid.map(column => column.held);
  const index = new Map(columns.flatMap((held, i) => held.map(n => [n.id, i])));
  const tracks = columns.map(() => 0);
  for (const wire of flow.inner) {
    if (!index.has(wire.from)) continue;
    const from = index.get(wire.from), to = index.get(wire.to);
    tracks[from]++;
    if (to - 1 !== from && to > 0) tracks[to - 1]++;
  }
  const rows = laid;
  const tall = Math.max(...rows.map(row => row.height)), at = new Map();
  let x = 0;
  for (const [i, held] of columns.entries()) {
    const top = onGrid((tall - rows[i].height) / 2);
    for (const [row, n] of held.entries()) at.set(n.id, { x, y: top + rows[i].tops[row] });
    const next = columns[i + 1] ?? [], steps = Math.max(0, ...next.map(n => flow.steps.get(n.id) ?? 0));
    x = upToGrid(x + Math.max(...held.map(n => Number(n.width))) + Math.max(...held.map(n => reach(n, 'out')))
      + channel(tracks[i]) + steps * stepRoom(chipRoom(metrics)) + Math.max(0, ...next.map(n => reach(n, 'in'))));
  }
  const lead = Math.max(0, ...nodes.map(n => reach(n, 'in') - at.get(n.id).x));
  const right = Math.max(...nodes.map(n => at.get(n.id).x + Number(n.width) + reach(n, 'out')));
  return { at, height: tall, lead, right };
}

const ASPECT = 1.6;
function rowsOf(forms) {
  const wide = form => form.lead + form.right;
  const width = upToGrid(Math.max(...forms.map(wide), Math.sqrt(ASPECT * forms.reduce((sum, form) => sum + wide(form) * form.height, 0))));
  const rows = [], taken = [];
  for (const form of forms) {
    let r = rows.findIndex(row => upToGrid(row.cursor + form.lead) + form.right <= width);
    const x = r < 0 ? 0 : upToGrid(rows[r].cursor + form.lead);
    if (r < 0) r = rows.push({ height: form.height }) - 1;
    rows[r].cursor = upToGrid(x + form.right + GAP);
    rows[r].height = Math.max(rows[r].height, form.height);
    taken.push({ x, r });
  }
  const tops = [];
  for (const r of rows.keys()) tops.push(r ? upToGrid(tops[r - 1] + rows[r - 1].height + GAP) : 0);
  return taken.map(({ x, r }) => ({ x, y: tops[r] }));
}

/**
 * The flow form of one scope's actors: every actor's place, as a Map of id → {x, y}.
 *
 * Cold (no `current`): the groups stand in rows (rowsOf) from `origin`, in declaration order.
 * With `current` — every actor's present place, id → {x, y} — the form nearest to those places is
 * answered (Organize): each actor keeps the column the viewer has it nearest to where the wires leave
 * it free and each column keeps the viewer's order top to bottom. Connected groups are gathered
 * into rows in the order of where they stand now: by their top, then by their left. The first
 * group's form stays centred on its present mean corner and the rows stand from it. A cold placement
 * organized again stays as it is: its groups are taken again in the order its rows were filled, each
 * form is the one it had (an organized form answers its own columns), and whether a form fits after
 * the forms before it in a row only gets less likely as they grow, so each form takes the row and the
 * place it took.
 *
 * `metrics` are the measuring document's (card-size.mjs documentMetrics): each channel is laid
 * past the port captions they measure. Every caller names them; where nothing measures it passes
 * card-size.mjs UNMEASURED.
 */
export function organized(nodes, wires, origin, metrics, current) {
  const flow = flowOf(nodes, wires), at = new Map();
  const columnOf = current ? columnsNear(nodes, flow, current) : flow.columnOf;
  const groups = [...groupBy(nodes, n => flow.group.get(n.id)).values()];
  if (!groups.length) return at;
  const least = (held, axis) => Math.min(...held.map(n => current.get(n.id)[axis]));
  if (current) groups.sort((a, b) => least(a, 'y') - least(b, 'y') || least(a, 'x') - least(b, 'x'));
  const forms = groups.map(held => formOf(held, flow, columnOf, current, metrics)), corners = rowsOf(forms);
  let x = onGrid(origin.x), y = onGrid(origin.y);
  if (current) {
    const [held] = groups, centre = axis => mean(held.map(n => current.get(n.id)[axis]));
    const shift = axis => onGrid(centre(axis) - mean(held.map(n => forms[0].at.get(n.id)[axis])));
    x = shift('x') - corners[0].x; y = shift('y') - corners[0].y;
  }
  const of = new Map(groups.flatMap((held, g) => held.map(n => [n.id, g])));
  for (const { id } of nodes) {
    const g = of.get(id);
    at.set(id, { x: x + corners[g].x + forms[g].at.get(id).x, y: y + corners[g].y + forms[g].at.get(id).y });
  }
  return at;
}

function placeScope(nodes, wires, origin, metrics, shown, obstacles) {
  const stand = new Map(nodes.filter(n => n.presentation?.fixed).map(n => [n.id, footprint(n)]));
  const declared = [...stand.values(), ...obstacles], at = new Map();
  for (const n of nodes) {
    const was = !stand.has(n.id) && shown.get(n.id);
    if (was && declared.every(d => clear(footprint(n, was), d))) { stand.set(n.id, footprint(n, was)); at.set(n.id, { x: was.x, y: was.y }); }
  }
  if (stand.size === nodes.length) return at;
  if (stand.size === 0 && !obstacles.length) return organized(nodes, wires, origin, metrics);
  const flow = flowOf(nodes, wires), { seat, steps } = flow;
  const taken = [...stand.values(), ...obstacles];
  const into = groupBy(flow.across, wire => wire.to), out = groupBy(flow.across, wire => wire.from);
  const byId = new Map(nodes.map(n => [n.id, n]));
  const room = id => GAP + (steps.get(id) ?? 0) * stepRoom(chipRoom(metrics)) + reach(byId.get(id), 'in');
  const right = id => stand.get(id).x + stand.get(id).w + reach(byId.get(id), 'out');
  for (const n of [...nodes].sort((a, b) => flow.columnOf(a.id) - flow.columnOf(b.id) || seat.get(a.id) - seat.get(b.id))) {
    if (stand.has(n.id)) continue;
    const ups = (into.get(n.id) ?? []).map(wire => wire.from).filter(id => stand.has(id));
    const downs = (out.get(n.id) ?? []).filter(wire => stand.has(wire.to));
    const asked = ups.length ? { x: Math.max(...ups.map(right)) + room(n.id), y: Math.min(...ups.map(id => stand.get(id).y)) }
      : downs.length ? { x: Math.min(...downs.map(wire => stand.get(wire.to).x - room(wire.to))) - reach(n, 'out') - Number(n.width),
        y: Math.min(...downs.map(wire => stand.get(wire.to).y)) }
      : origin;
    const [put] = place([footprint(n, asked)], taken);
    stand.set(n.id, footprint(n, put));
    taken.push(stand.get(n.id));
    at.set(n.id, put);
  }
  return at;
}

/**
 * Places every actor that declared no position, one scope at a time, and returns the nodes.
 *
 * `shown` maps an actor id to the spot this viewer last drew it at while it declared no
 * position; such an actor keeps that spot. With none standing in a scope (a first screen of
 * actors that declare no position) the scope takes its flow form from `origin`.
 *
 * A node keeps its identity when its placement does not change, so folding one accepted
 * edit forward stays a fold and never becomes a rebuild. Every node carries the width and
 * height its card is drawn at (scene.mjs). `metrics` are the measuring document's, as `organized`'s.
 */
export function placed(nodes, wires, origin, metrics, shown = new Map(), notes = []) {
  const at = new Map();
  for (const [scope, held] of groupBy(nodes, n => n.scope))
    for (const entry of placeScope(held, wires, origin, metrics, shown, notes.filter(n => n.scope === scope && n.presentation?.fixed).map(n => footprint(n)))) at.set(entry[0], entry[1]);
  return nodes.map(n => {
    const put = at.get(n.id);
    return put === undefined || (n.x === put.x && n.y === put.y) ? n : { ...n, ...put };
  });
}
