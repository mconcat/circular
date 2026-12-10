import { latestEmission } from '../../renderer/arrivals.mjs';
import { envelopeResultReason } from '@circular/protocol';
import { reasonText, codeText, deadLetterReasonParts } from '../../renderer/reasons.mjs';
import { formatReading } from '../../renderer/view-registry.mjs';
import { faceWords, recordKinds, outcomeState } from '../../renderer/record-words.mjs';
import { glyph, arrivalIndex, seqText } from './_glyph.mjs';

const D = 30, R = 12;

function data(node) {
  const { row, none } = latestEmission(node);
  const failure = row && envelopeResultReason(row.result);
  return { type: node.type, ins: node.in?.length ?? 0, outs: node.out?.length ?? 0, why: node.viewKind?.code ?? null,
    decl: node.presentation?.view?.kind ?? null, seq: arrivalIndex(node), fail: failure ? row.index : null, failure: failure && deadLetterReasonParts(failure), none };
}

function sub(name, d, seq = d.seq) {
  return [
    name !== d.type ? d.type : '',
    seq != null ? seqText(seq) : '',
    d.fail != null ? `· ${outcomeState({ ok: false })} ${seqText(d.fail)}` : '',
    d.why === 'VIEW_KIND_UNREGISTERED' && d.decl ? `· ${faceWords.noView(d.decl)}` : '',
  ].filter(Boolean).join(' ');
}
function lines(n) {
  const d = n.data, seq = n.kq?.seq ?? d.seq;
  return [`${d.type}${seq != null ? ` · ${recordKinds.actor_arrival} ${seqText(seq)}` : ''}`, faceWords.ports(d.ins, d.outs),
    ...(d.none ? [reasonText(d.none)] : d.failure ? [`${faceWords.lastFailure(formatReading(d.fail)?.text ?? String(d.fail))} · ${d.failure.whole}`] : [])].join('\n');
}

export default { data, ...glyph({ D, R, css: new URL('./fallback.css', import.meta.url).href, shape: 'fbk',
  body: () => `<circle class="body" r="${R}"/><circle class="ring" r="${(R * .58).toFixed(2)}" fill="none" stroke-width="1.35"/><circle class="core" r="${(R * .24).toFixed(2)}"/>`,
  markData(svg, d) {
    if (d?.fail != null) svg.dataset.failed = '';
    else delete svg.dataset.failed;
    if (d?.seq != null && !d?.none) svg.dataset.live = '';
    else delete svg.dataset.live;
  },
  sub, lines, reason: d => d.none ? codeText(d.none) : d.failure?.code, leave: 'tongue' }) };
