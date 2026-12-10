const spell = parts => parts.map(value => String(value).padStart(2, '0')).join(':');

export function recordedTime(clocks, seconds, precision = false) {
  const s = Math.max(0, seconds), ms = Math.round(s * 1000), pair = clocks.at(ms);
  const fraction = stamp => precision ? '.' + String(stamp % 1000).padStart(3, '0') : '';
  if (pair && ms >= pair.atMs) {
    const wall = new Date(pair.wallMs + (ms - pair.atMs));
    return spell([wall.getHours(), wall.getMinutes(), wall.getSeconds()]) + fraction(wall.getMilliseconds());
  }
  return `+${spell([Math.floor(s / 3600), Math.floor(s / 60) % 60, Math.floor(s) % 60])}${fraction(ms)}`;
}
