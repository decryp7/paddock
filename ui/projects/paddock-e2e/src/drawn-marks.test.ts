import assert from 'node:assert/strict';
import { test } from 'node:test';
import { contrast, deltaE2000, simulate } from '../../paddock-ui/shell/src/theme/color.ts';
import { drawnContrast, drawnDeltaE, drawnMarkProblems, seenBy, type Pixels } from './drawn-marks.ts';

type Rgb = [number, number, number];
const WHITE: Rgb = [255, 255, 255];

/** A white image of `w` x `h` with an axis line on the last row and the given rectangles painted on it. */
function image(w: number, h: number, rects: { x: number; y: number; w: number; h: number; c: Rgb }[]): Pixels {
  const data = new Array<number>(w * h * 4).fill(255);
  const paint = (x: number, y: number, c: Rgb) => {
    const i = (y * w + x) * 4;
    [data[i], data[i + 1], data[i + 2]] = c;
  };
  for (let x = 0; x < w; x += 1) paint(x, h - 1, [200, 200, 200]);
  for (const r of rects) for (let y = r.y; y < r.y + r.h; y += 1) for (let x = r.x; x < r.x + r.w; x += 1) paint(x, y, r.c);
  return { width: w, height: h, data };
}

test('solid bars of a 3:1 colour on a stated baseline pass, and are counted', () => {
  const px = image(60, 40, [
    { x: 5, y: 10, w: 8, h: 29, c: [80, 90, 110] },
    { x: 25, y: 20, w: 8, h: 19, c: [80, 90, 110] },
  ]);
  assert.deepEqual(drawnMarkProblems(px), { bars: 2, problems: [] });
});

test('a pale bar whose top edge is under 3:1 is a problem (positive control: the check sees it)', () => {
  const px = image(40, 40, [{ x: 5, y: 10, w: 6, h: 29, c: [200, 204, 210] }]);
  const r = drawnMarkProblems(px);
  assert.equal(r.bars, 1);
  assert.match(r.problems[0] ?? '', /^bar at x 5-10: its top edge is 1\.\d\d:1/);
});

test('a dark cap on a pale bar carries its top edge (a quiet level drawn with its outline)', () => {
  const px = image(40, 40, [
    { x: 5, y: 10, w: 6, h: 29, c: [220, 224, 230] },
    { x: 5, y: 10, w: 6, h: 1, c: [90, 95, 105] },
  ]);
  assert.deepEqual(drawnMarkProblems(px).problems, []);
});

test('two stacked segments that every vision sees alike are a problem; a luminance step or a separator line keeps them apart', () => {
  const [a, b]: Rgb[] = [[90, 100, 120], [110, 116, 134]];
  const stacked = image(40, 40, [
    { x: 5, y: 5, w: 8, h: 15, c: a },
    { x: 5, y: 20, w: 8, h: 19, c: b },
  ]);
  assert.match(drawnMarkProblems(stacked).problems.join('\n'), /segments #5a6478 on #6e7486 touch at x \d+ and merge for normal, protanopia, deuteranopia, tritanopia/);
  const stepped = image(40, 40, [
    { x: 5, y: 5, w: 8, h: 15, c: [40, 45, 55] },
    { x: 5, y: 20, w: 8, h: 19, c: b },
  ]);
  assert.deepEqual(drawnMarkProblems(stepped).problems, []);
  const separated = image(40, 40, [
    { x: 5, y: 5, w: 8, h: 15, c: a },
    { x: 5, y: 20, w: 8, h: 1, c: WHITE.map((v) => v - 1) as Rgb },
    { x: 5, y: 21, w: 8, h: 18, c: b },
  ]);
  assert.deepEqual(drawnMarkProblems({ ...separated }).problems.filter((p) => p.startsWith('segments')), [], 'a 1 px surface-coloured separator');
});

test('a hatched segment rests on its pattern', () => {
  const rects = [{ x: 5, y: 20, w: 8, h: 19, c: [96, 104, 122] as Rgb }];
  for (let y = 5; y < 20; y += 1) rects.push({ x: 5, y, w: 8, h: 1, c: y % 5 < 2 ? WHITE : ([90, 100, 120] as Rgb) });
  assert.deepEqual(drawnMarkProblems(image(40, 40, rects)).problems, []);
});

test('nothing drawn is nothing measured, never a pass', () => {
  assert.equal(drawnMarkProblems(image(30, 30, [])).bars, 0);
});

test('the colour maths agree with paddock-ui\'s (the registered copy)', () => {
  const samples: Rgb[] = [[90, 54, 0], [200, 0, 0], [12, 109, 190], [255, 216, 74], [128, 0, 76], [255, 255, 255]];
  const rgba = ([r, g, b]: Rgb) => ({ r, g, b, a: 1 });
  for (const x of samples)
    for (const y of samples) {
      assert.ok(Math.abs(drawnContrast(x, y) - contrast(rgba(x), rgba(y))) < 1e-9);
      assert.ok(Math.abs(drawnDeltaE(x, y) - deltaE2000(rgba(x), rgba(y))) < 1e-9);
    }
  for (const k of ['protanopia', 'deuteranopia', 'tritanopia'] as const) {
    for (const x of samples) {
      const [a, b] = [seenBy(x, k), simulate(rgba(x), k)];
      assert.ok(Math.abs(a[0] - b.r) < 1e-9 && Math.abs(a[1] - b.g) < 1e-9 && Math.abs(a[2] - b.b) < 1e-9);
    }
  }
});
