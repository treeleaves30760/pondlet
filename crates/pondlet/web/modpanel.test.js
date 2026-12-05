import test from 'node:test';
import assert from 'node:assert/strict';
import {
  actionArgs,
  applicableActions,
  boundAction,
  noActionsText,
  panelCells,
  panelKey,
  panelLines,
  panelStatus,
  pickContext,
  ranText,
  safeColor,
  safeRun,
  stripAnsi,
} from './modpanel.js';

const view = (render, output, extra = {}) => ({
  mod: 'm',
  panel: 'p',
  title: 'P',
  render,
  refresh: 'manual',
  running: false,
  last: { result: 'ok', output, took_ms: 1 },
  ...extra,
});

test('the status line says what the TUI says', () => {
  assert.equal(panelStatus(null, false).text, 'nothing to show while the daemon is down');
  assert.equal(panelStatus(null, true).text, 'asking the daemon…');
  assert.equal(panelStatus({ problem: "mod 'x' is not installed" }, true).text, "✕ not run: mod 'x' is not installed");
  assert.equal(panelStatus({ running: true }, true).text, '● refreshing…');
  assert.equal(panelStatus({ running: false }, true).text, 'not run yet - r runs it');
  assert.equal(panelStatus(view('text', 'x'), true), null);
  assert.equal(panelStatus({ last: { result: 'timed-out', error: '10 s' } }, true).text, '◆ timed out: 10 s');
  assert.equal(panelStatus({ last: { result: 'failed', error: 'exit 2' } }, true).cls, 'err');
});

test('text, json, markdown and ansi, as lines of text', () => {
  assert.deepEqual(panelLines(view('text', 'a\r\nb\n\n')).map((line) => line.text), ['a', 'b']);
  assert.deepEqual(panelLines(view('json', '{"a":[1]}')).map((line) => line.text), ['{', '  "a": [', '    1', '  ]', '}']);
  assert.equal(panelLines(view('json', 'nope'))[0].cls, 'err');
  const md = panelLines(view('markdown', '# Title\n- **one** [site](https://x.example)\n> said\n```\ncode\n```'));
  assert.deepEqual(
    md.map((line) => [line.text, line.cls]),
    [
      ['Title', 'md-h md-h1'],
      ['• one site (https://x.example)', 'md-li'],
      ['│ said', 'md-quote'],
      ['code', 'md-code'],
    ],
  );
  assert.deepEqual(panelLines(view('ansi', '\x1b[31mred\x1b[0m \x1b]0;title\x07ok')).map((line) => line.text), ['red ok']);
  assert.deepEqual(panelLines({ ...view('text', ''), last: null }), []);
  assert.equal(panelKey('ws-1', 'm/p'), 'ws-1|m/p');
  assert.equal(panelKey(null, 'm/p'), '|m/p');
});

test('control characters never reach the page', () => {
  assert.equal(stripAnsi('a\x00b\x07c\x1b[2Jd\x1bce\tf'), 'abcde    f');
});

