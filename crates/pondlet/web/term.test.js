import test from 'node:test';
import assert from 'node:assert/strict';
import { applyFrame, color256, decodeRun, fitScale, fitSize, maxScaleFor, newScreen, rowCells, rowText, runLook, termLayout, termRoom, BOLD, INVERSE, WIDE, UNDERLINE, TERM_MAX_PX } from './term.js';

test('a full frame, then a diff that carries only the changed rows', () => {
  const screen = newScreen();
  const changed = applyFrame(screen, {
    cols: 10,
    rows: 3,
    full: true,
    cursor: [2, 4],
    lines: [[0, [['one']]], [1, [['two', 1]]], [2, []]],
  });
  assert.deepEqual([...changed], [0, 1, 2]);
  assert.equal(rowText(screen.lines[1]), 'two');
  assert.equal(screen.lines[1][0].fg, 1);
  assert.deepEqual(screen.cursor, [2, 4]);
  const next = applyFrame(screen, { cols: 10, rows: 3, full: false, lines: [[2, [['three']]]] });
  assert.deepEqual([...next], [2]);
  assert.equal(rowText(screen.lines[0]), 'one', 'rows not carried stay');
  assert.equal(screen.cursor, null, 'no cursor: hidden');
  // A new size replaces everything even without `full`.
  const resized = applyFrame(screen, { cols: 12, rows: 2, full: false, lines: [[0, [['x']]]] });
  assert.equal(resized.size, 2);
  assert.equal(screen.lines.length, 2);
  assert.equal(rowText(screen.lines[1]), '');
});

test('runs decode with trailing defaults left out', () => {
  assert.deepEqual(decodeRun(['a']), { text: 'a', fg: null, bg: null, flags: 0 });
  assert.deepEqual(decodeRun(['b', null, '#0102ff', BOLD | WIDE]), { text: 'b', fg: null, bg: '#0102ff', flags: BOLD | WIDE });
});

test('wide runs take two cells a character', () => {
  assert.equal(rowCells([decodeRun(['ok ']), decodeRun(['完成', null, null, WIDE])]), 7);
});

test('the 256 colours', () => {
  assert.equal(color256(1), null);
  assert.equal(color256(16), '#000000');
  assert.equal(color256(196), '#ff0000');
  assert.equal(color256(231), '#ffffff');
  assert.equal(color256(232), '#080808');
  assert.equal(color256(255), '#eeeeee');
});

test('a run is drawn with theme classes for 16 colours and set colours for the rest', () => {
  assert.deepEqual(runLook(decodeRun(['x', 1])), { classes: ['f1'], style: {} });
  assert.deepEqual(runLook(decodeRun(['x', 2, null, BOLD])).classes, ['f10', 't-b'], 'bold brightens');
  assert.deepEqual(runLook(decodeRun(['x', 208, '#102030'])).style, { color: '#ff8700', backgroundColor: '#102030' });
  const inverse = runLook(decodeRun(['x', null, null, INVERSE | UNDERLINE]));
  assert.deepEqual(inverse.classes, ['fg-inv', 'bg-inv', 't-u']);
  const swapped = runLook(decodeRun(['x', 1, 4, INVERSE]));
  assert.deepEqual(swapped.classes, ['f4', 'b1']);
  // Nothing but a colour reaches a style: no markup, no url().
  assert.deepEqual(runLook(decodeRun(['x', 'url(evil)'])).style, {});
});

test('scaled down to fit, not below 60%, never up', () => {
  assert.equal(fitScale(80, 24, 8, 17, 1000, 800), 1);
  assert.equal(fitScale(100, 24, 8, 17, 400, 800), 0.6);
  assert.equal(fitScale(100, 24, 8, 17, 640, 800), 0.8);
  assert.deepEqual(fitSize(8, 17, 808, 400), { cols: 101, rows: 23 });
  assert.deepEqual(fitSize(8, 17, 10, 10), { cols: 20, rows: 5 });
});

