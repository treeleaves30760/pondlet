// The page (design 6.6): the TUI's twin in a browser. It speaks the IPC
// protocol over one WebSocket (proto.js), learns of every change by push
// (the same topics as the TUI) and refetches exactly what an event names;
// it never polls. Layouts are the TUI's files (layout.js); panels say what
// the TUI's say (panels.js); keys do what the TUI's do (model.js).

import { h, keyButton, swap, t } from './dom.js';
import * as dialogs from './dialogs.js';
import { GAP, drag, gapFor, plan, shares, withSizes, nodeAt, pickLayout } from './layout.js';
import { chunks, encodeKey, isLeaveKey, pageKey, pasteBytes, toBase64 } from './keys.js';
import { act, agentOf, counts, doneText, errorText, extraOf, hint, rows, selOf, selRow, terminalTarget, wsOf } from './model.js';
import { Connection, RequestError } from './proto.js';
import { actionArgs, applicableActions, boundAction, noActionsText, panelCells, panelKey, ranText } from './modpanel.js';
import { KINDS, PANELS, modPanel, panelTitle } from './panels.js';
import { TermView, applyFrame, fitSize, maxScaleFor, newScreen, termLayout, termRoom } from './term.js';
import { STATE_ORDER, clock, isConductor, plural, stateLook, trailLine } from './words.js';

const FLASH_MS = 6000;
const LOG_LINES = 500;
const STORE = 'pondlet.page';

const $ = (id) => document.getElementById(id);

function remembered() {
  try {
    return JSON.parse(sessionStorage.getItem(STORE)) || {};
  } catch {
    return {};
  }
}

const app = {
  data: {
    daemon: 'up',
    pid: null,
    here: { dir: '', name: '', team: false },
    workspaces: [],
    extra: {},
    log: [],
    now: Date.now(),
  },
  ui: { sel: null, tab: 0, focus: 0, panePanel: {}, reportsView: false },
  layouts: [],
  templates: [],
  layout: null,
  activeId: null,
  layoutErrors: [],
  sizes: remembered().sizes || {},
  wantedLayout: remembered().layout || null,
  machine: { state: 'connecting' },
  staleSince: null,
  flashState: null,
  screens: new Map(),
  // *(merge, mods)* Each mod panel on screen: its stream, and its last view.
  modStreams: new Map(),
  modViews: new Map(),
  views: new Map(),
  // *(step 12)* The user's key bindings for mod actions (`mod-list`'s `keys`).
  modKeys: {},
  attached: null,
  typing: null,
  fetching: new Map(),
  cell: null,
  colPx: 8,
  gap: GAP,
};

// ------------------------------------------------------------- the wire

// Whether the page is connected now (panels read it to say so).
Object.defineProperty(app, 'live', { get: () => conn.live });

const conn = new Connection({
  url: `ws://${location.host}/ws`,
  onState: (machine) => {
    const wasLive = app.machine.state === 'live';
    app.machine = machine;
    if (machine.state !== 'live' && wasLive) {
      app.staleSince = Date.now();
      // Streams died with the socket; they are opened again when live.
      app.screens.clear();
      app.modStreams.clear();
      app.logStream = null;
    }
    if (machine.state === 'live') app.staleSince = null;
    schedule();
  },
  onLive: () => {
    loadAll().catch((error) => app.flash('error', describe(error)));
  },
  fetchSession: async () => {
    const response = await fetch('/session', { cache: 'no-store', credentials: 'same-origin' });
    return response.status;
  },
});

function describe(error) {
  if (error instanceof RequestError) return errorText(error.body);
  return String(error && error.message ? error.message : error);
}

async function loadAll() {
  const status = await conn.request('page-status');
  if (status.here) app.data.here = status.here;
  app.data.pid = conn.server ? conn.server.pid : null;
  await loadLayouts();
  await fetchWorkspaces();
  await Promise.all(app.data.workspaces.map((ws) => fetchAllOf(ws)));
  await conn.stream('subscribe', { topics: ['agents', 'workspaces', 'board', 'reports', 'runs'] }, onEvent);
  app.data.log = [];
  app.logStream = await conn.stream('follow-log', undefined, (frame) => {
    if (frame.t !== 'log') return;
    app.data.log.push(frame.line);
    if (app.data.log.length > LOG_LINES) app.data.log.splice(0, app.data.log.length - LOG_LINES);
    schedule();
  });
  schedule();
}

async function loadLayouts() {
  const data = await conn.request('layouts', { dir: app.data.here.dir || null });
  app.layouts = data.layouts;
  // *(step 12)* The official templates: offered apart in the chooser.
  app.templates = data.templates || [];
  app.activeId = data.active;
  app.layoutErrors = data.errors || [];
  const current = app.layout ? app.layout.id : null;
  const { layout, gone } = pickLayout(app.layouts, { wanted: app.wantedLayout, current, active: data.active, templates: app.templates });
  if (gone) {
    // Removed while this tab showed it: the active one, as on a reload.
    app.wantedLayout = null;
    app.ui.tab = 0;
    app.ui.focus = 0;
    app.ui.panePanel = {};
    remember();
    app.flash('info', `layout ${gone} was removed; showing ${layout.id} - ${layout.name}`);
  }
  // The same layout read again keeps its place; only its object is new.
  app.layout = layout;
  if (app.ui.tab >= app.layout.tabs.length) app.ui.tab = 0;
}

async function fetchWorkspaces() {
  const data = await conn.request('ls', { all: true });
  const before = new Set(app.data.workspaces.map((ws) => ws.id));
  app.data.workspaces = data.workspaces;
  const ids = new Set(data.workspaces.map((ws) => ws.id));
  for (const id of Object.keys(app.data.extra)) if (!ids.has(id)) delete app.data.extra[id];
  // A workspace that just came up: everything about it.
  await Promise.all(data.workspaces.filter((ws) => !before.has(ws.id)).map((ws) => fetchAllOf(ws)));
  schedule();
}

function extra(id) {
  if (!app.data.extra[id]) app.data.extra[id] = {};
  return app.data.extra[id];
}

async function fetchAllOf(ws) {
  await Promise.all([fetchTeam(ws), fetchRuns(ws), fetchReports(ws), fetchBoard(ws), fetchMods(ws)]);
}

/** *(step 12)* The mods installed for a workspace, and the user's key bindings for their actions. */
async function fetchMods(ws) {
  const data = await conn.request('mod-list', { dir: ws.dir }).catch(() => null);
  if (!data) return;
  extra(ws.id).mods = data.mods;
  app.modKeys = data.keys || {};
}

async function fetchTeam(ws) {
  const team = await conn.request('team', { dir: ws.dir }).catch(() => null);
  if (!team) return;
  extra(ws.id).workflows = team.workflows.map((workflow) => workflow.name);
  extra(ws.id).channels = team.channels.map((channel) => channel.name);
}

