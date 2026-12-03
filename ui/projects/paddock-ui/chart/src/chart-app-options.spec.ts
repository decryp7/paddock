import { ChangeDetectionStrategy, Component, provideZonelessChangeDetection, signal } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import { FakeECharts } from '@decryp7/paddock-ui/testing';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { PD_ECHARTS, PdChart, fakeEchartsLoader, type PdChartInstance } from './chart';

/** What an app that brings its own option needs from `pd-chart`: merge updates, the first-draw animation, a height by CSS, events, failures. */
// eslint-disable-next-line @typescript-eslint/no-explicit-any -- the option tree is untyped JSON the specs walk by key
type LooseOption = any;

const FILLED = { series: [{ type: 'line', data: [1, 2] }] };

@Component({
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [PdChart],
  template: `<pd-chart label="Live" [option]="option()" [height]="height()" [merge]="merge()" [replaceKey]="key()" [animation]="animation()" [showTitle]="false" (chartZoom)="zooms = zooms + 1" (chartReady)="ready.push($event)" (chartDrawn)="drawn = drawn + 1" (retry)="retried = retried + 1" />`,
})
class Host {
  readonly option = signal<Record<string, unknown> | null>(FILLED);
  readonly height = signal<number | null>(200);
  readonly merge = signal(false);
  readonly key = signal('1h');
  readonly animation = signal<'always' | 'first'>('always');
  zooms = 0;
  drawn = 0;
  retried = 0;
  readonly ready: PdChartInstance[] = [];
}

async function settle(f: { whenStable(): Promise<unknown> }): Promise<void> {
  await f.whenStable();
  TestBed.tick();
  await f.whenStable();
  await Promise.resolve();
  TestBed.tick();
}

describe('pd-chart with an app-built option', () => {
  afterEach(() => document.documentElement.removeAttribute('data-motion'));

  async function setup(loader?: () => Promise<never>) {
    const fake = new FakeECharts();
    TestBed.configureTestingModule({ providers: [provideZonelessChangeDetection(), { provide: PD_ECHARTS, useValue: loader ?? fakeEchartsLoader(fake.init) }] });
    const f = TestBed.createComponent(Host);
    document.body.appendChild(f.nativeElement);
    await settle(f);
    await settle(f);
    return { f, fake };
  }

  it('leaves the height to CSS when height is null', async () => {
    const { f } = await setup();
    f.componentInstance.height.set(null);
    await settle(f);
    expect(f.nativeElement.querySelector('pd-chart').style.height).toBe('');
  });

  it('merges live updates into the chart (series replaced by name, no redraw from scratch)', async () => {
    const { f, fake } = await setup();
    const chart = fake.instances[0]!;
    const calls: unknown[] = [];
    const set = chart.setOption.bind(chart);
    chart.setOption = (o: unknown, opts?: unknown) => (calls.push(opts), set(o));
    f.componentInstance.merge.set(true);
    f.componentInstance.option.set({ series: [{ type: 'line', data: [1, 2, 3] }] });
    await settle(f);
    expect(calls.at(-1)).toEqual({ notMerge: false, replaceMerge: ['series'], lazyUpdate: true });
  });

  it('replaces instead of merging when the replace key changes (a new range), and merges again after', async () => {
    const { f, fake } = await setup();
    const chart = fake.instances[0]!;
    const calls: unknown[] = [];
    const set = chart.setOption.bind(chart);
    chart.setOption = (o: unknown, opts?: unknown) => (calls.push(opts), set(o));
    f.componentInstance.merge.set(true);
    f.componentInstance.option.set({ series: [{ type: 'line', data: [1, 2, 3] }] });
    await settle(f);
    f.componentInstance.key.set('24h');
    f.componentInstance.option.set({ series: [{ type: 'line', data: [4, 5] }] });
    await settle(f);
    expect(calls.at(-1)).toEqual({ notMerge: true });
    f.componentInstance.option.set({ series: [{ type: 'line', data: [4, 5, 6] }] });
    await settle(f);
    expect(calls.at(-1)).toEqual({ notMerge: false, replaceMerge: ['series'], lazyUpdate: true });
  });

  it('animates only the first draw of data when asked, and never with reduced motion', async () => {
    const { f, fake } = await setup();
    f.componentInstance.animation.set('first');
    f.componentInstance.option.set({ series: [{ type: 'line', data: [1, 2, 3] }] });
    await settle(f);
    f.componentInstance.option.set({ series: [{ type: 'line', data: [1, 2, 3, 4] }] });
    await settle(f);
    expect((fake.instances[0]!.lastOption as LooseOption)['animation']).toBe(false);
    document.documentElement.setAttribute('data-motion', 'reduce');
    f.componentInstance.animation.set('always');
    f.componentInstance.option.set({ series: [{ type: 'line', data: [9] }] });
    await settle(f);
    expect((fake.instances[0]!.lastOption as LooseOption)['animation']).toBe(false);
  });

  it('tells the app about a zoom, about the live instance and about every draw', async () => {
    const { f, fake } = await setup();
    (fake.instances[0]!.handlers['datazoom'] as (e: unknown) => void)({});
    expect(f.componentInstance.zooms).toBe(1);
    expect(f.componentInstance.ready).toEqual([fake.instances[0]]);
    const before = f.componentInstance.drawn;
    f.componentInstance.option.set({ series: [{ type: 'line', data: [5] }] });
    await settle(f);
    expect(f.componentInstance.drawn).toBeGreaterThan(before);
  });

  it('does not resize to a box with no size', async () => {
    const callbacks: ((e: unknown[]) => void)[] = [];
    vi.stubGlobal(
      'ResizeObserver',
      class {
        constructor(cb: (e: unknown[]) => void) {
          callbacks.push(cb);
        }
        observe(): void {}
        unobserve(): void {}
        disconnect(): void {}
      },
    );
    const { fake } = await setup();
    callbacks.forEach((cb) => cb([{ contentRect: { width: 0, height: 0 } }]));
    expect(fake.instances[0]!.resized).toBe(0);
    callbacks.forEach((cb) => cb([{ contentRect: { width: 300, height: 100 } }]));
    expect(fake.instances[0]!.resized).toBe(1);
    vi.unstubAllGlobals();
  });

  it('shows its own error with Retry when ECharts cannot load, and loads again on Retry', async () => {
    let fail = true;
    const fake = new FakeECharts();
    const { f } = await setup((async () => {
      if (fail) throw new Error('chunk failed');
      return fakeEchartsLoader(fake.init)();
    }) as () => Promise<never>);
    expect(f.nativeElement.querySelector('[data-testid=chart-error]')).not.toBeNull();
    fail = false;
    f.nativeElement.querySelector('.pd-retry').click();
    await settle(f);
    await settle(f);
    expect(f.componentInstance.retried).toBe(1);
    expect(f.nativeElement.querySelector('[data-testid=chart-error]')).toBeNull();
    expect(fake.instances).toHaveLength(1);
  });

  it('contains a draw that throws and shows the error instead of breaking the page', async () => {
    const { f, fake } = await setup();
    vi.spyOn(console, 'error').mockImplementation(() => undefined);
    fake.instances[0]!.setOption = () => {
      throw new Error('no 2d context');
    };
    f.componentInstance.option.set({ series: [{ type: 'line', data: [7] }] });
    await settle(f);
    expect(f.nativeElement.querySelector('[data-testid=chart-error]')).not.toBeNull();
  });
});
