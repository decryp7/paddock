import { ChangeDetectionStrategy, Component, provideZonelessChangeDetection, signal } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import { By } from '@angular/platform-browser';
import { FakeECharts } from '@decryp7/paddock-ui/testing';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { PD_ECHARTS, PdChart, chartFontReady, chartFonts, chartFontsLoaded, fakeEchartsLoader, reducedMotion, type PdChartInstance } from './chart';
import { withStackGap } from './stack';
import { donutNarrowHeight } from './options';
import type { PdChartSpec } from './options';
import { assertStatusGlyphs } from '@decryp7/paddock-ui/testing';

/** An ECharts option tree, inspected structurally by these specs. */
// eslint-disable-next-line @typescript-eslint/no-explicit-any -- the option tree is untyped JSON the specs walk by key
type LooseOption = any;

const SPEC: PdChartSpec = { kind: 'bar', x: ['A', 'B'], series: [{ name: 'Jobs', values: [2, 5] }], unit: 'jobs' };

@Component({
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [PdChart],
  template: `<pd-chart label="Jobs per day" [spec]="spec()" [option]="option()" [summary]="summary()" [height]="180" [showTitle]="title()" [state]="state()" errorText="Could not reach the engine." (retry)="retried = retried + 1" (chartClick)="clicks.push($event)" />`,
})
class Host {
  readonly spec = signal<PdChartSpec | null>(SPEC);
  readonly option = signal<Record<string, unknown> | null>(null);
  readonly summary = signal<string | null>(null);
  readonly title = signal(true);
  readonly state = signal<'ready' | 'loading' | 'error'>('ready');
  retried = 0;
  readonly clicks: unknown[] = [];
}

async function settle(f: { whenStable(): Promise<unknown> }): Promise<void> {
  await f.whenStable();
  TestBed.tick();
  await f.whenStable();
  await Promise.resolve();
  TestBed.tick();
}