async function fetchRuns(ws) {
  try {
    const log = await conn.request('run-log', { dir: ws.dir });
    extra(ws.id).run = log.run;
    extra(ws.id).trail = log.records.map(trailLine);
  } catch (error) {
    if (!(error instanceof RequestError) || error.body.code === 'io') throw error;
    extra(ws.id).run = null;
    extra(ws.id).trail = [];
  }
}

async function fetchReports(ws) {
  const data = await conn.request('reports', { dir: ws.dir }).catch(() => ({ reports: [] }));
  extra(ws.id).reports = data.reports;
}

async function fetchBoard(ws) {
  const data = await conn.request('board-show', { dir: ws.dir }).catch(() => null);
  extra(ws.id).board = data;
}

/** An event says "refetch": exactly that topic of that workspace, once at a time. */
function onEvent(frame) {
  if (frame.t !== 'event') return;
  const ws = frame.workspace && app.data.workspaces.find((view) => view.id === frame.workspace);
  switch (frame.topic) {
    case 'agents':
      refetch('ls', fetchWorkspaces);
      break;
    case 'workspaces':
      refetch('ls', fetchWorkspaces);
      // *(step 12)* What `mod install`, `update`, `remove` and `events`
      // announce (`mod-reload`): the mods and their actions.
      refetch('mods', () => Promise.all(app.data.workspaces.map((view) => fetchMods(view))));
      // Also what `layout import`, `rm` and `apply` (of a template) and a
      // save from another page announce: the list of layouts changed.
      refetch('layouts', async () => {
        await loadLayouts();
        schedule();
      });
      break;
    case 'board':
      if (ws) refetch(`board/${ws.id}`, () => fetchBoard(ws));
      break;
    case 'reports':
      if (ws) refetch(`reports/${ws.id}`, () => fetchReports(ws));
      break;
    case 'runs':
      if (ws) refetch(`runs/${ws.id}`, () => fetchRuns(ws));
      break;
    default:
      break;
  }
}

/** One fetch per key in flight; an event meanwhile fetches once more after it. */
function refetch(key, fetcher) {
  const state = app.fetching.get(key);
  if (state) {
    state.again = true;
    return;
  }
  const entry = { again: false };
  app.fetching.set(key, entry);
  const run = async () => {
    try {
      await fetcher();
    } catch {
      // The connection went: loadAll fetches everything when it is back.
    }
    if (entry.again && conn.live) {
      entry.again = false;
      await run();
      return;
    }
    app.fetching.delete(key);
    schedule();
  };
  run();
}

// ------------------------------------------------------------- actions

app.flash = (kind, text) => {
  app.flashState = { kind, text, at: Date.now() };
  $('live').textContent = text;
  clearTimeout(app.flashTimer);
  app.flashTimer = setTimeout(() => {
    app.flashState = null;
    schedule();
  }, FLASH_MS);
  schedule();
};

/** Carries out one request an action asked for, and says how it went. */
app.job = async (job) => {
  if (!conn.live) {
    app.flash('error', 'not connected to the daemon - wait for it to reconnect');
    return;
  }
  try {
    const data = await conn.request(job.op, job.args);
    app.flash(job.op === 'stop' ? 'info' : 'done', doneText(job.op, data));
    if (job.op === 'init') {
      const status = await conn.request('page-status');
      if (status.here) app.data.here = status.here;
    }
  } catch (error) {
    app.flash('error', describe(error));
  }
  schedule();
};

function blockedWhileStale() {
  if (conn.live) return false;
  app.flash('error', 'not connected to the daemon - nothing can be done until it reconnects');
  return true;
}

/** A key the TUI has, pressed (or its button clicked). */
app.press = (key) => {
  switch (key) {
    case '?':
      dialogs.help(app);
      return;
    case 'L':
      nextLayout();
      return;
    case 'v':
      app.ui.reportsView = !app.ui.reportsView;
      schedule();
      return;
    case 'w':
      nextPanel();
      return;
    case 'esc':
      app.flashState = null;
      schedule();
      return;
    default:
      break;
  }
  if (/^[1-9]$/.test(key)) {
    const tab = Number(key) - 1;
    if (app.layout && tab < app.layout.tabs.length) {
      app.ui.tab = tab;
      app.ui.focus = 0;
      remember();
      schedule();
    }
    return;
  }
  if (['up', 'down', 'k', 'j', 'pageup', 'pagedown', 'home', 'end', 'g', 'G'].includes(key)) {
    move(key);
    return;
  }
  // *(step 12)* `M`: the mod actions for the selection; a key the user
  // bound in `mods/keys.toml`: its action.
  if (key === 'M') {
    if (blockedWhileStale()) return;
    openModActions();
    return;
  }
  const bound = boundAction(app.modKeys, key, modActionsHere());
  if (bound) {
    if (blockedWhileStale()) return;
    if (bound.notHere) app.flash('info', `${bound.notHere} does not apply here`);
    else app.runModAction(bound);
    return;
  }
  // *(merge, mods)* `r` in a focused mod panel refreshes it, as in the TUI.
  const focusedKind = panelOf(app.ui.focus).panel;
  if (key === 'r' && focusedKind && !KINDS.includes(focusedKind)) {
    app.refreshModPanel(wsOf(app.data, app.ui), focusedKind);
    return;
  }
  if (blockedWhileStale()) return;
  const outcome = act({ ...app.data, now: Date.now() }, app.ui, key);
  if (outcome.flash) app.flash(outcome.flash.kind, outcome.flash.text);
  if (outcome.attach) attach(outcome.attach);
  if (outcome.dialog) {
    if (outcome.dialog.kind === 'confirm') dialogs.confirm(app, outcome.dialog);
    else dialogs.input(app, outcome.dialog);
  }
  for (const job of outcome.jobs || []) app.job(job);
};

/** *(step 12)* The mod actions that apply to the selection, as the TUI's `M` finds them. */
function modActionsHere() {
  const ws = wsOf(app.data, app.ui);
  const picked = agentOf(app.data, app.ui);
  const more = extraOf(app.data, ws);
  return applicableActions({ ws, agent: picked ? picked.agent.name : null, hasRun: !!more.run, mods: more.mods });
}

function openModActions() {
  const ws = wsOf(app.data, app.ui);
  const items = modActionsHere();
  if (!items.length) {
    const installed = !!(extraOf(app.data, ws).mods || []).length;
    app.flash('info', noActionsText(ws, installed));
    return;
  }
  const picked = agentOf(app.data, app.ui);
  dialogs.modActions(app, `mod actions for ${picked ? picked.agent.name : ws.name}`, items);
}

/**
 * *(step 12)* Runs one mod action (`mod-run`, the user's request) and says
 * how it went as the TUI does: a flash while it runs, then its first line of
 * output, or why it failed. The TUI asks nothing first, so neither does this.
 */
