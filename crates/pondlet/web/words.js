// The page's vocabulary: the TUI's words, glyphs and formats (design 6.5,
// 6.6), so the page says what the TUI says. Pure functions; no DOM.

/** A state's glyph, word and class: blocked ◆, working ●, done ✓, idle ○, unknown ?. */
export const STATES = {
  blocked: { glyph: '◆', word: 'blocked', cls: 's-blocked' },
  working: { glyph: '●', word: 'working', cls: 's-working' },
  done: { glyph: '✓', word: 'done', cls: 's-done' },
  idle: { glyph: '○', word: 'idle', cls: 's-idle' },
  unknown: { glyph: '?', word: 'unknown', cls: 's-unknown' },
};

/** The header's order of states. */
export const STATE_ORDER = ['blocked', 'working', 'done', 'idle', 'unknown'];

export function stateLook(state) {
  return STATES[state] || STATES.unknown;
}

/** A workspace's roll-up: a state, or `empty`. */
export function wsLook(state) {
  if (state === 'empty') return { glyph: '-', word: 'empty', cls: 's-faint' };
  return stateLook(state);
}

/** *(step 5)* The built-in top agent: run by the daemon, no terminal. */
export const CONDUCTOR_NOTE = 'the built-in top agent';
export const CONDUCTOR_NO_BRAIN = '; no brain';

export function isConductor(agent) {
  return !!(agent && agent.note && agent.note.startsWith(CONDUCTOR_NOTE));
}

export function conductorHasBrain(agent) {
  return isConductor(agent) && !agent.note.includes(CONDUCTOR_NO_BRAIN);
}

/** The conductor's note without its first clause. */
export function conductorNote(note) {
  const at = note.indexOf('; ');
  return at < 0 ? note : note.slice(at + 2);
}

/** An agent's glyph, word and class: its state while it runs, else how it ended. */
export function agentLook(agent) {
  if (isConductor(agent)) return { glyph: '▸', word: 'conductor', cls: 's-done' };
  if (agent.running) return stateLook(agent.state);
  let word;
  if (agent.exit && agent.exit.killed) word = 'stopped';
  else if (agent.exit) word = agent.exit.code != null ? `exited ${agent.exit.code}` : 'exited';
  else if (agent.note) word = 'not started';
  else word = 'stopped';
  return { glyph: '-', word, cls: 's-faint' };
}

/** "3s", "4m", "2h", "5d". */
export function age(nowMs, atMs) {
  if (atMs == null) return '-';
  const seconds = Math.max(0, Math.floor((nowMs - atMs) / 1000));
  if (seconds < 60) return `${seconds}s`;
  if (seconds < 3600) return `${Math.floor(seconds / 60)}m`;
  if (seconds < 86400) return `${Math.floor(seconds / 3600)}h`;
  return `${Math.floor(seconds / 86400)}d`;
}

function two(n) {
  return String(n).padStart(2, '0');
}

/** `HH:MM` (or with seconds) in the browser's local time. */
export function clock(ms, seconds = false) {
  const date = new Date(ms);
  const base = `${two(date.getHours())}:${two(date.getMinutes())}`;
  return seconds ? `${base}:${two(date.getSeconds())}` : base;
}

export function plural(count, one, many) {
  return `${count} ${count === 1 ? one : many}`;
}

/** Text from an agent, made one visible line: control characters as \xNN, a line break as ⏎. */
export function escapeLine(text) {
  let out = '';
  for (const character of String(text ?? '')) {
    const code = character.codePointAt(0);
    if (character === '\n') out += '⏎';
    else if (character === '\r') continue;
    else if (character === '\t') out += ' ';
    else if (code < 0x20 || (code >= 0x7f && code < 0xa0)) out += `\\x${code.toString(16).padStart(2, '0')}`;
    else out += character;
  }
  return out;
}

