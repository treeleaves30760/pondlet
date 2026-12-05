// The panels a layout names (design 6.5): tree, terminal, inbox, runs,
// board, log, and a mod's `<mod>/<panel>`. Each says what the TUI's says,
// in the same words; each empty state names what fills it. A panel is
// {title, top, bottom, right, body}: the app frames it in its box.
//
// Everything an agent wrote is inserted as text.

import { h, t } from './dom.js';
import { panelKey, panelLines, panelStatus } from './modpanel.js';
import { runLook } from './term.js';
import {
  agentOrder,
  agentOf,
  conductorRefusal,
  extraOf,
  rows as treeRows,
  selOf,
  selRow,
  terminalTarget,
  treeButtons,
  wsOf,
} from './model.js';
import {
  age,
  agentLook,
  clock,
  conductorNote,
  escapeLine,
  going,
  isConductor,
  logLine,
  plural,
  questionOf,
  shortPath,
  wsLook,
} from './words.js';

const SEP = ' · ';

function empty(...parts) {
  return h('div', { class: 'empty' }, parts.map((part) => (Array.isArray(part) ? t(part[0], part[1]) : part)));
}

function keyHint(key) {
  return t('k', key);
}

function line(...parts) {
  return h('div', { class: 'ln' }, parts);
}

function noDaemon() {
  return empty('nothing to show while the daemon is down');
}

// ------------------------------------------------------------------ tree

/** The last column: the mail badge, then what the agent last said or why its mail waits. */
function teaser(agent) {
  const out = [];
  if (agent.inbox.undelivered > 0) out.push(t('badge-mail', `✉${agent.inbox.undelivered}`));
  let text = null;
  let cls = 'dim';
  if (isConductor(agent)) text = agent.note ? conductorNote(agent.note) : null;
  else if (agent.state === 'blocked' && agent.message) {
    text = agent.message;
    cls = '';
  } else if (agent.last_report) {
    out.push(t('dim', `→ ${agent.last_report.to}: `));
    text = agent.last_report.text;
  } else if (agent.delivery) text = agent.delivery;
  else if (agent.note) text = agent.note;
  else if (agent.message) text = agent.message;
  if (text) out.push(t(`teaser ${cls}`, escapeLine(text)));
  return out;
}

export function tree(ctx) {
  const { data, ui, app } = ctx;
  const up = data.daemon === 'up';
  const agents = data.workspaces.reduce((sum, ws) => sum + ws.agents.length, 0);
  const buttons = treeButtons(data, ui);
  const panel = {
    title: [t('title', 'agents'), up ? t('meta', ` ${agents}`) : null],
    top: buttons.top,
    bottom: buttons.bottom,
    right: buttons.right,
  };
  if (!up) {
    panel.body = h(
      'div',
      { class: 'list-empty' },
      empty(['warn', 'the daemon is not running']),
      empty('`pondlet page` in a terminal starts it, and prints a new address'),
    );
    return panel;
  }
  const all = treeRows(data);
  if (!all.length) {
    panel.body = h(
      'div',
      { class: 'list-empty' },
      empty('no team is up here'),
      empty(keyHint('i'), ' writes a starter pondlet.toml in'),
      data.here.dir ? h('div', { class: 'path faint' }, data.here.dir) : null,
    );
    return panel;
  }
  const selected = selRow(data, ui, all);
  const list = h('div', {
    class: 'tree',
    role: 'listbox',
    tabindex: '0',
    aria: { label: 'agents', activedescendant: `row-${selected}` },
    data: { scroll: 'tree' },
  });
  list.append(
    h(
      'div',
      { class: 'tree-head', role: 'presentation' },
      t('c-name', 'name'),
      t('c-state', 'state'),
      t('c-age', 'age'),
      t('c-last', 'last'),
    ),
  );
  all.forEach((row, index) => {
    const isSelected = index === selected;
    let cells;
    if (row.kind === 'here') {
      cells = [
        h('span', { class: 'c-name' }, t('faint', '▸ '), t('strong', data.here.name)),
        t('c-state faint', 'down'),
        h('span', { class: 'c-age' }, keyHint('u'), t('dim', ' starts it')),
        t('c-last', ''),
      ];
    } else if (row.kind === 'ws') {
      const ws = data.workspaces[row.ws];
      const look = wsLook(ws.state);
      const running = ws.agents.filter((agent) => agent.running || isConductor(agent)).length;
      cells = [
        h('span', { class: 'c-name' }, t(look.cls, `${look.glyph} `), t('strong', escapeLine(ws.name))),
        t(`c-state ${look.cls}`, look.word),
        t('c-age dim', `${running}/${ws.agents.length} up`),
        h('span', { class: 'c-last faint', title: ws.dir }, shortPath(ws.dir, 40) || ''),
      ];
    } else {
      const agent = data.workspaces[row.ws].agents[row.agent];
      const look = agentLook(agent);
      cells = [
        h(
          'span',
          { class: 'c-name' },
          t('tree-lines', row.prefix),
          t(look.cls, `${look.glyph} `),
          t('agent-name', agent.name),
        ),
        t(`c-state ${look.cls}`, look.word),
        t('c-age dim', agent.running ? age(data.now, agent.since_ms) : ''),
        h('span', { class: 'c-last' }, teaser(agent)),
      ];
    }
    const element = h(
      'div',
      {
        id: `row-${index}`,
        class: `tree-row${isSelected ? ' sel' : ''}${row.kind === 'ws' ? ' ws-row' : ''}`,
        role: 'option',
        aria: { selected: isSelected ? 'true' : 'false' },
        on: {
          click: () => app.selectRow(index),
          dblclick: () => app.press('enter'),
        },
      },
      cells,
    );
    list.append(element);
  });
  panel.body = list;
  panel.selectedId = `row-${selected}`;
  return panel;
}

