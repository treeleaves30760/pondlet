// A mod's panel on the page (design 6.6, mods): what its latest output says,
// by its `render` kind, as plain text lines with a class each. Pure: the
// page inserts each line as text, so nothing a mod printed becomes markup.
// The TUI's twin is `crates/pondlet/src/tui/mods.rs`.
//
// *(step 12)* `ansi` output comes from the daemon as rows of styled runs
// (`view.runs`: its screen model read the escape sequences, as for a
// terminal), drawn with the terminal preview's classes. A run here is only
// text, colours checked to be a palette index or `#rrggbb`, and flag bits:
// nothing of a mod's output can become a class name, a style or markup.

/** The key a panel's view is kept under: its workspace (or none) and `<mod>/<panel>`. */
export function panelKey(workspace, ref) {
  return `${workspace || ''}|${ref}`;
}

/** Escape sequences a program writes (CSI, OSC, the two-byte ones), removed. */
export function stripAnsi(text) {
  return String(text)
    .replace(/\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)/g, '')
    .replace(/\x1b\[[0-?]*[ -/]*[@-~]/g, '')
    .replace(/\x1b[@-~]/g, '')
    .replace(/\t/g, '    ')
    .replace(/[\x00-\x09\x0b-\x1f\x7f]/g, '');
}

/**
 * *(step 12)* The columns and rows a panel's box shows, from its inner size
 * in pixels and one character cell's: what the page tells the daemon, which
 * runs the panel's command with `COLUMNS` and `LINES` of the largest viewer.
 */
export function panelCells(width, height, cellW, cellH) {
  // The page measures a cell over 100 characters; a hair of rounding below
  // a whole cell still fits that cell, as the browser lays it out.
  const EPSILON = 0.01;
  const cw = cellW > 0 ? cellW : 8;
  const ch = cellH > 0 ? cellH : 17;
  const clamp = (value, low, high) => Math.max(low, Math.min(high, Number.isFinite(value) ? value : low));
  return { cols: clamp(Math.floor((width + EPSILON) / cw), 10, 1000), rows: clamp(Math.floor((height + EPSILON) / ch), 2, 500) };
}

const HEX = /^#[0-9a-f]{6}$/i;

/** A colour off the wire, if it is one: null, a palette index 0-255 or `#rrggbb`. */
export function safeColor(value) {
  if (typeof value === 'number' && Number.isInteger(value) && value >= 0 && value <= 255) return value;
  if (typeof value === 'string' && HEX.test(value)) return value.toLowerCase();
  return null;
}

/**
 * *(step 12)* One run of a mod's `ansi` row (`[text, fg?, bg?, flags?]`),
 * checked: text without a control character, colours as [safeColor] says,
 * flags as the seven known bits. Anything else is dropped, never passed on.
 */
export function safeRun(parts) {
  if (!Array.isArray(parts)) return null;
  const flags = Number.isInteger(parts[3]) ? parts[3] & 127 : 0;
  return {
    text: String(parts[0] ?? '').replace(/[\x00-\x1f\x7f]/g, ''),
    fg: safeColor(parts[1]),
    bg: safeColor(parts[2]),
    flags,
  };
}

/** The status line over the output, or null when the last run went well. */
export function panelStatus(view, live) {
  if (!live) return { text: 'nothing to show while the daemon is down', cls: 'dim' };
  if (!view) return { text: 'asking the daemon…', cls: 'dim' };
  if (view.problem) return { text: `✕ not run: ${view.problem}`, cls: 'err' };
  if (view.running) return { text: '● refreshing…', cls: 'dim' };
  const last = view.last;
  if (!last) return { text: 'not run yet - r runs it', cls: 'dim' };
  if (last.result === 'ok') return null;
  if (last.result === 'timed-out') return { text: `◆ timed out: ${last.error || ''}`, cls: 'warn' };
  return { text: `✕ ${last.result}: ${last.error || ''}`, cls: 'err' };
}

function plain(text) {
  return String(text)
    .replace(/\n+$/, '')
    .split('\n')
    .map((line) => ({ text: stripAnsi(line.replace(/\r$/, '')), cls: '' }));
}

function json(text) {
  try {
    return JSON.stringify(JSON.parse(text), null, 2)
      .split('\n')
      .map((line) => ({ text: line, cls: '' }));
  } catch (error) {
    return [{ text: `not JSON: ${error.message}`, cls: 'err' }, ...plain(text)];
  }
}

