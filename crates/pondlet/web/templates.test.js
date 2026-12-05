// *(step 10)* The page can lay out every official template (the
// repository's `layouts/` folder): every tab at a wide and a 360 px window,
// every panel a kind the page draws or a mod's `<mod>/<panel>`, and a mod
// panel whose mod is not installed falls back to the clear placeholder.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { panes, plan } from './layout.js';

const folder = new URL('../../../layouts/', import.meta.url);
const templates = readdirSync(folder)
  .filter((name) => name.endsWith('.json'))
  .sort()
  .map((name) => [name, JSON.parse(readFileSync(new URL(name, folder), 'utf8'))]);

// The manifest's rule (pondlet-core `is_mod_id` / `is_entry_id`): no `_`.
const MOD = /^[a-z0-9][a-z0-9-]{1,39}\/[a-z0-9][a-z0-9-]{0,39}$/;

/** Just enough of a DOM to draw a panel: elements and text nodes. */
function fakeDocument() {
  class Node {
    constructor(tag) {
      this.tagName = tag;
      this.children = [];
      this.attributes = {};
      this.dataset = {};
      this.className = '';
    }
    append(...nodes) {
      this.children.push(...nodes);
    }
    setAttribute(name, value) {
      this.attributes[name] = value;
    }
    addEventListener() {}
    set textContent(value) {
      this.children = [{ text: String(value) }];
    }
    get textContent() {
      return this.children.map((child) => (child.text != null ? child.text : child.textContent)).join('');
    }
  }
  return {
    createElement: (tag) => new Node(tag),
    createTextNode: (text) => ({ text: String(text) }),
  };
}

const inbox = () => ({ undelivered: 0, unconfirmed: 0, total: 0, messages: [] });
const agent = (name, parent) => ({
  name,
  parent,
  privileged: !parent,
  running: true,
  pid: 4000,
  state: 'idle',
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
});

function data() {
  return {
    daemon: 'up',
    here: { dir: 'C:\\work\\team', name: 'team', team: true },
    now: 60000,
    log: [],
    workspaces: [
      {
        id: 'ws-1',
        name: 'team',
        dir: 'C:\\work\\team',
        root: 'lead',
        state: 'idle',
        agents: [agent('lead', null), agent('developer', 'lead'), agent('reviewer', 'lead')],
      },
    ],
    extra: { 'ws-1': { workflows: [], channels: [], run: null, reports: [], board: { markdown: '' } } },
  };
}

test('there are official templates, each with a description', () => {
  assert.ok(templates.length >= 4, `${templates.length}`);
  for (const [name, layout] of templates) {
    assert.equal(`${layout.id}.json`, name);
    assert.ok(layout.description, `${name}: say what it is for`);
  }
});

test('every tab of every template lays out wide and at 360 px', () => {
  for (const [name, layout] of templates) {
    for (const tab of layout.tabs) {
      const count = panes(tab.root).length;
      for (const [width, height] of [
        [1600, 900],
        [360, 640],
      ]) {
        const laid = plan(tab.root, width, height, 8);
        assert.equal(laid.panes.length, count, `${name}/${tab.id} at ${width}`);
        for (const pane of laid.panes) {
          assert.ok(pane.w > 0 && pane.h > 0, `${name}/${tab.id} at ${width}: an empty pane`);
          assert.ok(pane.x >= 0 && pane.x + pane.w <= width, `${name}/${tab.id} at ${width}: off the page`);
        }
      }
    }
  }
});

test('every panel is one the page draws; a missing mod gets the placeholder', async () => {
  globalThis.document = fakeDocument();
  try {
    const { KINDS, PANELS, modPanel } = await import('./panels.js');
    const { panelKey } = await import('./modpanel.js');
    let mods = 0;
    for (const [name, layout] of templates) {
      for (const tab of layout.tabs) {
        for (const pane of panes(tab.root)) {
          for (const ref of pane.panels) {
            const at = `${name}/${tab.id}: ${ref.panel}`;
            const ui = { sel: { kind: 'agent', ws: 'ws-1', agent: 'developer' }, tab: 0, focus: 0, panePanel: {} };
            if (KINDS.includes(ref.panel)) {
              const ctx = { data: data(), ui, app: { modViews: new Map(), live: true }, pane: 0 };
              const panel = ref.panel === 'terminal' ? PANELS.terminal(ctx, ref.params) : PANELS[ref.panel](ctx);
              assert.ok(panel && panel.title, at);
              if (ref.panel === 'terminal') {
                // @root and @selected both find their agent in this team.
                assert.ok(panel.terminal, `${at} (${JSON.stringify(ref.params)}): no agent`);
              }
              continue;
            }
            assert.match(ref.panel, MOD, `${at}: neither a panel kind nor <mod>/<panel>`);
            mods += 1;
            // Not installed: the daemon's reason (its own words) and how to
            // install one.
            const views = new Map([[panelKey('ws-1', ref.panel), { problem: `no mod '${ref.panel.split('/')[0]}' is installed` }]]);
            const panel = modPanel({ data: data(), ui, app: { modViews: views, live: true, refreshModPanel() {} } }, ref.panel);
            const text = panel.body.textContent;
            assert.ok(text.includes(`not run: no mod '${ref.panel.split('/')[0]}' is installed`), `${at}: ${text}`);
            assert.ok(text.includes('pondlet mod install'), `${at}: ${text}`);
            assert.deepEqual(panel.top, [], `${at}: no refresh for a panel that cannot run`);
          }
        }
      }
    }
    assert.ok(mods > 0, 'one template shows mod panels');
  } finally {
    delete globalThis.document;
  }
});

test('@root in a team without a top agent says so', async () => {
  globalThis.document = fakeDocument();
  try {
    const { PANELS } = await import('./panels.js');
    const flat = data();
    flat.workspaces[0].root = null;
    const ui = { sel: { kind: 'ws', ws: 'ws-1' }, tab: 0, focus: 0, panePanel: {} };
    const panel = PANELS.terminal({ data: flat, ui, app: {}, pane: 0 }, { agent: '@root' });
    assert.equal(panel.terminal, undefined);
    assert.ok(panel.body.textContent.includes('team has no top agent'), panel.body.textContent);
  } finally {
    delete globalThis.document;
  }
});
