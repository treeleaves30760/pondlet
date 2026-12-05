// Keys: what a key typed into a focused terminal sends (as a terminal
// would send it), what a paste sends, and how the page's own keys are
// named. Pure functions of a key event's fields; tested with node.

const ESC = '\x1b';

const FUNCTION_KEYS = {
  F1: `${ESC}OP`,
  F2: `${ESC}OQ`,
  F3: `${ESC}OR`,
  F4: `${ESC}OS`,
  F5: `${ESC}[15~`,
  F6: `${ESC}[17~`,
  F7: `${ESC}[18~`,
  F8: `${ESC}[19~`,
  F9: `${ESC}[20~`,
  F10: `${ESC}[21~`,
  F11: `${ESC}[23~`,
  F12: `${ESC}[24~`,
};

const CURSOR_KEYS = { ArrowUp: 'A', ArrowDown: 'B', ArrowRight: 'C', ArrowLeft: 'D', Home: 'H', End: 'F' };

const TILDE_KEYS = { Insert: 2, Delete: 3, PageUp: 5, PageDown: 6 };

/** The xterm modifier parameter: 1 + shift + 2 alt + 4 ctrl. */
function modifier(event) {
  return 1 + (event.shiftKey ? 1 : 0) + (event.altKey ? 2 : 0) + (event.ctrlKey ? 4 : 0);
}

/**
 * What a key sends to the program, or null when it sends nothing (a lone
 * modifier, a key the page keeps). `event` has `key`, `ctrlKey`,
 * `altKey`, `shiftKey`, `metaKey`.
 */
export function encodeKey(event) {
  const { key } = event;
  if (event.metaKey) return null;
  const mod = modifier(event);
  if (key in CURSOR_KEYS) {
    const letter = CURSOR_KEYS[key];
    return mod > 1 ? `${ESC}[1;${mod}${letter}` : `${ESC}[${letter}`;
  }
  if (key in TILDE_KEYS) {
    const code = TILDE_KEYS[key];
    return mod > 1 ? `${ESC}[${code};${mod}~` : `${ESC}[${code}~`;
  }
  if (key in FUNCTION_KEYS) return FUNCTION_KEYS[key];
  switch (key) {
    case 'Enter':
      return event.altKey ? `${ESC}\r` : '\r';
    case 'Backspace':
      return event.ctrlKey ? '\x08' : event.altKey ? `${ESC}\x7f` : '\x7f';
    case 'Tab':
      return event.shiftKey ? `${ESC}[Z` : '\t';
    case 'Escape':
      return ESC;
    default:
      break;
  }
  if ([...key].length !== 1) return null;
  if (event.ctrlKey && !event.altKey) {
    const control = controlOf(key);
    if (control != null) return control;
  }
  if (event.ctrlKey && event.altKey) {
    // AltGr arrives as Ctrl+Alt on Windows: type the character it made.
    return key;
  }
  return event.altKey ? `${ESC}${key}` : key;
}

/** Ctrl with a key: its control character, or null. */
export function controlOf(key) {
  const lower = key.toLowerCase();
  if (lower >= 'a' && lower <= 'z') return String.fromCharCode(lower.charCodeAt(0) - 96);
  switch (key) {
    case ' ':
    case '@':
    case '2':
      return '\x00';
    case '[':
    case '3':
      return ESC;
    case '\\':
    case '4':
      return '\x1c';
    case ']':
    case '5':
      return '\x1d';
    case '^':
    case '6':
      return '\x1e';
    case '_':
    case '-':
    case '7':
      return '\x1f';
    case '?':
    case '8':
      return '\x7f';
    default:
      return null;
  }
}

/** Ctrl-] leaves a focused terminal, as it detaches `pondlet attach`. */
export function isLeaveKey(event) {
  return event.ctrlKey && !event.altKey && !event.metaKey && (event.key === ']' || event.code === 'BracketRight');
}

