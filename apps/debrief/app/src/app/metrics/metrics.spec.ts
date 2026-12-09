import { Component, signal } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import { FakeECharts } from '../../testing/fake-echarts';
import type { EChartsCoreOption } from 'echarts/core';
import { all, buttonByText, el, FakeDock, provideFakeDock, provideTinyBackend, settle, text, tinyBackend, typeInto, manualFrames, settleUntil } from '../../testing/helpers';
import { ChartData, ChartDef } from '../core/api.types';
import { WorkspaceStore } from '../core/workspace.store';
import { ChartCard } from './chart-card';
import { buildOption, HALO_BLUR_PX, LINE_Z, LIVE_UPDATE_MS, liveOption } from './chart-option';
import { DebriefBackend } from '../core/backend';
import { LiveTail } from '../workspace/live-tail';
import { chartTokensOf, ChartTheme, ChartTokens } from './chart-theme';
import { UiPrefsStore } from '../core/workspace/ui-prefs.store';
import { ChartPointMenu, EChart, pointOf } from './echart';
import { NoteActions } from '../notes/note-actions';
import { ContextMenuService } from '../ui/context-menu.service';
import { MetricsView } from './metrics-view';
import { TimeCursor } from '../analysis/time-cursor';
import { at, must } from '../../testing/must';
import { otherDecal } from '../shared/colors';
import { RESIZE_SETTLE_MS } from '../shared/bucket-count';

// Through DI, not vi.mock('echarts/core'): with shared module graphs (isolate: false) a module mock only applies
// when no earlier spec in the worker has loaded echarts, which made these tests flaky.
const charts = new FakeECharts();
beforeEach(() => {
  charts.reset();
  TestBed.configureTestingModule({ providers: [charts.provider] });
});

const TOKENS: ChartTokens = {
  text: '#fff',
  muted: '#aaa',
  faint: '#888',
  grid: '#222',
  border: '#333',
  tooltipBg: '#111',
  accentSoft: 'rgba(0,0,255,.1)',
  accent: '#00f',
  series: ['#1', '#2', '#3', '#4'],
  other: '#o',
  surface: '#bg1',
  quietEdge: '#qe',
  levels: { Verbose: '#v', Debug: '#d', Information: '#i', Warning: '#w', Error: '#e', Fatal: '#f' },
  markers: { start: '#s', stop: '#x', fatal: '#f' },
  fontSans: 'sans',
  fontMono: 'mono',
};

const def = (patch: Partial<ChartDef> = {}): ChartDef => ({ id: 'c', title: 'C', y: 'avg(cpu)', bucket: '1m', splitBy: ['MachineName'], type: 'line', unit: '%', ...patch });
const data = (keys: string[], patch: Partial<ChartDef> = {}): ChartData => ({
  def: def(patch),
  from: 0,
  to: 120_000,
  bucketMs: 60_000,
  series: keys.map((key, i) => ({ key, points: [[0, i + 1], [60_000, null]] })),
  lifecycle: [
    { kind: 'fatal', ts: 30_000, group: 'A', id: 1 },
    { kind: 'custom', ts: 40_000, group: 'B', id: 2 },
  ],
});

// eslint-disable-next-line @typescript-eslint/no-explicit-any -- ECharts options are deeply nested loose objects; tests probe them structurally.
type Opt = Record<string, any>;