describe('pd-chart', () => {
  afterEach(() => document.documentElement.removeAttribute('data-motion'));

  async function setup() {
    const fake = new FakeECharts();
    TestBed.configureTestingModule({ providers: [provideZonelessChangeDetection(), { provide: PD_ECHARTS, useValue: fakeEchartsLoader(fake.init) }] });
    const f = TestBed.createComponent(Host);
    document.body.appendChild(f.nativeElement);
    await settle(f);
    await settle(f);
    return { f, fake };
  }

  it('is a named image with a text twin and the asked height', async () => {
    const { f } = await setup();
    const img = f.nativeElement.querySelector('[role=img]')!;
    expect(img.getAttribute('aria-label')).toBe('Jobs per day');
    const twin = f.nativeElement.querySelector(`#${img.getAttribute('aria-describedby')}`);
    expect(twin?.textContent).toBe('Jobs: 2 jobs to 5 jobs, latest 5 jobs');
    expect(f.nativeElement.querySelector('pd-chart').style.height).toBe('180px');
    f.componentInstance.summary.set('Five jobs on B.');
    await settle(f);
    expect(twin?.textContent).toBe('Five jobs on B.');
  });

  it('draws the label and the unit as the visible title, unless the card around it has one', async () => {
    const { f } = await setup();
    expect(f.nativeElement.querySelector('[data-testid=chart-title]')?.textContent).toBe('Jobs per day (jobs)');
    f.componentInstance.spec.set({ ...SPEC, unit: undefined });
    await settle(f);
    expect(f.nativeElement.querySelector('[data-testid=chart-title]')?.textContent).toBe('Jobs per day');
    f.componentInstance.title.set(false);
    await settle(f);
    expect(f.nativeElement.querySelector('[data-testid=chart-title]')).toBeNull();
  });

  it('puts a donut’s list under the ring and makes the card taller when the box is narrower than 400 px', async () => {
    const resizes: ((e: unknown[]) => void)[] = [];
    vi.stubGlobal(
      'ResizeObserver',
      class {
        constructor(cb: (e: unknown[]) => void) {
          resizes.push(cb);
        }
        observe(): void {}
        unobserve(): void {}
        disconnect(): void {}
      },
    );
    const { f, fake } = await setup();
    f.componentInstance.spec.set({ kind: 'donut', x: ['A', 'B', 'C', 'D'], series: [{ name: 'S', values: [4, 3, 2, 1] }], unit: 'GB' });
    await settle(f);
    const wide = fake.instances[0]!.lastOption as LooseOption;
    expect(wide['legend'].top).toBe('middle');
    resizes.forEach((r) => r([{ contentRect: { width: 320 } }]));
    await settle(f);
    const narrow = fake.instances[0]!.lastOption as LooseOption;
    expect(narrow['legend']).toMatchObject({ left: 'center', bottom: 4 });
    // The ring and the total share one centre, and the ring sits inside the card.
    expect(narrow['series'][0].center).toEqual([narrow['graphic'][0].x, narrow['graphic'][0].y]);
    expect(narrow['series'][0].center[0]).toBe(160);
    expect(f.nativeElement.querySelector('pd-chart').style.height).toBe(`${30 + donutNarrowHeight(4)}px`);
    vi.unstubAllGlobals();
  });

  it('shows ghosted axes while loading and the error with Retry, and measures the chart again when it comes back', async () => {
    const { f, fake } = await setup();
    f.componentInstance.state.set('loading');
    await settle(f);
    expect(f.nativeElement.querySelector('[data-testid=chart-loading]')).not.toBeNull();
    expect(f.nativeElement.querySelector('.pd-surface').hidden).toBe(true);
    f.componentInstance.state.set('error');
    await settle(f);
    expect(f.nativeElement.querySelector('[data-testid=chart-error]')?.textContent).toContain('Could not reach the engine.');
    assertStatusGlyphs(f.nativeElement.querySelector('[data-testid=chart-error]'));
    f.nativeElement.querySelector('.pd-retry').click();
    expect(f.componentInstance.retried).toBe(1);
    const before = fake.instances[0]!.resized;
    f.componentInstance.state.set('ready');
    await settle(f);
    expect(f.nativeElement.querySelector('.pd-surface').hidden).toBe(false);
    expect(fake.instances[0]!.resized).toBe(before + 1);
  });

  it('creates the chart once ECharts is loaded and draws the spec as an option', async () => {
    const { f, fake } = await setup();
    expect(fake.instances).toHaveLength(1);
    const option = fake.instances[0]!.lastOption as LooseOption;
    expect(option['series'][0]).toMatchObject({ type: 'bar', data: [2, 5] });
    f.componentInstance.spec.set({ ...SPEC, series: [{ name: 'Jobs', values: [9, 1] }] });
    await settle(f);
    expect((fake.instances[0]!.lastOption as LooseOption)['series'][0].data).toEqual([9, 1]);
  });

  it('loads the chart font before ECharts measures a label, and draws once it has (fonts measured in the fallback stay)', async () => {
    let release: () => void = () => undefined;
    // One load for both weights: the chart waits for all of them.
    const loaded = new Promise<unknown[]>((r) => (release = () => r([])));
    const load = vi.fn(() => loaded);
    // The app bundles Inter (an @font-face it imports): a chart names only generic or bundled families (decision 345).
    const forEach = (cb: (f: { family: string }) => void) => cb({ family: '"Inter"' });
    Object.defineProperty(document, 'fonts', { value: { load, forEach }, configurable: true });
    // The theme's font token as the page would compute it (jsdom does not cascade custom properties).
    const style = vi.spyOn(window, 'getComputedStyle').mockImplementation(() => ({ getPropertyValue: (n: string) => (n === '--pd-font-sans' ? 'Inter, sans-serif' : '') }) as unknown as CSSStyleDeclaration);
    try {
      const fake = new FakeECharts();
      TestBed.configureTestingModule({ providers: [provideZonelessChangeDetection(), { provide: PD_ECHARTS, useValue: fakeEchartsLoader(fake.init) }] });
      const f = TestBed.createComponent(Host);
      document.body.appendChild(f.nativeElement);
      await settle(f);
      expect(load).toHaveBeenCalledWith('400 12px Inter, sans-serif');
      expect(fake.instances, 'no chart before the font is loaded').toHaveLength(0);
      style.mockRestore();
      release();
      await settle(f);
      await settle(f);
      expect(fake.instances).toHaveLength(1);
    } finally {
      style.mockRestore();
      delete (document as { fonts?: unknown }).fonts;
    }
  });

  it('prefers a ready option over the spec', async () => {
    const { f, fake } = await setup();
    f.componentInstance.option.set({ series: [{ type: 'scatter', data: [] }] });
    await settle(f);
    expect(fake.instances[0]!.lastOption).toEqual({ series: [{ type: 'scatter', data: [] }] });
  });

  it('passes a click to the app', async () => {
    const { f, fake } = await setup();
    (fake.instances[0]!.handlers['click'] as (e: unknown) => void)({ name: 'B' });
    expect(f.componentInstance.clicks).toEqual([{ name: 'B' }]);
  });

  it('takes the new colours on the same instance when the theme changes, and the option follows', async () => {
    // The host here has no token styles, so the chart re-reads them on each frame until they come (decision 354). Frames are fake and
    // never step: only the switch's own read is counted, whatever the timing of real frames.
    vi.useFakeTimers({ toFake: ['requestAnimationFrame', 'cancelAnimationFrame'] });
    try {
      const { f, fake } = await setup();
      const reads = vi.spyOn(window, 'getComputedStyle');
      document.documentElement.setAttribute('data-motion', 'reduce');
      await new Promise((r) => setTimeout(r, 0));
      await settle(f);
      // One instance for the chart's life: a switch re-themes it (ECharts' setTheme), never disposes and creates it again (the
      // gallery's WebKit run spent seconds re-creating every chart on a theme switch).
      expect(fake.instances).toHaveLength(1);
      const chart = fake.instances[0]!;
      expect(chart.disposed).toBe(false);
      expect(chart.themes).toHaveLength(1);
      expect((chart.lastOption as LooseOption)['animation']).toBe(false);
      // The tokens are read once per switch (one computed style), not once per series or element.
      expect(reads).toHaveBeenCalledTimes(1);
      reads.mockRestore();
    } finally {
      vi.useRealTimers();
    }
  });

  it('resizes with its box and disposes with the component', async () => {
    const resizes: (() => void)[] = [];
    vi.stubGlobal(
      'ResizeObserver',
      class {
        constructor(cb: () => void) {
          resizes.push(cb);
        }
        observe(): void {}
        unobserve(): void {}
        disconnect(): void {}
      },
    );
    const { f, fake } = await setup();
    resizes.forEach((r) => (r as unknown as (e: unknown[]) => void)([]));
    expect(fake.instances[0]!.resized).toBe(1);
    f.destroy();
    expect(fake.instances[0]!.disposed).toBe(true);
    vi.unstubAllGlobals();
  });

  it('reads its tokens again once its styles apply, when the first read found none (user decision 354)', async () => {
    // A host whose styles were not applied yet when the chart was created (Pitcrew and Pitwall, now and then) read empty tokens: no
    // colours and the font fallen back to system-ui. The chart reads them again on the next frames until its styles are there.
    const real = window.getComputedStyle.bind(window);
    let styled = false;
    const style = vi.spyOn(window, 'getComputedStyle').mockImplementation((el: Element, pseudo?: string | null) => {
      const s = real(el, pseudo);
      return { colorScheme: s.colorScheme, getPropertyValue: (n: string) => (!styled ? '' : n === '--pd-text' ? '#111111' : n === '--pd-font-sans' ? 'Inter, system-ui' : s.getPropertyValue(n)) } as unknown as CSSStyleDeclaration;
    });
    // Only the frames are fake: each step is one frame, so the spec counts re-reads without waiting on real ones (rule 49).
    vi.useFakeTimers({ toFake: ['requestAnimationFrame', 'cancelAnimationFrame'] });
    try {
      const { f, fake } = await setup();
      const chart = fake.instances[0]!;
      vi.advanceTimersToNextFrame();
      await settle(f);
      expect(chart.themes, 'no theme while the styles are missing').toHaveLength(0);
      styled = true;
      vi.advanceTimersToNextFrame();
      await settle(f);
      expect(chart.themes, 'one re-theme once the styles are there').toHaveLength(1);
      vi.advanceTimersToNextFrame();
      vi.advanceTimersToNextFrame();
      await settle(f);
      expect(chart.themes, 'and no more').toHaveLength(1);
    } finally {
      vi.useRealTimers();
      style.mockRestore();
    }
  });

  it('never creates a chart when destroyed before ECharts arrived', async () => {
    const fake = new FakeECharts();
    let release!: () => void;
    const gate = new Promise<void>((r) => (release = r));
    TestBed.configureTestingModule({
      providers: [provideZonelessChangeDetection(), { provide: PD_ECHARTS, useValue: async () => (await gate, await fakeEchartsLoader(fake.init)()) }],
    });
    const f = TestBed.createComponent(Host);
    document.body.appendChild(f.nativeElement);
    await settle(f);
    f.destroy();
    release();
    await Promise.resolve();
    await Promise.resolve();
    expect(fake.instances).toHaveLength(0);
  });

  it('after each draw lays the stacks out with ECharts options at once and publishes the plot width (user decision 278)', async () => {
    const { f, fake } = await setup();
    const chart = fake.instances[0]!;
    let slot = 10.4;
    const series = () => ({
      subType: 'bar',
      coordinateSystem: { getArea: () => ({ x: 40, y: 10, width: 612.4, height: 200 }) },
      get: (p: string | string[]) => (p === 'stack' ? 's' : p === 'pdStackGap' ? true : p === 'data' ? [40, 30] : Array.isArray(p) ? 1 : undefined),
      getData: () => ({ count: () => 2, getItemLayout: (k: number) => ({ x: 100 + k * slot, y: 200, width: 8, height: -40 }) }),
    });
    Object.assign(chart, { getModel: () => ({ eachSeries: (cb: (s: unknown, i: number) => void) => cb(series(), 0) }) });
    const options = () => (chart as unknown as { options: unknown[] }).options ?? [];
    expect(f.debugElement.query(By.directive(PdChart)).componentInstance.plotWidth()).toBeUndefined();
    f.componentInstance.option.set({ series: [{ type: 'bar', stack: 's', data: [40, 30] }] });
    await settle(f);
    // No timer, no post-draw pass: the patch follows the option in the same task.
    expect(options().at(-1)).toEqual({ series: [{ barWidth: 8 }] });
    expect(f.debugElement.query(By.directive(PdChart)).componentInstance.plotWidth()).toBe(612);
    // Too thin for the gap: the border goes in the same way.
    slot = 4;
    f.componentInstance.option.set({ series: [{ type: 'bar', stack: 's', data: [41, 30] }] });
    await settle(f);
    expect(options().at(-1)).toEqual({ series: [{ barWidth: 3, itemStyle: { borderWidth: 0 } }] });
  });

  it('crisps the stacks again after an ECharts redraw it did not start (real ECharts through PdChart; the finished hook)', async () => {
    // Real ECharts (SVG, a fixed size: jsdom lays nothing out) through the real component. A resize called on the instance redraws
    // without pd-chart's own lay-out pass; only the `finished` hook puts the edges back on whole pixels.
    const loader = async () => {
      const [core, charts, components, renderers] = await Promise.all([import('echarts/core'), import('echarts/charts'), import('echarts/components'), import('echarts/renderers')]);
      core.use([charts.BarChart, components.GridComponent, renderers.SVGRenderer]);
      return {
        init: (el: HTMLElement, theme?: string) => core.init(el, theme, { renderer: 'svg', width: 400, height: 200 }) as unknown as PdChartInstance,
        registerTheme: (name: string, theme: object) => core.registerTheme(name, theme),
      };
    };
    TestBed.configureTestingModule({ providers: [provideZonelessChangeDetection(), { provide: PD_ECHARTS, useValue: loader }] });
    const f = TestBed.createComponent(Host);
    document.body.appendChild(f.nativeElement);
    await settle(f);
    await vi.waitFor(() => expect((f.nativeElement.querySelector('.pd-surface') as { pdEcharts?: unknown }).pdEcharts).toBeTruthy());
    f.componentInstance.option.set({
      animation: false,
      xAxis: { type: 'category', data: ['a', 'b', 'c'] },
      yAxis: { type: 'value', max: 113 },
      series: withStackGap([
        { type: 'bar', stack: 's', data: [41.7, 63.1, 27.3] },
        { type: 'bar', stack: 's', data: [13.9, 22.2, 31.7] },
      ], '#ffffff'),
    });
    await settle(f);
    const inst = (f.nativeElement.querySelector('.pd-surface') as { pdEcharts: { resize(o: object): void; getModel(): { eachSeries(cb: (s: { getData(): { count(): number; getItemGraphicEl(k: number): { shape: { y: number; height: number } } } }) => void): void } } }).pdEcharts;
    const edges = () => {
      const out: number[] = [];
      inst.getModel().eachSeries((s) => {
        const d = s.getData();
        for (let k = 0; k < d.count(); k += 1) {
          const sh = d.getItemGraphicEl(k).shape;
          out.push(Math.min(sh.y, sh.y + sh.height), Math.max(sh.y, sh.y + sh.height));
        }
      });
      return out;
    };
    const onGrid = (v: number) => [0, 0.5].includes(Math.round((((v % 1) + 1) % 1) * 1000) / 1000);
    inst.resize({ width: 391, height: 197 });
    await vi.waitFor(() => expect(edges().every(onGrid), edges().join(' ')).toBe(true));
  });

  it('knows reduced motion from the app attribute, else from the system', () => {
    document.documentElement.setAttribute('data-motion', 'reduce');
    expect(reducedMotion()).toBe(true);
    document.documentElement.setAttribute('data-motion', 'full');
    expect(reducedMotion()).toBe(false);
    document.documentElement.removeAttribute('data-motion');
    vi.stubGlobal('matchMedia', () => ({ matches: true }));
    expect(reducedMotion()).toBe(true);
    vi.unstubAllGlobals();
  });
});

