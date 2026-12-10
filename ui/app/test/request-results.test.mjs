import test from 'node:test';
import assert from 'node:assert/strict';
import { CircularUInt as UInt } from '@circular/protocol';
import { key } from '../renderer/scene.mjs';
import { outputsFromScene } from '../renderer/outputs.mjs';
import { renderSurface } from '../renderer/surface.mjs';
import { requestResults } from '../renderer/request-results.mjs';
import { views } from '../renderer/views.mjs';
import { viewRegistry } from '../renderer/view-registry.mjs';

const address = local => ({scope:[],local});
const stamp = (local,n) => [new UInt(1n),new UInt(0n),address(local),new UInt(n),new UInt(1n)];
const received = (local,index,body,parents=[]) => ({kind:'actor_arrival', result: [new UInt(1n)],actor:address(local),index,body,port:'event',
  at:stamp(local,index),observed_at_ms:1000n+index,causal_parents:parents});
const emitted = (local,index,port,body) => ({kind:'actor_emission', result: [new UInt(1n)],actor:address(local),index,body,port,
  at:stamp(local,100n+index),observed_at_ms:2000n+index});
const q1 = received('input',1n,'First <question>'), q2 = received('input',2n,'Second question');
const step = received('worker',3n,'work',[q1.at]);
const reply = received('answer',4n,'done',[step.at]);
const rows = [q1,q2,emitted('input',1n,'event',q1.body),emitted('input',2n,'event',q2.body),
  step,reply,emitted('answer',4n,'out','First answer')];
function surface(items, { diagnostic, kind = 'response', definition } = {}) {
  const nodes = ['input','worker','answer'].map(local => ({id:key(address(local)),address:address(local),type:'synthetic',
    viewKind:{kind:local === 'answer' ? kind : 'basic'},declaration:{config:{}},in:[['event']],out:[[local==='answer'?'out':'event']],
    arrivals:items.filter(r=>r.kind==='actor_arrival'&&r.actor.local===local),
    emitted:items.filter(r=>r.kind==='actor_emission'&&r.actor.local===local)}));
  const graph = {nodes,edges:[],journalPage:{items,terminal:2n},journalDiagnostic:diagnostic,anchor:{},snapshotPage:{terminal:2n},
    exportMounts:[{address:address('questions'),declaration:{roles:{request:{actor:address('input'),port:'event'},
      result:{actor:address('answer'),port:'out'}},surface:definition}}]};
  return outputsFromScene(graph, x=>x).surfaces[0];
}

test('Outputs connects an answer through recorded parents and leaves the second question waiting', () => {
  const s = surface(rows);
  assert.deepEqual(s.requests?.rows.map(r=>[r.text,r.state,r.responses.map(a=>a.text)]), [
    ['First <question>','completed',['First answer']], ['Second question','waiting',[]],
  ]);
  const html = renderSurface(s);
  assert.match(html, /data-request-state="completed"/);
  assert.match(html, /First &lt;question&gt;/);
  assert.match(html, /First answer/);
  assert.match(html, /data-request-state="waiting"/);
});

test('the declared response view owns question results; another view and a declared layout add no extra body', () => {
  const basic = surface(rows, {kind:'basic'});
  assert.doesNotMatch(renderSurface(basic), /class="request-results"/);
  const declared = surface(rows, {definition:{$circular:'export-definition',surfaces:[
    {mark:'window',spec:{title:'Only the declared label'},children:[{mark:'label',spec:{value:'Declared body'}}]},
  ]}});
  const html = renderSurface(declared);
  assert.match(html, /Declared body/);
  assert.doesNotMatch(html, /class="request-results"|First answer|data-request-state/);
});

test('the registered response view shows unanswered questions before the first result emission', () => {
  const s = surface(rows.filter(row => row.actor.local !== 'answer'));
  assert.match(renderSurface(s), /First &lt;question&gt;/);
  assert.match(renderSurface(s), /data-request-state="waiting"/);
});

test('an export view reads its registered projection without a bound emission or a renderer kind branch', () => {
  const registry = viewRegistry([...views.all(), {kind:'fixture-export',
    surfaceInput: (_binding, {requests}) => ({question:requests.rows[1].text}),
    render: node => `<p>${node.question}</p>`}]);
  const s = surface(rows.filter(row => row.actor.local !== 'answer'), {kind:'fixture-export'});
  const html = renderSurface(s, {registry});
  assert.match(html, /<p>Second question<\/p>/);
  assert.doesNotMatch(html, /class="request-results"/);
});