describe('buildOption', () => {
  it('shifts overlapping end labels and wraps the legend with headroom', () => {
    const few = buildOption(data(['a', 'b']), TOKENS, 'utc', new Map()) as Opt;
    expect(few['series'][0]['labelLayout']).toEqual({ moveOverlap: 'shiftY', hideOverlap: true });
    expect(few['legend'].type).toBe('plain');
    const many = buildOption(data(['a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i']), TOKENS, 'utc', new Map()) as Opt;
    expect(many['legend'].type).toBe('plain');
    expect(many['grid'].top).toBeGreaterThan(few['grid'].top);
  });

  it('draws a bar across its bucket, from its start to its end, as Grafana and Kibana do (round 9, P2-12)', () => {
    const o = buildOption(data(['a'], { type: 'bar' }), TOKENS, 'utc', new Map()) as Opt;
    // The bucket [0, 60 s) is centred on 30 s, so the bar spans the bucket, never [-30 s, 30 s).
    expect(o['series'][0]['data'][0]).toEqual([30_000, 1, 0]);
    // A note on the bar names its bucket's start.
    expect(pointOf(o['series'][0]['data'][0])).toEqual({ at: 0, value: 1 });
    const line = buildOption(data(['a']), TOKENS, 'utc', new Map()) as Opt;
    expect(line['series'][0]['data'][0]).toEqual([0, 1]);
    // The pointer names the bucket by its start.
    expect(o['xAxis'].axisPointer.label.formatter({ value: 30_000 })).toBe(line['xAxis'].axisPointer.label.formatter({ value: 0 }));
  });

  it('colours up to four series and labels line ends', () => {
    const o = buildOption(data(['a', 'b']), TOKENS, 'utc', new Map([['fatal', 'Fatal']])) as Opt;
    expect(o['series'].map((s: Opt) => s['color'])).toEqual(['#1', '#2']);
    expect(o['series'][0]['endLabel'].show).toBe(true);
    expect(o['series'][0]['markLine'].data).toHaveLength(2);
    expect(o['series'][0]['markLine'].data[0]).toMatchObject({ xAxis: 30_000, name: 'Fatal · A', lineStyle: { color: '#f' } });
    expect(o['series'][0]['markLine'].data[1].lineStyle.color).toBe('#aaa');
    // A lifecycle line casts no halo (user decision 329): one in the surface colour washed out the bars it crossed (round 9, P2-10);
    // pd-chart draws it beneath the data.
    for (const m of o['series'][0]['markLine'].data) {
      expect(m.lineStyle.shadowBlur).toBeUndefined();
      expect(m.lineStyle.shadowColor).toBeUndefined();
    }
    expect(o['series'][1]['markLine']).toBeUndefined();
    expect(o['xAxis']).toMatchObject({ type: 'time', min: 0, max: 120_000 });
    expect(o['grid'].right).toBe(130);
    expect(o['tooltip'].valueFormatter(12.345)).toBe('12.3 %');
    expect(o['tooltip'].valueFormatter(null)).toBe('—');
    expect(o['xAxis'].axisLabel.formatter(Date.UTC(2026, 9, 14, 10, 41))).toBe('10:41');
    expect(o['xAxis'].axisPointer.label.formatter({ value: Date.UTC(2026, 9, 14, 10, 41) })).toBe('14 Oct 10:41:00.000');
    expect(o['yAxis'].axisLabel.formatter(2500)).toBe('2500');
  });

  it('labels no window end on the time axis (ECharts 6 would label a mid-tick end beside the last real tick)', () => {
    const o = buildOption(data(['a']), TOKENS, 'utc', new Map()) as Opt;
    expect([o['xAxis'].axisLabel.showMinLabel, o['xAxis'].axisLabel.showMaxLabel]).toEqual([false, false]);
  });

  it('folds extra line series into thin neutral "Other" lines', () => {
    const o = buildOption(data(['a', 'b', 'c', 'd', 'e', 'f']), TOKENS, 'utc', new Map()) as Opt;
    const s = o['series'] as Opt[];
    expect(s.map((x) => x['name'])).toEqual(['a', 'b', 'c', 'd', 'Other', 'Other']);
    expect(at(s, 4)['color']).toBe('#o');
    expect(at(s, 4)['lineStyle'].width).toBe(1);
    expect(at(s, 4)['endLabel']).toBeUndefined();
    // Under the named lines, at full opacity (a translucent line would fall under 3:1 where it is drawn), and without a halo.
    expect(at(s, 4)['z']).toBe(LINE_Z.other);
    expect(at(s, 4)['lineStyle'].opacity).toBeUndefined();
    expect(at(s, 4)['lineStyle'].shadowBlur).toBeUndefined();
    expect(at(s, 0)['z']).toBe(LINE_Z.named);
    expect(LINE_Z.other).toBeLessThan(LINE_Z.named);
    // A named line: 2 px, with a halo in the surface colour over Other's lines.
    expect(at(s, 0)['lineStyle']).toEqual({ width: 2, shadowColor: TOKENS.surface, shadowBlur: HALO_BLUR_PX });
  });

  it('draws no halo when no line folds into Other', () => {
    const s = (buildOption(data(['a', 'b']), TOKENS, 'utc', new Map()) as Opt)['series'] as Opt[];
    expect(s.map((x) => x['name'])).toEqual(['a', 'b']);
    expect(at(s, 0)['lineStyle']).toEqual({ width: 2 });
  });

  it('sums extra bar series into one "Other" series', () => {
    const o = buildOption(data(['a', 'b', 'c', 'd', 'e', 'f'], { type: 'stacked', unit: '' }), TOKENS, 'utc', new Map()) as Opt;
    const s = o['series'] as Opt[];
    expect(s.map((x) => x['name'])).toEqual(['a', 'b', 'c', 'd', 'Other (2)']);
    // Each bar at its bucket's middle (P2-12), the bucket's start kept as the third value.
    expect(at(s, 4)['data']).toEqual([
      [30_000, 11, 0],
      [90_000, null, 60_000],
    ]);
    // The folded Other carries the surface-coloured hatch (its cue that is not colour), and an edge in its own fill so the hatch never
    // breaks its outline; the named series carry neither.
    expect(at(s, 4)['itemStyle'].decal).toEqual(otherDecal(TOKENS.surface));
    expect(at(s, 4)['itemStyle'].decal.color).toBe(TOKENS.surface);
    // Its edge in its own colour is a border now (rule NEW-pattern-has-edge), not a drawn outline series.
    expect(at(s, 4)['debriefOutline']).toBeUndefined();
    expect([at(s, 4)['itemStyle'].borderColor, at(s, 4)['itemStyle'].borderWidth]).toEqual([at(s, 4)['color'], 2]);
    expect(at(s, 0)['itemStyle'].decal).toBeUndefined();
    expect(at(s, 0)['itemStyle'].borderColor).toBe(TOKENS.surface);
    expect(at(s, 0)['stack']).toBe('total');
    expect(at(s, 0)['type']).toBe('bar');
    expect(o['grid'].right).toBe(20);
    expect(o['tooltip'].valueFormatter(3)).toBe('3');
  });

  it('uses level colours for split-by-level charts in level order', () => {
    const o = buildOption(data(['Error', 'Information', 'Nope'], { splitBy: ['@level'], type: 'bar' }), TOKENS, 'local', new Map()) as Opt;
    expect(o['series'].map((s: Opt) => [s['name'], s['color']])).toEqual([
      ['Information', '#i'],
      ['Error', '#e'],
    ]);
    expect(o['series'][0]['itemStyle'].borderRadius).toEqual([2, 2, 0, 0]);
  });
});

