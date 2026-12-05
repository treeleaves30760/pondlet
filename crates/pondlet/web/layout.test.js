import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { drag, gapFor, idFrom, isLayoutId, panes, pickLayout, plan, shares, wholePercents, withSizes, WIDE_COLUMNS, GAP, STACK_MIN, STACK_MIN_TERMINAL, STACK_TALL } from './layout.js';

const builtIn = (name) =>
  JSON.parse(readFileSync(new URL(`../src/layouts/${name}.json`, import.meta.url), 'utf8'));

test('panes come in reading order', () => {
  const overview = builtIn('overview');
  assert.deepEqual(
    panes(overview.tabs[0].root).map((pane) => pane.panels.map((panel) => panel.panel).join('+')),
    ['tree', 'terminal', 'inbox+board'],
  );
});

test('shares: given sizes, overrides, or equal', () => {
  assert.deepEqual(shares({ children: [1, 2], sizes: [38, 62] }), [38, 62]);
  assert.deepEqual(shares({ children: [1, 2], sizes: [] }), [50, 50]);
  assert.deepEqual(shares({ children: [1, 2], sizes: [1, 3] }), [25, 75]);
  assert.deepEqual(shares({ children: [1, 2], sizes: [50, 50] }, [30, 70]), [30, 70]);
});

test('wide: the overview tab laid out as written, the tree clamped to 42-84 columns', () => {
  const root = builtIn('overview').tabs[0].root;
  const laid = plan(root, 1400, 800, 8);
  assert.equal(laid.wide, true);
  assert.equal(laid.panes.length, 3);
  const [tree, terminal, inbox] = laid.panes;
  // 38% of 1400 is 532: inside 42*8=336 .. min(84*8, 700)=672.
  assert.ok(Math.abs(tree.w - Math.round((1400 - GAP) * 0.38)) <= 2, `${tree.w}`);
  assert.equal(tree.h, 800);
  assert.equal(terminal.x, tree.w + GAP);
  assert.equal(terminal.x + terminal.w, 1400);
  assert.equal(inbox.y, terminal.h + GAP);
  assert.equal(inbox.y + inbox.h, 800);
  // One gutter in each split.
  assert.deepEqual(laid.gutters.map((gutter) => [gutter.path, gutter.dir]), [['r', 'row'], ['r.1', 'column']]);
});

test('a tree is never wider than half the row nor narrower than 42 columns', () => {
  const root = {
    type: 'split',
    dir: 'row',
    sizes: [90, 10],
    children: [
      { type: 'pane', panels: [{ panel: 'tree' }] },
      { type: 'pane', panels: [{ panel: 'log' }] },
    ],
  };
  const wide = plan(root, 2000, 600, 8);
  assert.ok(wide.panes[0].w <= 84 * 8 + 1, `${wide.panes[0].w}`);
  root.sizes = [5, 95];
  const narrow = plan(root, 1000, 600, 8);
  assert.ok(narrow.panes[0].w >= 42 * 8 - 1, `${narrow.panes[0].w}`);
  // A dragged split keeps what the person chose.
  const dragged = plan(root, 1000, 600, 8, { r: [20, 80] });
  assert.ok(Math.abs(dragged.panes[0].w - (1000 - GAP) * 0.2) <= 1);
});

test('narrow: every pane stacked full width, the body scrolls, terminals taller', () => {
  const root = builtIn('wall').tabs[0].root;
  const width = (WIDE_COLUMNS - 1) * 8;
  const laid = plan(root, width, 600, 8);
  assert.equal(laid.wide, false);
  assert.equal(laid.panes.length, 4);
  for (const pane of laid.panes) {
    assert.equal(pane.x, 0);
    assert.equal(pane.w, width);
    assert.ok(pane.h >= 320);
  }
  for (let index = 1; index < 4; index += 1) {
    assert.equal(laid.panes[index].y, laid.panes[index - 1].y + laid.panes[index - 1].h + GAP);
  }
  assert.ok(laid.height > 600);
  assert.equal(laid.gutters.length, 0);
  // 360 px wide works too.
  assert.equal(plan(root, 360, 640, 8).panes.length, 4);
});

test('dragging trades share between the two neighbours, never below 8%', () => {
  assert.deepEqual(drag([50, 50], 0, 100, 1000), [60, 40]);
  assert.deepEqual(drag([50, 50], 0, -1000, 1000), [8, 92]);
  assert.deepEqual(drag([30, 30, 40], 1, 50, 500), [30, 40, 30]);
  assert.deepEqual(drag([50, 50], 1, 10, 100), [50, 50], 'no neighbour after the last');
});

test('save as writes the dragged sizes as whole percents, and nothing else changes', () => {
  const overview = builtIn('overview');
  overview.from = 'built-in';
  const saved = withSizes(overview, [{ r: [30.4, 69.6], 'r.1': [70, 30] }], 'mine', 'Mine');
  assert.equal(saved.id, 'mine');
  assert.equal(saved.name, 'Mine');
  assert.equal(saved.from, undefined);
  assert.deepEqual(saved.tabs[0].root.sizes, [30, 70]);
  assert.deepEqual(saved.tabs[0].root.children[1].sizes, [70, 30]);
  assert.deepEqual(saved.tabs[1], overview.tabs[1]);
  assert.deepEqual(wholePercents([33.3, 33.3, 33.4]), [33, 33, 34]);
});

