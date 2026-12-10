import { actorConfig, empty, escape, readViewPath } from './view-registry.mjs';
import { latestEmission, latestReceived } from './arrivals.mjs';
import { rowFailure, valueText } from './value-text.mjs';

const inline = text => text.replace(/`([^`]+)`|!?\[[^\]]*\]\([^)]*\)|\*\*(.+?)\*\*|__(.+?)__|(?<![\p{L}\p{N}_])\*([^*]+)\*(?![\p{L}\p{N}_])|(?<![\p{L}\p{N}_])_([^_]+)_(?![\p{L}\p{N}_])/gu,
  (whole, code, strong, bold, emphasis, italic) => code !== undefined ? `<code style="font-family:var(--mono);font-size:inherit">${code}</code>`
    : strong !== undefined || bold !== undefined ? `<strong>${inline(strong ?? bold)}</strong>`
      : emphasis !== undefined || italic !== undefined ? `<em>${inline(emphasis ?? italic)}</em>` : whole);

function markdown(text) {
  const lines = escape(text).replace(/\r\n?/g, '\n').split('\n'), blocks = [];
  let paragraph = [], list = [], listKind, fence, code = [];
  const flushParagraph = () => {
    if (paragraph.length) blocks.push(`<p>${inline(paragraph.join('\n'))}</p>`);
    paragraph = [];
  };
  const flushList = () => {
    if (list.length) blocks.push(`<${listKind}>${list.map(line => `<li>${inline(line)}</li>`).join('')}</${listKind}>`);
    list = [];
  };
  const flushCode = () => {
    blocks.push(`<pre style="font:inherit;font-family:var(--mono);white-space:pre-wrap;overflow-wrap:anywhere"><code>${code.join('\n')}</code></pre>`);
    code = [];
  };
  for (const line of lines) {
    if (fence) {
      if (line.trim().startsWith(fence) && /^(`+|~+)\s*$/.test(line.trim())) { flushCode(); fence = null; }
      else code.push(line);
      continue;
    }
    const opening = line.match(/^\s*(`{3,}|~{3,})/);
    if (opening) { flushParagraph(); flushList(); fence = opening[1]; continue; }
    if (!line.trim()) { flushParagraph(); flushList(); continue; }
    const heading = line.match(/^(#{1,6})\s+(.+)$/);
    if (heading) {
      flushParagraph(); flushList();
      const level = heading[1].length;
      blocks.push(`<h${level}>${inline(heading[2])}</h${level}>`);
      continue;
    }
    const item = line.match(/^\s*(?:([-+*])|\d+[.)])\s+(.+)$/);
    if (item) {
      flushParagraph();
      const kind = item[1] ? 'ul' : 'ol';
      if (listKind !== kind) flushList();
      listKind = kind; list.push(item[2]);
    } else { flushList(); paragraph.push(line); }
  }
  if (fence) flushCode();
  flushParagraph(); flushList();
  return blocks.join('');
}

function observedText(node) {
  if (!node.latest) return [];
  const side = node.viewConfig?.side ?? 'arrivals';
  const sides = side === 'both' ? ['arrivals', 'emitted'] : [side];
  return sides.flatMap(side => {
    const { row, none } = side === 'emitted' ? latestEmission(node) : latestReceived(node);
    if (none === 'VALUE_UNRECEIVED' || none === 'EMISSION_UNOBSERVED') return [];
    if (none) return [{ code: none }];
    const failure = rowFailure(row);
    if (failure) return [failure];
    const reading = readViewPath(row.body, node.viewConfig?.fields?.value ?? []);
    if (reading.code) return [reading];
    return [typeof reading.value === 'string' ? { text: reading.value } : valueText(reading.value)];
  });
}

function renderBody(node) {
  const readings = node.markdownReadings ?? observedText(node);
  const article = text => `<article style="box-sizing:border-box;flex:1;min-height:0;font:inherit;white-space:normal;overflow-wrap:anywhere">${markdown(text)}</article>`;
  if (readings.length) return readings.map(({ text, code }) => code ? empty(code) : article(text)).join('');
  const cfg = actorConfig(node);
  const initial = cfg && Object.hasOwn(cfg, 'initial') ? cfg.initial : cfg?.text;
  return initial === undefined ? empty('UNDECLARED') : article(String(initial));
}

export default {
  kind: 'markdown',
  reads: ['text'],
  latestReceived: true,
  input: node => ({ markdownReadings: observedText(node) }),
  render: renderBody,
  update(card, node) {
    const viewer = card.querySelector('.node-viewer[data-viewer="markdown"]');
    if (!viewer) return;
    const body = renderBody(node);
    if (viewer.innerHTML !== body) viewer.innerHTML = body;
  },
  size: { width: 480, height: 640, min: 200 },
  painter: false,
  floating: { keys: true, material: 'paper', crop: false },
};