// --------------------------------------------------------------- terminal

/** The head line: where the state came from, the process, the mail, hooks. */
function headLine(data, agent) {
  const parts = [];
  const source = agent.source;
  parts.push(
    t(
      'dim',
      `${source === 'none' ? 'no state source' : `state from ${source}, ${age(data.now, agent.since_ms)} ago`}${SEP}pid ${
        agent.pid ?? '-'
      }`,
    ),
  );
  if (agent.inbox.undelivered > 0) parts.push(t('warn', `${SEP}✉ ${agent.inbox.undelivered} waiting`));
  const hooks = agent.hooks;
  if (hooks && !hooks.installed && hooks.reason && !hooks.reason.startsWith('hooks = "none"')) {
    parts.push(t('faint', `${SEP}no hooks: ${escapeLine(hooks.reason)}`));
  }
  return h('div', { class: 'term-head' }, parts);
}

export function terminal(ctx, params) {
  const { data, ui, app, pane } = ctx;
  const up = data.daemon === 'up';
  const target = up ? terminalTarget(data, ui, params) : null;
  const wanted = (params && params.agent) || '@selected';
  const panel = { title: [t('title', 'terminal')], top: [], bottom: [], right: [] };
  if (target) {
    const look = agentLook(target.agent);
    panel.title = [
      t('title', target.agent.name),
      t(`meta ${look.cls}`, ` ${look.glyph} ${isConductor(target.agent) ? 'built-in top agent' : look.word}`),
    ];
    const on = (key) => () => app.pressOn(target, key);
    if (!isConductor(target.agent)) {
      if (target.agent.running) {
        panel.top.push(['⏎', 'attach', on('enter')]);
        panel.top.push(['', 'fit', () => app.fit(pane, target), 'resize its terminal to this box']);
        panel.top.push(['', 'history', () => app.history(target), 'what scrolled off its screen']);
      }
      panel.bottom.push(['m', 'message', on('m')]);
    }
  }
  if (!up) {
    panel.body = noDaemon();
    return panel;
  }
  if (!target) {
    const ws = wsOf(data, ui);
    if (wanted === '@selected') panel.body = empty('no agent selected - ', keyHint('↑ ↓'), ' selects one');
    else if (wanted === '@root') {
      panel.body = ws
        ? empty(`${escapeLine(ws.name)} has no top agent (no root)`)
        : empty('no team selected - its top agent shows here');
    } else panel.body = empty(`no agent ${wanted} in ${(ws || { name: 'the selected team' }).name}`);
    return panel;
  }
  const { agent } = target;
  if (isConductor(agent)) {
    panel.body = h(
      'div',
      { class: 'list' },
      empty('no terminal: the daemon runs it'),
      agent.note ? h('p', { class: 'dim prose' }, escapeLine(conductorNote(agent.note))) : null,
    );
    return panel;
  }
  if (!agent.running) {
    panel.body = h(
      'div',
      { class: 'list' },
      empty(`${agent.name} is not running - `, keyHint('s'), ' starts it'),
      agent.note ? line(t('dim', escapeLine(agent.note))) : null,
    );
    return panel;
  }
  panel.head = headLine(data, agent);
  panel.terminal = target;
  return panel;
}

// ------------------------------------------------------------------ inbox

