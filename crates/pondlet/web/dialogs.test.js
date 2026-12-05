import test from 'node:test';
import assert from 'node:assert/strict';
import { confirmKey, confirmPlan } from './dialogs.js';
import { act, rows, selOf } from './model.js';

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

/** A team where every action is possible: a run going, agents running and stopped. */
function team() {
  return {
    daemon: 'up',
    pid: 4242,
    here: { dir: 'D', name: 'team', team: true },
    now: 60000,
    workspaces: [
      {
        id: 'ws-1',
        name: 'team',
        dir: 'D',
        state: 'working',
        agents: [
          agent('lead', null, 'idle', { privileged: true }),
          agent('dev', 'lead', 'working', { inbox: inbox(2) }),
          agent('docs', 'lead', 'idle', { running: false, exit: { code: null, killed: true } }),
        ],
      },
    ],
    extra: {
      'ws-1': {
        workflows: ['review'],
        channels: ['tasks'],
        run: { id: 'run-1', state: 'running', ended_at_ms: null, waiting: [], waiting_on_you: false },
      },
    },
  };
}

const KEYS = ['enter', 'a', 'm', 'c', 's', 'x', 'u', 'd', 'r', 'R', 'b', 'S', 'i'];

/** Every confirmation the page can ask, found by pressing every key on every row. */
function everyConfirmation() {
  const found = new Map();
  const data = team();
  for (const row of rows(data)) {
    for (const key of KEYS) {
      const ui = { sel: selOf(data, row), tab: 0, focus: 0, panePanel: {} };
      const outcome = act(data, ui, key);
      if (outcome.dialog && outcome.dialog.kind === 'confirm') found.set(outcome.dialog.title, outcome.dialog);
    }
  }
  return [...found.values()];
}

test('every destructive confirmation is found (stop, remove, down, stop a run, stop the daemon)', () => {
  const titles = everyConfirmation()
    .filter((dialog) => dialog.danger)
    .map((dialog) => dialog.title)
    .sort();
  assert.deepEqual(titles, ['down team?', 'remove dev?', 'remove docs?', 'remove lead?', 'stop dev?', 'stop lead?', 'stop run-1?', 'stop the daemon?']);
});

test('a destructive confirmation starts on cancel: Enter cancels, y confirms', () => {
  for (const dialog of everyConfirmation().filter((spec) => spec.danger)) {
    const plan = confirmPlan(dialog);
    assert.equal(plan.focus, 'cancel', dialog.title);
    assert.equal(confirmKey('Enter', plan.focus), 'cancel', dialog.title);
    assert.equal(confirmKey(' ', plan.focus), 'cancel', dialog.title);
    assert.equal(confirmKey('y', plan.focus), 'yes', dialog.title);
    assert.equal(confirmKey('Y', plan.focus), 'yes', `${dialog.title} with Caps Lock`);
  }
});

test('Enter confirms only once the person moved the focus to the red button', () => {
  assert.equal(confirmKey('Enter', 'confirm'), 'yes');
  assert.equal(confirmKey(' ', 'confirm'), 'yes');
  for (const key of ['n', 'N', 'q', 'Escape']) assert.equal(confirmKey(key, 'confirm'), 'cancel', key);
  assert.equal(confirmKey('x', 'cancel'), null);
  assert.equal(confirmKey('Tab', 'cancel'), null, 'Tab moves the focus, as the browser does');
});

test('a confirmation that destroys nothing may start on its button', () => {
  assert.equal(confirmPlan({ title: 't', body: [], yes: { op: 'up' } }).focus, 'confirm');
});