/**
 * What a paste sends: inside ESC[200~ … ESC[201~ when the program turned
 * bracketed paste on (an end marker inside the text is removed, so the
 * text cannot end the paste early); otherwise the text with line breaks
 * as Enter.
 */
export function pasteBytes(text, bracketed) {
  const normal = String(text).replace(/\r\n?/g, '\n');
  if (bracketed) {
    return `${ESC}[200~${normal.split(`${ESC}[201~`).join('')}${ESC}[201~`;
  }
  return normal.replace(/\n/g, '\r');
}

/** UTF-8 bytes of a string, as base64 (what `send-raw` takes). */
export function toBase64(text) {
  const bytes = new TextEncoder().encode(text);
  let binary = '';
  for (let at = 0; at < bytes.length; at += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(at, at + 0x8000));
  }
  return btoa(binary);
}

/** Pieces of at most `size` UTF-16 units, never splitting a pair. */
export function chunks(text, size = 16 * 1024) {
  const out = [];
  let at = 0;
  while (at < text.length) {
    let end = Math.min(text.length, at + size);
    const code = text.charCodeAt(end - 1);
    if (end < text.length && code >= 0xd800 && code <= 0xdbff) end -= 1;
    out.push(text.slice(at, end));
    at = end;
  }
  return out;
}

/**
 * A key as the page's own shortcuts name it (the TUI's keys), or null:
 * a letter as Shift makes it (lower case without, upper case with),
 * `up`, `down`, `pageup`, `pagedown`, `home`, `end`, `enter`, `esc`, or the
 * character itself (`m`, `S`, `?`, `1`). Keys with Ctrl, Alt or Meta are
 * the browser's.
 */
export function appKey(event) {
  if (event.ctrlKey || event.altKey || event.metaKey) return null;
  // A letter is told apart by Shift, not by its case: Caps Lock must not
  // turn `s` (stop an agent) into `S` (stop the daemon). Case-folded, so
  // another layout's letters work the same way.
  const { key } = event;
  if ([...key].length === 1 && key.toLowerCase() !== key.toUpperCase()) {
    return event.shiftKey ? key.toUpperCase() : key.toLowerCase();
  }
  switch (event.key) {
    case 'ArrowUp':
      return 'up';
    case 'ArrowDown':
      return 'down';
    case 'PageUp':
      return 'pageup';
    case 'PageDown':
      return 'pagedown';
    case 'Home':
      return 'home';
    case 'End':
      return 'end';
    case 'Enter':
      return 'enter';
    case 'Escape':
      return 'esc';
    default:
      return [...event.key].length === 1 ? event.key : null;
  }
}

/** The page's own keys: the TUI's, as `appKey` names them. */
export const PAGE_KEYS = [
  '?', 'L', 'v', 'w', 'esc', 'up', 'down', 'k', 'j', 'pageup', 'pagedown', 'home', 'end', 'g', 'G',
  'enter', 'a', 'm', 'c', 's', 'x', 'u', 'd', 'r', 'R', 'b', 'S', 'i', 'M',
];

/**
 * *(step 12)* The page key a key event presses, or null when it is not the
 * page's to take. Only a key the person pressed (`isTrusted`: no script,
 * and nothing a mod panel shows, which is text, can press one); never while
 * a terminal has the keyboard (`terminal`: typing into one, or attached -
 * its keys are its program's), a dialog is open, the focus is in a field or
 * on a gutter; Enter and Space on a button are the button's. A key is the
 * page's when it is one of [PAGE_KEYS], a tab's digit, or one the user
 * bound to a mod action (`bound`: `mods/keys.toml`, which refuses the
 * page's own keys).
 */
export function pageKey(event, { dialog, terminal, field, gutter, button, bound }) {
  if (!event.isTrusted || dialog || terminal || field || gutter) return null;
  const key = appKey(event);
  if (!key) return null;
  if ((key === 'enter' || key === ' ') && button) return null;
  if (/^[1-9]$/.test(key) || PAGE_KEYS.includes(key)) return key;
  if (bound && Object.prototype.hasOwnProperty.call(bound, key)) return key;
  return null;
}