test('M offers the actions whose context fits the selection, as the TUI does', () => {
  const mods = [
    {
      id: 'nudge',
      actions: [
        { id: 'standup', title: 'Ask for a standup', contexts: ['agent'] },
        { id: 'all', title: 'Everyone', contexts: ['workspace', 'agent'] },
        { id: 'later', title: 'Later', contexts: ['run'] },
        { id: 'anywhere', title: 'Anywhere', contexts: ['global'] },
      ],
    },
    { id: 'broken', problem: 'changed since it was installed', actions: [{ id: 'x', title: 'X', contexts: ['global'] }] },
  ];
  const ws = { id: 'ws-1', name: 'team', dir: 'D:/team' };
  const onAgent = applicableActions({ ws, agent: 'lead', hasRun: false, mods });
  assert.deepEqual(
    onAgent.map((item) => [item.action, item.context, item.agent]),
    [
      ['standup', 'agent', 'lead'],
      ['all', 'agent', 'lead'],
      ['anywhere', 'global', null],
    ],
  );
  const onTeam = applicableActions({ ws, agent: null, hasRun: true, mods });
  assert.deepEqual(onTeam.map((item) => [item.action, item.context]), [['all', 'workspace'], ['later', 'run'], ['anywhere', 'global']]);
  assert.deepEqual(applicableActions({ ws: null, agent: null, hasRun: false, mods }), []);
  // The request: a global action names no folder; an agent's names it.
  assert.deepEqual(actionArgs(onAgent[0]), { dir: 'D:/team', mod: 'nudge', action: 'standup', agent: 'lead' });
  assert.deepEqual(actionArgs(onAgent[2]), { dir: null, mod: 'nudge', action: 'anywhere' });
  assert.equal(pickContext(['run', 'global'], { run: false }), 'global');
  assert.equal(pickContext(['agent'], { agent: false }), null);
  // Nothing to offer: said as the TUI says it.
  assert.equal(noActionsText(null, false), "select a team that is up: a mod's actions run for it");
  assert.equal(noActionsText(ws, true), 'no mod action applies here');
  assert.equal(noActionsText(ws, false), 'no mods installed - pondlet mod install <folder | owner/repo>');
  // A bound key: its action where it applies, else said; an unbound key is not one.
  assert.equal(boundAction({ P: 'nudge/standup' }, 'P', onAgent), onAgent[0]);
  assert.deepEqual(boundAction({ P: 'nudge/standup' }, 'P', onTeam), { notHere: 'nudge/standup' });
  assert.equal(boundAction({ P: 'nudge/standup' }, 'p', onAgent), null);
  assert.equal(boundAction({}, 'toString', onAgent), null, 'only the bindings themselves');
  // How it ended, in the TUI's words.
  assert.deepEqual(ranText({ mod: 'nudge', action: 'standup', outcome: { result: 'ok', output: '\n  asked lead\nmore' } }), [true, 'ran nudge/standup: asked lead']);
  assert.deepEqual(ranText({ mod: 'nudge', action: 'standup', outcome: { result: 'ok', output: '' } }), [true, 'ran nudge/standup']);
  assert.deepEqual(
    ranText({ mod: 'nudge', action: 'standup', outcome: { result: 'failed', output: '', error: 'exited with code 3: boom' } }),
    [false, 'nudge/standup failed: exited with code 3: boom'],
  );
});

test('a panel box says its size in whole cells, within sane bounds', () => {
  assert.deepEqual(panelCells(1200, 340, 8, 17), { cols: 150, rows: 20 });
  // A drag of a few pixels inside one cell is the same size: nothing is said.
  assert.deepEqual(panelCells(1203, 345, 8, 17), panelCells(1200, 340, 8, 17));
  assert.deepEqual(panelCells(20, 5, 8, 17), { cols: 10, rows: 2 });
  assert.deepEqual(panelCells(99999, 99999, 8, 17), { cols: 1000, rows: 500 });
  assert.deepEqual(panelCells(NaN, -4, 0, 0), { cols: 10, rows: 2 });
  // *(step 13)* A width a hair short of whole cells (subpixel rounding of
  // a cell measured over 100 characters) still counts them.
  assert.deepEqual(panelCells(7.324 * 132 - 0.004, 340, 7.324, 17), { cols: 132, rows: 20 });
  assert.deepEqual(panelCells(7.324 * 132 - 0.5, 340, 7.324, 17).cols, 131);
});