function statusClass(status) {
  switch (status) {
    case 'undelivered':
    case 'typing':
      return 'warn';
    case 'unconfirmed':
      return 'amber';
    case 'delivered':
    case 'read':
    case 'for-user':
      return 'ok';
    case 'cancelled':
      return 'faint';
    default:
      return 'dim';
  }
}

function entry(when, who, status, text, whoCls = '') {
  return h(
    'div',
    { class: 'entry' },
    t('when dim', when),
    h('div', { class: 'entry-main' }, t(`who ${whoCls}`, who), t(`status ${statusClass(status)}`, status), h('div', { class: 'entry-text' }, escapeLine(text))),
  );
}

export function inbox(ctx) {
  const { data, ui } = ctx;
  const up = data.daemon === 'up';
  const reportsView = !!ui.reportsView;
  const ws = up ? wsOf(data, ui) : null;
  const pick = up ? agentOf(data, ui) : null;
  const panel = { title: [t('title', reportsView ? 'reports' : 'inbox')], top: [], bottom: [], right: [] };
  if (pick) panel.title.push(t('meta', `${SEP}${pick.agent.name}`));
  else if (ws) panel.title.push(t('meta', `${SEP}${escapeLine(ws.name)}`));
  const body = h('div', { class: 'list', data: { scroll: 'inbox' } });
  if (!up) body.append(noDaemon());
  else if (!ws) body.append(empty('no team selected - its mail shows here'));
  else if (reportsView) {
    const name = pick && pick.agent.name;
    const reports = (extraOf(data, ws).reports || [])
      .filter((report) => !name || report.from === name || report.to === name)
      .slice()
      .reverse();
    if (!reports.length) body.append(empty('no reports yet - an agent hands one up with `pondlet report`'));
    for (const report of reports) {
      body.append(
        entry(age(data.now, report.at_ms), `${report.from} → ${report.to}`, report.status, report.text, report.blocked ? 'warn' : ''),
      );
    }
  } else if (pick) {
    const { agent } = pick;
    const box = agent.inbox;
    const summary = [
      t(box.undelivered > 0 ? 'warn' : 'dim', box.undelivered > 0 ? `✉ ${plural(box.undelivered, 'message', 'messages')} waiting` : 'no mail waiting'),
    ];
    if (box.unconfirmed > 0) summary.push(t('amber', `${SEP}${box.unconfirmed} unconfirmed (typed, never confirmed)`));
    summary.push(t('dim', `${SEP}${box.total} in all`));
    body.append(h('div', { class: 'summary' }, summary));
    if (agent.delivery) body.append(line(t('dim', 'waits: '), t('warn', escapeLine(agent.delivery))));
    if (agent.last_report) {
      const report = agent.last_report;
      body.append(
        line(
          t(report.blocked ? 'warn' : 'dim', `last report → ${report.to} `),
          t('dim', `(${report.status}, ${age(data.now, report.at_ms)}) `),
          t('', escapeLine(report.text)),
        ),
      );
    }
    const brainListens = isConductor(agent) && !conductorRefusal(data, ws, agent);
    if (!box.messages.length) {
      if (brainListens) body.append(empty('no messages - ', keyHint('m'), ' writes to its brain'));
      else if (isConductor(agent)) body.append(empty('it takes no messages: it reads the reports no wire routes - ', keyHint('v'), ' shows them'));
      else body.append(empty('no messages - ', keyHint('m'), ' sends one'));
    }
    for (const message of box.messages.slice().reverse()) {
      let from = message.from;
      if (message.channel) from = `#${message.channel}${SEP}${message.from}`;
      else if (message.via === 'wire') from = `wire from ${message.from}`;
      else if (message.via === 'report') from = `report from ${message.from}`;
      else if (message.via === 'briefing') from = `briefing from ${message.from}`;
      body.append(entry(age(data.now, message.at_ms), escapeLine(from), message.status, message.text));
    }
  } else {
    for (const agent of ws.agents) {
      if (agent.inbox.undelivered + agent.inbox.unconfirmed === 0) continue;
      body.append(
        line(
          t('', `${agent.name} `),
          t('warn', `✉${agent.inbox.undelivered} `),
          agent.delivery ? t('dim', `waits: ${escapeLine(agent.delivery)}`) : null,
        ),
      );
    }
    if (!body.childNodes.length) {
      body.append(
        ws.agents.length
          ? empty('no mail waiting in this team - select an agent to read its inbox')
          : empty('no agents in this team'),
      );
    }
  }
  if (ws) {
    panel.top.push(['v', reportsView ? 'inbox' : 'reports']);
    if (pick && (!isConductor(pick.agent) || !conductorRefusal(data, ws, pick.agent))) panel.bottom.push(['m', 'message']);
    if ((extraOf(data, ws).channels || []).length) panel.right.push(['c', '#channel']);
  }
  panel.body = body;
  return panel;
}