@Component({ selector: 'debrief-host', imports: [EChart], template: `<debrief-echart label="Test chart" [options]="opts()" (brushed)="got = $event" />` })
class Host {
  readonly opts = signal<EChartsCoreOption>({ series: [] });
  got: [number, number] | null = null;
}

describe('EChart', () => {
  beforeEach(() => (charts.instances.length = 0));

  it('initialises, updates, reports brushes and disposes', async () => {
    // jsdom has no layout: a box with a size, so the chart follows it (pd-chart does not resize to a box with none).
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue({ width: 300, height: 100 } as DOMRect);
    const fixture = TestBed.createComponent(Host);
    await settle(fixture);
    const c = at(charts.instances, 0);
    expect(c.setOption).toHaveBeenCalledWith({ series: [] }, { notMerge: true });
    expect(c.dispatchAction).toHaveBeenCalledWith(expect.objectContaining({ type: 'takeGlobalCursor' }));
    fixture.componentInstance.opts.set({ series: [{}] });
    await settle(fixture);
    expect(c.setOption).toHaveBeenLastCalledWith({ series: [{}] }, { notMerge: true });
    must(c.handlers['brushEnd'])({ areas: [{ coordRange: [10.4, 20.2] }] });
    expect(fixture.componentInstance.got).toEqual([10, 21]);
    fixture.componentInstance.got = null;
    must(c.handlers['brushEnd'])({ areas: [] });
    must(c.handlers['brushEnd'])({ areas: [{ coordRange: [5, 5] }] });
    expect(fixture.componentInstance.got).toBeNull();
    expect(c.resize).toHaveBeenCalled();
    fixture.destroy();
    expect(c.dispose).toHaveBeenCalled();
  });

  it('reports a right-click on a point once, and one on the empty plot with its x', async () => {
    const fixture = TestBed.createComponent(MenuHost);
    await settle(fixture);
    const c = at(charts.instances, 0);
    const native = () => new MouseEvent('contextmenu', { clientX: 40, clientY: 50, cancelable: true });
    const onPoint = native();
    must(c.handlers['contextmenu'])({ componentType: 'series', seriesName: 'web01', value: [1_000, 93.5], event: { event: onPoint } });
    // zrender then reports the same click: it is not taken again.
    must(c.zrHandlers['contextmenu'])({ offsetX: 1, offsetY: 2, event: onPoint });
    expect(onPoint.defaultPrevented).toBe(true);
    expect(fixture.componentInstance.menus).toEqual([{ x: 40, y: 50, at: 1_000, series: 'web01', value: 93.5 }]);

    const onPlot = native();
    must(c.zrHandlers['contextmenu'])({ offsetX: 7.4, offsetY: 2, event: onPlot });
    expect(fixture.componentInstance.menus.at(-1)).toEqual({ x: 40, y: 50, at: 7_400, series: null, value: null });
    expect(onPlot.defaultPrevented).toBe(true);

    // Outside the plot, on an item that is not a point, or without a native event: nothing.
    c.containPixel.mockReturnValueOnce(false);
    must(c.zrHandlers['contextmenu'])({ offsetX: 1, offsetY: 1, event: native() });
    c.convertFromPixel.mockReturnValueOnce([Number.NaN, 0]);
    must(c.zrHandlers['contextmenu'])({ offsetX: 1, offsetY: 1, event: native() });
    must(c.zrHandlers['contextmenu'])({ offsetX: 1, offsetY: 1 });
    must(c.handlers['contextmenu'])({ componentType: 'markLine', value: 5, event: { event: native() } });
    must(c.handlers['contextmenu'])({ componentType: 'series', value: [1, 2] });
    expect(fixture.componentInstance.menus).toHaveLength(2);
  });

  it('reads points as [x, y] pairs', () => {
    expect(pointOf([5, 2])).toEqual({ at: 5, value: 2 });
    expect(pointOf([5, null])).toEqual({ at: 5, value: null });
    expect(pointOf([5, Number.POSITIVE_INFINITY])).toEqual({ at: 5, value: null });
    expect(pointOf(['a', 1])).toBeNull();
    expect(pointOf(3)).toBeNull();
  });
});