describe('chartFontReady: every chart canvas draws after its fonts (user decisions 326 and 330)', () => {
  afterEach(() => vi.unstubAllGlobals());

  it('names the theme sans at 400 and 600 and every family an option or a drawing names, bounded, never a var()', () => {
    const el = document.createElement('div');
    el.style.setProperty('--pd-font-sans', 'Inter, sans-serif');
    document.body.append(el);
    const option = {
      textStyle: { fontFamily: "'JetBrains Mono', monospace" },
      series: [{ endLabel: { fontFamily: "'Geist Mono', monospace", fontWeight: 600 } }],
      yAxis: { axisLabel: { fontFamily: 'var(--pd-font-sans)' } },
      graphic: { style: { font: '11px "IBM Plex Mono", monospace' } },
    };
    expect(chartFonts(el, option).sort()).toEqual(['11px "IBM Plex Mono", monospace', "400 12px 'JetBrains Mono', monospace", '400 12px Inter, sans-serif', "600 12px 'Geist Mono', monospace", '600 12px Inter, sans-serif'].sort());
    const many = { series: Array.from({ length: 40 }, (_, i) => ({ label: { fontFamily: `Face ${i}` } })) };
    expect(chartFonts(null, many).length).toBeLessThanOrEqual(16);
    el.remove();
  });

  it('waits for the pending loads, then loads each named font once; a font that fails is not waited for again', async () => {
    const order: string[] = [];
    let resolveReady!: () => void;
    const ready = new Promise<void>((r) => (resolveReady = r));
    const load = vi.fn(async (f: string) => {
      order.push(`load ${f}`);
      if (f.includes('Broken')) throw new Error('404');
      return [];
    });
    const check = vi.fn(() => false);
    vi.stubGlobal('document', Object.assign(Object.create(document), { fonts: { ready, load, check } }));
    const waiting = chartFontReady(null, { textStyle: { fontFamily: 'Broken Face' } }).then(() => order.push('drawn'));
    await Promise.resolve();
    expect(order, 'nothing loads before the pending loads settle').toEqual([]);
    resolveReady();
    await waiting;
    expect(order).toEqual(['load 400 12px Broken Face', 'drawn']);
    // Waited for once: the draw is no longer held for it, and a second wait loads nothing.
    expect(chartFontsLoaded(null, { textStyle: { fontFamily: 'Broken Face' } })).toBe(true);
    await chartFontReady(null, { textStyle: { fontFamily: 'Broken Face' } });
    expect(load).toHaveBeenCalledTimes(1);
  });

  it('holds pd-chart\'s draw until the fonts its option names are loaded, then draws (no draw measured in a fallback face)', async () => {
    let loaded = false;
    const load = vi.fn(async () => {
      loaded = true;
      return [];
    });
    vi.stubGlobal('document', Object.assign(Object.create(document), { fonts: { ready: Promise.resolve(), load, check: () => loaded } }));
    expect(chartFontsLoaded(null, { textStyle: { fontFamily: 'Late Face' } })).toBe(false);
    await chartFontReady(null, { textStyle: { fontFamily: 'Late Face' } });
    expect(chartFontsLoaded(null, { textStyle: { fontFamily: 'Late Face' } })).toBe(true);
  });
});
