import test from 'node:test';
import assert from 'node:assert/strict';
import { appKey, chunks, controlOf, encodeKey, isLeaveKey, pageKey, pasteBytes, toBase64 } from './keys.js';

const key = (k, mods = {}) => ({ key: k, ctrlKey: false, altKey: false, shiftKey: false, metaKey: false, ...mods });

test('printable keys, Enter, Backspace, Tab, Escape', () => {
  assert.equal(encodeKey(key('a')), 'a');
  assert.equal(encodeKey(key('é')), 'é');
  assert.equal(encodeKey(key('Enter')), '\r');
  assert.equal(encodeKey(key('Backspace')), '\x7f');
  assert.equal(encodeKey(key('Tab')), '\t');
  assert.equal(encodeKey(key('Tab', { shiftKey: true })), '\x1b[Z');
  assert.equal(encodeKey(key('Escape')), '\x1b');
  assert.equal(encodeKey(key('Shift')), null);
  assert.equal(encodeKey(key('a', { metaKey: true })), null);
});

test('cursor and editing keys, with modifiers as xterm sends them', () => {
  assert.equal(encodeKey(key('ArrowUp')), '\x1b[A');
  assert.equal(encodeKey(key('ArrowLeft', { ctrlKey: true })), '\x1b[1;5D');
  assert.equal(encodeKey(key('ArrowRight', { shiftKey: true, altKey: true })), '\x1b[1;4C');
  assert.equal(encodeKey(key('Home')), '\x1b[H');
  assert.equal(encodeKey(key('End')), '\x1b[F');
  assert.equal(encodeKey(key('PageUp')), '\x1b[5~');
  assert.equal(encodeKey(key('Delete', { ctrlKey: true })), '\x1b[3;5~');
  assert.equal(encodeKey(key('F1')), '\x1bOP');
  assert.equal(encodeKey(key('F12')), '\x1b[24~');
});

test('Ctrl and Alt', () => {
  assert.equal(encodeKey(key('c', { ctrlKey: true })), '\x03');
  assert.equal(encodeKey(key('C', { ctrlKey: true, shiftKey: true })), '\x03');
  assert.equal(encodeKey(key(' ', { ctrlKey: true })), '\x00');
  assert.equal(encodeKey(key('[', { ctrlKey: true })), '\x1b');
  assert.equal(encodeKey(key('x', { altKey: true })), '\x1bx');
  assert.equal(controlOf('z'), '\x1a');
  assert.equal(controlOf('%'), null);
  // AltGr (Ctrl+Alt on Windows) types the character it made.
  assert.equal(encodeKey(key('@', { ctrlKey: true, altKey: true })), '@');
  assert.equal(encodeKey(key('€', { ctrlKey: true, altKey: true })), '€');
});

test('Ctrl-] leaves a terminal, as it detaches `pondlet attach`', () => {
  assert.ok(isLeaveKey(key(']', { ctrlKey: true })));
  assert.ok(isLeaveKey({ ...key('Unidentified', { ctrlKey: true }), code: 'BracketRight' }));
  assert.ok(!isLeaveKey(key(']')));
});

test('a paste is bracketed when the program asked, and cannot end the bracket early', () => {
  assert.equal(pasteBytes('a\nb', true), '\x1b[200~a\nb\x1b[201~');
  assert.equal(pasteBytes('x\x1b[201~y', true), '\x1b[200~xy\x1b[201~');
  assert.equal(pasteBytes('a\r\nb\nc', false), 'a\rb\rc');
});

test('base64 of UTF-8, and chunks that never split a pair', () => {
  assert.equal(toBase64('hi'), 'aGk=');
  assert.equal(Buffer.from(toBase64('完成 ✓'), 'base64').toString('utf8'), '完成 ✓');
  const text = `${'a'.repeat(9)}😀b`;
  const parts = chunks(text, 10);
  assert.equal(parts.join(''), text);
  for (const part of parts) assert.ok(!/[\ud800-\udbff]$/.test(part));
});

test("the page's own keys are named as the TUI names them", () => {
  assert.equal(appKey(key('ArrowDown')), 'down');
  assert.equal(appKey(key('Enter')), 'enter');
  assert.equal(appKey(key('S', { shiftKey: true })), 'S');
  assert.equal(appKey(key('r', { ctrlKey: true })), null, 'Ctrl-R is the browser’s');
  assert.equal(appKey(key('F5')), null);
});

test('a letter is told apart by Shift, not by the case Caps Lock gives it', () => {
  const caps = (k, shiftKey) => appKey(key(k, { shiftKey }));
  // Caps Lock on, no Shift: the browser says `S`; the action is `s`'s.
  for (const [lower, upper] of [['s', 'S'], ['r', 'R'], ['l', 'L'], ['g', 'G'], ['m', 'M']]) {
    assert.equal(caps(upper, false), lower, `Caps Lock ${upper}`);
    assert.equal(caps(lower, false), lower, lower);
    assert.equal(caps(upper, true), upper, `Shift ${upper}`);
    // Caps Lock and Shift: the browser says the lower case; Shift wins.
    assert.equal(caps(lower, true), upper, `Caps Lock + Shift ${lower}`);
  }
  // Another layout's letters fold the same way.
  assert.equal(caps('Ж', false), 'ж');
  assert.equal(caps('ж', true), 'Ж');
  // Not letters: as the browser says them.
  assert.equal(caps('?', true), '?');
  assert.equal(caps('1', false), '1');
  assert.equal(caps('ArrowDown', true), 'down');
});

test('a page key is only a key the person pressed, never one a terminal or a panel has', () => {
  const pressed = (k, mods = {}) => ({ ...key(k, mods), isTrusted: true });
  const free = { dialog: false, terminal: false, field: false, gutter: false, button: false, bound: {} };
  assert.equal(pageKey(pressed('M', { shiftKey: true }), free), 'M');
  assert.equal(pageKey(pressed('s'), free), 's');
  assert.equal(pageKey(pressed('3'), free), '3');
  // A key a script made (or anything not from the keyboard): never.
  assert.equal(pageKey({ ...key('S', { shiftKey: true }), isTrusted: false }, free), null);
  assert.equal(pageKey(key('S', { shiftKey: true }), free), null, 'no isTrusted is not trusted');
  // While a terminal has the keyboard, its program gets the keys.
  assert.equal(pageKey(pressed('S', { shiftKey: true }), { ...free, terminal: true }), null);
  assert.equal(pageKey(pressed('M', { shiftKey: true }), { ...free, terminal: true }), null);
  assert.equal(pageKey(pressed('x'), { ...free, field: true }), null);
  assert.equal(pageKey(pressed('x'), { ...free, dialog: true }), null);
  assert.equal(pageKey(pressed('x'), { ...free, gutter: true }), null);
  assert.equal(pageKey(pressed('Enter'), { ...free, button: true }), null);
  // A key bound to a mod action is the page's; an unbound one is not.
  assert.equal(pageKey(pressed('P', { shiftKey: true }), free), null);
  assert.equal(pageKey(pressed('P', { shiftKey: true }), { ...free, bound: { P: 'nudge/standup' } }), 'P');
  assert.equal(pageKey(pressed('P', { shiftKey: true }), { ...free, terminal: true, bound: { P: 'nudge/standup' } }), null);
  assert.equal(pageKey(pressed('o'), { ...free, bound: { toString: 'x/y' } }), null);
});