@Component({ selector: 'debrief-menu-host', imports: [EChart], template: `<debrief-echart label="Test chart" [options]="{ series: [] }" (pointMenu)="menus.push($event)" />` })
class MenuHost {
  readonly menus: ChartPointMenu[] = [];
}

describe('ChartTheme', () => {
  it('takes the tokens of the theme and scheme in effect, and follows changes', () => {
    const theme = TestBed.inject(ChartTheme);
    const prefs = TestBed.inject(UiPrefsStore);
    // The default theme, whatever an earlier test left behind.
    prefs.setTheme('calm');
    prefs.setScheme('dark');
    expect(theme.tokens().series).toHaveLength(4);
    expect(theme.tokens().text).toBe('#e7e8eb');
    // The interface font defaults to the operating system's (native feel, ADR 0028).
    expect(theme.tokens().fontSans).toContain('system-ui');
    prefs.setScheme('light');
    expect(theme.tokens().text).toBe('#1a1c20');
    prefs.setTheme('console');
    expect(theme.tokens().accent).toBe('#5b47e8');
    expect(theme.tokens().levels['Information']).toBe('#e0e5f2');
    expect(theme.tokens().markers['fatal']).toBe('#d02a8a');
    // A missing token reads as empty rather than throwing.
    expect(chartTokensOf({}).text).toBe('');
    TestBed.resetTestingModule();
  });

  it('keeps only the chart fonts the app bundles, up to the first generic family (decision 345)', () => {
    const t = { 'font-sans': "Inter, 'Segoe UI', system-ui, sans-serif", 'font-mono': "'JetBrains Mono', Menlo, ui-monospace, monospace" };
    // The "OS font" preference names fonts no build bundles: the chart draws in the generic family, the same on every machine.
    expect([chartTokensOf(t).fontSans, chartTokensOf(t).fontMono]).toEqual(['system-ui', 'ui-monospace']);
    const bundled = new Set(['inter', 'jetbrains mono']);
    expect([chartTokensOf(t, bundled).fontSans, chartTokensOf(t, bundled).fontMono]).toEqual(['Inter, system-ui', "'JetBrains Mono', ui-monospace"]);
  });
});

