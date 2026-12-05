// Layouts on the page (design 6.5, 6.6): the same files as the TUI, laid
// out as boxes. Pure: a layout tree and a size in, rectangles out.
//
// - From 110 columns' worth of width (a column is the terminal font's
//   cell), the splits are drawn as written; below that every pane is
//   stacked, full width, in reading order. *(step 13)* When the stack fits
//   the height, the boxes share it; when it does not, each box takes most
//   of the height (one at a time, as on a phone) and the body scrolls.
// - A `tree` pane that is a direct child of a `row` split takes its share
//   clamped to 42-84 columns and at most half the row (the TUI's rule),
//   unless the person dragged that split.
// - Dragged sizes live in the tab's memory, keyed by the split's path;
//   nothing is written to a layout file unless the person saves one.

export const WIDE_COLUMNS = 110;
export const GAP = 8;
/** *(step 13)* A stacked box's height when the stack does not fit: this share of the window's. */
export const STACK_TALL = 0.85;

/** *(step 13)* The gap in this window's px: GAP on the 13.5 px root, growing with it, whole px. */
export function gapFor(rootPx) {
  const root = rootPx > 0 ? rootPx : 13.5;
  return Math.max(GAP, Math.round((GAP * root) / 13.5));
}
/** A stacked pane's height: at least this, more for a terminal. */
export const STACK_MIN = 220;
export const STACK_MIN_TERMINAL = 320;
/** No child of a dragged split gets less than this share. */
export const MIN_SHARE = 8;

/** Every pane under `node`, in reading order. */
export function panes(node) {
  if (!node) return [];
  if (node.type === 'pane') return [node];
  return node.children.flatMap(panes);
}

/** The sizes of a split as shares that add up to 100. */
export function shares(node, override) {
  const count = node.children.length;
  const given = override && override.length === count ? override : node.sizes;
  const raw = given && given.length === count ? given : new Array(count).fill(1);
  const total = raw.reduce((sum, size) => sum + size, 0) || count;
  return raw.map((size) => (size * 100) / total);
}

function split(total, percents, gap) {
  const room = Math.max(0, total - gap * (percents.length - 1));
  const out = [];
  let used = 0;
  percents.forEach((percent, index) => {
    const size = index === percents.length - 1 ? room - used : Math.round((room * percent) / 100);
    out.push(size);
    used += size;
  });
  return out;
}

function firstPanel(pane) {
  return pane.type === 'pane' && pane.panels[0] ? pane.panels[0].panel : null;
}

/**
 * Lays `root` out in `width` x `height` pixels. `colPx` is one terminal
 * column. `sizes` maps a split's path (`r`, `r.1`, ...) to dragged sizes;
 * `gap` is the space between boxes, in px.
 * Returns {wide, height, panes: [{index, path, x, y, w, h}], gutters:
 * [{path, index, dir, x, y, w, h, total}]} - index is the pane's place in
 * reading order; a gutter sits between child `index` and `index + 1`.
 */
export function plan(root, width, height, colPx, sizes = {}, gap = GAP) {
  const wide = width >= WIDE_COLUMNS * colPx;
  const out = { wide, height, panes: [], gutters: [] };
  if (!root) return out;
  if (!wide) {
    // Stacked: every pane full width, one under the other.
    const all = panes(root);
    let y = 0;
    const mins = all.map((pane) => (firstPanel(pane) === 'terminal' ? STACK_MIN_TERMINAL : STACK_MIN));
    const room = height - gap * Math.max(0, all.length - 1);
    const need = mins.reduce((sum, min) => sum + min, 0);
    // They fit: each its least, and what is left shared equally. They do
    // not: each most of the window, one at a time.
    const extra = need <= room && all.length ? Math.floor((room - need) / all.length) : 0;
    const tall = Math.floor(height * STACK_TALL);
    all.forEach((pane, index) => {
      const h = need <= room ? mins[index] + extra : Math.max(mins[index], tall);
      out.panes.push({ index, path: `p${index}`, x: 0, y, w: width, h });
      y += h + gap;
    });
    out.height = Math.max(height, y - gap);
    return out;
  }
  let next = 0;
  const walk = (node, path, x, y, w, h) => {
    if (node.type === 'pane') {
      out.panes.push({ index: next, path, x, y, w, h });
      next += 1;
      return;
    }
    const row = node.dir === 'row';
    const total = row ? w : h;
    let percents = shares(node, sizes[path]);
    if (row && !sizes[path]) percents = clampTree(node, percents, total, colPx, gap);
    const lengths = split(total, percents, gap);
    let at = row ? x : y;
    node.children.forEach((child, index) => {
      const length = lengths[index];
      if (row) walk(child, `${path}.${index}`, at, y, length, h);
      else walk(child, `${path}.${index}`, x, at, w, length);
      at += length;
      if (index < node.children.length - 1) {
        out.gutters.push(
          row
            ? { path, index, dir: 'row', x: at, y, w: gap, h, total }
            : { path, index, dir: 'column', x, y: at, w, h: gap, total },
        );
        at += gap;
      }
    });
  };
  walk(root, 'r', 0, 0, width, height);
  return out;
}