test('ansi output is drawn from the daemon’s styled rows, colours checked', () => {
  const runs = [
    [['red', 1], [' plain'], ['完成', null, '#0102ff', 65]],
    [],
    [['x', 300, 'url(evil)', 999], ['y', '#12345g', -1, 'bold'], ['z', 1.5, '#ABCDEF']],
  ];
  const lines = panelLines(view('ansi', 'ignored when runs are there', { runs }));
  assert.deepEqual(
    lines.map((line) => line.text),
    ['red plain完成', '', 'xyz'],
  );
  assert.deepEqual(lines[0].runs[0], { text: 'red', fg: 1, bg: null, flags: 0 });
  assert.deepEqual(lines[0].runs[2], { text: '完成', fg: null, bg: '#0102ff', flags: 65 });
  // Nothing that is not a palette index or #rrggbb survives as a colour;
  // flags are the seven known bits.
  assert.deepEqual(lines[2].runs[0], { text: 'x', fg: null, bg: null, flags: 999 & 127 });
  assert.deepEqual(lines[2].runs[1], { text: 'y', fg: null, bg: null, flags: 0 });
  assert.deepEqual(lines[2].runs[2], { text: 'z', fg: null, bg: '#abcdef', flags: 0 });
  assert.equal(safeColor('red'), null);
  assert.equal(safeColor('#fff'), null);
  assert.equal(safeColor(255), 255);
  assert.equal(safeColor(256), null);
  assert.equal(safeRun('not a run'), null);
  assert.equal(safeRun(['a\x1b[31mb\x07']).text, 'a[31mb');
  // An older daemon sends no runs: the text, its escapes removed.
  assert.deepEqual(panelLines(view('ansi', '\x1b[31mred\x1b[0m')).map((line) => line.text), ['red']);
});

// ---------------------------------------------------------------- a DOM

/** Just enough of a DOM to draw a panel: elements, text nodes, attributes. */
function fakeDocument() {
  const made = [];
  class Node {
    constructor(tag) {
      this.tagName = tag;
      this.children = [];
      this.attributes = {};
      this.dataset = {};
      this.className = '';
      this.listeners = {};
      this.style = {};
    }
    append(...nodes) {
      this.children.push(...nodes);
    }
    setAttribute(name, value) {
      this.attributes[name] = value;
    }
    addEventListener(name, handler) {
      this.listeners[name] = handler;
    }
    set textContent(value) {
      this.children = [{ text: String(value) }];
    }
    get textContent() {
      return this.children.map((child) => (child.text != null ? child.text : child.textContent)).join('');
    }
    set innerHTML(_value) {
      throw new Error('innerHTML was set');
    }
  }
  return {
    made,
    createElement(tag) {
      const node = new Node(tag);
      made.push(node);
      return node;
    },
    createTextNode(text) {
      return { text: String(text) };
    },
  };
}

test("a mod's output is inserted as text, never as markup", async () => {
  const fake = fakeDocument();
  globalThis.document = fake;
  try {
    const { modPanel } = await import('./panels.js');
    const hostile = '<img src=x onerror=alert(1)><script>alert(2)</script>\x1b]8;;javascript:alert(3)\x07link';
    for (const render of ['text', 'markdown', 'ansi', 'json']) {
      fake.made.length = 0;
      const views = new Map([[panelKey('ws-1', 'evil/out'), view(render, hostile, { title: '<b>title</b>' })]]);
      const ctx = {
        data: { daemon: 'up', workspaces: [{ id: 'ws-1', name: 'team', dir: 'D', agents: [] }], here: {}, extra: {} },
        ui: { sel: { kind: 'ws', ws: 'ws-1' } },
        app: { modViews: views, live: true, refreshModPanel() {} },
      };
      const panel = modPanel(ctx, 'evil/out');
      const tags = fake.made.map((node) => node.tagName);
      assert.ok(tags.every((tag) => tag === 'div' || tag === 'span'), `${render}: ${tags}`);
      const text = panel.body.textContent + panel.title.map((part) => part.textContent).join('');
      if (render !== 'json') assert.ok(text.includes('<script>alert(2)</script>'), `${render}: ${text}`);
      assert.ok(text.includes('<b>title</b>'), 'the title too is text');
      assert.ok(!text.includes('\x1b'), `${render}: an escape reached the page`);
      for (const node of fake.made) {
        for (const name of Object.keys(node.attributes)) assert.ok(!/^on/i.test(name), `${render}: attribute ${name}`);
      }
    }
  } finally {
    delete globalThis.document;
  }
});

