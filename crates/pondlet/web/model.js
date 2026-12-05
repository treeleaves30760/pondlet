// What the page knows and what each key does: the TUI's model
// (`tui/model.rs`) in the page's terms. Pure: a key returns effects - jobs
// for the daemon, a dialog to open, a flash - and the app carries them out,
// so every path is tested with node.
//
// `data`: {daemon: 'up'|'down', here: {dir, name, team}, workspaces:
//   [WorkspaceView], extra: {wsId: {run, trail, reports, board, workflows,
//   channels}}, now}
// `ui`: {sel: {kind: 'here'|'ws'|'agent', ws, agent} | null, ...}

import { conductorHasBrain, going, isConductor, plural } from './words.js';

/** The agents of a workspace in tree order, each with its tree lines. */
export function agentOrder(ws) {
  const names = new Set(ws.agents.map((agent) => agent.name));
  const out = [];
  const walk = (index, prefix, connector, depth) => {
    out.push({ index, prefix: `${prefix}${connector}` });
    if (depth > 32) return;
    const name = ws.agents[index].name;
    const children = [];
    ws.agents.forEach((agent, child) => {
      if (agent.parent === name) children.push(child);
    });
    let below;
    if (!connector) below = prefix;
    else if (connector.startsWith('└─')) below = `${prefix}   `;
    else below = `${prefix}│  `;
    children.forEach((child, position) => {
      walk(child, below, position + 1 === children.length ? '└─ ' : '├─ ', depth + 1);
    });
  };
  ws.agents.forEach((agent, index) => {
    if (!agent.parent || !names.has(agent.parent)) walk(index, '', '', 0);
  });
  return out;
}

export function hereUp(data) {
  return data.workspaces.find((ws) => ws.dir === data.here.dir) || null;
}

/** The tree's rows: the starting folder (a team file, not up), then each workspace and its agents. */
export function rows(data) {
  const out = [];
  if (data.here.team && !hereUp(data)) out.push({ kind: 'here' });
  data.workspaces.forEach((ws, wsIndex) => {
    out.push({ kind: 'ws', ws: wsIndex });
    for (const { index, prefix } of agentOrder(ws)) {
      out.push({ kind: 'agent', ws: wsIndex, agent: index, prefix });
    }
  });
  return out;
}

export function selOf(data, row) {
  if (row.kind === 'here') return { kind: 'here' };
  const ws = data.workspaces[row.ws];
  if (row.kind === 'ws') return { kind: 'ws', ws: ws.id };
  return { kind: 'agent', ws: ws.id, agent: ws.agents[row.agent].name };
}

export function sameSel(a, b) {
  return !!a && !!b && a.kind === b.kind && a.ws === b.ws && a.agent === b.agent;
}

/**
 * The selected row, after making sure the selection exists: one that is
 * gone falls back to its workspace, then to the starting folder's first
 * agent, then to the first row. Updates `ui.sel`.
 */
export function selRow(data, ui, all = rows(data)) {
  if (!all.length) {
    ui.sel = null;
    return -1;
  }
  const find = (sel) => all.findIndex((row) => sameSel(selOf(data, row), sel));
  if (ui.sel) {
    const at = find(ui.sel);
    if (at >= 0) return at;
    if (ui.sel.kind === 'agent') {
      const wsAt = find({ kind: 'ws', ws: ui.sel.ws });
      if (wsAt >= 0) {
        ui.sel = selOf(data, all[wsAt]);
        return wsAt;
      }
    }
  }
  const here = hereUp(data);
  let start = here ? all.findIndex((row) => row.kind === 'agent' && data.workspaces[row.ws].id === here.id) : -1;
  if (start < 0) start = 0;
  ui.sel = selOf(data, all[start]);
  return start;
}

/** The workspace the panels are about. */
export function wsOf(data, ui) {
  if (!ui.sel) return hereUp(data) || data.workspaces[0] || null;
  if (ui.sel.kind === 'here') return null;
  return data.workspaces.find((ws) => ws.id === ui.sel.ws) || null;
}

export function agentOf(data, ui) {
  if (!ui.sel || ui.sel.kind !== 'agent') return null;
  const ws = data.workspaces.find((view) => view.id === ui.sel.ws);
  const agent = ws && ws.agents.find((view) => view.name === ui.sel.agent);
  return agent ? { ws, agent } : null;
}

