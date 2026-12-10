import { escape, kicker, readViewPath, formatTime, formatReading } from './view-registry.mjs';
import { primaryOutlet, primaryOutletReading, outletRows, recordPort, drawnPorts, drawnSide, outletReading, turnOutletReading, stampSequence } from './arrivals.mjs';
import { reasonText } from './reasons.mjs';
import { moreText } from './record-words.mjs';
import { latestResultRow, reasonReading, rowFailure, valueText, valueFields, shapeAt } from './value-text.mjs';
import tableFace from '../float/faces/table.mjs';

const object = value => value !== null && typeof value === 'object' && !Array.isArray(value);
const tabular = body => body !== null && typeof body === 'object';
const member = (value, name) => value != null && Object.hasOwn(value, name) ? value[name] : undefined;

function fields(values, shape, path = []) {
  const declared = shape?.kind === 'Object' ? shape.fields : [];
  const names = [...new Set([...declared.map(field => field.name),
    ...values.flatMap(value => object(value) ? Object.keys(value) : [])])];
  return names.flatMap(name => {
    const nested = values.map(value => member(value, name));
    const nestedShape = declared.find(field => field.name === name)?.shape;
    const nestedPath = [...path, name];
    const children = fields(nested, nestedShape, nestedPath);
    return children.length ? [...children,
      ...(nested.some(value => value !== undefined && !object(value)) ? [nestedPath] : [])] : [nestedPath];
  });
}

export function tableColumns(value, shape, projection) {
  const keyed = !Array.isArray(value) && (shape?.kind !== 'Object' || shape.open === true);
  const entries = keyed ? Object.entries(value) : null;
  const values = entries ? entries.map(([, item]) => item) : Array.isArray(value) ? value : [value];
  if (projection !== undefined) return { keyed, entries, values, paths: null };
  const paths = fields(values, keyed ? undefined : shape?.kind === 'Array' ? shape.item : shape);
  if (paths.length && values.some(item => !object(item))) paths.push([]);
  return { keyed, entries, values, paths };
}
export const declaredColumns = shape => fields([], shape?.kind === 'Array' ? shape.item : shape);

const valueWord = 'Value', noRowsWord = 'No recorded rows';
function rowsOf({ entries, values, paths }, projection) {
  if (projection !== undefined) return { columns: projection.map(column => column.label),
    rows: values.map(item => projection.map(column => readViewPath(item, column.path))) };
  const columns = paths.length ? paths.map(path => path.join(' · ') || valueWord) : [valueWord];
  const rows = values.map((item, index) => {
    const cells = paths.length ? paths.map(path => path.length ? path.reduce(member, item)
      : object(item) ? undefined : item) : [item];
    return entries ? [entries[index][0], ...cells] : cells;
  });
  return {columns: entries ? ['Key', ...columns] : columns, rows};
}

const cell = (value, code = value === undefined ? 'READ_UNAVAILABLE' : null) => code
  ? `<span data-reason="${escape(code)}" title="${escape(reasonText(code))}">${escape(reasonText(code))}</span>`
  : `<span>${escape(valueText(value).text)}</span>`;

export const tableRow = (rows, display) => latestResultRow(rows, body => {
  const value = display(body);
  return tabular(value) ? value : null;
});
export const tableShape = outlet => outlet?.[1]?.kind === 'Known' ? outlet[1].flow.item : undefined;
const sourceText = (node, port, row) => `${drawnSide(node) === 'arrivals' ? 'Received' : 'Emitted'}${port ? ` on ${port}` : ''} · ${formatTime(row.observed_at_ms)?.detail ?? reasonText('TIME_UNRECORDED')}`;

function declaredTotal(node, ctx, read) {
  const total = node.viewConfig?.total;
  if (!total) return undefined;
  const outlet = node.out?.find(([name]) => name === total.outlet);
  const { latest, code, failure } = read(node, total.outlet);
  const label = outlet?.[3] ?? total.outlet;
  if (latest?.body_unreadable) return { label, ...reasonReading({ detail: latest.body_unreadable }) };
  if (failure) return { label, ...reasonReading({ failure }) };
  return { label, ...(latest ? readViewPath(ctx.display(latest.body), total.path) : { code: outlet ? code : 'UNDECLARED' }) };
}