describe('ChartCard', () => {
  beforeEach(() => (charts.instances.length = 0));

  async function render(d: ChartDef, fromProfile = true, backend = tinyBackend()) {
    TestBed.configureTestingModule({ providers: [provideTinyBackend(backend), charts.provider] });
    const fixture = TestBed.createComponent(ChartCard);
    fixture.componentRef.setInput('def', d);
    fixture.componentRef.setInput('fromProfile', fromProfile);
    await settle(fixture);
    return { fixture, store: TestBed.inject(WorkspaceStore) };
  }

  it('queries profile charts and renders them', async () => {
    const { fixture } = await render(def({ id: 'cpu', y: 'avg(cpu)', splitBy: ['MachineName', 'ProcessId'] }));
    expect(text(fixture)).toContain('avg(cpu) (%) · per 1 min · split by MachineName, ProcessId');
    expect(charts.instances).toHaveLength(1);
    expect(text(fixture)).toContain('Fatal');
  });

  it('re-themes the one chart on a theme switch: it is not disposed and no new canvas is created', async () => {
    await render(def({ id: 'cpu', y: 'avg(cpu)' }));
    expect(charts.instances).toHaveLength(1);
    document.documentElement.setAttribute('data-theme', 'dark-test');
    await settle(undefined, 3);
    document.documentElement.removeAttribute('data-theme');
    expect(charts.instances).toHaveLength(1);
    expect(at(charts.instances, 0).dispose).not.toHaveBeenCalled();
    expect(at(charts.instances, 0).setTheme).toHaveBeenCalled();
  });

  it('shows empty and error states', async () => {
    const empty = await render(def({ id: 'x', y: 'avg(nothing)', splitBy: [] }), false);
    expect(text(empty.fixture)).toContain('No numeric values for avg(nothing)');
    TestBed.resetTestingModule();
    const failing = await render(def({ id: 'missing' }));
    expect(el(failing.fixture, '.err').textContent).toMatch(/Unknown chart/);
  });

  it('zooms the shared range from a brush and can be removed', async () => {
    const { fixture, store } = await render(def({ id: 'x', y: 'count()', splitBy: [], bucket: 'auto' }), false);
    fixture.componentRef.setInput('removable', true);
    let removed = false;
    fixture.componentInstance.remove.subscribe(() => (removed = true));
    await settle(fixture);
    const t0 = store.summary()!.from!;
    must(at(charts.instances, 0).handlers['brushEnd'])({ areas: [{ coordRange: [t0 + 1000, t0 + 60_000] }] });
    expect(store.query().from).toBe(t0 + 1000);
    expect(TestBed.inject(TimeCursor).selection()).toEqual({ from: t0 + 1000, to: t0 + 60_000 });
    el<HTMLButtonElement>(fixture, '[aria-label="Remove chart C"]').click();
    expect(removed).toBe(true);
  });

  it('offers "Add note…" on a chart point and on a moment of the plot', async () => {
    const { fixture } = await render(def({ id: 'x', title: 'CPU', y: 'count()', splitBy: [], bucket: 'auto' }), false);
    const open = vi.spyOn(TestBed.inject(ContextMenuService), 'open').mockImplementation(() => undefined);
    const write = vi.spyOn(TestBed.inject(NoteActions), 'write').mockResolvedValue(null);
    const c = at(charts.instances, 0);
    must(c.handlers['contextmenu'])({ componentType: 'series', seriesName: 'web01', value: [1_000.4, 93], event: { event: new MouseEvent('contextmenu', { clientX: 3, clientY: 4 }) } });
    expect(open).toHaveBeenCalledWith(3, 4, [expect.objectContaining({ label: 'Add note to this point (web01)…' })]);
    at(open.mock.calls[0]![2], 0).run();
    expect(write).toHaveBeenCalledWith({ kind: 'chartPoint', chart: 'CPU', series: 'web01', at: 1_000, value: 93 });

    must(c.zrHandlers['contextmenu'])({ offsetX: 2, offsetY: 1, event: new MouseEvent('contextmenu', { clientX: 5, clientY: 6 }) });
    expect(open).toHaveBeenLastCalledWith(5, 6, [expect.objectContaining({ label: 'Add note at this moment…' })]);
    at(open.mock.calls[1]![2], 0).run();
    expect(write).toHaveBeenLastCalledWith({ kind: 'chartPoint', chart: 'CPU', series: null, at: 2_000, value: null });
    await settle(fixture);
  });
});