app.runModAction = async (item) => {
  if (blockedWhileStale()) return;
  app.flash('info', `running ${item.mod}/${item.action}…`);
  try {
    const data = await conn.request('mod-run', actionArgs(item));
    const [ok, text] = ranText(data);
    app.flash(ok ? 'done' : 'error', text);
  } catch (error) {
    app.flash('error', describe(error));
  }
};

/** A button bound to one agent: select it, then the key. */
app.pressOn = (target, key) => {
  select({ kind: 'agent', ws: target.ws.id, agent: target.agent.name });
  app.press(key);
};

function select(sel) {
  const before = app.ui.sel;
  app.ui.sel = sel;
  const same = before && before.kind === sel.kind && before.ws === sel.ws && before.agent === sel.agent;
  // Selecting an agent is a person looking at it (design 5.2).
  if (!same && sel.kind === 'agent' && conn.live) {
    const ws = app.data.workspaces.find((view) => view.id === sel.ws);
    if (ws) conn.request('status', { dir: ws.dir, agent: sel.agent, seen: true }).catch(() => {});
  }
  schedule();
}

app.selectRow = (index) => {
  const all = rows(app.data);
  if (all[index]) select(selOf(app.data, all[index]));
  const tree = paneIndexOf('tree');
  if (tree >= 0) app.ui.focus = tree;
};

function paneIndexOf(kind) {
  const panes = currentPanes();
  return panes.findIndex((_, index) => panelOf(index).panel === kind);
}

function move(key) {
  const focusedKind = panelOf(app.ui.focus).panel;
  const tabHasTree = paneIndexOf('tree') >= 0;
  if (focusedKind === 'tree' || !tabHasTree) {
    const all = rows(app.data);
    if (!all.length) return;
    const at = selRow(app.data, app.ui, all);
    // *(step 13)* A page of rows as tall as they are drawn (they grow with the window).
    const tree = document.querySelector('.tree');
    const rowPx = tree?.querySelector('.tree-row')?.getBoundingClientRect().height || 26;
    const page = Math.max(1, Math.floor((tree?.clientHeight || 400) / rowPx) - 1);
    const delta = { up: -1, k: -1, down: 1, j: 1, pageup: -page, pagedown: page, home: -1e6, g: -1e6, end: 1e6, G: 1e6 }[key];
    const next = Math.max(0, Math.min(all.length - 1, at + delta));
    select(selOf(app.data, all[next]));
    return;
  }
  const body = document.querySelector(`.pane[data-index="${app.ui.focus}"] .box-body`);
  if (!body) return;
  const page = body.clientHeight - 40;
  const delta = { up: -40, k: -40, down: 40, j: 40, pageup: -page, pagedown: page, home: -1e9, g: -1e9, end: 1e9, G: 1e9 }[key];
  body.scrollBy({ top: delta, behavior: 'auto' });
}

function nextPanel() {
  const panes = currentPanes();
  const pane = panes[app.ui.focus];
  if (!pane || pane.panels.length < 2) return;
  const key = `${app.ui.tab}:${app.ui.focus}`;
  const current = panelIndex(app.ui.focus);
  app.ui.panePanel[key] = (current + 1) % pane.panels.length;
  schedule();
}

function nextLayout() {
  if (!app.layouts.length) return;
  const at = app.layouts.findIndex((layout) => layout.id === app.layout.id);
  const next = app.layouts[(at + 1) % app.layouts.length];
  app.useLayout(next.id);
  app.flash('info', `layout ${next.id} - ${next.name}`);
}

app.useLayout = (id) => {
  // A template is tried in this tab, as `pondlet tui --layout <template>`:
  // nothing is copied (one of the user's with that id wins).
  const layout = app.layouts.find((candidate) => candidate.id === id) || app.templates.find((candidate) => candidate.id === id);
  if (!layout) return;
  app.layout = layout;
  app.wantedLayout = id;
  app.ui.tab = 0;
  app.ui.focus = 0;
  app.ui.panePanel = {};
  remember();
  schedule();
};

/**
 * *(step 12)* "Add to my layouts": what `pondlet layout apply <template>`
 * does (`layout-apply`, the user's request) - the template copied into the
 * user's layouts and made active, so the TUI and every page have it too.
 */
app.addTemplate = async (id) => {
  if (blockedWhileStale()) return;
  try {
    const data = await conn.request('layout-apply', { id, dir: app.data.here.dir || null });
    await loadLayouts();
    app.useLayout(id);
    app.flash(
      'done',
      data.copied_template
        ? `added the template ${id} to your layouts; it is the active layout now`
        : `${id} is one of your layouts already; it is the active layout now`,
    );
  } catch (error) {
    app.flash('error', describe(error));
  }
};

app.saveLayout = async (id, name, force) => {
  const tabSizes = app.layout.tabs.map((_, tab) => (app.sizes[app.layout.id] || {})[tab] || {});
  const layout = withSizes(app.layout, tabSizes, id, name);
  try {
    await conn.request('layout-save', { layout, force });
  } catch (error) {
    return { error: describe(error) };
  }
  await loadLayouts();
  app.useLayout(id);
  app.flash('done', `saved layout ${id} to your layouts; this tab draws it now`);
  return {};
};

function remember() {
  try {
    sessionStorage.setItem(STORE, JSON.stringify({ layout: app.wantedLayout, sizes: app.sizes }));
  } catch {
    // Private mode: the tab forgets on reload, nothing more.
  }
}

// ------------------------------------------------------------ terminals

function screenKey(target) {
  return `${target.ws.id}/${target.agent.name}`;
}

/** Keeps exactly the screen streams that are on show. */
/**
 * *(merge, mods)* Keeps exactly the `mod-panel` streams of the mod panels
 * on show, watched as the TUI watches them: a panel nobody shows is not
 * looked at, so its `interval:N` does not run. The daemon pushes a view on
 * every refresh, interval and `mod-reload` (a mod installed, updated or
 * removed while the page is open); nothing here polls.
 */
function ensureModPanels(wanted) {
  if (!conn.live) return;
  for (const [key, entry] of app.modStreams) {
    if (!wanted.has(key)) {
      if (entry.stream) entry.stream.cancel();
      entry.cancelled = true;
      app.modStreams.delete(key);
    }
  }
  for (const [key, want] of wanted) {
    const open = app.modStreams.get(key);
    if (open) {
      // *(step 12)* Shown at another size: said on its stream (whole cells
      // only, so a drag says a new size per column, not per pixel; the
      // daemon waits for it to hold before it runs the panel again).
      if (open.cols !== want.cols || open.rows !== want.rows) {
        open.cols = want.cols;
        open.rows = want.rows;
        if (open.stream) open.stream.resize(want.cols, want.rows);
      }
      continue;
    }
    const entry = { stream: null, cancelled: false, cols: want.cols, rows: want.rows };
    app.modStreams.set(key, entry);
    const [mod, panel] = want.ref.split('/');
    const asked = { cols: want.cols, rows: want.rows };
    conn
      .stream('mod-panel', { dir: want.dir || null, mod, panel: panel || '', watch: true, ...asked }, (frame) => {
        if (frame.t !== 'panel') return;
        app.modViews.set(key, frame.panel);
        schedule();
      })
      .then((stream) => {
        app.modViews.set(key, stream.data);
        if (entry.cancelled) stream.cancel();
        else {
          entry.stream = stream;
          // Resized while it was being opened.
          if (entry.cols !== asked.cols || entry.rows !== asked.rows) stream.resize(entry.cols, entry.rows);
        }
        schedule();
      })
      .catch((error) => {
        app.modViews.set(key, { mod, panel, title: want.ref, problem: describe(error) });
        schedule();
      });
  }
}

