import { sameValue } from '@circular/protocol';

export const esc = value => String(value ?? '').replace(/[&<>"']/g,
  c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]);
export const applicationCodes = { pending: 'HARNESS_APPLYING', failed: 'HARNESS_APPLY_FAILED', unavailable: 'HARNESS_APPLY_UNAVAILABLE' };
const sameSettings = (left = {}, right = {}) => {
  const keys = Object.keys(left);
  return keys.length === Object.keys(right).length && keys.every(key => Object.hasOwn(right, key) && right[key] === left[key]);
};
export const applicationOf = ({ saved, savedSettings, savedPool, application }) => {
  const request = application?.request;
  return request == null || (request.program === saved && sameSettings(request.settings, savedSettings)
    && sameValue(request.pool, savedPool)) ? application : undefined;
};
