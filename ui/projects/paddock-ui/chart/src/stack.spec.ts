import { afterEach, describe, expect, it, vi } from 'vitest';
import { canvasRowImage, crispStacks, cutRowRuns, shortCueStyle, SHORT_RHYTHM, SHORT_ROW_CUT_PX, SHORT_ROW_MIN_PX, shortRowBands, type PdShortDraw, type PdShortShape, BUCKET_BAR_PX, MIN_BAR_PX, maxBucketsForWidth, PATTERN_BAR_PX, PATTERN_EDGE_PX, PD_BAR_RADIUS, plotArea, stackLayoutPatch, stackMinSegmentPx, withPatternEdge, STACK_GAP_MIN_FILL_DEVICE_PX, stackCorners, stackGap, stackGapFits, stackTops, withStackGap, type StackLayoutChart } from './stack';

describe('stack corners', () => {
  it('finds the top segment of each stack, skipping empty series', () => {
    expect(
      stackTops([
        [4, 2, 0, null],
        [1, 0, 0, null],
      ]),
    ).toEqual([1, 0, -1, -1]);
  });

  it('rounds only the top segment, never a join', () => {
    const tops = stackTops([
      [4, 2],
      [1, null],
    ]);
    expect([stackCorners(tops, 0, 0), stackCorners(tops, 1, 0)]).toEqual([0, [PD_BAR_RADIUS, PD_BAR_RADIUS, 0, 0]]);
    expect([stackCorners(tops, 0, 1, 2), stackCorners(tops, 1, 1, 2)]).toEqual([[2, 2, 0, 0], 0]);
  });

  it('handles no series and ragged series', () => {
    expect(stackTops([])).toEqual([]);
    expect(stackTops([[1], [0, 3]])).toEqual([0, 1]);
  });
});