/**
 * *(step 12)* One character cell of a mod panel's text (its own font, not a
 * terminal's). *(step 13)* Measured inside the panel's own output, over 100
 * characters, so it is the font the panel really shows, whatever size the
 * window gives it; kept per font until the window is resized.
 */
function modCell(list, look) {
  const font = `${look.fontSize} ${look.fontFamily}`;
  app.modCells = app.modCells || new Map();
  const known = app.modCells.get(font);
  if (known) return known;
  const probe = h('div', { class: 'mod-line mod-measure', aria: { hidden: 'true' } }, t('', 'M'.repeat(100)));
  list.append(probe);
  const span = probe.querySelector('span');
  const width = span ? span.getBoundingClientRect().width / 100 : 0;
  const height = probe.getBoundingClientRect().height;
  probe.remove();
  const cell = { w: width || 8, h: height || 18 };
  app.modCells.set(font, cell);
  return cell;
}

/** *(step 12)* The columns and rows a mod panel's box shows its output at. */
function modPanelSize(pane) {
  const list = pane.querySelector('.mod-output');
  if (!list) return { cols: 80, rows: 24 };
  const look = getComputedStyle(list);
  const padX = (parseFloat(look.paddingLeft) || 0) + (parseFloat(look.paddingRight) || 0);
  const padY = (parseFloat(look.paddingTop) || 0) + (parseFloat(look.paddingBottom) || 0);
  const cell = modCell(list, look);
  return panelCells(list.clientWidth - padX, list.clientHeight - padY, cell.w, cell.h);
}

/** *(merge, mods)* `r` on a mod panel: run its command now; whoever watches it gets the output. */
app.refreshModPanel = (ws, ref) => {
  if (blockedWhileStale()) return;
  const [mod, panel] = ref.split('/');
  conn
    .request('mod-refresh', { dir: ws ? ws.dir : null, mod, panel: panel || '' })
    .then(() => app.flash('info', `refreshing ${ref}`))
    .catch((error) => app.flash('error', describe(error)));
};

function ensureScreens(wanted) {
  if (!conn.live) return;
  for (const [key, entry] of app.screens) {
    if (!wanted.has(key)) {
      if (entry.stream) entry.stream.cancel();
      entry.cancelled = true;
      app.screens.delete(key);
    }
  }
  for (const [key, target] of wanted) {
    if (app.screens.has(key)) continue;
    openScreen(key, target);
  }
}

function openScreen(key, target) {
  const entry = { screen: newScreen(), stream: null, note: null, pending: new Set(), target, cancelled: false };
  app.screens.set(key, entry);
  conn
    .stream('screen', { dir: target.ws.dir, agent: target.agent.name }, (frame) => {
      if (frame.t === 'screen') {
        for (const row of applyFrame(entry.screen, frame)) entry.pending.add(row);
        entry.note = null;
      } else if (frame.t === 'exit') entry.note = 'its terminal ended';
      else if (frame.t === 'end') entry.note = frame.reason;
      drawSoon();
    })
    .then((stream) => {
      if (entry.cancelled) stream.cancel();
      else entry.stream = stream;
    })
    .catch((error) => {
      entry.note = describe(error);
      drawSoon();
    });
}

let drawQueued = false;

/** Terminal rows are drawn at most once per animation frame; the latest screen wins. */
function drawSoon() {
  if (drawQueued) return;
  drawQueued = true;
  requestAnimationFrame(() => {
    drawQueued = false;
    for (const [key, entry] of app.screens) {
      const views = [...app.views.values()].filter((view) => view.key === key);
      for (const view of views) drawView(view, entry);
      entry.pending.clear();
    }
    // *(step 13)* A terminal no stream feeds (the connection is down, its
    // screen greyed) still fits its box when the box changes - the
    // "Reconnecting" banner takes height from every box.
    for (const view of app.views.values()) {
      if (!app.screens.has(view.key) && view.lastScreen) scaleView(view, view.lastScreen);
    }
  });
}

function drawView(view, entry) {
  const changed = view.fresh ? new Set(entry.screen.lines.keys()) : entry.pending;
  view.fresh = false;
  view.term.draw(entry.screen, changed);
  view.term.placeCursor(entry.screen, !conn.live);
  view.note.textContent = entry.note ? `(${entry.note})` : '';
  view.note.hidden = !entry.note;
  view.lastScreen = entry.screen;
  scaleView(view, entry.screen);
}

function measureCell() {
  if (app.cell) return app.cell;
  const probe = h('div', { class: 'term-grid measure' });
  document.body.append(probe);
  const view = new TermView(document, probe);
  app.cell = view.measure();
  probe.remove();
  app.colPx = app.cell.w;
  return app.cell;
}

/**
 * *(step 13)* A terminal's room in its box, measured: the box's size with
 * its scroll bars (they come and go; the scale must not), less the padding
 * the style sheet gives it at this window's size.
 */
function roomOf(wrap) {
  const box = wrap.getBoundingClientRect();
  return termRoom(box.width, box.height, getComputedStyle(wrap));
}

function scaleView(view, screen) {
  const cell = measureCell();
  // *(step 13)* Scaled up to fill a large box too, to 1.5 times a laptop's 13 px.
  const laid = termLayout(screen.cols, screen.rows, cell.w, cell.h, roomOf(view.wrap), 0.6, maxScaleFor(cell.fontPx));
  const scale = laid.scale;
  view.screenEl.style.transform = `scale(${scale})`;
  view.sizer.style.width = `${laid.width}px`;
  view.sizer.style.height = `${laid.height}px`;
  view.screenEl.dataset.size = `${screen.cols}×${screen.rows}`;
  const percent = Math.round(scale * 100);
  view.size.textContent = screen.cols ? `${screen.cols}×${screen.rows}${percent !== 100 ? ` · ${percent}%` : ''}` : '';
}

function sendRaw(target, text) {
  if (!text || !conn.live) return;
  for (const piece of chunks(text)) {
    conn
      .request('send-raw', { dir: target.ws.dir, agent: target.agent.name, data: toBase64(piece) })
      .catch((error) => app.flash('error', describe(error)));
  }
}