/** The TUI's rule for a tree beside other boxes: 42-84 columns, at most half the row. */
function clampTree(node, percents, total, colPx, gap = GAP) {
  const index = node.children.findIndex((child) => firstPanel(child) === 'tree');
  if (index < 0 || node.children.length < 2) return percents;
  // Percent of what is left once the gutters are taken, as `split` shares it.
  total -= gap * (node.children.length - 1);
  const want = (percents[index] * total) / 100;
  const low = 42 * colPx;
  const high = Math.min(84 * colPx, total / 2);
  const width = Math.max(Math.min(want, high), Math.min(low, high));
  const treePercent = (width * 100) / total;
  const rest = percents.reduce((sum, percent, at) => (at === index ? sum : sum + percent), 0) || 1;
  return percents.map((percent, at) =>
    at === index ? treePercent : (percent * (100 - treePercent)) / rest,
  );
}

/**
 * Drags the gutter after child `index` of a split by `delta` pixels of
 * `total`: the two children beside it trade share, neither below
 * MIN_SHARE. Returns new shares (adding up to 100).
 */
export function drag(percents, index, delta, total) {
  const out = percents.slice();
  if (index < 0 || index + 1 >= out.length || total <= 0) return out;
  const pair = out[index] + out[index + 1];
  let first = out[index] + (delta * 100) / total;
  first = Math.max(MIN_SHARE, Math.min(pair - MIN_SHARE, first));
  out[index] = first;
  out[index + 1] = pair - first;
  return out;
}

/** Shares as the whole percents a layout file holds (adding up to 100). */
export function wholePercents(percents) {
  const rounded = percents.map((percent) => Math.max(1, Math.round(percent)));
  const diff = 100 - rounded.reduce((sum, value) => sum + value, 0);
  const last = rounded.length - 1;
  if (last >= 0) rounded[last] = Math.max(1, rounded[last] + diff);
  return rounded;
}

/** The node at a split path (`r`, `r.0.1`). */
export function nodeAt(root, path) {
  let node = root;
  for (const part of path.split('.').slice(1)) {
    if (!node || node.type !== 'split') return null;
    node = node.children[Number(part)];
  }
  return node;
}

/**
 * The layout with the tab's dragged sizes written in: what "save as"
 * saves. `tabSizes` is one `{path: shares}` per tab.
 */
export function withSizes(layout, tabSizes, id, name) {
  const copy = JSON.parse(JSON.stringify(layout));
  delete copy.from;
  delete copy.shadows;
  copy.id = id;
  copy.name = name;
  copy.tabs.forEach((tab, at) => {
    const dragged = tabSizes[at] || {};
    for (const [path, percents] of Object.entries(dragged)) {
      const node = nodeAt(tab.root, path);
      if (node && node.type === 'split' && node.children.length === percents.length) {
        node.sizes = wholePercents(percents);
      }
    }
  });
  return copy;
}

/** A layout id: ^[a-z0-9][a-z0-9-]{0,39}$ (it names a file). */
export function isLayoutId(id) {
  return /^[a-z0-9][a-z0-9-]{0,39}$/.test(id);
}

/**
 * The layout a tab draws after its list was read (again): the one it chose
 * (`wanted`) or is showing (`current`) while it is still there - a tab's
 * choice is its own, an `apply` elsewhere does not change it - else the
 * active one, else the first. `gone` names the layout it showed that is no
 * longer listed (removed while the page was open), so it can say so.
 * `templates`: the official templates, which a tab may try without copying.
 */
export function pickLayout(layouts, { wanted, current, active, templates = [] }) {
  // *(step 12)* A template this tab is trying is kept too (it is never
  // active, and a layout of the user's with its id wins over it).
  const byId = (id) =>
    id ? layouts.find((layout) => layout.id === id) || templates.find((layout) => layout.id === id) : undefined;
  const listed = (id) => (id ? layouts.find((layout) => layout.id === id) : undefined);
  const layout = byId(wanted) || byId(current) || listed(active) || layouts[0];
  const gone = current && !byId(current) ? current : null;
  return { layout, gone };
}

/** A name made into a layout id: `My Wall` → `my-wall`. */
export function idFrom(name) {
  return String(name)
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 40)
    .replace(/-+$/, '');
}