// ------------------------------------------------------------------- runs

function runStateClass(state) {
  switch (state) {
    case 'running':
      return 's-working';
    case 'blocked':
      return 'warn';
    case 'finished':
      return 'ok';
    case 'stopped':
      return 'dim';
    default:
      return 'err';
  }
}

export function runs(ctx) {
  const { data, ui } = ctx;
  const up = data.daemon === 'up';
  const ws = up ? wsOf(data, ui) : null;
  const extra = extraOf(data, ws);
  const run = extra.run;
  const workflows = extra.workflows || [];
  const panel = {
    title: run ? [t('title', run.id), t('meta', `${SEP}${run.workflow}`)] : [t('title', 'runs')],
    top: [],
    bottom: [],
    right: [],
  };
  const body = h('div', { class: 'list', data: { scroll: 'runs' } });
  if (!up) body.append(noDaemon());
  else if (!ws) body.append(empty('no team selected - its runs show here'));
  else if (!run) {
    if (!workflows.length) {
      body.append(empty(`${escapeLine(ws.name)} has no [[workflow]] in its team file`));
      body.append(empty('add one, then ', keyHint('r'), ' starts a run'));
    } else {
      body.append(empty('no run yet - ', keyHint('r'), ' starts one'));
      body.append(line(t('dim', `workflows: ${workflows.join(', ')}`)));
    }
  } else {
    const head = [t(runStateClass(run.state), run.state), t('dim', `${SEP}round ${run.rounds}${run.max_rounds != null ? ` of ${run.max_rounds}` : ''}`)];
    if (run.time_left_ms != null) head.push(t('dim', `${SEP}${age(run.time_left_ms, 0)} left`));
    if (run.holder) head.push(t('dim', `${SEP}with ${run.holder}`));
    if (run.consulting) head.push(t('dim', `${SEP}the conductor is thinking`));
    body.append(h('div', { class: 'summary' }, head));
    body.append(line(t('dim', 'task '), t('', escapeLine(run.task))));
    body.append(line(t('faint', `${run.enter} → ${run.finish}`)));
    const on = run.waiting_on_you ? 'you' : run.waiting_on;
    if (on) body.append(h('div', { class: 'callout' }, t('warn', `◆ waiting on ${on}: ${questionOf(run)}`), on == 'you' && h('div', { class: 'dim' }, 'your next message (m to an agent, c to a channel) resumes it')));
    if (run.waiting.length) body.append(line(t('dim', `mail waiting for ${run.waiting.join(', ')}`)));
    if (run.reason) body.append(line(t('dim', `ended: ${escapeLine(run.reason)}`)));
    const trail = extra.trail || [];
    body.append(h('div', { class: 'sub-head' }, `log${SEP}${plural(trail.length, 'record', 'records')}`));
    const log = h('div', { class: 'trail' });
    for (const [at, kind, text] of trail) {
      log.append(h('div', { class: 'trail-row' }, t('when dim', clock(at, true)), t('kind', kind), t('trail-text', text)));
    }
    body.append(log);
  }
  if (ws && workflows.length) panel.top.push(['r', 'run']);
  if (going(run)) panel.top.push(['R', 'stop run', null, null, true]);
  panel.body = body;
  panel.endScroll = true;
  return panel;
}

// ------------------------------------------------------------------ board

