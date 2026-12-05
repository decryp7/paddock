import { legendKeyStyle, seriesMarkStyle } from '@decryp7/paddock-ui/testing';
import type { EChartsCoreOption } from 'echarts/core';
import { MIN_BOX_OUTLINE_PX } from '../timeline/histogram';
import { applyLevelOutlines, outlineShape, type OutlineApi } from './level-outline';

interface S {
  type: string;
  name: string;
  stack?: string;
  data: unknown[];
  itemStyle?: { borderColor?: string; borderWidth?: number };
  debriefOutline?: string;
  tooltip?: { show: boolean };
  silent?: boolean;
  renderItem?: (params: unknown, api: OutlineApi) => unknown;
}

const option = (points: number): EChartsCoreOption => ({
  legend: { top: 0 },
  series: [
    { type: 'bar', name: 'Warning', stack: 'events', itemStyle: { color: '#a60' }, data: Array.from({ length: points }, (_, i) => [i * 1000, 2]) },
    { type: 'bar', name: 'Information', stack: 'events', debriefOutline: '#667', itemStyle: { color: '#dde' }, data: Array.from({ length: points }, (_, i) => [i * 1000, i % 4 === 0 ? 0 : 5]) },
  ],
});
const drawn = (o: EChartsCoreOption): S[] => (o as { series: S[] }).series;
const barPx = (plot: number, points: number) => (plot / points) * 0.8;