/** The folder a workspace action is about: the selected workspace's, else here when it has a team file. */
export function wsDir(data, ui) {
  const ws = wsOf(data, ui);
  if (ws) return ws.dir;
  return data.here.team ? data.here.dir : null;
}

export function extraOf(data, ws) {
  return (ws && data.extra[ws.id]) || {};
}

/** The run of a workspace that waits on you, if one does. */
export function waitingRun(data, ws) {
  const run = extraOf(data, ws).run || ws.run;
  return run && run.waiting_on_you && going(run) ? run : null;
}

/** Why `send` to the conductor would be refused now - the daemon's own words - or null. */
export function conductorRefusal(data, ws, agent) {
  const run = extraOf(data, ws).run;
  const runGoing = !!run && run.ended_at_ms == null;
  if (!conductorHasBrain(agent)) {
    return `'${agent.name}' is the built-in top agent without a brain: nothing would read the message`;
  }
  if (!runGoing) {
    return `no run is going: '${agent.name}' (the built-in top agent) is asked only while a workflow run goes`;
  }
  return null;
}

/**
 * The agent a terminal panel shows: `@selected`, `@root` (the selected
 * team's top agent), `@n` of the selected team, or a name in it.
 */
export function terminalTarget(data, ui, params) {
  const wanted = (params && params.agent) || '@selected';
  if (wanted === '@selected') return agentOf(data, ui);
  const ws = wsOf(data, ui);
  if (!ws) return null;
  if (wanted === '@root') {
    const root = ws.root ? ws.agents.find((view) => view.name === ws.root) : null;
    return root ? { ws, agent: root } : null;
  }
  if (wanted.startsWith('@')) {
    const n = Number(wanted.slice(1));
    const entry = agentOrder(ws)[n - 1];
    return entry ? { ws, agent: ws.agents[entry.index] } : null;
  }
  const agent = ws.agents.find((view) => view.name === wanted);
  return agent ? { ws, agent } : null;
}

const flash = (kind, text) => ({ flash: { kind, text } });

function notATerminal(agent, what) {
  return flash(
    'info',
    `${agent.name} is the built-in top agent: the daemon runs it, so there is no terminal to ${what} - m on another agent or c on a channel reaches the team`,
  );
}

function noDaemon() {
  return flash('error', 'the daemon is not running - `pondlet page` starts it and prints a new address');
}

function noTeam(data) {
  if (data.daemon !== 'up') return noDaemon();
  return flash(
    'info',
    data.here.team ? 'no team is up - u starts the one in this folder' : 'no team here - i writes a starter pondlet.toml',
  );
}

/**
 * What a key does now (the TUI's keys). Returns {jobs?, dialog?, flash?,
 * attach?, move?, ...}: the app carries it out. Keys that only move the
 * page (tabs, panels, scrolling) are the app's own.
 */