/** A path kept by its last components: `…\review-team`. */
export function shortPath(dir, room) {
  if (dir.length <= room) return dir;
  const sep = dir.includes('\\') ? '\\' : '/';
  const parts = dir.split(sep).filter(Boolean);
  let kept = '';
  for (let index = parts.length - 1; index >= 0; index -= 1) {
    const next = `${sep}${parts[index]}${kept}`;
    if (next.length + 1 > room) break;
    kept = next;
  }
  return kept ? `…${kept}` : null;
}

function cut(text, room) {
  return text.length > room ? `${text.slice(0, Math.max(0, room - 1))}…` : text;
}

/** *(step 5)* What a run waits on you for, on one line. */
export function questionOf(run) {
  return escapeLine((run.question || 'a report no wire routes came to you').replace(/\n/g, ' '));
}

/** A run is going while it is `running` or `blocked`. */
export function going(run) {
  return !!run && (run.state === 'running' || run.state === 'blocked');
}

/**
 * A run-log record as a trail line: [ms, kind, text] - the words of
 * `pondlet run log` (`topology::trail_line`).
 */
export function trailLine(record) {
  const one = (text) => escapeLine(String(text ?? '').replace(/\n/g, ' '));
  const at = record.at_ms;
  switch (record.kind) {
    case 'started':
      return [at, 'started', `${record.workflow} by ${record.by}: ${one(record.task)}`];
    case 'posted':
      return [at, 'posted', `${record.from ?? '?'} → ${record.to}: ${one(record.text)}`];
    case 'delivered':
      return [at, 'typed', `into ${record.agent} (from ${record.from ?? '?'})`];
    case 'reported':
      return [at, 'reported', `${record.agent}: ${one(record.text)}`];
    case 'wire-fired':
      return [at, 'wire', `${record.from} → ${record.to} fired`];
    case 'wire-skipped':
      return [at, 'wire', `${record.from} → ${record.to} did not fire: ${record.reason}`];
    case 'round':
      return [at, 'round', `${record.round}`];
    case 'to-user':
      return [at, 'to you', `${record.agent}'s report, no wire routes it: ${one(record.text)}`];
    case 'brain-asked':
      return [
        at,
        'brain',
        `asked (call ${record.call}${record.attempt > 1 ? ', again' : ''}, ${record.trigger}; ${
          String(record.prompt ?? '').length
        } bytes on stdin)`,
      ];
    case 'brain-replied':
      return [
        at,
        'brain',
        record.ok
          ? `answered call ${record.call} in ${(record.took_ms / 1000).toFixed(1)} s: ${cut(one(record.reply), 160)}`
          : `call ${record.call} unusable after ${(record.took_ms / 1000).toFixed(1)} s: ${one(
              record.error ?? '?',
            )}; it said: ${cut(one(record.reply), 120)}`,
      ];
    case 'conducted':
      return [at, 'conductor', `${cut(one(record.action), 160)} → ${one(record.outcome)}`];
    case 'asked':
      return [at, record.blocked ? 'blocked' : 'asks you', one(record.question)];
    case 'held':
      return [at, 'held', `${record.from} → ${record.to} looped; waits on ${record.on}: ${one(record.why)}`];
    case 'resumed':
      return [at, 'resumed', `${record.by} ${record.how ?? 'answered'}; the run goes on`];
    case 'ended':
      return [at, 'ended', `${record.outcome}${record.reason ? `: ${one(record.reason)}` : ''}`];
    default:
      return [at, record.kind || '?', ''];
  }
}

/** A daemon log line (`2026-12-04T10:00:00.123Z [pid] text`) as [ms or null, text]. */
export function logLine(line) {
  const space = line.indexOf(' ');
  const stamp = space < 0 ? '' : line.slice(0, space);
  let rest = space < 0 ? line : line.slice(space + 1);
  const pid = /^\[\d+\] /.exec(rest);
  if (pid) rest = rest.slice(pid[0].length);
  const ms = Date.parse(stamp);
  return [Number.isNaN(ms) ? null : ms, rest];
}
