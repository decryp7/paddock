import { Component, signal } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import * as echarts from 'echarts';
import type { EChartsCoreOption } from 'echarts/core';
import { PD_ECHARTS, type PdChartInstance } from '@decryp7/paddock-ui/chart';
import { ChartData } from '../core/api.types';
import { CHART_GRID, buildOption } from './chart-option';
import { ChartTokens } from './chart-theme';
import { EChart, plotBoxGrids } from './echart';
import { settle, settleUntil } from '../../testing/helpers';
import { at } from '../../testing/must';

// The real ECharts lays the chart out here (server-side rendering, no canvas), under the paddock theme pd-chart registers:
// the fake of the other specs has no layout, and the layout is what this file checks.
const WIDTH = 288;
const HEIGHT = 160;
const real: echarts.ECharts[] = [];
const realEcharts = async () => ({
  init: (_element: HTMLElement, theme?: string) => {
    const chart = echarts.init(null, theme, { renderer: 'svg', ssr: true, width: WIDTH, height: HEIGHT });
    real.push(chart);
    return chart as unknown as PdChartInstance;
  },
  registerTheme: (name: string, theme: object) => echarts.registerTheme(name, theme),
});

const TOKENS: ChartTokens = {
  text: '#e6e6e6',
  muted: '#a0a0a0',
  faint: '#8a8a8a',
  grid: '#2a2a2a',
  border: '#3a3a3a',
  tooltipBg: '#111111',
  accentSoft: 'rgba(0,0,255,.1)',
  accent: '#0000ff',
  series: ['#4e79a7', '#f28e2b', '#59a14f', '#e15759'],
  other: '#777777',
  surface: '#1b1b1b',
  quietEdge: '#555555',
  levels: { Verbose: '#666666', Debug: '#777777', Information: '#4e79a7', Warning: '#f28e2b', Error: '#e15759', Fatal: '#b07aa1' },
  markers: { start: '#59a14f', stop: '#e15759', fatal: '#b07aa1' },
  fontSans: 'sans-serif',
  fontMono: 'monospace',
};

const MINUTE = 60_000;
/** Five minutes of 2 s samples for three processes, the window ending at `to` (the Process Monitor's live chart). */
function window5m(to: number): ChartData {
  const from = to - 5 * MINUTE;
  const points = (k: number): [number, number | null][] => Array.from({ length: 151 }, (_, i) => [from + i * 2000, 10 + ((i * 7 + k) % 30)]);
  return {
    def: { id: 'cpu', title: 'CPU', y: 'avg(cpu)', bucket: 'auto', splitBy: ['process'], type: 'line', unit: '%' },
    from,
    to,
    bucketMs: 2000,
    series: ['OrderService.exe · 4120', 'Worker.exe · 5232', 'sqlservr.exe · 1880'].map((key, k) => ({ key, points: points(k) })),
    lifecycle: [],
  };
}

@Component({ selector: 'debrief-layout-host', imports: [EChart], template: `<debrief-echart label="CPU" [options]="opts()" />` })
class LayoutHost {
  readonly opts = signal<EChartsCoreOption>({ series: [] });
}

/** Where the x axis' ends are drawn (px): the plot box's left and right edges. */
function plotEdges(chart: echarts.ECharts, data: ChartData): [number, number] {
  const left = chart.convertToPixel({ xAxisIndex: 0 }, data.from) as unknown as number;
  const right = chart.convertToPixel({ xAxisIndex: 0 }, data.to) as unknown as number;
  return [Math.round(left), Math.round(right)];
}

describe('EChart layout under the paddock theme', () => {
  beforeEach(() => {
    real.length = 0;
    TestBed.configureTestingModule({ providers: [{ provide: PD_ECHARTS, useValue: realEcharts }] });
  });
  afterEach(() => real.forEach((c) => c.dispose()));

  // The Process Monitor's tooltip was dead after Pause: its window then ended between two minute ticks, ECharts 6 labels
  // that end too (Time.js adds a tick at the extent's max), and the theme's grid.containLabel shrank the plot to fit
  // that label, so the plot ended left of where the pointer was. Debrief's grid insets are the plot box (chart-card
  // places its overlays by them); they must not move with the axis labels.
  it('keeps the plot box at the grid insets whether the window ends on a tick or between ticks', async () => {
    const fixture = TestBed.createComponent(LayoutHost);
    await settle(fixture);
    const onTick = window5m(30_000 * MINUTE);
    const betweenTicks = window5m(30_000 * MINUTE + 2000);
    const expected: [number, number] = [CHART_GRID.left, WIDTH - CHART_GRID.rightLabelled];

    fixture.componentInstance.opts.set(buildOption(onTick, TOKENS, 'utc', new Map()));
    await settleUntil(fixture, () => expect(real.length).toBe(1));
    const chart = at(real, 0);
    const edges = { onTick: plotEdges(chart, onTick), betweenTicks: [0, 0] };
    fixture.componentInstance.opts.set(buildOption(betweenTicks, TOKENS, 'utc', new Map()));
    await settle(fixture);
    edges.betweenTicks = plotEdges(chart, betweenTicks);
    fixture.destroy();
    // ECharts' brush debounces its event with a 0 ms timer; let it run before the leak check.
    await settle();
    expect(edges, 'the plot box (left and right edge, px) moved off the grid insets').toEqual({ onTick: expected, betweenTicks: expected });
  });
});

describe('plotBoxGrids', () => {
  it('makes every grid a plot box unless the grid says containLabel itself', () => {
    const none = { series: [] };
    expect(plotBoxGrids(none)).toBe(none);
    expect(plotBoxGrids({ grid: { left: 56 } })).toEqual({ grid: { left: 56, containLabel: false } });
    expect(plotBoxGrids({ grid: [{ left: 48 }, { left: 48, containLabel: true }] })).toEqual({ grid: [{ left: 48, containLabel: false }, { left: 48, containLabel: true }] });
  });
});
