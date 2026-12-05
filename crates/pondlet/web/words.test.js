import test from 'node:test';
import assert from 'node:assert/strict';
import { age, agentLook, escapeLine, logLine, shortPath, stateLook, trailLine } from './words.js';

test('the state glyphs and words of the TUI', () => {
  assert.deepEqual(
    ['blocked', 'working', 'done', 'idle', 'unknown'].map((state) => `${stateLook(state).glyph} ${stateLook(state).word}`),
    ['◆ blocked', '● working', '✓ done', '○ idle', '? unknown'],
  );
  assert.equal(agentLook({ running: false, exit: { killed: true } }).word, 'stopped');
  assert.equal(agentLook({ running: false, exit: { code: 2, killed: false } }).word, 'exited 2');
  assert.equal(agentLook({ running: false, exit: null, note: 'launcher missing' }).word, 'not started');
  assert.equal(agentLook({ running: false, note: 'the built-in top agent, run by the daemon' }).word, 'conductor');
});

test('ages', () => {
  assert.deepEqual([0, 59e3, 60e3, 3599e3, 3600e3, 86400e3].map((ms) => age(ms, 0)), ['0s', '59s', '1m', '59m', '1h', '1d']);
  assert.equal(age(1, null), '-');
});

test('agent text is one visible line: control characters escaped', () => {
  assert.equal(escapeLine('a\x1b[31mb\nc\r\td'), 'a\\x1b[31mb⏎c d');
});

test('paths keep their last components', () => {
  assert.equal(shortPath('C:\\work\\review-team', 40), 'C:\\work\\review-team');
  assert.equal(shortPath('C:\\a\\very\\long\\path\\review-team', 16), '…\\review-team');
  assert.equal(shortPath('/x/abcdefghijklmnopqrstuvwxyz', 10), null);
});

test('run-log records in the words of `pondlet run log`', () => {
  assert.deepEqual(trailLine({ kind: 'started', at_ms: 1, workflow: 'review', task: 'fix\nit', by: 'user' }), [1, 'started', 'review by user: fix it']);
  assert.deepEqual(trailLine({ kind: 'wire-fired', at_ms: 2, from: 'developer', to: 'reviewer' }), [2, 'wire', 'developer → reviewer fired']);
  assert.deepEqual(trailLine({ kind: 'asked', at_ms: 3, question: 'which?', blocked: false }), [3, 'asks you', 'which?']);
  assert.deepEqual(trailLine({ kind: 'ended', at_ms: 4, outcome: 'finished', reason: null }), [4, 'ended', 'finished']);
  assert.equal(trailLine({ kind: 'brain-replied', at_ms: 5, call: 1, reply: 'ok', ok: true, took_ms: 1500 })[2], 'answered call 1 in 1.5 s: ok');
});

test('(wp23) a held run says who it waits on, and how it went on', () => {
  const held = { kind: 'held', at_ms: 6, from: 'dev', to: 'reviewer', text: 'review A', round: 3, on: 'lead', why: 'asked to step in' };
  assert.deepEqual(trailLine(held), [6, 'held', 'dev → reviewer looped; waits on lead: asked to step in']);
  assert.equal(trailLine({ ...held, on: 'user', why: 'the same loop came back\nagain' })[2], 'dev → reviewer looped; waits on user: the same loop came back again');
  assert.deepEqual(trailLine({ kind: 'resumed', at_ms: 7, by: 'lead', how: 'let it through once' }), [7, 'resumed', 'lead let it through once; the run goes on']);
  assert.equal(trailLine({ kind: 'resumed', at_ms: 8, by: 'user' })[2], 'user answered; the run goes on');
});

test('log lines lose the stamp and the pid', () => {
  const [ms, text] = logLine('2026-12-04T10:00:00.123Z [4242] page: a browser signed in');
  assert.equal(ms, Date.UTC(2026, 11, 4, 10, 0, 0, 123));
  assert.equal(text, 'page: a browser signed in');
});