/** A modest Markdown, as the TUI's: headings, rules, quotes, lists, code; links as `text (url)`. */
function markdown(text) {
  const out = [];
  let fenced = false;
  for (const raw of String(text).replace(/\n+$/, '').split('\n')) {
    const line = stripAnsi(raw.replace(/\r$/, ''));
    const trimmed = line.trimStart();
    if (trimmed.startsWith('```') || trimmed.startsWith('~~~')) {
      fenced = !fenced;
      continue;
    }
    if (fenced || line.startsWith('    ')) {
      out.push({ text: line.replace(/^ {4}/, ''), cls: 'md-code' });
      continue;
    }
    const heading = /^(#{1,6})\s+(.*)$/.exec(trimmed);
    if (heading) {
      out.push({ text: inline(heading[2]), cls: `md-h md-h${Math.min(3, heading[1].length)}` });
      continue;
    }
    if (/^(---|\*\*\*|___)$/.test(trimmed)) {
      out.push({ text: '─'.repeat(20), cls: 'dim' });
      continue;
    }
    const quote = /^>\s?(.*)$/.exec(trimmed);
    if (quote) {
      out.push({ text: `│ ${inline(quote[1])}`, cls: 'md-quote' });
      continue;
    }
    const item = /^([-*+]|\d+\.)\s+(.*)$/.exec(trimmed);
    if (item) {
      const indent = '  '.repeat(Math.floor((line.length - trimmed.length) / 2));
      const bullet = /\d/.test(item[1]) ? item[1] : '•';
      out.push({ text: `${indent}${bullet} ${inline(item[2])}`, cls: 'md-li' });
      continue;
    }
    out.push({ text: inline(line), cls: trimmed ? '' : 'md-gap' });
  }
  return out;
}

/** Inline Markdown, as text: emphasis marks dropped, a link as `text (url)`. */
function inline(text) {
  return text
    .replace(/\[([^\]]*)\]\(([^)\s]*)\)/g, '$1 ($2)')
    .replace(/\*\*([^*]+)\*\*/g, '$1')
    .replace(/(^|\W)[*_]([^*_]+)[*_](?=\W|$)/g, '$1$2')
    .replace(/`([^`]*)`/g, '$1');
}

/** A panel's output as lines, by its render kind; [] before its first run. */
export function panelLines(view) {
  if (!view || !view.last) return [];
  const output = view.last.output || '';
  switch (view.render) {
    case 'markdown':
      return markdown(output);
    case 'json':
      return json(output);
    // `ansi`: the daemon's screen model read it into styled rows (`runs`);
    // from an older daemon without them, the text with its escape
    // sequences removed.
    case 'ansi':
      if (Array.isArray(view.runs)) return ansiRows(view.runs);
      return plain(output);
    case 'text':
    default:
      return plain(output);
  }
}

/** Styled rows as lines: `runs` checked run by run, `text` for reading. */
function ansiRows(rows) {
  return rows.map((row) => {
    const runs = (Array.isArray(row) ? row : []).map(safeRun).filter((run) => run && run.text);
    return { text: runs.map((run) => run.text).join(''), cls: 'mod-ansi', runs };
  });
}

// ------------------------------------------------------------ actions
//
// *(step 12)* A mod's actions on the page, as the TUI's `M` offers them
// (`crates/pondlet/src/tui/mods.rs`): those whose context fits what is
// selected, each run in the most specific context it declares, through the
// same `mod-run` request; the user's key bindings (`mods/keys.toml`, read
// by the daemon) run one directly.

const CONTEXTS = ['agent', 'run', 'workspace', 'global'];

/** The most specific of `contexts` that `have` ({agent, run, workspace}) gives; null if none. */
export function pickContext(contexts, have) {
  return CONTEXTS.find((context) => (contexts || []).includes(context) && (context === 'global' || !!have[context])) || null;
}

/**
 * The actions that apply to a selection: `ws` (a workspace that is up, or
 * null), `agent` (the selected agent's name, or null), `hasRun` (the
 * workspace has a run), `mods` (its `mod-list`). Mods that cannot run are
 * left out. Each item says how it would run: {mod, action, title, context,
 * dir, agent}.
 */
export function applicableActions({ ws, agent, hasRun, mods }) {
  if (!ws) return [];
  const out = [];
  for (const view of mods || []) {
    if (view.problem) continue;
    for (const action of view.actions || []) {
      const context = pickContext(action.contexts, { agent: !!agent, run: !!hasRun, workspace: true });
      if (!context) continue;
      out.push({
        mod: view.id,
        action: action.id,
        title: action.title || action.id,
        context,
        dir: ws.dir,
        agent: context === 'agent' ? agent : null,
      });
    }
  }
  return out;
}

/** The `mod-run` arguments for an applicable action (a global one names no folder). */
export function actionArgs(item) {
  const args = { dir: item.context === 'global' ? null : item.dir, mod: item.mod, action: item.action };
  if (item.agent) args.agent = item.agent;
  return args;
}

/** Why `M` has nothing to offer, in the TUI's words. */
export function noActionsText(ws, installed) {
  if (!ws) return "select a team that is up: a mod's actions run for it";
  if (installed) return 'no mod action applies here';
  return 'no mods installed - pondlet mod install <folder | owner/repo>';
}

/** How an action ended, as the TUI's flash says it: [ok, text]. */
export function ranText(data) {
  const outcome = (data && data.outcome) || {};
  const first = String(outcome.output || '')
    .split('\n')
    .map((line) => stripAnsi(line).trim())
    .find((line) => line);
  if (outcome.result === 'ok') return [true, `ran ${data.mod}/${data.action}${first ? `: ${first}` : ''}`];
  return [false, `${data.mod}/${data.action} ${outcome.result}: ${outcome.error || ''}`];
}

/**
 * A key bound in `mods/keys.toml` ({key: "mod/action"}), if `key` is one:
 * the applicable action it names, or `{notHere: target}`. Null for a key
 * nothing binds.
 */
export function boundAction(keys, key, items) {
  if (!keys || typeof key !== 'string' || !Object.prototype.hasOwnProperty.call(keys, key)) return null;
  const target = keys[key];
  return items.find((item) => `${item.mod}/${item.action}` === target) || { notHere: target };
}