/** A terminal's input: a hidden text area that takes the keys while it has the focus. */
function inputFor(view) {
  const area = h('textarea', {
    class: 'term-input',
    aria: { label: `type into ${view.target.agent.name}'s terminal` },
    autocomplete: 'off',
    autocapitalize: 'off',
    spellcheck: 'false',
  });
  area.addEventListener('keydown', (event) => {
    const target = view.target;
    if (isLeaveKey(event)) {
      event.preventDefault();
      area.blur();
      if (view.attached) detach();
      else view.pane.focus();
      return;
    }
    if (event.isComposing) return;
    const selection = window.getSelection();
    const selected = selection && !selection.isCollapsed && view.wrap.contains(selection.anchorNode);
    // Copy and paste stay the browser's: Ctrl-C copies a selection,
    // Ctrl-V (and Ctrl-Shift-V) pastes, Ctrl-Shift-C copies.
    if (event.ctrlKey && (event.key === 'c' || event.key === 'C') && (selected || event.shiftKey)) {
      if (event.shiftKey && selected) {
        event.preventDefault();
        navigator.clipboard?.writeText(selection.toString()).catch(() => {});
      }
      return;
    }
    if ((event.ctrlKey || event.metaKey) && (event.key === 'v' || event.key === 'V')) return;
    const bytes = encodeKey(event);
    if (bytes == null) return;
    event.preventDefault();
    sendRaw(target, bytes);
  });
  area.addEventListener('paste', (event) => {
    event.preventDefault();
    const text = event.clipboardData ? event.clipboardData.getData('text/plain') : '';
    sendRaw(view.target, pasteBytes(text, !!view.target.agent.bracketed_paste));
  });
  area.addEventListener('compositionend', (event) => {
    sendRaw(view.target, event.data || '');
    area.value = '';
  });
  area.addEventListener('input', (event) => {
    // What no keydown sent (a phone's keyboard): send it as typed.
    if (!event.isComposing && event.inputType === 'insertText' && event.data) sendRaw(view.target, event.data);
    if (!event.isComposing) area.value = '';
  });
  area.addEventListener('focus', () => {
    view.wrap.classList.add('typing');
    app.typing = view;
    view.chip.hidden = false;
  });
  area.addEventListener('blur', () => {
    view.wrap.classList.remove('typing');
    if (app.typing === view) app.typing = null;
    view.chip.hidden = true;
  });
  return area;
}

/** A terminal view in an element: the screen, its input, its notes. */
function makeView(key, target, pane) {
  const wrap = h('div', { class: 'term-wrap', tabindex: '-1' });
  const sizer = h('div', { class: 'term-sizer' });
  const screenEl = h('div', { class: 'term-screen' });
  sizer.append(screenEl);
  const note = h('div', { class: 'term-note', hidden: true });
  const size = t('term-size', '');
  const chip = h('div', { class: 'typing-chip', hidden: true }, t('dot', ''), `typing into ${target.agent.name}`, t('k', 'Ctrl-]'), 'leaves');
  const shell = h('div', { class: 'term-shell' });
  const view = { key, target, shell, wrap, sizer, screenEl, note, size, chip, pane, fresh: true, attached: false };
  view.term = new TermView(document, screenEl);
  view.term.cell = measureCell();
  const input = inputFor(view);
  view.input = input;
  wrap.append(sizer);
  shell.append(wrap, input, note, chip);
  wrap.addEventListener('click', () => {
    const selection = window.getSelection();
    if (selection && !selection.isCollapsed && wrap.contains(selection.anchorNode)) return;
    input.focus({ preventScroll: true });
  });
  return view;
}

function attach(target) {
  const ws = app.data.workspaces.find((view) => view.dir === target.dir);
  const agent = ws && ws.agents.find((view) => view.name === target.agent);
  if (!agent) return;
  app.attached = { ws, agent };
  // Attaching is a person looking (design 5.2).
  conn.request('status', { dir: ws.dir, agent: agent.name, seen: true }).catch(() => {});
  // Drawn now, not at the next frame: the keys typed straight after Enter
  // must find the terminal's input focused.
  render();
}

function detach() {
  app.attached = null;
  const view = app.views.get('attached');
  if (view) {
    view.shell.remove();
    app.views.delete('attached');
  }
  render();
  // The keyboard goes back to the tree, where Enter attached.
  document.querySelector('#body .tree')?.focus({ preventScroll: true });
}

app.fit = async (paneIndex, target) => {
  if (blockedWhileStale()) return;
  const view = paneIndex === 'attached' ? app.views.get('attached') : app.views.get(`pane-${paneIndex}`);
  if (!view) return;
  const cell = measureCell();
  const room = roomOf(view.wrap);
  const size = fitSize(cell.w, cell.h, room.width, room.height);
  try {
    await conn.request('resize', { dir: target.ws.dir, agent: target.agent.name, cols: size.cols, rows: size.rows });
    // Follow it afresh at its new size.
    const key = screenKey(target);
    const entry = app.screens.get(key);
    if (entry) {
      if (entry.stream) entry.stream.cancel();
      entry.cancelled = true;
      app.screens.delete(key);
    }
    for (const other of app.views.values()) if (other.key === key) other.fresh = true;
    app.flash('done', `resized ${target.agent.name}'s terminal to ${size.cols}×${size.rows}`);
    schedule();
  } catch (error) {
    app.flash('error', describe(error));
  }
};

app.history = async (target) => {
  try {
    const data = await conn.request('peek', { dir: target.ws.dir, agent: target.agent.name, lines: 2000 });
    dialogs.history(app, target.agent.name, data.lines);
  } catch (error) {
    app.flash('error', describe(error));
  }
};

// --------------------------------------------------------------- render

let renderQueued = false;

function schedule() {
  if (renderQueued) return;
  renderQueued = true;
  requestAnimationFrame(() => {
    renderQueued = false;
    render();
  });
}

function currentPanes() {
  if (!app.layout) return [];
  const tab = app.layout.tabs[app.ui.tab] || app.layout.tabs[0];
  const out = [];
  const walk = (node) => (node.type === 'pane' ? out.push(node) : node.children.forEach(walk));
  walk(tab.root);
  return out;
}

function panelIndex(pane) {
  const node = currentPanes()[pane];
  if (!node) return 0;
  const chosen = app.ui.panePanel[`${app.ui.tab}:${pane}`];
  const index = chosen ?? node.active ?? 0;
  return Math.min(index, node.panels.length - 1);
}

function panelOf(pane) {
  const node = currentPanes()[pane];
  return node ? node.panels[panelIndex(pane)] : { panel: '' };
}

function render() {
  app.data.now = Date.now();
  const live = conn.live;
  document.body.classList.toggle('stale', !live);
  renderHeader();
  renderBanner();
  renderBody();
  renderFooter();
}