test('(step 13) a terminal scales up to fill a large box, to maxScale, and only when asked', () => {
  // 80x24 cells of 8x17 is 640x408: a 1280x816 box is twice as large.
  assert.equal(fitScale(80, 24, 8, 17, 1280, 816), 1, 'the default never scales up');
  assert.equal(fitScale(80, 24, 8, 17, 1280, 816, 0.6, 1.5), 1.5);
  assert.equal(fitScale(80, 24, 8, 17, 800, 816, 0.6, 1.5), 1.25, 'the narrower side decides');
  assert.equal(fitScale(100, 24, 8, 17, 400, 800, 0.6, 1.5), 0.6, 'still never below the least');
  assert.equal(fitScale(80, 24, 8, 17, 1280, 816, 0.6, 0.5), 1, 'a maxScale under 1 means none');
});

test('(step 13) the cap: text at most 1.5 times 13 px, whatever size it is drawn at', () => {
  assert.equal(TERM_MAX_PX, 19.5);
  assert.equal(maxScaleFor(13), 1.5);
  assert.equal(maxScaleFor(19.5), 1);
  assert.equal(maxScaleFor(25), 1, 'never below 1');
  assert.equal(maxScaleFor(0), 1);
  assert.ok(Math.abs(maxScaleFor(16.37) * 16.37 - 19.5) < 1e-9);
});

test('(step 13) the room is the box less its padding as computed, whole px, scroll bars or not', () => {
  // A 17 px root: padding 6 and 8 of 13.5ths, about 7.56 and 10.07 px.
  const look = { paddingTop: '7.5556px', paddingBottom: '7.5556px', paddingLeft: '10.0741px', paddingRight: '10.0741px' };
  assert.deepEqual(termRoom(1259, 458, look), { width: 1238, height: 442 });
  // The old rule (16 and 12 px taken off) gave 1243 x 446: 4-5 px too much.
  assert.ok(1259 - 16 > termRoom(1259, 458, look).width);
  assert.deepEqual(termRoom(100.4, 50.9, { paddingLeft: '0px' }), { width: 100, height: 50 });
  assert.deepEqual(termRoom(10, 10, { paddingLeft: '20px', paddingTop: '20px' }), { width: 0, height: 0 });
  assert.deepEqual(termRoom(120, 60, { borderLeftWidth: '1px', borderRightWidth: '1px', paddingLeft: '4px', paddingRight: '4px' }).width, 110);
});

test('(step 13) a fitted terminal is never a pixel larger than its room; only the floor overflows', () => {
  const cell = [9.0234, 21.4074];
  const check = (cols, rows, room, max) => {
    const laid = termLayout(cols, rows, cell[0], cell[1], room, 0.6, max);
    if (laid.scale > 0.6) {
      assert.ok(laid.width <= room.width && laid.height <= room.height, JSON.stringify({ cols, rows, room, laid }));
    }
    return laid;
  };
  // Height-limited, scaled down (the wall at 2560 px): fits in both axes.
  let laid = check(120, 32, { width: 1238, height: 442 }, 1.19);
  assert.ok(laid.scale < 1 && laid.height === 442, JSON.stringify(laid));
  // Scaled up in a wide box: fills exactly, never past the room.
  laid = check(120, 32, { width: 2000, height: 1000 }, 1.19);
  assert.ok(laid.scale > 1);
  // Many rooms, many sizes: never over by rounding.
  for (let w = 300; w < 2600; w += 37) for (let h = 200; h < 1400; h += 41) check(120, 32, { width: w, height: h }, 1.19);
  for (let w = 300; w < 1400; w += 53) check(80, 24, { width: w, height: 777 }, 1.5);
  // At the floor and still too wide: that axis is larger (it scrolls), the other still fits.
  laid = termLayout(120, 32, cell[0], cell[1], { width: 400, height: 900 }, 0.6, 1.19);
  assert.equal(laid.scale, 0.6);
  assert.ok(laid.width > 400 && laid.height <= 900);
});