describe('applyLevelOutlines at real bar widths', () => {
  /** A fake custom-series api: x in ms maps to px at `pxPerMs` plus an offset; y maps to 100 - y * 4 (a half pixel off the grid). */
  const api = (row: number[], pxPerMs: number, offset = 0.37): OutlineApi => ({
    value: (dim) => row[dim] ?? NaN,
    coord: ([x, y]) => [x * pxPerMs + offset, 100.5 - y * 4],
    size: ([dx]) => [dx * pxPerMs],
  });

  it('outlines a quiet level with one silent custom series, out of the tooltip, and never a box stroke on the bar itself', () => {
    const series = drawn(applyLevelOutlines(option(300), 1100));
    const info = series.find((s) => s.name === 'Information')!;
    expect(info.itemStyle?.borderColor, 'the bar itself draws no outline stroke (its border is only the gap)').not.toBe('#667');
    expect(info.debriefOutline, 'the flag never reaches ECharts').toBeUndefined();
    const outline = series.find((s) => s.type === 'custom')!;
    expect(outline.name).toBe('Information (outline)');
    expect([outline.silent, outline.tooltip]).toEqual([true, { show: false }]);
    // [x, segment bottom, segment top] on the stack (Warning 2 under Information 5); no segment where Information is 0.
    expect(outline.data.slice(0, 2)).toEqual([[0, 2, 2, 0], [1000, 2, 7, 0]]);
  });

  it('draws a 1 px cap on the segment top of a thin bar, on whole pixels (full colour, not antialiased)', () => {
    const outline = drawn(applyLevelOutlines(option(300), 1100)).find((s) => s.type === 'custom')!;
    const shape = outline.renderItem!(null, api([1000, 2, 7], 0.003)) as { shape: { x: number; y: number; width: number; height: number }; style: { fill: string } };
    expect(shape.style.fill).toBe('#667');
    expect(shape.shape.height).toBe(1);
    for (const v of [shape.shape.x, shape.shape.y, shape.shape.width]) expect(Number.isInteger(v), `${v} is on the pixel grid`).toBe(true);
    // No segment, no cap.
    expect(outline.renderItem!(null, api([0, 2, 2], 0.003))).toBeNull();
  });

  it('strokes a 1 px box on bars 6 px wide or more, on the half pixel inside whole-pixel edges', () => {
    expect(barPx(1100, 100)).toBeGreaterThanOrEqual(MIN_BOX_OUTLINE_PX);
    const series = drawn(applyLevelOutlines(option(100), 1100));
    expect(series.find((s) => s.name === 'Information')?.itemStyle).toEqual({ color: '#dde' });
    const outline = series.find((s) => s.type === 'custom')!;
    const box = outline.renderItem!(null, api([1000, 2, 7], 0.011)) as { shape: { x: number; y: number; width: number; height: number }; style: { stroke: string; lineWidth: number; fill: string } };
    expect(box.style).toEqual({ fill: 'none', stroke: '#667', lineWidth: 1 });
    expect([box.shape.x % 1, box.shape.y % 1]).toEqual([0.5, 0.5]);
    expect([Number.isInteger(box.shape.width), Number.isInteger(box.shape.height)]).toEqual([true, true]);
  });

  it('flips from cap to box at the threshold for the same data', () => {
    const points = 200;
    const shapeAt = (plot: number) => (drawn(applyLevelOutlines(option(points), plot)).find((s) => s.type === 'custom')!.renderItem!(null, api([1000, 2, 7], plot / points / 1000)) as { style: { stroke?: string } }).style.stroke;
    expect(shapeAt((points * MIN_BOX_OUTLINE_PX) / 0.8 + 1)).toBe('#667');
    expect(shapeAt((points * MIN_BOX_OUTLINE_PX) / 0.8 - 5)).toBeUndefined();
  });

  it('outlineShape: the cap and the box cover every pixel the bar touches, so no antialiased bar edge shows outside them', () => {
    // The bar ECharts draws spans cx +- width / 2 and starts at yTop, on fractional pixels; its partly covered edge columns and its
    // partly covered top row read at a share of the fill's contrast (Other's thin bars measured 1.5 to 1.7:1 at the top edge).
    const a = api([1000, 2, 7], 0.003);
    const [cx = 0, yTop = 0] = a.coord([1000, 7]);
    const half = ((a.size([1000, 0])[0] ?? 0) * 0.8) / 2;
    const cap = outlineShape(a, 1000, '#667', false)!;
    expect(cap.shape.x, 'the cap starts at or left of the bar').toBeLessThanOrEqual(cx - half);
    expect(cap.shape.x + cap.shape.width, 'and ends at or right of it').toBeGreaterThanOrEqual(cx + half);
    expect(cap.shape.y, 'its row is the bar\'s first, partly covered one').toBe(Math.floor(yTop));
    const b = api([1000, 2, 7], 0.011);
    const [bx = 0, bTop = 0] = b.coord([1000, 7]);
    const bHalf = ((b.size([1000, 0])[0] ?? 0) * 0.8) / 2;
    const box = outlineShape(b, 1000, '#667', true)!;
    expect(box.shape.x - 0.5).toBeLessThanOrEqual(bx - bHalf);
    expect(box.shape.x - 0.5 + box.shape.width + 1).toBeGreaterThanOrEqual(bx + bHalf);
    expect(box.shape.y - 0.5).toBe(Math.floor(bTop));
  });

  it('reads data items that carry their own style ({ value, itemStyle }), as Home\'s rounded stack tops do', () => {
    const items: EChartsCoreOption = {
      series: [
        { type: 'bar', name: 'Warning', stack: 'events', data: [{ value: [0, 2], itemStyle: { borderRadius: 0 } }, { value: [1000, 2], itemStyle: { borderRadius: 0 } }] },
        { type: 'bar', name: 'Information', stack: 'events', debriefOutline: '#667', data: [{ value: [0, 5], itemStyle: { borderRadius: [2, 2, 0, 0] } }, { value: [1000, null] }] },
      ],
    };
    const outline = drawn(applyLevelOutlines(items, 1100)).find((s) => s.type === 'custom')!;
    // [x, segment bottom, segment top, the segment on it]: Information 5 on Warning 2, nothing where it is empty. Read as nothing, no
    // outline was drawn (Home's quiet levels lost theirs when their data became styled items).
    expect(outline.data).toEqual([[0, 2, 7, 0], [1000, 2, 2, 0]]);
  });

  it('outlineShape: under another segment the outline starts on the first whole row below the gap border (user decisions 267 and 269)', () => {
    // A value is 4 px; the segment top lands at y 72.5, so the 1 px gap border covers rows 72 and 73 by half each.
    const at = (pxPerMs: number, row: number[], dpr = 1) =>
      outlineShape({ value: (d) => row[d] ?? NaN, coord: ([x = 0, y = 0]) => [x * pxPerMs + 0.37, 100.5 - y * 4], size: ([dx = 0, dy = 0]) => [dx * pxPerMs, dy * 4] }, 1000, '#667', false, dpr)!;
    const [alone, under] = [at(0.006, [1000, 2, 7, 0]), at(0.006, [1000, 2, 7, 5])];
    expect([alone.shape.y, under.shape.y]).toEqual([72, 73]);
    // A stack too dense for the border has none (stackGapPatch): a 2.4 px bar at a device pixel ratio of 1 keeps its outline at the top row,
    // and the same bar at a ratio of 2 too (1.4 px of fill is 2.8 device pixels, under 3).
    expect(at(0.003, [1000, 2, 7, 5]).shape.y).toBe(alone.shape.y);
    expect(at(0.003, [1000, 2, 7, 5], 2).shape.y).toBe(alone.shape.y);
  });

  it('a legend toggle recomputes the outlines from the shown series only (user decision 269)', () => {
    const shown = drawn(applyLevelOutlines(option(4), 1100)).find((s) => s.type === 'custom')!;
    expect(shown.data[1]).toEqual([1000, 2, 7, 0]);
    // Warning hidden: Information sits on the axis, as ECharts draws it, and the legend keeps the choice.
    const o = applyLevelOutlines(option(4), 1100, { selected: { Warning: false } });
    expect(drawn(o).find((s) => s.type === 'custom')!.data[1]).toEqual([1000, 0, 5, 0]);
    expect((o as { legend: { selected: Record<string, boolean> } }).legend.selected).toEqual({ Warning: false });
    // Information hidden: its outline draws nothing.
    const gone = applyLevelOutlines(option(4), 1100, { selected: { Information: false } });
    expect(drawn(gone).find((s) => s.type === 'custom')!.data.every((r) => (r as number[])[1] === (r as number[])[2])).toBe(true);
  });

  it('outlineShape: a segment under a pixel tall is a box of height 0, drawn as one whole-pixel row', () => {
    const box = outlineShape(api([1000, 2, 2.05], 0.011), 1000, '#667', true)!;
    expect(box.shape.height).toBe(0);
    expect(box.shape.y % 1).toBe(0.5);
  });

  it('keeps the added outlines out of the legend, and leaves an option without quiet levels untouched', () => {
    const o = applyLevelOutlines(option(300), 1100) as { legend: { data: { name: string }[] } };
    expect(o.legend.data.map((e) => e.name)).toEqual(['Warning', 'Information']);
    const plain: EChartsCoreOption = { series: [{ type: 'bar', name: 'Error', data: [[0, 1]] }] };
    expect(applyLevelOutlines(plain, 1100)).toBe(plain);
  });

  it('the legend key of an outlined series shows the outline (the bar draws its outline through the custom series)', () => {
    for (const points of [100, 300]) {
      const o = applyLevelOutlines(option(points), 1100);
      const key = legendKeyStyle(o, 'Information');
      expect(key).toMatchObject({ borderColor: '#667', borderWidth: 1 });
      expect(key.color).toBe(seriesMarkStyle(o, 'Information').color);
      expect(legendKeyStyle(o, 'Warning').borderColor).toBeUndefined();
    }
  });
});