function renderHeader() {
  const top = $('top');
  const data = app.data;
  const parts = [];
  parts.push(h('div', { class: 'brand' }, h('img', { src: '/favicon.svg', alt: '', class: 'mark' }), t('word', 'pondlet')));
  const tabs = h('nav', { class: 'tabs', aria: { label: 'tabs of the layout' } });
  if (app.layout) {
    app.layout.tabs.forEach((tab, index) => {
      const current = index === app.ui.tab;
      tabs.append(
        h(
          'button',
          {
            type: 'button',
            class: `tab${current ? ' current' : ''}`,
            aria: { current: current ? 'page' : null, keyshortcuts: String(index + 1) },
            on: { click: () => app.press(String(index + 1)) },
          },
          t('k', String(index + 1)),
          t('', tab.title),
        ),
      );
    });
  }
  parts.push(tabs);
  const status = h('div', { class: 'counts', role: 'status' });
  if (app.machine.state === 'live' || app.staleSince) {
    const tally = counts(data);
    if (!tally.running) status.append(t('chip dim', 'no agent running'));
    for (const state of STATE_ORDER) {
      const count = tally.states[state];
      if (!count) continue;
      const look = stateLook(state);
      status.append(h('span', { class: 'chip' }, t(look.cls, look.glyph), ` ${count} `, t('chip-word', look.word)));
    }
    if (tally.mail) status.append(h('span', { class: 'chip chip-warn' }, `✉ ${tally.mail} waiting`));
    if (tally.waiting) {
      status.append(h('span', { class: 'chip chip-warn' }, `◆ ${tally.waiting === 1 ? 'a run waits on you' : `${tally.waiting} runs wait on you`}`));
    }
  }
  parts.push(status);
  const right = h('div', { class: 'top-right' });
  right.append(connectionPill());
  if (app.layout) {
    right.append(
      keyButton('L', app.layout.id, () => dialogs.layouts(app), {
        cls: 'kb-layout',
        title: `layout: ${app.layout.name} - L switches, click to choose or save`,
      }),
    );
  }
  right.append(keyButton('?', 'keys', () => app.press('?'), { cls: 'kb-quiet' }));
  right.append(t('clock', clock(data.now)));
  parts.push(right);
  swap(top, parts);
}

function connectionPill() {
  const { state } = app.machine;
  if (state === 'live') return h('span', { class: 'conn conn-live', title: 'every change is pushed to this page' }, t('dot', ''), 'live');
  if (state === 'connecting') return h('span', { class: 'conn' }, t('dot', ''), 'connecting');
  if (state === 'checking' || state === 'reconnecting') return h('span', { class: 'conn conn-warn' }, t('dot', ''), 'reconnecting');
  if (state === 'signed-out') return h('span', { class: 'conn conn-err' }, t('dot', ''), 'signed out');
  return h('span', { class: 'conn conn-err' }, t('dot', ''), 'refused');
}

function renderBanner() {
  const banner = $('banner');
  const { state, retryIn } = app.machine;
  let content = null;
  if (state === 'checking' || state === 'reconnecting') {
    const since = app.staleSince ? clock(app.staleSince, true) : '';
    content = [
      h('strong', null, 'Reconnecting.'),
      ` Nothing below is live: it is as it was at ${since}. `,
      state === 'reconnecting' ? `Trying again in ${Math.max(1, Math.round((retryIn || 0) / 1000))} s. ` : 'Checking the sign-in… ',
      'If the daemon stopped, `pondlet page` starts it and prints a new address.',
      state === 'reconnecting' ? keyButton('', 'try now', () => conn.retryNow(), { cls: 'kb-quiet' }) : null,
    ];
  } else if (state === 'signed-out') {
    content = [
      h('strong', null, 'Signed out.'),
      ' This browser’s sign-in ended: the page or daemon stopped, or this browser lost its half. ',
      'Run `pondlet page` and open the address it prints, here.',
    ];
  } else if (state === 'refused') {
    content = [h('strong', null, 'Refused. '), conn.refusal ? errorText(conn.refusal) : 'The daemon refused this page.'];
  }
  banner.hidden = !content;
  banner.className = `banner${state === 'signed-out' || state === 'refused' ? ' banner-err' : ''}`;
  if (content) swap(banner, content);
}

function buttonsFor(list, panelKey) {
  return (list || []).map(([key, label, handler, title, danger]) =>
    keyButton(key, label, handler || (() => app.press(key === '⏎' ? 'enter' : key)), {
      title: title || null,
      danger: danger || key === 'R',
      shortcut: key === '⏎' ? 'Enter' : null,
      cls: panelKey,
    }),
  );
}

function renderBody() {
  const body = $('body');
  if (!app.layout) {
    const { state } = app.machine;
    swap(body, /out|ref/.test(state) ? null : h('div', { class: 'loading' }, t('dot', ''), state === 'live' ? 'loading…' : 'connecting to the daemon…'));
    return;
  }
  if (body.querySelector('.loading')) body.replaceChildren();
  measureCell();
  const tab = app.layout.tabs[app.ui.tab] || app.layout.tabs[0];
  const width = body.clientWidth;
  const height = body.clientHeight;
  const sizes = ((app.sizes[app.layout.id] || {})[app.ui.tab]) || {};
  // *(step 13)* The gap between boxes grows with the type, as the spacing does.
  app.gap = gapPx();
  const laid = plan(tab.root, width, height, app.colPx, sizes, app.gap);
  body.classList.toggle('stacked', !laid.wide);
  const panes = currentPanes();
  const ctxBase = { data: app.data, ui: app.ui, app };
  const keep = new Set();
  const wantedScreens = new Map();
  const wantedMods = new Map();
  if (app.ui.focus >= panes.length) app.ui.focus = 0;
  // The tree first: it settles the selection the other panels follow.
  const order = laid.panes.slice().sort((a, b) => (panelOf(b.index).panel === 'tree') - (panelOf(a.index).panel === 'tree'));
  for (const box of order) {
    const node = panes[box.index];
    const ref = panelOf(box.index);
    const kind = ref.panel;
    const id = `pane-${box.index}`;
    keep.add(id);
    let pane = body.querySelector(`#${id}`);
    if (!pane) {
      pane = h('section', { id, class: 'pane', tabindex: '-1', data: { index: box.index } });
      pane.addEventListener('mousedown', () => {
        app.ui.focus = Number(pane.dataset.index);
        markFocus();
      });
      body.append(pane);
    }
    Object.assign(pane.style, { left: `${box.x}px`, top: `${box.y}px`, width: `${box.w}px`, height: `${box.h}px` });
    pane.dataset.kind = KINDS.includes(kind) ? kind : 'mod';
    pane.setAttribute('aria-label', panelTitle(ref));
    const ctx = { ...ctxBase, pane: box.index };
    const panel = KINDS.includes(kind) ? (kind === 'terminal' ? PANELS.terminal(ctx, ref.params) : PANELS[kind](ctx)) : modPanel(ctx, kind);
    drawPane(pane, node, box.index, panel, kind, wantedScreens);
    if (!KINDS.includes(kind) && app.data.daemon === 'up') {
      const ws = wsOf(app.data, app.ui);
      // *(step 12)* The size the box shows it at: the daemon runs the
      // panel's command as wide as the widest viewer.
      const size = modPanelSize(pane);
      const key = panelKey(ws && ws.id, kind);
      const known = wantedMods.get(key);
      // The same panel twice on screen: the larger box counts.
      if (known) {
        size.cols = Math.max(size.cols, known.cols);
        size.rows = Math.max(size.rows, known.rows);
      }
      wantedMods.set(key, { ref: kind, dir: ws ? ws.dir : '', ...size });
    }
  }
  for (const pane of [...body.querySelectorAll('.pane')]) {
    if (!keep.has(pane.id)) {
      app.views.delete(pane.id);
      pane.remove();
    }
  }
  // Gutters: drag (or arrow keys) to resize a split, in this tab only.
  for (const gutter of [...body.querySelectorAll('.gutter')]) gutter.remove();
  if (laid.wide) for (const gutter of laid.gutters) body.append(gutterElement(gutter, tab));
  body.style.setProperty('--content-h', `${laid.height}px`);
  body.querySelector('.stack-spacer')?.remove();
  if (!laid.wide) body.append(h('div', { class: 'stack-spacer', aria: { hidden: 'true' } }));
  // *(step 13)* Its last pixel at the content's end, not one past it (a
  // stack that fits had a scroll bar for one pixel).
  body.querySelector('.stack-spacer')?.style.setProperty('top', `${laid.height - 1}px`);
  renderAttached(wantedScreens);
  ensureScreens(wantedScreens);
  ensureModPanels(wantedMods);
  markFocus();
  drawSoon();
}

