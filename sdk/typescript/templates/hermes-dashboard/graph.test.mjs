import assert from 'node:assert/strict';
import fs from 'node:fs';
import test from 'node:test';
import { CONTENTION_FIELDS, CONTENTION_MARKERS, LEVELS, LINE_PATTERN, PATH_PATTERN } from './source-adapter.mjs';
const FIXTURE = JSON.parse(fs.readFileSync(new URL('./samples/fleet-lines.json', import.meta.url), 'utf8'));

test("the measured corpus contributes lines that do not parse, which is why match is wired", () => {
  const measuredErr = FIXTURE.lines.filter((line) => line.origin === "measured" && line.expect === null);
  assert.ok(measuredErr.length >= 2, "banner art and the diag dump are both real unparseable lines");
});

test("both patterns stay in the engine's RE2 dialect and name every field they publish", () => {
  for (const pattern of [PATH_PATTERN, LINE_PATTERN]) {
    assert.ok(!/\(\?=|\(\?!|\(\?<=|\(\?<!/.test(pattern), `${pattern} uses lookaround`);
    assert.ok(!/\\[1-9]/.test(pattern), `${pattern} uses a backreference`);
    assert.ok(!/\((?!\?)/.test(pattern), `${pattern} carries an unnamed capture group`);
  }
  const named = (pattern) => [...pattern.matchAll(/\(\?P<([a-z_]+)>/g)].map((match) => match[1]);
  assert.deepEqual(named(PATH_PATTERN), ["agent", "log"]);
  assert.deepEqual(named(LINE_PATTERN), ["at", "level", "session", "logger", "message"]);
});

test("severity reads the level field and never message text", () => {
  const stdlib = new Set(["DEBUG", "INFO", "WARNING", "ERROR", "CRITICAL"]);
  const seen = new Set();
  for (const band of ["error", "warning", "normal"]) {
    for (const level of LEVELS[band]) {
      assert.ok(stdlib.has(level), `${level} is not a Python logging level name`);
      assert.ok(!seen.has(level), `${level} appears in two bands`);
      seen.add(level);
    }
  }
  const trap = FIXTURE.lines.find((line) => line.expect?.message.includes("error"));
  assert.ok(trap, "the corpus holds a WARNING whose message contains `error`");
  assert.equal(trap.expect.level, "WARNING");
  assert.equal(trap.expect.classification, "warning");
});

test("each contention marker is carried by at least one fixture line and none by all of them", () => {
  for (const field of CONTENTION_FIELDS) {
    const carrying = FIXTURE.lines.filter((line) => line.expect?.contention[field] === true);
    assert.equal(carrying.length, 1, `${field} must have exactly one witness line`);
    assert.ok(
      carrying[0].expect.message.includes(CONTENTION_MARKERS[field]),
      `${field}'s witness must literally contain its marker`,
    );
    assert.equal(carrying[0].origin, "measured", `${field}'s marker must come from a measured line`);
  }
});