export function tableInput(node, ctx) {
  const config = node.viewConfig ?? {};
  const tableTotal = declaredTotal(node, ctx, outletReading);
  const port = primaryOutlet(node);
  const latest = port === undefined ? null : tableRow(outletRows(node, port), ctx.display);
  const outlet = drawnPorts(node)?.find(([name]) => name === port);
  const tableTitle = outlet?.[3] ?? null;
  if (latest?.failure) return {preview: undefined, tableTitle, tableTotal, tableReason: latest.failure.code, tableCaption: latest.failure.text, tableWhole: latest.failure.whole};
  if (latest) {
    const shape = tableShape(outlet);
    const preview = rowsOf(tableColumns(latest.value, shape, config.columns), config.columns);
    return {preview, tableReason: null, tableTitle, tableTotal,
      tableCaption: `${preview.rows.length} recorded ${preview.rows.length === 1 ? 'row' : 'rows'}.`,
      tableSource: sourceText(node, port, latest.row)};
  }
  return {preview: undefined, tableTitle, tableTotal,
    tableReason: primaryOutletReading(node, ctx.graph.edges)?.code
      ?? node.portsUnavailableReason ?? (port === undefined ? 'UNDECLARED' : 'READ_UNAVAILABLE')};
}

export function updateTableView(card, node) {
  const viewer = card?.querySelector('.node-viewer[data-viewer="table"]');
  if (!viewer) return;
  const table = viewer.querySelector('.result-table');
  if (!table) return;
  const code = table.getAttribute('data-reason');
  viewer.setAttribute('aria-disabled',String(Boolean(code)));
  if (code) viewer.setAttribute('data-reason',code); else viewer.removeAttribute?.('data-reason');
  viewer.title = code ? node?.tableWhole ?? node?.tableCaption ?? reasonText(code) : '';
  const rows = [...table.querySelectorAll('[data-table-row]')];
  for (const row of rows) row.style.display = '';
  const padding = parseFloat(table.ownerDocument.defaultView.getComputedStyle(table).paddingBottom) || 0;
  const bottom = table.clientHeight - padding;
  const firstHidden = rows.findIndex(row => row.offsetTop + row.offsetHeight > bottom);
  const visible = firstHidden < 0 ? rows.length : firstHidden;
  for (const row of rows.slice(visible)) row.style.display = 'none';
  const more = viewer.querySelector('.viewer-kicker > span');
  if (more) more.textContent = visible < rows.length ? moreText(rows.length - visible) : '';
}

const cellText = (n, v) => n.viewConfig?.columns !== undefined ? (v.code ? reasonText(v.code) : valueText(v.value).text)
  : v === undefined ? reasonText('READ_UNAVAILABLE') : valueText(v).text;

const tableHeading = node => node.viewConfig?.heading ?? node.tableTitle ?? null;
export function tableFaceData(node, ctx) {
  const projection = node.viewConfig?.columns;
  const { port, latest: newest, previous, code: none } = primaryOutletReading(node, [], turnOutletReading)
    ?? { code: node.portsUnavailableReason ?? 'UNDECLARED' };
  const outletOf = port => drawnPorts(node)?.find(([name]) => name === port);
  const at = row => formatTime(row.observed_at_ms)?.text ?? null;
  const kind = value => value === null ? 'null' : typeof value === 'boolean' ? 'bool'
    : typeof value !== 'string' && formatReading(value) ? 'num'
    : value === '' || (Array.isArray(value) && !value.length) || valueFields(value)?.length === 0 ? 'empty' : 'text';
  const spelled = (value, code = value === undefined ? 'READ_UNAVAILABLE' : null) => code ? { text: '', code, t: 'na' }
    : { text: valueText(value).text, t: kind(value) };
  const column = (label, path, item, cells, projected) => {
    const base = shapeAt(item, path)?.base, values = cells.filter(cell => cell.t !== 'na' && cell.t !== 'null');
    const t = base === 'bool' ? 'bool' : ['uint', 'int', 'float'].includes(base) ? 'num'
      : values.length && values.every(cell => cell.t === 'num') ? 'num' : values.length && values.every(cell => cell.t === 'bool') ? 'bool' : 'text';
    return { label, path, t, group: !projected && path.length > 1 ? path.slice(0, -1).join(' · ') : '',
      leaf: !projected && path.length ? path[path.length - 1] : label };
  };
  const declared = () => {
    const shape = tableShape(outletOf(port)), item = shape?.kind === 'Array' ? shape.item : shape;
    return declaredColumns(shape).map(path => column(path.join(' · '), path, item, [], false));
  };
  const tableOf = row => {
    const value = ctx.display(row.body), shape = tableShape(outletOf(recordPort(node, row)));
    const item = shape?.kind === 'Array' ? shape.item : shape, projected = projection !== undefined;
    const columns = tableColumns(value, shape, projection), preview = rowsOf(columns, projection);
    const { keyed, entries, paths } = columns;
    const lead = entries && !projected ? 1 : 0;
    const body = preview.rows.map((cells, i) => ({ key: entries ? entries[i][0] : String(i),
      cells: cells.map((cell, j) => j < lead ? { text: valueText(cell).text, t: 'key' } : projected ? spelled(cell.value, cell.code) : spelled(cell)) }));
    const shown = projected ? projection.map(entry => entry.path) : paths.length ? paths : [[]];
    const cols = shown.map((path, i) => column(preview.columns[i + lead], path, item, body.map(r => r.cells[i + lead]), projected));
    return { state: body.length ? 'rows' : 'zero', at: at(row), keyed, rows: body, source: sourceText(node, recordPort(node, row), row),
      cols: lead ? [{ label: preview.columns[0], path: null, t: 'key', group: '', leaf: preview.columns[0] }, ...cols] : cols,
      zero: body.length ? null : `${noRowsWord} · ${valueText(value).text}` };
  };
  const changed = (before, now) => {
    const index = new Map(before.rows.map(r => [r.key, r]));
    for (const r of now.rows) {
      const o = index.get(r.key);
      r.cells.forEach((c, i) => {
        const j = o ? before.cols.findIndex(x => x.label === now.cols[i].label) : -1;
        if (!o || j < 0 || o.cells[j].text !== c.text || o.cells[j].t !== c.t) c.up = true;
      });
    }
  };
  const failure = rowFailure(newest);
  const before = previous && !rowFailure(previous) && tabular(ctx.display(previous.body)) ? tableOf(previous) : null;
  let m;
  if (!newest) m = { state: 'unobserved', cols: declared(), rows: [], code: none };
  else if (failure) m = { state: 'failed', at: at(newest), cols: declared(), rows: [], err: failure };
  else if (!tabular(ctx.display(newest.body))) m = { state: 'scalar', at: at(newest), cols: declared(), rows: [], name: valueWord, value: spelled(ctx.display(newest.body)),
    source: sourceText(node, port, newest) };
  else {
    m = tableOf(newest);
    if (before) changed(before, m);
  }
  const reading = declaredTotal(node, ctx, turnOutletReading);
  const total = reading ? { label: reading.label,
    ...(reading.code ? { code: reading.code, text: reading.whole ?? reading.text ?? reasonText(reading.code) } : { text: valueText(reading.value).text }) } : null;
  return { sub: node.viewConfig?.heading ?? outletOf(port)?.[3] ?? null, seq: stampSequence(newest), port: port ?? null, total, m,
    prev: m.state === 'failed' || m.state === 'scalar' ? before : null };
}

