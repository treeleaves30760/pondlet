import test from 'node:test';
import assert from 'node:assert/strict';
import { act, agentOrder, counts, doneText, hint, rows, selRow, submit, terminalTarget, treeButtons, wsOf } from './model.js';

const inbox = (undelivered = 0) => ({ undelivered, unconfirmed: 0, total: undelivered, messages: [] });

function agent(name, parent, state, extra = {}) {
  return {
    name,
    parent,
    privileged: false,
    running: true,
    pid: 4000 + name.length,
    state,
    source: 'osc',
    message: null,
    since_ms: 0,
    bracketed_paste: true,
    inbox: inbox(),
    delivery: null,
    added: false,
    last_report: null,
    exit: null,
    note: null,
    ...extra,
  };
}

/** The golden frames' team: review-team, the same states. */
function team() {
  return {
    daemon: 'up',
    pid: 4242,
    here: { dir: 'C:\\work\\review-team', name: 'review-team', team: true },
    now: 60000,
    workspaces: [
      {
        id: 'ws-1',
        name: 'review-team',
        dir: 'C:\\work\\review-team',
        state: 'blocked',
        agents: [
          agent('lead', null, 'idle'),
          agent('developer', 'lead', 'working', { inbox: inbox(2), delivery: 'it is working; mail waits until it says idle' }),
          agent('tester', 'developer', 'done', { last_report: { to: 'developer', text: '14 passed', status: 'delivered' } }),
          agent('reviewer', 'lead', 'blocked', { message: 'which database?' }),
          agent('scout', 'lead', 'unknown'),
          agent('docs', 'lead', 'idle', { running: false, exit: { code: null, killed: true } }),
        ],
      },
    ],
    extra: { 'ws-1': { workflows: ['review'], channels: ['tasks', 'review'], run: null } },
  };
}

const ui = (sel = null) => ({ sel, tab: 0, focus: 0, panePanel: {} });

test('tree order: each parent before its children, with the tree lines', () => {
  const order = agentOrder(team().workspaces[0]);
  const names = order.map(({ index, prefix }) => `${prefix}${team().workspaces[0].agents[index].name}`);
  assert.deepEqual(names, ['lead', '├─ developer', '│  └─ tester', '├─ reviewer', '├─ scout', '└─ docs']);
});

test('rows and the selection: the starting folder’s first agent, kept by name', () => {
  const data = team();
  const state = ui();
  const all = rows(data);
  assert.equal(all.length, 7);
  assert.equal(selRow(data, state, all), 1);
  assert.deepEqual(state.sel, { kind: 'agent', ws: 'ws-1', agent: 'lead' });
  // A selection that is gone falls back to its workspace.
  state.sel = { kind: 'agent', ws: 'ws-1', agent: 'gone' };
  assert.equal(selRow(data, state, all), 0);
  assert.deepEqual(state.sel, { kind: 'ws', ws: 'ws-1' });
  // A team file here that is not up is the first row.
  const down = { ...team(), workspaces: [] };
  assert.deepEqual(rows(down), [{ kind: 'here' }]);
});

test('destructive keys ask first and say what will happen', () => {
  const data = team();
  const stop = act(data, ui({ kind: 'agent', ws: 'ws-1', agent: 'developer' }), 's');
  assert.equal(stop.dialog.kind, 'confirm');
  assert.equal(stop.dialog.title, 'stop developer?');
  assert.deepEqual(stop.dialog.body, [
    "developer's terminal (pid 4009) will be ended.",
    'It stays in the team; s starts it again.',
    'Mail waiting for it stays in its inbox.',
  ]);
  assert.deepEqual(stop.dialog.yes, { op: 'agent-stop', args: { dir: 'C:\\work\\review-team', name: 'developer' } });
  const remove = act(data, ui({ kind: 'agent', ws: 'ws-1', agent: 'developer' }), 'x');
  assert.deepEqual(remove.dialog.body, [
    'developer will be stopped and removed from the running team.',
    'It stays in pondlet.toml: the next u (up) starts it again.',
    'The 2 messages waiting for it will be cancelled.',
  ]);
  const down = act(data, ui({ kind: 'ws', ws: 'ws-1' }), 'd');
  assert.equal(down.dialog.title, 'down review-team?');
  assert.equal(down.dialog.body[0], 'Every agent of review-team will be stopped: lead, developer, tester, reviewer, scout.');
  const daemon = act(data, ui(), 'S');
  assert.equal(daemon.dialog.title, 'stop the daemon?');
  assert.deepEqual(daemon.dialog.yes, { op: 'stop' });
});

test('starting a stopped agent does not ask; a stopped agent cannot be attached', () => {
  const data = team();
  const docs = ui({ kind: 'agent', ws: 'ws-1', agent: 'docs' });
  assert.deepEqual(act(data, docs, 's').jobs, [{ op: 'agent-start', args: { dir: 'C:\\work\\review-team', name: 'docs' } }]);
  assert.equal(act(data, docs, 'enter').flash.text, 'docs is not running - s starts it');
  assert.deepEqual(act(data, ui({ kind: 'agent', ws: 'ws-1', agent: 'lead' }), 'a').attach, { dir: 'C:\\work\\review-team', agent: 'lead' });
});