function markFocus() {
  for (const pane of document.querySelectorAll('#body .pane')) {
    pane.classList.toggle('focused', Number(pane.dataset.index) === app.ui.focus);
  }
}

function drawPane(pane, node, index, panel, kind, wantedScreens) {
  // The box's head: its panels (when it has several), title, buttons.
  const head = h('header', { class: 'box-head' });
  if (node.panels.length > 1) {
    const tabs = h('div', { class: 'box-tabs', role: 'tablist', aria: { label: 'panels in this box' } });
    node.panels.forEach((ref, at) => {
      const current = at === panelIndex(index);
      tabs.append(
        h(
          'button',
          {
            type: 'button',
            role: 'tab',
            class: `box-tab${current ? ' current' : ''}`,
            aria: { selected: current ? 'true' : 'false' },
            on: {
              click: () => {
                app.ui.focus = index;
                app.ui.panePanel[`${app.ui.tab}:${index}`] = at;
                schedule();
              },
            },
          },
          panelTitle(ref),
        ),
      );
    });
    head.append(tabs);
  }
  head.append(h('h2', { class: 'box-title' }, panel.title));
  const actions = h('div', { class: 'box-actions' }, buttonsFor(panel.top));
  if (node.panels.length > 1) actions.append(keyButton('w', 'next panel', () => { app.ui.focus = index; app.press('w'); }, { cls: 'kb-quiet' }));
  head.append(actions);
  const parts = [head];
  if (panel.head) parts.push(panel.head);
  // The body: a terminal keeps its element; anything else is drawn again,
  // keeping its scroll (a log that rests at its end stays there).
  const oldBody = pane.querySelector(':scope > .box-body');
  let bodyEl;
  if (panel.terminal) {
    const key = screenKey(panel.terminal);
    wantedScreens.set(key, panel.terminal);
    let view = app.views.get(pane.id);
    if (!view || view.key !== key) {
      if (view && app.typing === view) app.typing = null;
      view = makeView(key, panel.terminal, pane);
      app.views.set(pane.id, view);
    }
    view.target = panel.terminal;
    bodyEl = oldBody && oldBody.firstChild === view.shell ? oldBody : h('div', { class: 'box-body term-body' }, view.shell);
    parts.push(bodyEl);
  } else {
    app.views.delete(pane.id);
    const scrolled = oldBody && oldBody.firstChild;
    const atEnd = scrolled && scrolled.scrollTop + scrolled.clientHeight >= scrolled.scrollHeight - 4;
    const top = scrolled ? scrolled.scrollTop : 0;
    bodyEl = h('div', { class: 'box-body' }, panel.body);
    parts.push(bodyEl);
    requestAnimationFrame(() => {
      const list = bodyEl.firstChild;
      if (!list) return;
      if (panel.endScroll && (atEnd || !scrolled)) list.scrollTop = list.scrollHeight;
      else list.scrollTop = top;
      if (panel.selectedId) {
        const row = bodyEl.querySelector(`#${panel.selectedId}`);
        if (row) row.scrollIntoView({ block: 'nearest' });
      }
    });
  }
  // *(step 13)* A box with nothing to say at its foot (a mod's panel) has none.
  if (panel.terminal || (panel.bottom && panel.bottom.length) || (panel.right && panel.right.length)) {
    const foot = h(
      'footer',
      { class: 'box-foot' },
      h('div', { class: 'foot-left' }, buttonsFor(panel.bottom)),
      h('div', { class: 'foot-right' }, panel.terminal ? app.views.get(pane.id).size : null, buttonsFor(panel.right)),
    );
    parts.push(foot);
  }
  // Keep the focused element (a tree that has the keyboard) across redraws.
  const hadFocus = pane.contains(document.activeElement) ? document.activeElement : null;
  const focusTree = hadFocus && hadFocus.classList.contains('tree');
  const typingHere = hadFocus && hadFocus.classList.contains('term-input');
  pane.replaceChildren(...parts);
  if (focusTree) pane.querySelector('.tree')?.focus({ preventScroll: true });
  if (typingHere) hadFocus.focus({ preventScroll: true });
}

function renderAttached(wantedScreens) {
  let layer = $('attach');
  if (!app.attached) {
    if (layer) layer.remove();
    return;
  }
  const ws = app.data.workspaces.find((view) => view.id === app.attached.ws.id);
  const agent = ws && ws.agents.find((view) => view.name === app.attached.agent.name);
  if (!agent || !agent.running) {
    app.attached = null;
    if (layer) layer.remove();
    app.views.delete('attached');
    app.flash('info', agent ? `${agent.name} stopped - detached` : 'the agent is gone - detached');
    return;
  }
  const target = { ws, agent };
  const key = screenKey(target);
  wantedScreens.set(key, target);
  let view = app.views.get('attached');
  if (!view || view.key !== key) {
    view = makeView(key, target, null);
    view.attached = true;
    app.views.set('attached', view);
  }
  view.target = target;
  if (!layer) {
    layer = h('div', { id: 'attach', class: 'attach', role: 'dialog', aria: { modal: 'true', label: `attached to ${agent.name}` } });
    document.body.append(layer);
  }
  const look = stateLook(agent.state);
  const bar = h(
    'header',
    { class: 'attach-bar' },
    h('div', { class: 'attach-title' }, t('title', agent.name), t(`meta ${look.cls}`, ` ${look.glyph} ${look.word}`), t('dim', ` · ${ws.name}`)),
    h('div', { class: 'attach-hint' }, 'keys go to its program', t('k', 'Ctrl-]'), 'returns'),
    h(
      'div',
      { class: 'box-actions' },
      keyButton('', 'fit', () => app.fit('attached', target), { title: 'resize its terminal to this view' }),
      keyButton('', 'history', () => app.history(target)),
      keyButton('m', 'message', () => app.pressOn(target, 'm')),
      keyButton('', 'detach', () => detach(), { cls: 'kb-quiet' }),
    ),
  );
  const holder = h('div', { class: 'attach-body' }, view.shell);
  const foot = h('footer', { class: 'attach-foot' }, view.size);
  layer.replaceChildren(bar, holder, foot);
  if (document.activeElement !== view.input && !dialogs.isOpen()) view.input.focus({ preventScroll: true });
}