export function act(data, ui, key) {
  const pick = agentOf(data, ui);
  const ws = wsOf(data, ui);
  switch (key) {
    case 'enter':
    case 'a': {
      if (!pick) return flash('info', 'select an agent first (↑ ↓)');
      const { agent } = pick;
      if (isConductor(agent)) return notATerminal(agent, 'attach to');
      if (!agent.running) return flash('error', `${agent.name} is not running - s starts it`);
      return { attach: { dir: pick.ws.dir, agent: agent.name } };
    }
    case 'm': {
      if (!pick) return flash('info', 'select an agent to message (↑ ↓)');
      const { agent } = pick;
      if (isConductor(agent)) {
        const why = conductorRefusal(data, pick.ws, agent);
        if (why) return flash('info', why);
        return {
          dialog: {
            kind: 'input',
            purpose: { kind: 'message', dir: pick.ws.dir, agent: agent.name },
            title: `message to ${agent.name}'s brain`,
            hint: "the conductor's brain reads it next, and decides the run's next step",
          },
        };
      }
      return {
        dialog: {
          kind: 'input',
          purpose: { kind: 'message', dir: pick.ws.dir, agent: agent.name },
          title: `message to ${agent.name}`,
          hint: 'it waits in the inbox until the agent is free',
        },
      };
    }
    case 'c': {
      if (!ws) return noTeam(data);
      const channels = extraOf(data, ws).channels || [];
      if (!channels.length) return flash('info', 'the team file has no [[channel]]');
      return {
        dialog: {
          kind: 'input',
          purpose: { kind: 'channel', dir: ws.dir, channels },
          title: `message to a channel of ${ws.name}`,
          hint: 'every listener but you gets it',
        },
      };
    }
    case 's': {
      if (!pick) return flash('info', 'select an agent to stop or start (↑ ↓)');
      const { agent } = pick;
      if (isConductor(agent)) return notATerminal(agent, 'start or stop');
      if (agent.running) {
        return {
          dialog: {
            kind: 'confirm',
            title: `stop ${agent.name}?`,
            body: [
              `${agent.name}'s terminal (pid ${agent.pid ?? '-'}) will be ended.`,
              'It stays in the team; s starts it again.',
              'Mail waiting for it stays in its inbox.',
            ],
            yes: { op: 'agent-stop', args: { dir: pick.ws.dir, name: agent.name } },
            danger: true,
            confirm: 'stop',
          },
        };
      }
      return { jobs: [{ op: 'agent-start', args: { dir: pick.ws.dir, name: agent.name } }] };
    }
    case 'x': {
      if (!pick) return flash('info', 'select an agent to remove (↑ ↓)');
      const { agent } = pick;
      const body = [
        `${agent.name} will be ${agent.running ? 'stopped and ' : ''}removed from the running team.`,
        agent.added
          ? 'It was added at run time: it will be gone for good.'
          : 'It stays in pondlet.toml: the next u (up) starts it again.',
      ];
      if (agent.inbox.undelivered > 0) {
        body.push(
          agent.inbox.undelivered === 1
            ? 'The message waiting for it will be cancelled.'
            : `The ${agent.inbox.undelivered} messages waiting for it will be cancelled.`,
        );
      }
      return {
        dialog: {
          kind: 'confirm',
          title: `remove ${agent.name}?`,
          body,
          yes: { op: 'agent-rm', args: { dir: pick.ws.dir, name: agent.name } },
          danger: true,
          confirm: 'remove',
        },
      };
    }
    case 'u': {
      if (data.daemon !== 'up') return noDaemon();
      const dir = wsDir(data, ui);
      if (!dir) return noTeam(data);
      return { jobs: [{ op: 'up', args: { dir } }] };
    }
    case 'd': {
      if (!ws) return noTeam(data);
      const running = ws.agents.filter((agent) => agent.running).map((agent) => agent.name);
      if (!running.length) return flash('info', `no agent of ${ws.name} is running`);
      const body = [`Every agent of ${ws.name} will be stopped: ${running.join(', ')}.`];
      const run = extraOf(data, ws).run;
      if (going(run)) body.push(`The run going (${run.id}) will end as stopped.`);
      body.push('u starts the team again.');
      return {
        dialog: {
          kind: 'confirm',
          title: `down ${ws.name}?`,
          body,
          yes: { op: 'down', args: { dir: ws.dir } },
          danger: true,
          confirm: 'down',
        },
      };
    }
    case 'r': {
      if (!ws) return noTeam(data);
      const workflows = extraOf(data, ws).workflows || [];
      if (!workflows.length) return flash('info', 'the team file has no [[workflow]] - add one to start runs');
      return {
        dialog: {
          kind: 'input',
          purpose: { kind: 'run', dir: ws.dir, workflows },
          title: `start a run in ${ws.name}`,
          hint: "the task is posted at the workflow's enter",
        },
      };
    }
    case 'R': {
      if (!ws) return noTeam(data);
      const run = extraOf(data, ws).run;
      if (!going(run)) return flash('info', 'no run is going - r starts one');
      const body = [`${run.id} (${run.workflow}) will end as stopped.`];
      if (run.waiting.length) body.push(`Its mail still waiting for ${run.waiting.join(', ')} will be cancelled.`);
      body.push('The agents keep running.');
      return {
        dialog: {
          kind: 'confirm',
          title: `stop ${run.id}?`,
          body,
          yes: { op: 'run-stop', args: { dir: ws.dir, run: run.id } },
          danger: true,
          confirm: 'stop the run',
        },
      };
    }
    case 'b': {
      if (!ws) return noTeam(data);
      return {
        dialog: {
          kind: 'input',
          purpose: { kind: 'board', dir: ws.dir },
          title: `append to ${ws.name}'s board`,
          hint: 'one Markdown line',
        },
      };
    }
    case 'S': {
      if (data.daemon !== 'up') return noDaemon();
      const agents = data.workspaces.reduce(
        (sum, view) => sum + view.agents.filter((agent) => agent.running).length,
        0,
      );
      const teams = data.workspaces.length === 1 ? '1 team' : `${data.workspaces.length} teams`;
      return {
        dialog: {
          kind: 'confirm',
          title: 'stop the daemon?',
          body: [
            `The daemon (pid ${data.pid ?? '-'}) will stop, and with it every agent: ${agents} running in ${teams}.`,
            'This page goes with it. Mail and run logs are kept; `pondlet page` starts both again.',
          ],
          yes: { op: 'stop' },
          danger: true,
          confirm: 'stop the daemon',
        },
      };
    }
    case 'i': {
      if (data.here.team) return flash('info', 'this folder already has a pondlet.toml');
      if (!data.here.dir) return flash('info', 'the page was not started from a folder');
      return { jobs: [{ op: 'init', args: { dir: data.here.dir } }] };
    }
    default:
      return {};
  }
}