test('the built-in top agent: no terminal, its brain only during a run', () => {
  const data = team();
  data.workspaces[0].agents[0] = agent('lead', null, 'idle', { running: false, note: 'the built-in top agent, run by the daemon; its brain is ["claude", "-p"]' });
  const lead = ui({ kind: 'agent', ws: 'ws-1', agent: 'lead' });
  assert.match(act(data, lead, 'enter').flash.text, /no terminal to attach to/);
  assert.match(act(data, lead, 'm').flash.text, /no run is going/);
  data.extra['ws-1'].run = { id: 'run-1', state: 'running', ended_at_ms: null, waiting: [] };
  assert.equal(act(data, lead, 'm').dialog.title, "message to lead's brain");
  assert.deepEqual(treeButtons(data, lead).bottom, [['m', 'message'], ['x', 'remove']]);
});

test('only what can be done now', () => {
  const data = team();
  const dev = treeButtons(data, ui({ kind: 'agent', ws: 'ws-1', agent: 'developer' }));
  assert.deepEqual(dev.top, [['u', 'up'], ['d', 'down']]);
  assert.deepEqual(dev.bottom, [['⏎', 'attach'], ['m', 'message'], ['s', 'stop'], ['x', 'remove']]);
  assert.deepEqual(dev.right, [['c', '#channel']]);
  const docs = treeButtons(data, ui({ kind: 'agent', ws: 'ws-1', agent: 'docs' }));
  assert.deepEqual(docs.bottom, [['m', 'message'], ['s', 'start'], ['x', 'remove']]);
  const gone = { ...data, daemon: 'down' };
  assert.deepEqual(treeButtons(gone, ui()), { top: [], bottom: [], right: [] });
  // No workflow, no channel: no r, no c.
  data.extra['ws-1'] = { workflows: [], channels: [] };
  assert.match(act(data, ui({ kind: 'ws', ws: 'ws-1' }), 'r').flash.text, /no \[\[workflow\]\]/);
  assert.equal(act(data, ui({ kind: 'ws', ws: 'ws-1' }), 'c').flash.text, 'the team file has no [[channel]]');
});

test('inputs are checked as the TUI checks them', () => {
  const channel = { kind: 'channel', dir: 'D', channels: ['tasks', 'review'] };
  assert.equal(submit(channel, { channel: 'nope', text: 'x' }).error, "'nope' is not a channel; the channels are #tasks #review");
  assert.equal(submit(channel, { channel: 'tasks', text: '  ' }).error, 'type the message after the channel');
  assert.deepEqual(submit(channel, { channel: '#tasks', text: 'fix\nit' }).job, { op: 'send', args: { dir: 'D', agent: '#tasks', text: 'fix it' } });
  const run = { kind: 'run', dir: 'D', workflows: ['review'] };
  assert.equal(submit(run, { workflow: 'review', text: '' }).error, "type the task after the workflow's name");
  assert.deepEqual(submit(run, { workflow: 'review', text: 'go' }).job.op, 'run-start');
  assert.equal(submit({ kind: 'message', dir: 'D', agent: 'a' }, { text: '\x1b' }).error, 'type a message first');
  assert.deepEqual(submit({ kind: 'board', dir: 'D' }, { text: '- done' }).job.args, { dir: 'D', mode: 'append', markdown: '- done' });
});

test('the footer says what the TUI says', () => {
  const data = team();
  assert.equal(hint(data, ui({ kind: 'agent', ws: 'ws-1', agent: 'developer' })).text, '✉ 2 messages wait for developer: it is working; mail waits until it says idle');
  assert.equal(hint(data, ui({ kind: 'agent', ws: 'ws-1', agent: 'reviewer' })).text, '◆ reviewer is blocked: which database?');
  assert.equal(hint(data, ui({ kind: 'agent', ws: 'ws-1', agent: 'tester' })).text, '✓ tester is done; its report went to developer');
  // A run that waits on you comes first, wherever you are.
  data.extra['ws-1'].run = { id: 'run-8c2kq4fz', state: 'running', waiting_on_you: true, question: 'postgres or sqlite?', waiting: [] };
  const said = hint(data, ui({ kind: 'agent', ws: 'ws-1', agent: 'developer' }));
  assert.equal(said.text, '◆ run-8c2kq4fz waits on you: postgres or sqlite?');
  assert.equal(counts(data).waiting, 1);
});

test('counts, @n terminals, done texts', () => {
  const data = team();
  const tally = counts(data);
  assert.deepEqual(tally.states, { blocked: 1, working: 1, done: 1, idle: 1, unknown: 1 });
  assert.equal(tally.mail, 2);
  const state = ui({ kind: 'ws', ws: 'ws-1' });
  assert.equal(terminalTarget(data, state, { agent: '@2' }).agent.name, 'developer');
  assert.equal(terminalTarget(data, state, { agent: '@3' }).agent.name, 'tester');
  assert.equal(terminalTarget(data, state, { agent: 'scout' }).agent.name, 'scout');
  assert.equal(terminalTarget(data, state, { agent: '@12' }), null);
  // *(step 10)* @root: the selected team's top agent; none in a flat team.
  assert.equal(terminalTarget(data, state, { agent: '@root' }), null, 'no root named');
  data.workspaces[0].root = 'lead';
  assert.equal(terminalTarget(data, state, { agent: '@root' }).agent.name, 'lead');
  assert.equal(terminalTarget(data, ui({ kind: 'agent', ws: 'ws-1', agent: 'tester' }), { agent: '@root' }).agent.name, 'lead');
  assert.equal(wsOf(data, state).id, 'ws-1');
  assert.equal(doneText('send', { agent: 'lead', id: 7, status: 'undelivered' }), "message #7 is in lead's inbox (undelivered)");
  assert.equal(doneText('send', { agent: '#tasks', recipients: [{}, {}], finished_run: null }), 'sent to #tasks: 2 listeners');
  assert.equal(doneText('down', { stopped: [] }), 'nothing was running');
});