describe('ChartCard time cursor', () => {
  beforeEach(() => (charts.instances.length = 0));

  it('publishes the hovered time of the plot box and draws the shared cursor line', async () => {
    TestBed.configureTestingModule({ providers: [provideTinyBackend()] });
    const fixture = TestBed.createComponent(ChartCard);
    fixture.componentRef.setInput('def', def({ id: 'x', y: 'count()', splitBy: [], bucket: 'auto', type: 'bar' }));
    fixture.componentRef.setInput('fromProfile', false);
    await settle(fixture);
    const cursor = TestBed.inject(TimeCursor);
    const shown = () => fixture.nativeElement.querySelector('.hover-line:not([hidden])');
    expect(shown()).toBeNull();

    const frames = manualFrames();
    const plot = el<HTMLElement>(fixture, '.plot');
    plot.getBoundingClientRect = () => ({ left: 0, width: 56 + 20 + 400 }) as DOMRect;
    plot.dispatchEvent(new PointerEvent('pointermove', { clientX: 56 + 200, bubbles: true }));
    frames.flush();
    const hovered = cursor.hovered()!;
    expect(hovered).not.toBeNull();
    await settle(fixture);
    const line = el<HTMLElement>(fixture, '.hover-line');
    expect(line.style.left).toContain('56px');
    expect(line.style.left).toContain('0.5');
    plot.dispatchEvent(new PointerEvent('pointermove', { clientX: 10, bubbles: true }));
    frames.flush();
    expect(cursor.hovered()).toBeNull();
    frames.restore();

    // A time hovered elsewhere (e.g. the timeline) draws the line; one outside the axis hides it.
    cursor.hover(hovered);
    await settle(fixture);
    expect(shown()).not.toBeNull();
    cursor.hover(0);
    await settle(fixture);
    expect(shown()).toBeNull();
  });

  it('asks for buckets from its own width, and a resize re-queries only once it settles', async () => {
    const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
    try {
      const backend = tinyBackend();
      const query = vi.spyOn(backend, 'queryChart');
      const callbacks: ((entries: unknown[]) => void)[] = [];
      const observed = () => callbacks.forEach((cb) => cb([]));
      vi.stubGlobal(
        'ResizeObserver',
        class {
          constructor(cb: (entries: unknown[]) => void) {
            callbacks.push(cb);
          }
          observe() {}
          disconnect() {}
        },
      );
      TestBed.configureTestingModule({ providers: [provideTinyBackend(backend)] });
      const fixture = TestBed.createComponent(ChartCard);
      let width = 876;
      (fixture.nativeElement as HTMLElement).getBoundingClientRect = () => ({ width }) as DOMRect;
      fixture.componentRef.setInput('def', def({ id: 'x', y: 'count()', splitBy: [], bucket: 'auto', type: 'bar' }));
      fixture.componentRef.setInput('fromProfile', false);
      await fixture.whenStable();
      await vi.waitFor(() => expect(query).toHaveBeenCalledTimes(1));
      // An 800 px plot asks for at most 100 buckets: every bar's share 6 px, drawn at least 5 px wide (decisions 272, 278).
      expect(at(query.mock.calls, 0)[0].buckets).toBe(100);
      // The timeline's resolution changing does not re-query the chart.
      TestBed.inject(WorkspaceStore).setBuckets(1000);
      await fixture.whenStable();
      // A splitter drag: many sizes, one query once it settles.
      for (const w of [900, 950, 1000, 1076]) {
        width = w;
        observed();
        await wait(20);
      }
      await fixture.whenStable();
      expect(query).toHaveBeenCalledTimes(1);
      await wait(RESIZE_SETTLE_MS + 20);
      await fixture.whenStable();
      await vi.waitFor(() => expect(query).toHaveBeenCalledTimes(2));
      expect(at(query.mock.calls, 1)[0].buckets).toBe(130);
      // A resize that keeps the bucket step does not re-query.
      width = 1080;
      observed();
      await wait(RESIZE_SETTLE_MS + 20);
      await fixture.whenStable();
      expect(query).toHaveBeenCalledTimes(2);
      fixture.destroy();
    } finally {
      vi.unstubAllGlobals();
    }
  });
});