describe('the stack gap (user decisions 267 and 269)', () => {
  it('is a 1 px border in the background colour', () => {
    expect(stackGap('#fff')).toEqual({ borderColor: '#fff', borderWidth: 1 });
  });

  it('goes on every stacked bar series under its own item style, and nowhere else', () => {
    const [stacked, hollow, alone, line] = withStackGap(
      [
        { type: 'bar', stack: 's', itemStyle: { color: '#123' } },
        { type: 'bar', stack: 's', itemStyle: { color: '#fff', borderColor: '#888', borderWidth: 2 } },
        { type: 'bar', itemStyle: { color: '#123' } },
        { type: 'line', stack: 's' },
      ],
      '#fff',
    ) as Record<string, unknown>[];
    expect(stacked).toEqual({ type: 'bar', stack: 's', pdStackGap: true, itemStyle: { color: '#123', borderColor: '#fff', borderWidth: 1 } });
    // A series with its own edge keeps it: ECharts draws borders inside the bar, so its neighbours' gaps still show at its joins.
    expect(hollow).toEqual({ type: 'bar', stack: 's', itemStyle: { color: '#fff', borderColor: '#888', borderWidth: 2 } });
    expect(alone).toEqual({ type: 'bar', itemStyle: { color: '#123' } });
    expect(line).toEqual({ type: 'line', stack: 's' });
    // A patterned series without an edge gets one in its own colour, not the gap.
    const [hatched] = withStackGap([{ type: 'bar', stack: 's', itemStyle: { color: '#c00', decal: { symbol: 'rect' } } }], '#fff') as Record<string, unknown>[];
    expect(hatched!['itemStyle']).toEqual({ color: '#c00', decal: { symbol: 'rect' }, borderColor: '#c00', borderWidth: 2 });
  });

  it('fits a bar that keeps 3 device pixels of fill inside its gap on both sides, at each device pixel ratio', () => {
    // The fill is the width less the gap on both sides (review 2026-12-05: the rule took the gap off once).
    expect(STACK_GAP_MIN_FILL_DEVICE_PX).toBe(3);
    expect([stackGapFits(4.9, 1), stackGapFits(5, 1)]).toEqual([false, true]);
    expect([stackGapFits(3.4, 2), stackGapFits(3.5, 2)]).toEqual([false, true]);
  });

  /** A laid-out chart as stackLayoutPatch reads it: one series per entry, bars at `xs` (left edges) `w` wide, `hs` tall. */
  type Fake = { stack?: string; gap?: boolean; border?: number; barWidth?: number; maxWidth?: number; xs: number[]; w: number; hs: number[]; data?: unknown[]; short?: PdShortShape };
  const laid = (series: Fake[], area = { x: 40, y: 10, width: 600, height: 200 }): StackLayoutChart => ({
    getModel: () => ({
      eachSeries: (cb) =>
        series.forEach((s, i) =>
          cb(
            {
              subType: 'bar',
              coordinateSystem: { getArea: () => area },
              get: (path) =>
                path === 'stack' ? (s.stack ?? 's') : path === 'pdStackGap' ? (s.gap ?? true) : path === 'barWidth' ? s.barWidth : path === 'barMaxWidth' ? s.maxWidth : path === 'data' ? (s.data ?? s.hs) : Array.isArray(path) ? (path[1] === 'borderColor' ? '#c00' : path[1] === 'pdShort' ? s.short : (s.border ?? 1)) : undefined,
              getData: () => ({ count: () => s.xs.length, getItemLayout: (k) => ({ x: s.xs[k], y: 200, width: s.w, height: -(s.hs[k] ?? 0) }) }),
            },
            i,
          ),
        ),
    }),
  });

  it('stackLayoutPatch gives a stack a whole-pixel width from its slot, 1 px under the slot, and settles (user decision 278)', () => {
    // Slots 10.4 px apart, ECharts' 20% gap: 8.32 px, drawn 8 px; a second pass changes nothing.
    const xs = [100.3, 110.7, 121.1];
    const p = stackLayoutPatch(laid([{ xs, w: 8.3, hs: [40, 30, 20] }]), 1);
    expect(p).toEqual({ series: [{ barWidth: 8 }] });
    expect(stackLayoutPatch(laid([{ xs, w: 8, hs: [40, 30, 20], barWidth: 8 }]), 1)).toBeNull();
    // A cap (barMaxWidth) and a slot with no gap: never wider than the cap, always 1 px under the slot.
    expect(stackLayoutPatch(laid([{ xs, w: 8, hs: [40, 30, 20], maxWidth: 6 }]), 1)).toEqual({ series: [{ barWidth: 6 }] });
    // A series alone (no stack) is left as ECharts lays it out.
    expect(stackLayoutPatch(laid([{ stack: '', xs, w: 8, hs: [40] }]), 1)).toBeNull();
  });

  it('stackLayoutPatch drops the gap where the whole-pixel bar is too thin for it, and puts it back where it fits', () => {
    const thin = [100, 104, 108];
    expect(stackLayoutPatch(laid([{ xs: thin, w: 3.2, hs: [40, 30, 20], barWidth: 3 }, { gap: false, border: 2, xs: thin, w: 3.2, hs: [40, 30, 20], barWidth: 3 }]), 1)).toEqual({ series: [{ itemStyle: { borderWidth: 0 } }, {}] });
    expect(stackLayoutPatch(laid([{ border: 0, xs: [100, 105, 110], w: 4, hs: [40, 30, 20], barWidth: 4 }]), 2)).toEqual({ series: [{ itemStyle: { borderWidth: 1 } }] });
  });

  it('stackLayoutPatch draws a short segment and a zero at their true height without the gap, keeps an own edge, and restores them (rule NEW-stack-top-true)', () => {
    const xs = [100, 110, 120, 130];
    const data = [40, { value: 2, itemStyle: { borderRadius: [4, 4, 0, 0] } }, 0, null];
    const p = stackLayoutPatch(laid([{ xs, w: 8, hs: [40, 2.4, 0, Number.NaN], barWidth: 8, data }]), 1)!;
    expect(stackMinSegmentPx(1, 1)).toBe(5);
    expect((p.series![0] as { data: unknown[] }).data).toEqual([
      40,
      // Square corners: a radius on a 2 px segment drew off-colour corner pixels (round 9, Debrief's Home).
      { value: 2, pdItemStyle: { borderRadius: [4, 4, 0, 0] }, itemStyle: { borderRadius: 0, borderWidth: 0 } },
      { value: 0, pdItemStyle: {}, itemStyle: { borderWidth: 0, borderRadius: 0 } },
      null,
    ]);
    // Patched: settled. Grown tall enough: its own style back.
    const patched = (p.series![0] as { data: unknown[] }).data;
    expect(stackLayoutPatch(laid([{ xs, w: 8, hs: [40, 2.4, 0, Number.NaN], barWidth: 8, data: patched }]), 1)).toBeNull();
    const grown = stackLayoutPatch(laid([{ xs, w: 8, hs: [40, 20, 0, Number.NaN], barWidth: 8, data: patched }]), 1)!;
    expect((grown.series![0] as { data: unknown[] }).data[1]).toEqual({ value: 2, itemStyle: { borderRadius: [4, 4, 0, 0] } });
    // A series with its own 2 px edge (Unknown's hollow outline): a 3 px segment keeps a 1 px edge and is drawn solid in the edge's
    // colour, its pattern off; a zero has no edge.
    const edged = stackLayoutPatch(laid([{ gap: false, border: 2, xs: [100, 110], w: 8, hs: [3, 0], barWidth: 8, data: [3, 0] }]), 1)!;
    const solid = { color: '#c00', decal: { symbol: 'rect', color: '#c00' } };
    expect((edged.series![0] as { data: unknown[] }).data).toEqual([{ value: 3, pdItemStyle: {}, itemStyle: { borderWidth: 1, borderRadius: 0, ...solid } }, { value: 0, pdItemStyle: {}, itemStyle: { borderWidth: 0, borderRadius: 0, ...solid } }]);
  });

  it('stackLayoutPatch keeps an all-small stack at its true height: the patch never moves a bar, it only changes styles', () => {
    const p = stackLayoutPatch(laid([0, 1, 2].map(() => ({ xs: [100], w: 480, hs: [1.2], barWidth: 480 }))), 1)!;
    for (const s of p.series as { barWidth?: number; data?: { value: number; itemStyle: { borderWidth: number } }[] }[]) {
      expect(s.barWidth).toBeUndefined();
      expect(s.data).toEqual([{ value: 1.2, pdItemStyle: {}, itemStyle: { borderWidth: 0, borderRadius: 0 } }]);
    }
  });

  it('crispStacks puts every horizontal edge on a whole device pixel, flush between segments, once (user decision 279)', () => {
    type Shape = { x: number; y: number; width: number; height: number };
    const el = (sh: Shape, lineWidth: number) => {
      const e = { shape: sh, style: { lineWidth, stroke: '#fff' }, setShape: (n: { y: number; height: number; x?: number; width?: number }) => void (e.shape = { ...e.shape, ...n }) };
      return e;
    };
    // Two segments of one stack laid out upward (negative heights) on fractional rows; ECharts insets each by half its border.
    const layouts = [
      { x: 10, y: 100.3, width: 8, height: -20.4 },
      { x: 10, y: 79.9, width: 8, height: -10.2 },
    ];
    const els = layouts.map((l) => el({ x: l.x + 0.5, y: l.y - 0.5, width: l.width - 1, height: l.height + 1 }, 1));
    let gapped = [true, true];
    const chart = (dpr: number): [StackLayoutChart, number] => [
      {
        getModel: () => ({
          eachSeries: (cb) =>
            layouts.forEach((l, i) =>
              cb({ subType: 'bar', get: (p) => (p === 'stack' ? 's' : p === 'pdStackGap' ? gapped[i] : undefined), getData: () => ({ count: () => 1, getItemLayout: () => l, getItemGraphicEl: () => els[i] }) }, i),
            ),
        }),
      },
      dpr,
    ];
    expect(crispStacks(...chart(1))).toBe(2);
    // Bottom 100, shared boundary 80, top 70: shapes 0.5 px inside them; the top's surface border goes above its value (outer top 69),
    // so its fill starts at the value, 70 (it started 1 px below, 2 device pixels at a ratio of 2). Its sides go outside the laid
    // width the same way (round 9, P2-11): the fill spans the laid 10 to 18, the ring 9 to 19.
    expect(els.map((e) => e.shape)).toEqual([
      { x: 9.5, y: 80.5, width: 9, height: 19 },
      { x: 9.5, y: 69.5, width: 9, height: 10 },
    ]);
    expect(crispStacks(...chart(1)), 'settled').toBe(0);
    // At a device pixel ratio of 2 the edges land on half CSS pixels: 100.5, 80, 69.5.
    crispStacks(...chart(2));
    expect(els.map((e) => [e.shape.y, e.shape.y + e.shape.height])).toEqual([
      [80.5, 100],
      [69, 79.5],
    ]);
    // Two segments that each draw their own edge (no surface gap between them): the upper one ends 1 px above the boundary.
    gapped = [false, false];
    crispStacks(...chart(1));
    expect(els.map((e) => [e.shape.y, e.shape.y + e.shape.height])).toEqual([
      [80.5, 99.5],
      [70.5, 78.5],
    ]);
    // A gapped segment under an edged one (Succeeded under Failed): both show their colour from the laid 10 to 18, the gapped one's
    // ring outside it and the edged one's edge inside it, so the stack is as wide as an all-gapped neighbour (round 9, P2-11: the
    // edged one was drawn 1 px in on each side and the busiest bar read thinner).
    gapped = [true, false];
    crispStacks(...chart(1));
    expect(els.map((e) => [e.shape.x, e.shape.width])).toEqual([
      [9.5, 9],
      [10.5, 7],
    ]);
    // A sliver on top (another series' tiny value, under a device pixel once snapped) does not take the lift: the segment under it
    // is the visible top, and its border goes above its value.
    layouts.push({ x: 10, y: 69.9, width: 8, height: -0.2 });
    els.push(el({ x: 10.5, y: 69.4, width: 7, height: 0.8 }, 1));
    gapped = [true, true, true];
    crispStacks(...chart(1));
    expect(els[1]!.shape.y).toBe(69.5);
    layouts.pop();
    els.pop();
    // A short segment of a gapped series has its border dropped (no stroke): it spans the laid width too, as the fill under it.
    gapped = [true, true];
    els[1]!.style.lineWidth = 0;
    els[1]!.shape = { x: 10, y: 79.9, width: 8, height: -10.2 };
    crispStacks(...chart(1));
    expect(els.map((e) => [e.shape.x, e.shape.width])).toEqual([
      [9.5, 9],
      [10, 8],
    ]);
    // A stack laid out at a fractional x (review of ea05e5867, P1-2): its sides on whole device pixels, so a 1 px outline never splits
    // across two columns. At a ratio of 1, 10.3 to 18.3 becomes 10 to 18; at 2, 10.5 to 18.5.
    els[1]!.style.lineWidth = 1;
    for (const l of layouts) l.x = 10.3;
    crispStacks(...chart(1));
    // The fill inside each 1 px ring: the shape less half the ring on each side.
    expect(els.map((e) => [e.shape.x + 0.5, e.shape.x + e.shape.width - 0.5])).toEqual([
      [10, 18],
      [10, 18],
    ]);
    crispStacks(...chart(2));
    expect(els.map((e) => [e.shape.x + 0.5, e.shape.x + e.shape.width - 0.5])).toEqual([
      [10.5, 18.5],
      [10.5, 18.5],
    ]);
  });

  it('crispStacks relies on ECharts\' BarView: shape = layout less min(border, width, height) / 2, moved by setShape (fails on an upgrade that changes it)', async () => {
    const [core, charts, components, renderers] = await Promise.all([import('echarts/core'), import('echarts/charts'), import('echarts/components'), import('echarts/renderers')]);
    core.use([charts.BarChart, components.GridComponent, renderers.SVGRenderer]);
    const chart = core.init(null, undefined, { renderer: 'svg', ssr: true, width: 300, height: 200 });
    chart.setOption({ animation: false, xAxis: { type: 'category', data: ['a', 'b'] }, yAxis: { type: 'value', max: 113 }, series: [
      { type: 'bar', stack: 's', pdStackGap: true, barWidth: 1.5, data: [41.7, 3], itemStyle: { borderColor: '#fff', borderWidth: 2 } },
      { type: 'bar', stack: 's', pdStackGap: true, barWidth: 1.5, data: [13.9, 7], itemStyle: { borderColor: '#fff', borderWidth: 2 } },
    ] });
    const laid = chart as unknown as StackLayoutChart;
    laid.getModel()!.eachSeries((s) => {
      const data = s.getData();
      for (let k = 0; k < data.count(); k += 1) {
        const l = data.getItemLayout(k)!;
        const sh = data.getItemGraphicEl!(k)!.shape!;
        const inset = Math.min(2, Math.abs(l.width!), Math.abs(l.height!)) / 2;
        expect([sh.x, sh.width, Math.min(sh.y, sh.y + sh.height), Math.abs(sh.height)].map((v) => +v.toFixed(6))).toEqual(
          [l.x! + inset, Math.abs(l.width!) - 2 * inset, Math.min(l.y!, l.y! + l.height!) + inset, Math.abs(l.height!) - 2 * inset].map((v) => +v.toFixed(6)),
        );
      }
    });
    expect(crispStacks(laid, 1)).toBeGreaterThan(0);
    // The moved shapes are what ECharts draws: every element's new top is a bar path's y in the SVG (within its rounding).
    const tops: number[] = [];
    laid.getModel()!.eachSeries((s) => {
      const data = s.getData();
      for (let k = 0; k < data.count(); k += 1) tops.push(data.getItemGraphicEl!(k)!.shape!.y);
    });
    const ys = [...chart.renderToSVGString().matchAll(/<path d="M[\d.]+ ([\d.]+)l[\d.]+ 0l0 (-?[\d.]+)/g)].map((m) => Number(m[1]));
    chart.dispose();
    expect(ys.length).toBe(4);
    for (const t of tops) expect(ys.some((y) => Math.abs(y - t) <= 0.06), `${t} in ${ys.join(' ')}`).toBe(true);
  });

  it('a short edged segment\'s style draws in real ECharts: a decal in the fill\'s own colour, no "none" (which threw)', async () => {
    const [core, charts, components, renderers] = await Promise.all([import('echarts/core'), import('echarts/charts'), import('echarts/components'), import('echarts/renderers')]);
    core.use([charts.BarChart, components.GridComponent, components.AriaComponent, renderers.SVGRenderer]);
    const chart = core.init(null, undefined, { renderer: 'svg', ssr: true, width: 200, height: 120 });
    const decal = { symbol: 'rect', symbolSize: 1, dashArrayX: [1, 3], dashArrayY: [1, 3], color: '#fff' };
    chart.setOption({ animation: false, aria: { enabled: true, decal: { show: true } }, xAxis: { type: 'category', data: ['a', 'b'] }, yAxis: { type: 'value' }, series: [
      { type: 'bar', stack: 's', data: [10, 20] },
      { type: 'bar', stack: 's', itemStyle: { color: '#c00', borderColor: '#c00', borderWidth: 2, decal }, data: [{ value: 1, itemStyle: { borderWidth: 0, color: '#c00', decal: { symbol: 'rect', color: '#c00' } } }, 5] },
    ] });
    expect(() => chart.renderToSVGString()).not.toThrow();
    chart.dispose();
  });

  it('a status segment too small for its look takes its short shape, in height or width, and gets its look back (decision 328)', () => {
    const dashes: PdShortShape = { cue: 'wide-cuts', fill: '#c00', surface: '#fff', fits: 9 };
    const xs = [100, 120, 140];
    const p = stackLayoutPatch(laid([{ gap: false, border: 2, short: dashes, xs, w: 16, hs: [30, 4, 8.9], barWidth: 16, data: [30, 4, 8.9] }]), 2)!;
    const data = (p.series[0] as { data: unknown[] }).data;
    // 30 px fits the hatch inside its edge; 4 and 8.9 px do not (a 2 px edge on both sides and one 5 px period need 9).
    expect(data[0]).toBe(30);
    expect(data[1]).toEqual({ value: 4, pdItemStyle: {}, itemStyle: shortCueStyle(dashes, 4, 2) });
    expect(data[2]).toEqual({ value: 8.9, pdItemStyle: {}, itemStyle: shortCueStyle(dashes, 8.9, 2) });
    expect(stackLayoutPatch(laid([{ gap: false, border: 2, short: dashes, xs, w: 16, hs: [30, 4, 8.9], barWidth: 16, data }]), 2), 'settled').toBeNull();
    // Bars too narrow for the look (a sparkline's 7 px): every segment is short, however tall.
    const narrow = stackLayoutPatch(laid([{ gap: false, border: 2, short: dashes, xs: [100, 109], w: 7, hs: [30, 4], barWidth: 7, data: [30, 4] }]), 1)!;
    expect((narrow.series[0] as { data: { itemStyle: unknown }[] }).data.map((d) => d.itemStyle)).toEqual([shortCueStyle(dashes, 30, 1), shortCueStyle(dashes, 4, 1)]);
    // Grown tall enough: its own style back.
    const grown = stackLayoutPatch(laid([{ gap: false, border: 2, short: dashes, xs, w: 16, hs: [30, 20, 20], barWidth: 16, data }]), 2)!;
    expect((grown.series[0] as { data: unknown[] }).data.slice(1)).toEqual([{ value: 4, itemStyle: {} }, { value: 8.9, itemStyle: {} }]);
  });

  it('shortCueStyle says what crispStacks draws: a cut row (its rhythm, no decal) at least 2 px tall (round 11 P2-1), or a 1 px hollow where one fits (decision 344)', () => {
    const shape = (cue: PdShortShape['cue']): PdShortShape => ({ cue, fill: '#5a6270', surface: '#fff', fits: 10 });
    // A cut row: the fill colour, square, the series' pattern off; crispStacks fills it with the row anchored to the bar.
    expect(shortCueStyle(shape('wide-cuts'), 1, 1)).toEqual({ color: '#5a6270', borderWidth: 0, borderRadius: 0, decal: { symbol: 'rect', color: '#5a6270' }, pdShortDraw: { need: 2, row: { fill: 3, cut: 2, ink: '#5a6270', surface: '#fff' } } });
    expect((shortCueStyle(shape('sparse-cuts'), 6, 2)['pdShortDraw'] as PdShortDraw).row).toEqual({ fill: SHORT_RHYTHM.sparse.fill, cut: SHORT_RHYTHM.sparse.cut, ink: '#5a6270', surface: '#fff' });
    // A hollow needs its two 1 px outline rows and a device pixel of surface between them: 3 px at a ratio of 1, 2.5 at 2.
    expect(shortCueStyle(shape('hollow'), 3, 1)).toEqual({ color: '#fff', borderColor: '#5a6270', borderWidth: 1, borderRadius: 0, decal: { symbol: 'rect', color: '#fff' }, pdShortDraw: { need: 3 } });
    expect(shortCueStyle(shape('hollow'), 2.5, 2)['borderWidth']).toBe(1);
    expect((shortCueStyle(shape('hollow'), 2.9, 1)['pdShortDraw'] as PdShortDraw).row).toEqual({ fill: 1, cut: 1, ink: '#5a6270', surface: '#fff' });
    expect((shortCueStyle(shape('hollow'), 2.4, 2)['pdShortDraw'] as PdShortDraw).need).toBe(2);
    // Every rhythm differs from every other (decision 328: a shape, not a shade).
    const rhythms = Object.values(SHORT_RHYTHM).map((r) => `${r.fill}/${r.cut}`);
    expect(new Set(rhythms).size).toBe(rhythms.length);
  });

  it('cutRowRuns centres a cut row on its bar: it starts and ends with fill, every cut whole (decision 344, round 10 P2-4)', () => {
    // 16 px of wide cuts (fill 3, cut 2): two cuts, the 3 px left over split between the two ends.
    expect(cutRowRuns(16, 3, 2)).toEqual([4, 2, 3, 2, 5]);
    // At a ratio of 2 the same bar is 32 device px: lengths in device px.
    expect(cutRowRuns(32, 6, 4)).toEqual([9, 4, 6, 4, 9]);
    // Narrower than a whole period on both sides: one cut, centred, with at least a device pixel of fill at each end.
    expect(cutRowRuns(7, 3, 2)).toEqual([2, 2, 3]);
    // No room for a cut between two fills: the row is solid, which the chart check reports.
    expect(cutRowRuns(3, 3, 2)).toEqual([3]);
    for (const w of [5, 8, 13, 40, 77]) for (const [f, c] of [[3, 2], [2, 4], [1, 1]] as const) {
      const runs = cutRowRuns(w, f, c);
      expect(runs.reduce((a: number, b: number) => a + b, 0), `${w} ${f}/${c}`).toBe(w);
      expect(runs.length % 2, `${w} ${f}/${c}: ends with fill`).toBe(1);
      expect(runs.filter((_, i) => i % 2 === 1).every((r) => r === c), `${w} ${f}/${c}: whole cuts`).toBe(true);
    }
  });

  it('shortRowBands stacks rows of at least the least row height, a surface row between two, ink first and last (round 12 P2-3)', () => {
    // At a ratio of 1: one row up to 4 px (a fifth pixel makes room for two of 2 with a surface row between).
    expect(shortRowBands(2, 1)).toEqual([2]);
    expect(shortRowBands(4, 1)).toEqual([4]);
    expect(shortRowBands(5, 1)).toEqual([2, 1, 2]);
    expect(shortRowBands(9, 1)).toEqual([3, 1, 2, 1, 2]);
    // The round-12 Thu: a 9.5 px Cancelled at a ratio of 2 (19 device px) is three rows, not one 19 px comb.
    expect(shortRowBands(19, 2)).toEqual([5, 2, 5, 2, 5]);
    for (const dpr of [1, 1.5, 2, 3])
      for (let h = 1; h <= 40; h += 1) {
        const bands = shortRowBands(h, dpr);
        const [f, c] = [Math.round(SHORT_ROW_MIN_PX * dpr), Math.max(1, Math.round(SHORT_ROW_CUT_PX * dpr))];
        expect(bands.reduce((a, b) => a + b, 0), `${h} at ${dpr}`).toBe(h);
        expect(bands.length % 2, `${h} at ${dpr}: ink first and last`).toBe(1);
        expect(bands.filter((_, i) => i % 2 === 1).every((b) => b === c), `${h} at ${dpr}: whole surface rows`).toBe(true);
        // No ink row tall enough to hold two: the short look stays a row at any height.
        expect(bands.filter((_, i) => i % 2 === 0).every((b) => b < 2 * f + c), `${h} at ${dpr}: rows`).toBe(true);
        if (bands.length > 1) expect(bands.filter((_, i) => i % 2 === 0).every((b) => b >= f), `${h} at ${dpr}: least row`).toBe(true);
      }
  });

  it('crispStacks draws a short status taller than one row as rows of its legend sample, anchored to its top (round 12 P2-3)', () => {
    type Shape = { x: number; y: number; width: number; height: number };
    const made: { runs: readonly number[]; bands: readonly number[]; bandOffset: number }[] = [];
    const rowImage = (runs: readonly number[], _ink: string, _surface: string, _offset: number, bands: readonly number[] = [1], bandOffset = 0) => {
      const img = { runs, bands, bandOffset };
      made.push(img);
      return img;
    };
    // A 9.5 px Cancelled alone, at a ratio of 2: 19 device rows from 181 (90.5 px).
    const l = { x: 10, y: 100, width: 16, height: -9.5 };
    const e = {
      shape: { x: l.x, y: l.y + l.height, width: l.width, height: -l.height } as Shape,
      style: { lineWidth: 0, stroke: 'none', fill: '#000' as unknown, decal: {} as unknown },
      setShape: (n: Partial<Shape>) => void (e.shape = { ...e.shape, ...n }),
      setStyle: (k: string, v: unknown) => void ((e.style as Record<string, unknown>)[k] = v),
    };
    const draw: PdShortDraw = { need: SHORT_ROW_MIN_PX, row: { fill: 2, cut: 4, ink: '#555', surface: '#fff' } };
    const chart: StackLayoutChart = {
      getModel: () => ({
        eachSeries: (cb) => cb({ subType: 'bar', get: (p) => (p === 'stack' ? 's' : undefined), getData: () => ({ count: () => 1, getItemLayout: () => l, getItemGraphicEl: () => e, getItemModel: () => ({ get: () => draw }) }) }, 0),
      }),
    };
    crispStacks(chart, 2, rowImage);
    // Its rows (device px), turned by its top modulo its height so a pattern from the drawing's origin starts them at the top.
    expect(made.map((m) => [m.runs, m.bands, m.bandOffset])).toEqual([[cutRowRuns(32, 4, 8), [5, 2, 5, 2, 5], 181 % 19]]);
  });

  it('crispStacks keeps a surface row under every short status, raises one too small to its least height and anchors its row to the bar (decision 344)', () => {
    type Shape = { x: number; y: number; width: number; height: number };
    const made: { runs: readonly number[]; ink: string; surface: string; offset: number }[] = [];
    // Cached by its runs, colours and turn, as the canvas one is.
    const rowImage = (runs: readonly number[], ink: string, surface: string, offset: number) => {
      const have = made.find((m) => m.ink === ink && m.offset === offset && m.runs.join() === runs.join());
      if (have) return have;
      const img = { runs, ink, surface, offset };
      made.push(img);
      return img;
    };
    // Succeeded 20 px, then a short Failed and a short Cancelled of 1.5 px each (3 device px at a ratio of 2): round 10 P2-3 drew the
    // Cancelled row straight on the Failed one (1.09:1 in grey).
    const layouts = [
      { x: 10, y: 100, width: 16, height: -20 },
      { x: 10, y: 80, width: 16, height: -1.5 },
      { x: 10, y: 78.5, width: 16, height: -1.5 },
    ];
    const draws: (PdShortDraw | undefined)[] = [undefined, { need: 1, row: { fill: 3, cut: 2, ink: '#c00', surface: '#fff' } }, { need: 1, row: { fill: 2, cut: 4, ink: '#555', surface: '#fff' } }];
    const els = layouts.map((l) => {
      const e = {
        shape: { x: l.x, y: l.y + l.height, width: l.width, height: -l.height } as Shape,
        style: { lineWidth: 0, stroke: 'none', fill: '#000' as unknown, decal: {} as unknown },
        pdRaised: undefined as number | undefined,
        setShape: (n: Partial<Shape>) => void (e.shape = { ...e.shape, ...n }),
        setStyle: (k: string, v: unknown) => void ((e.style as Record<string, unknown>)[k] = v),
      };
      return e;
    });
    const chart: StackLayoutChart = {
      getModel: () => ({
        eachSeries: (cb) =>
          layouts.forEach((l, i) =>
            cb({ subType: 'bar', get: (p) => (p === 'stack' ? 's' : p === 'pdStackGap' ? false : undefined), getData: () => ({ count: () => 1, getItemLayout: () => l, getItemGraphicEl: () => els[i], getItemModel: () => ({ get: () => draws[i] }) }) }, i),
          ),
      }),
    };
    crispStacks(chart, 2, rowImage);
    const span = els.map((e) => [e.shape.y, e.shape.y + e.shape.height]);
    // Bottom first: Succeeded 80-100; Failed gives 1 px to the gap and is raised to 1 px (78-79); Cancelled likewise (76-77).
    expect(span).toEqual([
      [80, 100],
      [78, 79],
      [76, 77],
    ]);
    // A surface row between each pair, every short status at least its least height.
    for (let k = 1; k < span.length; k += 1) expect(span[k - 1]![0]! - span[k]![1]!, `gap under ${k}`).toBeGreaterThanOrEqual(1);
    // How far the stack grew under each segment: the chart check allows the top that much above its value.
    expect(els.map((e) => e.pdRaised ?? 0)).toEqual([0, 0.5, 1]);
    // Each short row is one image of the bar's own width (device px), turned by the bar's left (20 device px) modulo that width so a
    // pattern from the drawing's origin starts it at the bar, the series' decal off.
    expect(made.map((m) => [m.runs, m.ink, m.offset])).toEqual([
      [cutRowRuns(32, 6, 4), '#c00', 20],
      [cutRowRuns(32, 4, 8), '#555', 20],
    ]);
    for (const e of els.slice(1)) {
      expect(e.style.fill).toMatchObject({ repeat: 'repeat', scaleX: 0.5, scaleY: 0.5 });
      expect(e.style.decal).toBeNull();
    }
    expect(crispStacks(chart, 2, rowImage), 'settled').toBe(0);
  });

  it('stackLayoutPatch judges a status segment by the height it is drawn at: less the 1 px gap it gives a segment under it (round 10 P2-5)', () => {
    const dashes: PdShortShape = { cue: 'wide-cuts', fill: '#c00', surface: '#fff', fits: 9 };
    // Alone (the bottom of its stack), 9 px fits a 2 px edge on both sides and one 5 px period: its tall look.
    expect(stackLayoutPatch(laid([{ gap: false, border: 2, short: dashes, xs: [100, 120], w: 16, hs: [9, 9], barWidth: 16 }]), 1)).toBeNull();
    // On a segment without a surface ring it gives 1 px to the gap and is drawn 8 px: short.
    const p = stackLayoutPatch(laid([{ gap: false, border: 0, xs: [100, 120], w: 16, hs: [20, 20], barWidth: 16 }, { gap: false, border: 2, short: dashes, xs: [100, 120], w: 16, hs: [9, 9], barWidth: 16 }]), 1)!;
    expect((p.series[1] as { data: { itemStyle: unknown }[] }).data[0]!.itemStyle).toEqual(shortCueStyle(dashes, 8, 1));
  });

  it('the short shapes draw in real ECharts and settle: Failed wide cuts, Cancelled sparse cuts, Unknown hollow (decision 328)', async () => {
    const [core, charts, components, renderers, outcome] = await Promise.all([import('echarts/core'), import('echarts/charts'), import('echarts/components'), import('echarts/renderers'), import('./outcome')]);
    core.use([charts.BarChart, components.GridComponent, components.LegendComponent, components.AriaComponent, renderers.SVGRenderer]);
    const c = { neutralBar: '#868f9d', neutralBarAlt: '#5a6270', danger: '#c00', surface1: '#ffffff' };
    const chart = core.init(null, undefined, { renderer: 'svg', ssr: true, width: 300, height: 200 });
    // A 160 px plot: 3 of 100 is 4.8 px, short for every look; 30 of 100 is 48 px, tall.
    chart.setOption({ animation: false, legend: {}, grid: { top: 20, bottom: 20, left: 20, right: 20 }, xAxis: { type: 'category', data: ['a', 'b'] }, yAxis: { type: 'value', max: 200 }, series: withStackGap([
      { name: 'Succeeded', type: 'bar', stack: 's', itemStyle: outcome.outcomeItemStyle('succeeded', c), data: [60, 60] },
      { name: 'Failed', type: 'bar', stack: 's', itemStyle: outcome.outcomeItemStyle('failed', c), data: [6, 60] },
      { name: 'Cancelled', type: 'bar', stack: 's', itemStyle: outcome.outcomeItemStyle('cancelled', c), data: [6, 30] },
      { name: 'Unknown', type: 'bar', stack: 's', itemStyle: outcome.outcomeItemStyle('unknown', c), data: [6, 30] },
    ], c.surface1) });
    // A row image as a data URL (no canvas in the test DOM): what the SVG renderer writes for a canvas.
    const made: string[] = [];
    const img = (runs: readonly number[], ink: string, surface: string) => {
      made.push(`${runs.join(',')}|${ink}|${surface}`);
      return `data:image/png;base64,${btoa(`${runs.join(',')}|${ink}`)}`;
    };
    const patch = stackLayoutPatch(chart as unknown as StackLayoutChart, 1, img)!;
    chart.setOption(patch);
    const short = (i: number) => (patch.series[i] as { data: { itemStyle?: Record<string, unknown> }[] }).data[0]!.itemStyle!;
    expect((short(1)['pdShortDraw'] as PdShortDraw).row).toMatchObject({ fill: 3, cut: 2 });
    expect((short(2)['pdShortDraw'] as PdShortDraw).row).toMatchObject({ fill: 2, cut: 4 });
    expect([short(3)['color'], short(3)['borderColor'], short(3)['borderWidth']]).toEqual(['#ffffff', '#868f9d', 1]);
    // The tall ones keep their look (no item override).
    expect((patch.series[2] as { data: unknown[] }).data[1]).toBe(30);
    // Each status's legend key shows its short look too (user decision 351): a 16 px row of its rhythm beside its name, Succeeded's solid.
    expect(made).toEqual([`16|#868f9d|#868f9d`, `${cutRowRuns(16, 3, 2).join(',')}|#c00|#ffffff`, `${cutRowRuns(16, 2, 4).join(',')}|#5a6270|#ffffff`, `${cutRowRuns(16, 1, 1).join(',')}|#868f9d|#ffffff`]);
    const legend = patch.legend as { formatter: (n: string) => string; textStyle: { rich: Record<string, { width: number; height: number }> } };
    expect(['Succeeded', 'Failed', 'Cancelled', 'Unknown', 'Other'].map(legend.formatter)).toEqual(['{pdk0|} Succeeded', '{pdk1|} Failed', '{pdk2|} Cancelled', '{pdk3|} Unknown', 'Other']);
    expect(legend.textStyle.rich['pdk1']).toMatchObject({ width: 16, height: 2 });
    const svg = chart.renderToSVGString();
    for (const m of made) expect(svg).toContain(btoa(m.split('|').slice(0, 2).join('|')));
    expect(stackLayoutPatch(chart as unknown as StackLayoutChart, 1, img), 'settled').toBeNull();
    // A new ratio draws the rows again, from the app's own formatter, never the wrapped one.
    const again = stackLayoutPatch(chart as unknown as StackLayoutChart, 2, img)!;
    expect((again.legend as { formatter: (n: string) => string }).formatter('Failed')).toBe('{pdk1|} Failed');
    chart.dispose();
  });

  it('plotArea is the grid ECharts laid out, or null before', () => {
    expect(plotArea(laid([{ xs: [1], w: 1, hs: [1] }], { x: 3, y: 4, width: 500, height: 90 }))).toEqual({ x: 3, y: 4, width: 500, height: 90 });
    expect(plotArea({ getModel: () => ({ eachSeries: () => undefined }) })).toBeNull();
    // An instance with no option yet has no model (ECharts' getModel() before the first setOption): nothing read, nothing thrown.
    expect([plotArea({ getModel: () => undefined }), stackLayoutPatch({ getModel: () => undefined }, 1)]).toEqual([null, null]);
  });

  it('maxBucketsForWidth gives a bar 6 px of its slot (5 px drawn after a whole-pixel width), 9 px for a patterned chart', () => {
    expect([MIN_BAR_PX, BUCKET_BAR_PX, PATTERN_BAR_PX]).toEqual([4, 6, 9]);
    expect([maxBucketsForWidth(1000), maxBucketsForWidth(137), maxBucketsForWidth(0), maxBucketsForWidth(1000, 1), maxBucketsForWidth(1000, 0.8, PATTERN_BAR_PX)]).toEqual([133, 18, 1, 166, 88]);
    for (const w of [137, 480, 1100]) expect(stackGapFits(Math.floor((w / maxBucketsForWidth(w)) * 0.8), 1)).toBe(true);
  });

  it('withPatternEdge edges a patterned style in its own colour, and leaves others alone (rule NEW-pattern-has-edge)', () => {
    expect(withPatternEdge({ color: '#c00', decal: { symbol: 'rect' } })).toEqual({ color: '#c00', decal: { symbol: 'rect' }, borderColor: '#c00', borderWidth: PATTERN_EDGE_PX });
    expect(PATTERN_EDGE_PX).toBe(2);
    expect(withPatternEdge({ color: '#c00' })).toEqual({ color: '#c00' });
    expect(withPatternEdge({ color: '#fff', decal: {}, borderColor: '#888', borderWidth: 2 })).toEqual({ color: '#fff', decal: {}, borderColor: '#888', borderWidth: 2 });
  });
});

describe('canvasRowImage paints the bands of a stacked short status (round 13 P2-2)', () => {
  afterEach(() => vi.restoreAllMocks());

  /** A 2D context that paints into a grid of colours, clipped to the canvas like a real one. */
  function paintingCanvas(): void {
    const real = document.createElement.bind(document);
    vi.spyOn(document, 'createElement').mockImplementation((tag: string, o?: ElementCreationOptions) => {
      if (tag !== 'canvas') return real(tag, o);
      const c = { width: 0, height: 0, grid: [] as string[][], getContext: () => ctx } as unknown as HTMLCanvasElement & { grid: string[][] };
      const ctx = {
        fillStyle: '',
        fillRect(x: number, y: number, w: number, h: number) {
          if (c.grid.length !== c.height) c.grid = Array.from({ length: c.height }, () => Array.from({ length: c.width }, () => ''));
          for (let yy = Math.max(0, y); yy < Math.min(c.height, y + h); yy += 1)
            for (let xx = Math.max(0, x); xx < Math.min(c.width, x + w); xx += 1) c.grid[yy]![xx] = this.fillStyle;
        },
      };
      return c;
    });
  }
  const rowsOf = (img: unknown) => (img as { grid: string[][] }).grid.map((r) => r.map((p) => (p === 'I' ? '#' : '.')).join(''));

  it('starts its bands at the turn and wraps the band that crosses the bottom back to the top', () => {
    paintingCanvas();
    // Runs ink 2, cut 1, ink 2; bands ink 2, cut 1, ink 2 (5 rows), turned down by 1: ink rows 1-2, cut row 3, ink row 4 and row 0.
    const img = canvasRowImage([2, 1, 2], 'I', 'S', 0, [2, 1, 2], 1);
    expect(rowsOf(img)).toEqual(['##.##', '##.##', '##.##', '.....', '##.##']);
  });

  it('turns the runs right and wraps them at the end', () => {
    paintingCanvas();
    // Turned right by 1: what falls off the right end comes back at column 0.
    const img = canvasRowImage([2, 1, 2], 'I', 'T', 1, [2, 1, 2], 0);
    expect(rowsOf(img)).toEqual(['###.#', '###.#', '.....', '###.#', '###.#']);
  });
});
