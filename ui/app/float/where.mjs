import { identity } from '../renderer/query.mjs';

export function viewingPlace() {
  let scope = null, draw = () => {}, steps = () => [];
  let project, cameras = new Map();
  const places = new Map();
  const at = address => (address?.length ? address : null);
  const named = address => identity(address ?? []);
  return {
    select(next, cam) {
      if (project === next) return;
      if (project) {
        cameras.set(named(scope), { x: cam.x, y: cam.y, z: cam.z });
        places.set(project, { scope, cameras });
      }
      project = next;
      const held = places.get(next);
      scope = held?.scope ?? null;
      cameras = held?.cameras ?? new Map();
      draw = () => {};
      steps = () => [];
    },
    get scope() { return scope; },
    go(address) { scope = at(address); draw(); },
    keep(address) { scope = at(address); },
    follow(drawing, naming) { draw = drawing; steps = naming; },
    steps: address => steps(address),
    camera: address => cameras.get(named(address)),
    remember(address, camera) { cameras.set(named(address), { x: camera.x, y: camera.y, z: camera.z }); },
  };
}
