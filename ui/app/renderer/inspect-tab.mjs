import { key } from './scene.mjs';

const keyed = new WeakMap();
export function accessByKey(page) {
  if (!page) return new Map();
  let index = keyed.get(page);
  if (!index) {
    index = new Map();
    for (const item of page.items) {
      const id = key(item.actor.value);
      if (!index.has(id)) index.set(id, item);
    }
    keyed.set(page, index);
  }
  return index;
}
