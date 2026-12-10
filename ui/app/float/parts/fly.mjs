import { faceWords } from '../../renderer/record-words.mjs';

const ENTER_MS = 420, EXIT_MS = 260, FILL = 1.1, BACK = .6, BAND_MS = 1200, FADE_MS = 450;
const PLATE = 34, MARGIN_W = 60, MARGIN_H = 30;
const ease = k => (k < .5 ? 4 * k * k * k : 1 - Math.pow(-2 * k + 2, 3) / 2);

export default function install(canvas) {
  const cam = canvas.cam;
  const band = canvas.el('div', 'float-jump');
  band.hidden = true;
  canvas.stage.append(band);
  let flight = null, seen = null, shown = null, faded = null;
  const where = () => canvas.use('where');

  function stand(x, y, z) {
    cam.x = cam.tx = x;
    cam.y = cam.ty = y;
    cam.z = cam.tz = z;
    canvas.want();
  }
  function start(x, y, z, info = {}) {
    settle();
    canvas.want();
    if (canvas.reduce) { stand(x, y, z); info.done?.(); return; }
    const dist = Math.hypot(x - cam.x, y - cam.y) * Math.min(cam.z, z);
    flight = { t0: performance.now(), d: info.ms ?? 560 + 300 * Math.log2(1 + dist / 400),
      x0: cam.x, y0: cam.y, z0: cam.z, x1: x, y1: y, z1: z,
      arc: info.arc ?? canvas.clamp((dist - 420) / 1800, 0, .6), done: info.done };
    stand(cam.x, cam.y, cam.z);
    seen = { x: cam.x, y: cam.y, z: cam.z };
  }
  function step(t) {
    const f = flight;
    if (!f) return;
    if (cam.tx !== seen.x || cam.ty !== seen.y || cam.tz !== seen.z) { flight = null; f.done?.(); return; }
    const k = canvas.clamp((t - f.t0) / f.d, 0, 1), e = ease(k);
    stand(f.x0 + (f.x1 - f.x0) * e, f.y0 + (f.y1 - f.y0) * e,
      Math.exp(Math.log(f.z0) + (Math.log(f.z1) - Math.log(f.z0)) * e) * (1 - f.arc * Math.sin(Math.PI * e)));
    seen = { x: cam.x, y: cam.y, z: cam.z };
    if (k >= 1) { flight = null; f.done?.(); }
  }
  function settle() { if (flight) step(flight.t0 + flight.d); }

  function arrive() {
    const held = where().camera(where().scope);
    if (held) { stand(held.x, held.y, held.z); return; }
    let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
    for (const n of canvas.nodes.values()) {
      x0 = Math.min(x0, n.x - n.w / 2);
      x1 = Math.max(x1, n.x + n.w / 2);
      y0 = Math.min(y0, n.y - n.h / 2);
      y1 = Math.max(y1, n.y + n.h / 2 + PLATE);
    }
    if (x0 > x1) { stand(cam.x, cam.y, Math.min(1, cam.z)); return; }
    stand((x0 + x1) / 2, (y0 + y1) / 2, Math.min(1, canvas.W / (x1 - x0 + MARGIN_W), canvas.H / (y1 - y0 + MARGIN_H)));
  }
  const nameOf = step => step ? [step.name, step.hex, step.key, step.prototype ? faceWords.prototypeStep : null].filter(Boolean).join(' ') : '';
  function jump(from, before = where().steps(from).at(-1)) {
    const fromName = nameOf(before), toName = nameOf(where().steps(where().scope).at(-1));
    band.replaceChildren(...(fromName ? [canvas.el('span', '', fromName), canvas.el('i', '', '›')] : []), canvas.el('b', '', toName));
    band.hidden = false;
    band.classList.add('on');
    shown = performance.now();
    faded = null;
  }
  function go(address, from) {
    where().go(address);
    arrive();
    jump(from);
  }
  function enter(n, address, landed) {
    settle();
    const from = where().scope;
    where().remember(from, cam);
    const done = () => { go(address, from); landed?.(); };
    if (!n || canvas.nodes.get(n.id) !== n) { done(); return; }
    start(n.x, n.y, Math.min(canvas.W / n.w, canvas.H / n.h) * FILL, { ms: ENTER_MS, arc: 0, done });
  }
  function exit(address) {
    settle();
    const from = where().scope;
    where().remember(from, cam);
    start(cam.x, cam.y, cam.z * BACK, { ms: EXIT_MS, arc: 0, done: () => go(address, from) });
  }

  canvas.part('fly', {
    settle, moving: () => Boolean(flight || shown !== null),
    flyCam: (x, y, z, info) => start(x, y, canvas.clampZ(z), { why: info?.why }),
    onFrame(t) {
      step(t);
      if (shown === null) return;
      const now = performance.now();
      if (faded === null && now - shown >= BAND_MS) { band.classList.remove('on'); faded = now; }
      if (faded !== null && (canvas.reduce || now - faded >= FADE_MS)) { band.hidden = true; shown = faded = null; }
    },
  });
  canvas.provide('fly', { enter, exit, switched(from) { arrive(); jump(null, from); canvas.redraw(); } });
}