function gutterElement(gutter, tab) {
  const node = nodeAt(tab.root, gutter.path);
  const element = h('div', {
    class: `gutter gutter-${gutter.dir}`,
    role: 'separator',
    tabindex: '0',
    aria: {
      orientation: gutter.dir === 'row' ? 'vertical' : 'horizontal',
      label: 'drag to resize; arrow keys too',
      valuenow: Math.round(currentShares(gutter.path, node)[gutter.index]),
      valuemin: 8,
      valuemax: 92,
    },
  });
  Object.assign(element.style, { left: `${gutter.x}px`, top: `${gutter.y}px`, width: `${gutter.w}px`, height: `${gutter.h}px` });
  const apply = (percents) => {
    const layoutSizes = (app.sizes[app.layout.id] = app.sizes[app.layout.id] || {});
    const tabSizes = (layoutSizes[app.ui.tab] = layoutSizes[app.ui.tab] || {});
    tabSizes[gutter.path] = percents;
    remember();
    schedule();
  };
  element.addEventListener('pointerdown', (event) => {
    event.preventDefault();
    element.setPointerCapture(event.pointerId);
    const start = gutter.dir === 'row' ? event.clientX : event.clientY;
    const startShares = currentShares(gutter.path, node);
    element.classList.add('dragging');
    const onMove = (moveEvent) => {
      const now = gutter.dir === 'row' ? moveEvent.clientX : moveEvent.clientY;
      apply(drag(startShares, gutter.index, now - start, gutter.total - app.gap * (node.children.length - 1)));
    };
    const onUp = () => {
      element.classList.remove('dragging');
      element.removeEventListener('pointermove', onMove);
      element.removeEventListener('pointerup', onUp);
      element.removeEventListener('pointercancel', onUp);
    };
    element.addEventListener('pointermove', onMove);
    element.addEventListener('pointerup', onUp);
    element.addEventListener('pointercancel', onUp);
  });
  element.addEventListener('keydown', (event) => {
    const step = { ArrowLeft: -1, ArrowUp: -1, ArrowRight: 1, ArrowDown: 1 }[event.key];
    if (!step) return;
    event.preventDefault();
    event.stopPropagation();
    const total = gutter.total - app.gap * (node.children.length - 1);
    apply(drag(currentShares(gutter.path, node), gutter.index, step * total * 0.02, total));
    requestAnimationFrame(() => document.querySelector(`.gutter[data-path="${gutter.path}"][data-index="${gutter.index}"]`)?.focus());
  });
  element.dataset.path = gutter.path;
  element.dataset.index = gutter.index;
  return element;
}

function currentShares(path, node) {
  const dragged = ((app.sizes[app.layout.id] || {})[app.ui.tab] || {})[path];
  return dragged || shares(node);
}

function renderFooter() {
  const foot = $('foot');
  const now = Date.now();
  const flash = app.flashState && now - app.flashState.at < FLASH_MS ? app.flashState : null;
  const left = h('div', { class: 'foot-say' });
  if (flash) {
    left.append(t(`flash flash-${flash.kind}`, flash.text));
  } else if (conn.live) {
    const said = hint({ ...app.data, now }, app.ui);
    if (said.text) left.append(t(said.warn ? 'warn' : 'dim', said.text));
    for (const [key, label] of said.keys) {
      left.append(keyButton(key, label, () => app.press(key === '⏎' ? 'enter' : key === '↓' ? 'down' : key), { cls: 'kb-inline' }));
    }
    // *(step 12)* `M` only when a mod action applies, as in the TUI.
    if (modActionsHere().length) left.append(keyButton('M', 'mod actions', () => app.press('M'), { cls: 'kb-inline' }));
  }
  const right = h(
    'div',
    { class: 'foot-keys' },
    keyButton('L', 'layout', () => app.press('L'), { cls: 'kb-inline' }),
    keyButton('?', 'help', () => app.press('?'), { cls: 'kb-inline' }),
  );
  swap(foot, left, right);
}

// ------------------------------------------------------------------ keys

// The page's own keys. Not while a terminal has the keyboard (typing into
// it, or attached: its keys are the program's), not in a field, a dialog
// or a gutter, and only for a key the person pressed (`isTrusted`): no
// script, and nothing a panel shows (text only), can press one.
document.addEventListener('keydown', (event) => {
  const target = event.target;
  const element = target instanceof HTMLElement ? target : null;
  const key = pageKey(event, {
    dialog: dialogs.isOpen(),
    terminal: !!(app.typing || app.attached),
    field: !!element && (element.matches('input, textarea, select') || element.isContentEditable),
    gutter: !!element && element.classList.contains('gutter'),
    button: !!element && element.matches('button, a, [role="tab"]'),
    bound: app.modKeys,
  });
  if (!key) return;
  event.preventDefault();
  app.press(key);
});

document.addEventListener('focusin', (event) => {
  const pane = event.target instanceof Element && event.target.closest('#body .pane');
  if (pane) {
    app.ui.focus = Number(pane.dataset.index);
    markFocus();
  }
});

window.addEventListener('resize', () => {
  // *(step 13)* The type grows with the window: every cell is measured again.
  app.cell = null;
  app.modCells = null;
  schedule();
});

/** *(step 13)* The gap between boxes: the spacing scale's 8, in this window's px. */
function gapPx() {
  const root = parseFloat(getComputedStyle(document.documentElement).fontSize) || 13.5;
  return gapFor(root);
}

// The clock and the ages move once a minute, on the minute: the page's own
// timer, not the daemon's.
function tick() {
  schedule();
  setTimeout(tick, 60000 - (Date.now() % 60000) + 50);
}

// A sign-in address, loaded or pasted (proto.js).
const takeKey = async (event) =>
  (await conn.takeKey(location, !event)) || app.flash('error', 'that sign-in address is used, expired or wrong: `pondlet page` prints a new one');
addEventListener('hashchange', takeKey);

window.matchMedia('(prefers-color-scheme: dark)').addEventListener('change', () => {
  for (const view of app.views.values()) view.fresh = true;
  drawSoon();
});

takeKey();
tick();
schedule();