test('layout ids', () => {
  assert.ok(isLayoutId('my-wall'));
  assert.ok(!isLayoutId('-x'));
  assert.ok(!isLayoutId('My'));
  assert.equal(idFrom('My Wall (mine)'), 'my-wall-mine');
});

test('a layout list read again keeps the tab’s own layout, and falls back when it is gone', () => {
  const ids = (list) => list.map((id) => ({ id, name: id.toUpperCase(), tabs: [] }));
  // `layout apply dashboard` elsewhere added one: the tab keeps `pair`, and
  // the cycle now has `dashboard`.
  const before = ids(['overview', 'runs', 'wall', 'pair']);
  const after = ids(['overview', 'runs', 'wall', 'dashboard', 'pair']);
  let picked = pickLayout(after, { wanted: 'pair', current: 'pair', active: 'dashboard' });
  assert.equal(picked.layout.id, 'pair');
  assert.equal(picked.gone, null);
  assert.ok(after.some((layout) => layout.id === 'dashboard') && !before.some((layout) => layout.id === 'dashboard'));
  // Showing a layout nobody chose for this tab: still kept (the active one
  // changing elsewhere does not move it).
  picked = pickLayout(after, { wanted: null, current: 'wall', active: 'dashboard' });
  assert.equal(picked.layout.id, 'wall');
  // `layout rm pair` while the tab shows it: the active one, and said.
  picked = pickLayout(ids(['overview', 'runs', 'wall']), { wanted: 'pair', current: 'pair', active: 'overview' });
  assert.equal(picked.layout.id, 'overview');
  assert.equal(picked.gone, 'pair');
  // The active one gone too: the first.
  picked = pickLayout(ids(['runs', 'wall']), { wanted: 'pair', current: 'pair', active: 'pair' });
  assert.equal(picked.layout.id, 'runs');
  // The first read: nothing shown yet, nothing gone.
  picked = pickLayout(ids(['overview', 'runs']), { wanted: null, current: null, active: 'runs' });
  assert.deepEqual([picked.layout.id, picked.gone], ['runs', null]);
});

test('a template tried in a tab is kept, and one of the user’s with its id wins', () => {
  const ids = (list, from) => list.map((id) => ({ id, name: id, from, tabs: [] }));
  const templates = ids(['focus', 'pair', 'review', 'dashboard'], 'template');
  // Tried (chosen in the chooser), not copied: kept across a list read again.
  let picked = pickLayout(ids(['overview', 'runs', 'wall'], 'built-in'), { wanted: 'pair', current: 'pair', active: 'overview', templates });
  assert.deepEqual([picked.layout.id, picked.layout.from, picked.gone], ['pair', 'template', null]);
  // Added to the user's layouts ("add to my layouts", or `layout apply`): the user's copy.
  picked = pickLayout([...ids(['overview', 'runs', 'wall'], 'built-in'), ...ids(['pair'], 'user')], { wanted: 'pair', current: 'pair', active: 'pair', templates });
  assert.equal(picked.layout.from, 'user');
  // A template is never the active one by itself.
  picked = pickLayout(ids(['overview', 'runs'], 'built-in'), { wanted: null, current: null, active: 'focus', templates });
  assert.equal(picked.layout.id, 'overview');
});

test('(step 13) stacked: when the boxes fit the height they share it exactly, none below its least', () => {
  const root = builtIn('overview').tabs[0].root; // tree, terminal, inbox/board
  const laid = plan(root, 700, 1000, 8);
  assert.equal(laid.wide, false);
  const [tree, terminal, inbox] = laid.panes;
  assert.ok(tree.h >= STACK_MIN && inbox.h >= STACK_MIN && terminal.h >= STACK_MIN_TERMINAL);
  assert.equal(terminal.h - tree.h, STACK_MIN_TERMINAL - STACK_MIN, 'the rest is shared equally');
  const bottom = inbox.y + inbox.h;
  assert.ok(bottom <= 1000 && bottom >= 1000 - 3, `nothing to scroll: ${bottom}`);
  assert.equal(laid.height, 1000);
});

test('(step 13) stacked: when they do not fit, each takes most of the window, one at a time', () => {
  const root = builtIn('overview').tabs[0].root;
  const laid = plan(root, 360, 600, 8);
  for (const pane of laid.panes) assert.equal(pane.h, Math.floor(600 * STACK_TALL));
  assert.ok(laid.height > 600, 'the body scrolls');
  // A box's least still wins over a short window.
  for (const pane of plan(root, 360, 300, 8).panes) assert.ok(pane.h >= STACK_MIN);
});

test('(step 13) the gap grows with the root size, whole px, never below GAP', () => {
  assert.equal(gapFor(13.5), GAP);
  assert.equal(gapFor(13), GAP);
  assert.equal(gapFor(17), 10);
  assert.equal(gapFor(0), GAP);
  const root = builtIn('overview').tabs[0].root;
  const laid = plan(root, 2000, 900, 10, {}, 10);
  assert.ok(laid.gutters.every((gutter) => (gutter.dir === 'row' ? gutter.w : gutter.h) === 10));
  const [tree, terminal] = laid.panes;
  assert.equal(terminal.x, tree.x + tree.w + 10);
});