describe('MetricsView', () => {
  let dock: FakeDock;
  async function render() {
    dock = new FakeDock();
    TestBed.configureTestingModule({ providers: [provideTinyBackend(), provideFakeDock(dock)] });
    const fixture = TestBed.createComponent(MetricsView);
    await settle(fixture);
    return { fixture, store: TestBed.inject(WorkspaceStore) };
  }

  it('renders profile charts and the range', async () => {
    const { fixture, store } = await render();
    expect(all(fixture, 'debrief-chart-card')).toHaveLength(3);
    expect(text(fixture)).toContain('3 charts');
    expect(text(fixture)).toContain('UTC');
    store.setRange(store.summary()!.from!, store.summary()!.from! + 60_000);
    await settle(fixture);
    buttonByText(fixture, /Reset zoom/).click();
    expect(store.hasRange()).toBe(false);
    buttonByText(fixture, 'Edit charts in profile').click();
    expect(dock.calls).toContain('show:profile');
  });

  it('builds ad-hoc charts', async () => {
    const { fixture } = await render();
    buttonByText(fixture, '+ Add chart').click();
    await settle(fixture);
    const form = el<HTMLFormElement>(fixture, '.builder');
    const [title, unit] = [at(form.querySelectorAll('input'), 0), at(form.querySelectorAll('input'), 1)];
    const selects = form.querySelectorAll('select');
    typeInto(title, 'My CPU');
    typeInto(unit, '%');
    typeInto(selects[1] as unknown as HTMLInputElement, 'cpu', 'change');
    typeInto(selects[2] as unknown as HTMLInputElement, '1m', 'change');
    const split = selects[3] as HTMLSelectElement;
    at(split.options, 0).selected = true;
    split.dispatchEvent(new Event('change'));
    typeInto(selects[4] as unknown as HTMLInputElement, 'bar', 'change');
    form.dispatchEvent(new Event('submit'));
    await settle(fixture);
    expect(all(fixture, 'debrief-chart-card')).toHaveLength(4);
    expect(text(fixture)).toContain('My CPU');

    buttonByText(fixture, '+ Add chart').click();
    await settle(fixture);
    typeInto(el<HTMLFormElement>(fixture, '.builder').querySelector('select') as unknown as HTMLInputElement, 'count', 'change');
    await settle(fixture);
    el<HTMLFormElement>(fixture, '.builder').dispatchEvent(new Event('submit'));
    await settle(fixture);
    expect(text(fixture)).toContain('count()');
    buttonByText(fixture, '+ Add chart').click();
    await settle(fixture);
    buttonByText(fixture, 'Cancel').click();
    await settle(fixture);

    for (const b of all<HTMLButtonElement>(fixture, '[aria-label^="Remove chart"]')) b.click();
    await settle(fixture);
    expect(all(fixture, 'debrief-chart-card')).toHaveLength(3);
  });

  it('shows an empty state without charts', async () => {
    const { fixture, store } = await render();
    await TestBed.inject(WorkspaceStore).applySummary({ ...store.summary()!, charts: [] });
    await settle(fixture);
    expect(text(fixture)).toContain('No charts defined');
  });
});