export function board(ctx) {
  const { data, ui } = ctx;
  const up = data.daemon === 'up';
  const ws = up ? wsOf(data, ui) : null;
  const panel = { title: [t('title', 'board')], top: [], bottom: [], right: [] };
  if (ws) panel.title.push(t('meta', `${SEP}${escapeLine(ws.name)}`));
  const body = h('div', { class: 'list board', data: { scroll: 'board' } });
  if (!up) body.append(noDaemon());
  else if (!ws) body.append(empty('no team selected - its board shows here'));
  else {
    const markdown = (extraOf(data, ws).board || {}).markdown || '';
    if (!markdown.trim()) body.append(empty('the board is empty - ', keyHint('b'), ' appends a line'));
    else {
      for (const text of markdown.split('\n')) {
        const trimmed = text.trimStart();
        let cls = 'md';
        if (/^#{1,6} /.test(text)) cls = `md md-h md-h${Math.min(3, text.indexOf(' '))}`;
        else if (/^- \[[xX]\]/.test(trimmed)) cls = 'md md-done';
        else if (/^- \[ \]/.test(trimmed)) cls = 'md md-todo';
        else if (/^[-*] /.test(trimmed)) cls = 'md md-li';
        else if (!trimmed) cls = 'md md-gap';
        body.append(h('div', { class: cls }, escapeLine(text)));
      }
    }
    panel.top.push(['b', 'append']);
  }
  panel.body = body;
  return panel;
}

// -------------------------------------------------------------------- log

export function log(ctx) {
  const { data } = ctx;
  const panel = { title: [t('title', 'daemon log')], top: [], bottom: [], right: [] };
  const body = h('div', { class: 'list mono-list', data: { scroll: 'log' } });
  if (!data.log.length) body.append(empty('nothing logged yet'));
  for (const raw of data.log) {
    const [ms, rest] = logLine(raw);
    body.append(
      h('div', { class: 'log-row' }, t('when dim', ms != null ? clock(ms, true) : ''), t(rest.includes('refused') ? 'warn' : '', escapeLine(rest))),
    );
  }
  panel.body = body;
  panel.endScroll = true;
  return panel;
}

// -------------------------------------------------------------------- mod

/**
 * A mod's panel: what its `mod-panel` stream last pushed (`ctx.app.modViews`,
 * kept by app.js, one watched stream per panel on screen, as the TUI does),
 * drawn by its render kind as text. A panel of a mod that is not
 * installed says so and how to install one; it never breaks the page.
 */
export function modPanel(ctx, name) {
  const { data, ui, app } = ctx;
  const [owner, panelName] = name.split('/');
  const up = data.daemon === 'up';
  const ws = up ? wsOf(data, ui) : null;
  const view = app && app.modViews ? app.modViews.get(panelKey(ws && ws.id, name)) : null;
  const title = view && view.title ? view.title : name;
  const panel = {
    title: [t('title', title), t('meta', `${SEP}${name}`)],
    top: [],
    bottom: [],
    right: [],
  };
  if (view && view.ran_at_ms) panel.title.push(t('meta', `${SEP}${clock(view.ran_at_ms, true)}`));
  if (up && view && !view.problem && !view.running) {
    panel.top.push(['r', 'refresh', () => app.refreshModPanel(ws, name)]);
  }
  const body = h('div', { class: 'list mod-output', data: { scroll: `mod:${name}` } });
  const status = panelStatus(view, up && !!(app && app.live));
  if (status) body.append(h('div', { class: `mod-status ${status.cls}` }, status.text));
  if (view && view.problem) {
    body.append(
      h('div', { class: 'mod-name' }, t('strong', owner), t('faint', ' / '), t('', panelName || '')),
      empty('a layout names this panel; install its mod with ', t('k', 'pondlet mod install'), ' and it shows here'),
    );
  }
  for (const line of up ? panelLines(view) : []) {
    if (line.runs) {
      // *(step 12)* `ansi`: styled runs, drawn as a terminal preview's
      // are (classes for the palette; a checked colour through the style
      // API), each run's text as text.
      body.append(h('div', { class: `mod-line ${line.cls}`.trim() }, line.runs.map(runSpan)));
      continue;
    }
    body.append(h('div', { class: `mod-line ${line.cls}`.trim() }, line.text));
  }
  if (view && view.last && view.last.truncated) body.append(empty('(its output was cut at 1 MiB)'));
  panel.body = body;
  return panel;
}

/**
 * *(step 12)* One checked run of a mod's `ansi` row (`modpanel.safeRun`) as
 * a span: the terminal preview's classes, a 256 or true colour set through
 * the style API from a checked value, the text as text. A wide run keeps its
 * characters in one span: the line wraps, it is not a cell grid.
 */
function runSpan(run) {
  const look = runLook(run);
  const span = document.createElement('span');
  const classes = look.classes.filter((cls) => cls !== 't-w');
  if (classes.length) span.className = classes.join(' ');
  if (look.style.color) span.style.color = look.style.color;
  if (look.style.backgroundColor) span.style.backgroundColor = look.style.backgroundColor;
  span.textContent = run.text;
  return span;
}

export const PANELS = { tree, terminal, inbox, runs, board, log };

/** The built-in panel kinds; anything else a layout names is a mod's `<mod>/<panel>`. */
export const KINDS = Object.keys(PANELS);

export function panelTitle(ref) {
  if (ref.panel === 'log') return 'daemon log';
  return ref.panel;
}

export { agentOrder, selOf };