test('a refused journal remains a coded refusal beside held request facts, never an empty successful read', () => {
  const diagnostic = {space:'Query',code:19n};
  for (const held of [[],rows]) {
    const s = surface(held, {diagnostic});
    assert.deepEqual(s.requests.code, diagnostic);
    const html = renderSurface(s);
    assert.match(html, /data-reason="19"/);
    assert.match(html, /Could not prepare the result/);
    assert.doesNotMatch(html, /No questions in these records/);
    if (held.length) assert.match(html, /First answer/);
  }
});

test('an absent parent leaves the response unassigned with its SDK code', () => {
  const s = surface(rows.filter(r=>r!==step));
  assert.deepEqual(s.requests?.rows.map(r=>r.state), ['waiting','waiting']);
  assert.deepEqual(s.requests.unassigned.map(r=>[r.text,r.codes]), [['First answer',['not_in_rows']]]);
  assert.match(renderSurface(s), /data-reason="not_in_rows"/);
});

test('unknown causality does not use value equality or record time to pick a question', () => {
  const unknown = {...reply}; delete unknown.causal_parents;
  const s = surface(rows.map(r=>r===reply?unknown:r));
  assert.deepEqual(s.requests?.rows.map(r=>r.responses), [[],[]]);
  assert.deepEqual(s.requests.unassigned[0].codes, ['CAUSAL_PARENTS_UNRECORDED']);
});

test('progress keeps a question waiting and multiple recorded results stay together', () => {
  const requestRows = rows.filter(r=>r.kind==='actor_emission'&&r.actor.local==='input');
  const progress = emitted('answer',4n,'progress','Still working');
  const result = rows.at(-1), error = emitted('answer',4n,'failure','Recorded failure');
  const bindings = [{role:'request',rows:requestRows},{role:'progress',rows:[progress]}];
  const waiting = requestResults(bindings,[...rows,progress]);
  assert.deepEqual(waiting.rows.map(r=>[r.state,r.responses.map(a=>a.role)]),[['waiting',['progress']],['waiting',[]]]);
  const done = requestResults([...bindings,{role:'result',rows:[result]},{role:'error',rows:[error]}],[...rows,progress,error]);
  assert.deepEqual(done.rows[0].responses.map(r=>[r.role,r.text]),
    [['progress','Still working'],['result','First answer'],['error','Recorded failure']]);
  assert.equal(done.rows[0].state,'completed');
});

test('a wired ambiguous parent is not attributed to either candidate request', () => {
  const emittedStamp = stamp('input',91n);
  const candidates = [1n,2n].map(n=>({...received('worker',n,'same'),origin:emittedStamp,
    edge:[1n,{actor:address('input'),port:'event'},{actor:address('worker'),port:'in'},0n]}));
  const answer = {...received('answer',4n,'answer',[emittedStamp]),
    edge:[1n,{actor:address('worker'),port:'out'},{actor:address('answer'),port:'in'},0n]};
  const result = requestResults([{role:'request',rows:candidates},{role:'result',rows:[answer]}],[...candidates,answer]);
  assert.deepEqual(result.rows.map(r=>r.responses),[[],[]]);
  assert.deepEqual(result.unassigned[0].codes,['emission_arrived_twice']);
});

test('two wired hops use the sending arrival that carried the recorded emission', () => {
  const wire = (from,to) => [1n,{actor:address(from),port:'out'},{actor:address(to),port:'in'},0n];
  const middle = {...received('worker',3n,'transformed',[q1.at]),edge:wire('input','worker'),origin:stamp('input',91n)};
  const last = {...received('answer',4n,'answer',[middle.origin]),edge:wire('worker','answer'),origin:stamp('worker',92n)};
  const s = surface(rows.map(row=>row===step?middle:row===reply?last:row));
  assert.deepEqual(s.requests.rows.map(r=>[r.state,r.responses.map(a=>a.text)]),
    [['completed',['First answer']],['waiting',[]]]);
  assert.deepEqual(s.requests.unassigned,[]);
});
