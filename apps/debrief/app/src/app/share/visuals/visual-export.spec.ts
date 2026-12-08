import { TestBed } from '@angular/core/testing';
import { WorkspaceStore } from '../../core/workspace.store';
import { settle } from '../../../testing/helpers';
import { loadWorkspace } from '../../analysis/test-setup';
import { MockShareBackend } from '../mock/mock-share-backend';
import { ShareBackend } from '../share-backend';
import { fileStem, SVG_RASTERIZER, svgSize, VISUAL_ECHARTS, VisualExportService } from './visual-export.service';
import { setupVisuals } from './visual-testing';
import { VisualCommands } from './visual.commands';
import { TimelineAnnotations } from '../../timeline/annotations.store';
import { at } from '../../../testing/must';

describe('VisualExportService', () => {
  it('renders charts off screen as SVG and PNG, without animation or brushing, and cleans up', async () => {
    const { charts, service } = setupVisuals();
    const svg = await service.chartSvg({ animation: true, brush: { x: 1 }, toolbox: {}, series: [] });
    expect(svg).toContain('<text>chart</text>');
    expect(charts[0]?.opts).toEqual({ renderer: 'svg', ssr: true, width: 1000, height: 360 });
    expect(charts[0]?.option).toEqual({ animation: false, series: [] });
    expect(charts[0]?.disposed).toBe(true);
    const before = document.body.children.length;
    const png = await service.chartPng({ series: [] }, { width: 300, height: 200 });
    expect(png.startsWith('data:image/png')).toBe(true);
    expect(charts[1]?.opts.renderer).toBe('canvas');
    expect(charts[1]?.host?.style.width).toBe('300px');
    expect(charts[1]?.disposed).toBe(true);
    expect(document.body.children.length).toBe(before);
  });

  it('exports a PNG at the screen\'s pixel ratio but never under 2 (review of ea05e5867, P2-4)', async () => {
    const { charts, service } = setupVisuals();
    for (const dpr of [1, 2, 3]) await service.chartPng({ series: [] }, { width: 300, height: 200 }, dpr);
    expect(charts.map((c) => c.pixelRatio)).toEqual([2, 2, 3]);
  });

  it('exports a stack as the screen draws it through the real PdChart, and keeps the gap at a Debug/Information join (rule NEW-pixel-promise-from-pixels)', async () => {
    const [core, charts, components, renderers, pd] = await Promise.all([import('echarts/core'), import('echarts/charts'), import('echarts/components'), import('echarts/renderers'), import('@decryp7/paddock-ui/chart')]);
    core.use([charts.BarChart, components.GridComponent, renderers.SVGRenderer]);
    const size = { width: 301, height: 197 };
    // The screen: the real PdChart over real ECharts (SVG at the card's size; jsdom lays nothing out), its own lay-out pass included.
    const screenLoader = async () => ({
      init: (el: HTMLElement, theme?: string) => core.init(el, theme, { renderer: 'svg', ...size }) as unknown as import('@decryp7/paddock-ui/chart').PdChartInstance,
      registerTheme: (name: string, theme: object) => core.registerTheme(name, theme),
    });
    const { service } = setupVisuals(undefined, [
      { provide: VISUAL_ECHARTS, useValue: async () => core.init },
      { provide: pd.PD_ECHARTS, useValue: screenLoader },
    ]);
    // Debug under Information, both quiet levels edged in their own colour (no surface gap of their own): the crisping keeps 1 px.
    const edged = (name: string, data: number[]) => ({ name, type: 'bar', stack: 's', itemStyle: { color: '#e0e5f2', borderColor: '#8892ac', borderWidth: 1 }, data });
    const option = {
      animation: false,
      grid: { left: 33.3, right: 17.7, top: 11.1, bottom: 19.9 },
      xAxis: { type: 'category', data: ['x', 'y', 'z'] },
      yAxis: { type: 'value', max: 113 },
      series: pd.withStackGap([edged('Debug', [41.7, 33.3, 27.1]), edged('Information', [43.9, 51.3, 61.7])], '#ffffff'),
    };
    const f = TestBed.createComponent(pd.PdChart);
    document.body.appendChild(f.nativeElement);
    f.componentRef.setInput('option', option);
    f.componentRef.setInput('label', 'screen');
    await settle();
    type Laid = { getModel(): { eachSeries(cb: (s: { getData(): { count(): number; getItemGraphicEl(k: number): { shape: { x: number; y: number; width: number; height: number } } } }, i: number) => void): void } };
    const surface = f.nativeElement.querySelector('.pd-surface') as { pdEcharts?: Laid };
    await vi.waitFor(() => expect(surface.pdEcharts).toBeTruthy());
    await settle();
    // The screen's drawn bars: each element's shape as the canvas or SVG draws it (series, item, x, y, width, height).
    const onScreen: number[][] = [];
    surface.pdEcharts!.getModel().eachSeries((s, i) => {
      const d = s.getData();
      for (let k = 0; k < d.count(); k += 1) {
        const sh = d.getItemGraphicEl(k).shape;
        const [y, h] = sh.height < 0 ? [sh.y + sh.height, -sh.height] : [sh.y, sh.height];
        onScreen.push([sh.x, y, sh.width, h, i, k]);
      }
    });
    const exported = await service.chartSvg(option, size, 1);
    // ECharts writes a bar as "M<x> <y>l<width> 0l0 <height>l<-width> 0Z": the same bars, in the same places, on screen and exported.
    const bars = (svg: string) =>
      [...svg.matchAll(/<path d="M(-?[\d.]+) (-?[\d.]+)l(-?[\d.]+) 0l0 (-?[\d.]+)l-?[\d.]+ 0Z"[^>]*ecmeta_series_index="(\d+)" ecmeta_data_index="(\d+)"/g)].map((m) => m.slice(1).map(Number));
    expect(bars(exported).length).toBe(6);
    // Within 0.05 px: the SVG path rounds a fractional x (42.4667 is written 42.5); the crisped rows are whole and match exactly.
    const same = (a: number[], b: number[]) => a.every((v, n) => Math.abs(v - b[n]!) <= 0.05);
    for (const b of bars(exported)) {
      const [x, y, w, h, si, k] = b as [number, number, number, number, number, number];
      const norm = [x, h < 0 ? y + h : y, w, Math.abs(h), si, k];
      expect(onScreen.some((o) => same(norm, o)), `${norm.join(' ')} not in ${onScreen.map((o) => o.join(' ')).join(' | ')}`).toBe(true);
    }
    // At each category, Debug's outer top is at least 1 px below Information's outer bottom (each shape is 0.5 px inside its rectangle).
    for (const k of [0, 1, 2]) {
      const [, dy, , dh] = bars(exported).find((b) => b[4] === 0 && b[5] === k)!;
      const [, iy, , ih] = bars(exported).find((b) => b[4] === 1 && b[5] === k)!;
      const debugTop = Math.min(dy!, dy! + dh!) - 0.5;
      const infoBottom = Math.max(iy!, iy! + ih!) + 0.5;
      expect(debugTop - infoBottom, `category ${k}`).toBeGreaterThanOrEqual(1 - 1e-6);
    }
    f.destroy();
  });

  it('exports a chart through the save dialog and the engine', async () => {
    const { service, share, picks } = setupVisuals();
    const store = TestBed.inject(WorkspaceStore);
    expect(await service.exportChart({ series: [] }, 'CPU %', 'svg')).toBe('/out/cpu.svg');
    expect(await service.exportChart({ series: [] }, 'CPU %', 'png')).toBe('/out/cpu.png');
    expect(picks).toEqual(['cpu.svg', 'cpu.png']);
    expect(share.written.map((w) => w.kind)).toEqual(['svg', 'png']);
    expect(store.notice()).toBe('Saved cpu.png');
  });

  it('reports a cancelled dialog as nothing and failures as an error', async () => {
    const { service } = setupVisuals(() => null);
    expect(await service.exportChart({}, 'x', 'png')).toBeNull();
    const failing = setupVisualsFailing();
    expect(await failing.exportChart({}, 'x', 'png')).toBeNull();
    expect(TestBed.inject(WorkspaceStore).error()).toContain('Could not export the image: disk full');
  });

  it('serializes the loaded timeline with annotations and exports it as SVG and PNG', async () => {
    const { service, share } = setupVisuals();
    const store = await loadWorkspace();
    await settle(undefined, 6);
    expect(store.timeline()).not.toBeNull();
    TestBed.inject(TimelineAnnotations).items.set([{ annotator: 'a', owner: 'o', kind: 'k', from: store.timeline()!.from, to: store.timeline()!.to, instance: null, on: null, label: 'reboot', severity: 'info', evidenceQuery: store.query() }]);
    const svg = service.timelineSvg('light')!;
    expect(svg).toContain('<title>Timeline — ');
    expect(svg).toContain('reboot');
    store.setScheme('dark');
    expect(service.theme()).toBe('dark');
    store.setScheme('light');
    expect(service.theme()).toBe('light');
    expect(await service.exportTimeline('svg')).toBe('/out/timeline.svg');
    expect(await service.exportTimeline('png')).toBe('/out/timeline.png');
    expect(share.written.at(-1)?.kind).toBe('png');
  });

  it('has nothing to export without a timeline', async () => {
    const { service } = setupVisuals();
    expect(service.timelineSvg()).toBeNull();
    expect(await service.exportTimeline('svg')).toBeNull();
    expect(TestBed.inject(WorkspaceStore).error()).toContain('There is no timeline to export.');
    TestBed.inject(WorkspaceStore).setScheme('system');
    expect(['light', 'dark']).toContain(service.theme());
  });

  it('offers timeline commands only when there is a timeline', async () => {
    setupVisuals();
    const commands = TestBed.inject(VisualCommands).commands;
    const ctx = {} as never;
    expect(commands.map((c) => c.when?.(ctx))).toEqual([false, false]);
    await loadWorkspace();
    await settle(undefined, 6);
    expect(commands.map((c) => c.when?.(ctx))).toEqual([true, true]);
    await at(commands, 0).run(ctx);
    await at(commands, 1).run(ctx);
    expect((TestBed.inject(ShareBackend) as MockShareBackend).written.map((w) => w.path)).toEqual(['/out/timeline.png', '/out/timeline.svg']);
  });

  it('defaults to ECharts (loaded on first use) and a canvas rasterizer', async () => {
    TestBed.configureTestingModule({});
    expect(typeof (await TestBed.inject(VISUAL_ECHARTS)())).toBe('function');
    expect(typeof TestBed.inject(SVG_RASTERIZER)).toBe('function');
  });

  it('names files and reads SVG sizes', () => {
    expect(fileStem('  Events per interval by level! ')).toBe('events-per-interval-by-level');
    expect(fileStem('***')).toBe('chart');
    expect(svgSize('<svg width="640" height="200.5">')).toEqual({ width: 640, height: 200.5 });
    expect(svgSize('<svg viewBox="0 0 1 1">')).toEqual({ width: 1200, height: 400 });
    expect(svgSize('nothing', { width: 1, height: 2 })).toEqual({ width: 1, height: 2 });
  });
});

function setupVisualsFailing(): VisualExportService {
  TestBed.resetTestingModule();
  const { service, share } = setupVisuals();
  vi.spyOn(share, 'saveVisual').mockRejectedValue('disk full');
  return service;
}