/** One line: newlines and tabs as spaces, other control characters dropped. */
export function oneLine(text) {
  let out = '';
  for (const character of String(text)) {
    if (character === '\n' || character === '\t') out += ' ';
    else if (character === '\r') continue;
    else if (/[\x00-\x1f\x7f-\x9f]/.test(character)) continue;
    else out += character;
  }
  return out;
}

/**
 * What submitting an input dialog does: {job} or {error} - the TUI's
 * checks and words. `values`: {text, channel?, workflow?}.
 */
export function submit(purpose, values) {
  const text = oneLine(values.text || '').trim();
  switch (purpose.kind) {
    case 'message':
      if (!text) return { error: 'type a message first' };
      return { job: { op: 'send', args: { dir: purpose.dir, agent: purpose.agent, text } } };
    case 'channel': {
      const name = String(values.channel || '').replace(/^#/, '');
      if (!purpose.channels.includes(name)) {
        return {
          error: `'${values.channel}' is not a channel; the channels are ${purpose.channels.map((c) => `#${c}`).join(' ')}`,
        };
      }
      if (!text) return { error: 'type the message after the channel' };
      return { job: { op: 'send', args: { dir: purpose.dir, agent: `#${name}`, text } } };
    }
    case 'board':
      if (!text) return { error: 'type the line to append' };
      return { job: { op: 'board-write', args: { dir: purpose.dir, mode: 'append', markdown: text } } };
    case 'run': {
      const workflow = String(values.workflow || '');
      if (!purpose.workflows.includes(workflow)) {
        return { error: `'${workflow}' is not a workflow; the workflows are ${purpose.workflows.join(', ')}` };
      }
      if (!text) return { error: "type the task after the workflow's name" };
      return { job: { op: 'run-start', args: { dir: purpose.dir, workflow, task: text } } };
    }
    default:
      return { error: 'nothing to submit' };
  }
}

/** What a finished job says in the flash: the TUI's words. */
export function doneText(op, data) {
  switch (op) {
    case 'up': {
      const parts = [];
      if (data.started && data.started.length) parts.push(`started ${data.started.join(', ')}`);
      if (data.not_started && data.not_started.length) {
        parts.push(`not started: ${data.not_started.map((skip) => `${skip.agent} (${skip.reason})`).join(', ')}`);
      }
      return parts.length ? parts.join('; ') : `${data.workspace.name} is up; nothing to start`;
    }
    case 'down':
      return data.stopped.length ? `stopped ${data.stopped.join(', ')}` : 'nothing was running';
    case 'agent-stop':
    case 'agent-start':
    case 'agent-rm':
      return `${data.done} ${data.agent.name}`;
    case 'send':
      if (data.agent.startsWith('#')) {
        return `sent to ${data.agent}: ${plural((data.recipients || []).length, 'listener', 'listeners')}${
          data.finished_run ? `; it finished ${data.finished_run}` : ''
        }`;
      }
      if (data.status === 'for-conductor') return `your message went to ${data.agent}'s brain`;
      return `message #${data.id} is in ${data.agent}'s inbox (${data.status})`;
    case 'run-start':
      return `started ${data.id}; the task is posted at ${data.enter}`;
    case 'run-stop':
      return `stopped ${data.id}; the agents stay, idle`;
    case 'board-write':
      return 'appended to the board';
    case 'init':
      return `wrote ${data.file}: edit the agents' run lines, then u starts the team`;
    case 'stop':
      return 'the daemon is stopping; every agent with it';
    default:
      return 'done';
  }
}

/** An error as the flash says it: the message, then the hint. */
export function errorText(body) {
  return body.hint ? `${body.message} (${body.hint})` : body.message;
}

/**
 * "Only what can be done now" (design 6.5): the buttons a box offers, as
 * [key, label] pairs, by where they sit.
 */
export function treeButtons(data, ui) {
  const top = [];
  const bottom = [];
  const right = [];
  if (data.daemon !== 'up') return { top, bottom, right };
  const ws = wsOf(data, ui);
  if (wsDir(data, ui)) top.push(['u', 'up']);
  if (ws && ws.agents.some((agent) => agent.running)) top.push(['d', 'down']);
  const pick = agentOf(data, ui);
  if (pick && isConductor(pick.agent)) {
    if (!conductorRefusal(data, pick.ws, pick.agent)) bottom.push(['m', 'message']);
    bottom.push(['x', 'remove']);
  } else if (pick) {
    if (pick.agent.running) bottom.push(['⏎', 'attach']);
    bottom.push(['m', 'message']);
    bottom.push(['s', pick.agent.running ? 'stop' : 'start']);
    bottom.push(['x', 'remove']);
  }
  if (ws && (extraOf(data, ws).channels || []).length) right.push(['c', '#channel']);
  return { top, bottom, right };
}

/** The footer's line about the cursor, and its keys: the TUI's `hint`. */
export function hint(data, ui) {
  if (data.daemon !== 'up') return { text: null, keys: [] };
  const ws = wsOf(data, ui);
  const waiting = ws && waitingRun(data, ws);
  if (waiting) {
    return { text: `◆ ${waiting.id} waits on you: ${waiting.question ? waiting.question.replace(/\n/g, ' ') : 'a report no wire routes came to you'}`, warn: true, keys: [] };
  }
  const pick = agentOf(data, ui);
  if (pick) {
    const { agent } = pick;
    const name = agent.name;
    if (isConductor(agent)) {
      const keys = [];
      if (!conductorRefusal(data, pick.ws, agent)) keys.push(['m', 'message its brain']);
      keys.push(['v', 'reports']);
      return { text: `${name} is the built-in top agent: the daemon runs it, with no terminal`, keys };
    }
    const keys = (running) => {
      const out = [];
      if (running) out.push(['⏎', 'attach']);
      if (running) out.push(['m', 'message']);
      out.push(['s', running ? 'stop' : 'start']);
      out.push(['x', 'remove']);
      return out;
    };
    if (!agent.running) return { text: `${name} is not running`, keys: keys(false) };
    if (agent.state === 'blocked') {
      return { text: `◆ ${name} is blocked${agent.message ? `: ${agent.message}` : ''}`, warn: true, keys: keys(true) };
    }
    if (agent.state === 'done') {
      return {
        text: `✓ ${name} is done${agent.last_report ? `; its report went to ${agent.last_report.to}` : ''}`,
        keys: keys(true),
      };
    }
    if (agent.inbox.undelivered > 0) {
      return {
        text: `✉ ${plural(agent.inbox.undelivered, 'message waits', 'messages wait')} for ${name}${
          agent.delivery ? `: ${agent.delivery}` : ''
        }`,
        keys: keys(true),
      };
    }
    return { text: null, keys: keys(true) };
  }
  if (ui.sel && ui.sel.kind === 'here') {
    return { text: `${data.here.name} has a team file and is not up`, keys: [['u', 'start it']] };
  }
  if (ui.sel && ui.sel.kind === 'ws' && ws) {
    const keys = [['u', 'up']];
    if (ws.agents.some((agent) => agent.running)) keys.push(['d', 'down']);
    if ((extraOf(data, ws).workflows || []).length) keys.push(['r', 'run']);
    keys.push(['b', 'board']);
    if (ws.agents.length) keys.push(['↓', 'an agent']);
    return { text: ws.name, keys };
  }
  if (data.here.team) return { text: 'the team in this folder is not up', keys: [['u', 'start it']] };
  return { text: 'no team here', keys: [['i', 'write a starter pondlet.toml']] };
}

/** The header's counts: running agents per state, mail waiting, runs that wait on you. */
export function counts(data) {
  const states = { blocked: 0, working: 0, done: 0, idle: 0, unknown: 0 };
  let mail = 0;
  let running = 0;
  let waiting = 0;
  for (const ws of data.workspaces) {
    for (const agent of ws.agents) {
      mail += agent.inbox.undelivered;
      if (agent.running) {
        running += 1;
        states[agent.state] = (states[agent.state] || 0) + 1;
      }
    }
    if (waitingRun(data, ws)) waiting += 1;
  }
  return { states, mail, running, waiting };
}