@Component({ selector: 'debrief-merge-host', imports: [EChart], template: `<debrief-echart label="Test chart" [options]="opts()" [merge]="merge()" />` })
class MergeHost {
  readonly opts = signal<EChartsCoreOption>({ series: [] });
  readonly merge = signal(false);
}

describe('live charts', () => {
  beforeEach(() => (charts.instances.length = 0));
  afterEach(() => delete (globalThis as Record<string, unknown>)['IntersectionObserver']);

  it('merge mode updates the chart in place (notMerge false, series replaced by name)', async () => {
    const fixture = TestBed.createComponent(MergeHost);
    await settle(fixture);
    const c = at(charts.instances, 0);
    fixture.componentInstance.merge.set(true);
    fixture.componentInstance.opts.set({ series: [{ name: 'a' }] });
    await settle(fixture);
    expect(c.setOption).toHaveBeenLastCalledWith({ series: [{ name: 'a' }] }, { notMerge: false, replaceMerge: ['series'], lazyUpdate: true });
  });

  it('live options glide briefly unless motion is reduced', () => {
    const o = { animation: false, series: [] };
    expect(liveOption(o, true)).toBe(o);
    expect(liveOption(o, false)).toMatchObject({ animation: true, animationDuration: 0, animationDurationUpdate: LIVE_UPDATE_MS });
    expect(liveOption(o)).toBeTruthy();
  });

  it('a card scrolled out of view skips live refreshes until it is visible again, without a spinner', async () => {
    let observed: ((entries: { isIntersecting: boolean }[]) => void) | null = null;
    const disconnect = vi.fn();
    (globalThis as Record<string, unknown>)['IntersectionObserver'] = class {
      constructor(cb: (entries: { isIntersecting: boolean }[]) => void) {
        observed = cb;
      }
      observe() {}
      disconnect = disconnect;
    };
    const backend = tinyBackend();
    TestBed.configureTestingModule({ providers: [provideTinyBackend(backend)] });
    const store = TestBed.inject(WorkspaceStore);
    const live = TestBed.inject(LiveTail);
    const fixture = TestBed.createComponent(ChartCard);
    fixture.componentRef.setInput('def', def({ id: 'cpu', y: 'avg(cpu)' }));
    await settleUntil(fixture, () => expect(observed).not.toBeNull());
    const query = vi.spyOn(TestBed.inject(DebriefBackend), 'queryChart');
    await live.set(true);
    await settle(fixture);
    // Live: option animates updates and the chart merges.
    expect(charts.instances.at(-1)!.setOption.mock.calls.at(-1)![0]).toMatchObject({ animation: true });
    observed!([{ isIntersecting: false }]);
    await live.refresh();
    await settle(fixture);
    expect(query).not.toHaveBeenCalled();
    observed!([{ isIntersecting: true }]);
    await settle(fixture);
    expect(query).toHaveBeenCalledTimes(1);
    expect(el(fixture, '.head').querySelector('.spinner')).toBeNull();
    // Not a live change (a profile save): fetched even out of view.
    observed!([{ isIntersecting: false }]);
    store.applySummary(store.summary()!);
    await settle(fixture);
    expect(query).toHaveBeenCalledTimes(2);
    await live.set(false);
    fixture.destroy();
    expect(disconnect).toHaveBeenCalled();
  });
});