test("an ansi panel's colours are drawn with fixed classes and checked values only", async () => {
  const fake = fakeDocument();
  globalThis.document = fake;
  try {
    const { modPanel } = await import('./panels.js');
    // What a hostile daemon answer (or a bug) could put in the runs: markup
    // as text, colours that are style strings, a class-name-like index.
    const runs = [
      [
        ['<script>alert(1)</script>', 1, null, 1],
        ['<img src=x onerror=alert(2)>', 'red;background:url(javascript:alert(3))', '#00ff00"><b>', 16],
        ['ok', 196, '#0A0B0C', 8],
        ['x', '1 f2', -3],
      ],
    ];
    const views = new Map([[panelKey('ws-1', 'evil/out'), view('ansi', '\x1b[31mignored', { runs })]]);
    const ctx = {
      data: { daemon: 'up', workspaces: [{ id: 'ws-1', name: 'team', dir: 'D', agents: [] }], here: {}, extra: {} },
      ui: { sel: { kind: 'ws', ws: 'ws-1' } },
      app: { modViews: views, live: true, refreshModPanel() {} },
    };
    const panel = modPanel(ctx, 'evil/out');
    const text = panel.body.textContent;
    assert.ok(text.includes('<script>alert(1)</script>'), text);
    assert.ok(text.includes('<img src=x onerror=alert(2)>'), text);
    assert.ok(fake.made.every((node) => node.tagName === 'div' || node.tagName === 'span'));
    const known = /^(f|b)([0-9]|1[0-5])$|^(fg-inv|bg-inv|t-b|t-d|t-i|t-u|t-s)$/;
    for (const node of fake.made) {
      for (const cls of node.className.split(' ').filter(Boolean)) {
        assert.ok(known.test(cls) || /^(list|mod-|title|meta|kb|dim|err|warn)/.test(cls), `class ${cls}`);
      }
      for (const [name, value] of Object.entries(node.style)) {
        assert.ok(['color', 'backgroundColor'].includes(name), `style ${name}`);
        assert.match(String(value), /^#[0-9a-f]{6}$/i, `${name}: ${value}`);
      }
    }
    const spans = fake.made.filter((node) => node.tagName === 'span' && node.textContent === 'ok');
    assert.equal(spans.length, 1);
    assert.equal(spans[0].style.color, '#ff0000', 'index 196 is the 256-colour cube');
    assert.equal(spans[0].style.backgroundColor, '#0a0b0c');
    assert.equal(spans[0].className, 't-u');
    const red = fake.made.find((node) => node.tagName === 'span' && node.textContent.startsWith('<script>'));
    assert.equal(red.className, 'f9 t-b', 'bold brightens a named colour, as in a terminal');
  } finally {
    delete globalThis.document;
  }
});

test('a layout naming a mod that is not installed gets a clear placeholder', async () => {
  const fake = fakeDocument();
  globalThis.document = fake;
  try {
    const { modPanel } = await import('./panels.js');
    const views = new Map([[panelKey('ws-1', 'ghost/p'), { mod: 'ghost', panel: 'p', title: 'p', problem: "mod 'ghost' is not installed for this workspace or for you" }]]);
    const ctx = {
      data: { daemon: 'up', workspaces: [{ id: 'ws-1', name: 'team', dir: 'D', agents: [] }], here: {}, extra: {} },
      ui: { sel: { kind: 'ws', ws: 'ws-1' } },
      app: { modViews: views, live: true, refreshModPanel() {} },
    };
    const panel = modPanel(ctx, 'ghost/p');
    const text = panel.body.textContent;
    assert.ok(text.includes("not run: mod 'ghost' is not installed"), text);
    assert.ok(text.includes('pondlet mod install'), text);
    assert.deepEqual(panel.top, [], 'no refresh for a panel that cannot run');
    // Before the daemon answers: asking, not broken.
    const asking = modPanel({ ...ctx, app: { modViews: new Map(), live: true } }, 'ghost/p');
    assert.ok(asking.body.textContent.includes('asking the daemon'));
  } finally {
    delete globalThis.document;
  }
});