export default {
  kind: 'table',
  render: n => {
    const columns = n.preview?.columns || [], data = n.preview?.rows || [];
    const grid = `grid-template-columns:repeat(${columns.length},minmax(0,1fr))`;
    const caption = n.tableReason ? n.tableWhole ?? n.tableCaption ?? reasonText(n.tableReason) : n.viewConfig?.caption ?? n.tableCaption ?? '';
    const message = `<p class="viewer-message"${n.tableReason ? ` data-reason="${escape(n.tableReason)}" title="${escape(caption)}"` : n.tableSource ? ` title="${escape(n.tableSource)}"` : ''}>${escape(caption)}</p>`;
    return kicker(tableHeading(n), '') +
      `<div class="result-table" style="position:relative;min-height:0;overflow:hidden"${n.tableReason ? ` aria-disabled="true" data-reason="${escape(n.tableReason)}"` : ''}>${columns.length ? `<div data-table-head style="${grid}">${columns.map(v => `<b>${escape(v)}</b>`).join('')}</div>` : ''}${data.length ? (columns.length ? data.map(r => `<div data-table-row style="${grid}">${r.map(v => n.viewConfig?.columns !== undefined ? cell(v.value, v.code) : cell(v)).join('')}</div>`).join('') : '') : `<div><span>—</span><span${n.tableReason ? ` data-reason="${escape(n.tableReason)}"` : ''}>${n.tableReason || !n.preview ? '' : noRowsWord}</span></div>`}</div>` +
      (n.tableTotal ? `<div data-table-total><span>${escape(n.tableTotal.label)}</span> ${cell(n.tableTotal.value, n.tableTotal.code)}</div>` : '') + message;
  },
  glance: {
    cells: n => {
      const total = n.tableTotal, data = n.preview?.rows ?? [];
      return { total: total ? (total.code ? { reason: total.code } : { reading: valueText(total.value).text, caption: total.label }) : null,
        rows: n.tableReason && n.tableCaption ? { words: n.tableCaption, whole: n.tableWhole, code: n.tableReason } : n.tableReason ? { reason: n.tableReason } : data.length
          ? { rows: data.map(r => [cellText(n, r[0]), r.length > 1 ? r.slice(1).map(v => cellText(n, v)).join(' · ') : '']),
            title: n.tableSource ?? '' }
          : { words: n.preview ? noRowsWord : '—' } };
    },
    reduced: ['total', 'rows'],
    names: ['total', 'rows'],
  },
  defaultFor: [],
  acceptsOutput: shape => shape?.kind === 'Object',
  size: { height: 248, min: 174 },
  input: tableInput,
  update: updateTableView,
  painter: false,
  floating: { input: null, face: tableFace, data: tableFaceData },
};
