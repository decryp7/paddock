import { SU_ACCENTS, SU_CONTRASTS, SU_DENSITIES, SU_MOTIONS, SU_THEMES, applyPaddockAppearance } from './appearance';
import {
  EVENT_SHAPES,
  PADDOCK_THEME_DARK,
  PADDOCK_THEME_LIGHT,
  areaGradient,
  createEchartsTheme,
  PD_AXIS_TOOLTIP,
  PD_LEGEND_LAYOUT,
  eventLaneFragment,
  registerPaddockTheme,
} from './echarts/theme';
import { type PaddockChartTokens, mixColors, parseCssColor, readPaddockTokens, sequentialRamp, withAlpha } from './echarts/tokens';

/** An ECharts option tree, inspected structurally by these specs. */
// eslint-disable-next-line @typescript-eslint/no-explicit-any -- the option tree is untyped JSON the specs walk by key
type LooseOption = any;

const tokens = (scheme: 'dark' | 'light' = 'dark'): PaddockChartTokens => ({
  scheme,
  fontFamily: 'system-ui',
  fontMono: 'monospace',
  text: '#eceef1',
  textMuted: '#a0a7b2',
  textSubtle: '#8b93a0',
  surface1: '#15171b',
  surface2: '#1b1e23',
  surface3: '#22262c',
  hairline: 'rgba(255, 255, 255, 0.08)',
  borderStrong: 'rgba(255, 255, 255, 0.16)',
  accent: '#5b9bff',
  palette: ['#60aeeb', '#f3aa25', '#3dd39d', '#d68cc2', '#f07d3a', '#8fa3ff', '#e8dc5a', '#a2acb1'],
  divergingNeg: '#60aeeb',
  divergingMid: '#22262c',
  divergingPos: '#f3aa25',
  neutralBar: '#5e6775',
  neutralBarAlt: '#8a93a1',
  success: '#3dd68c',
  warning: '#f2b84b',
  danger: '#ff6b6b',
  info: '#7db2e8',
});

describe('colour helpers', () => {
  it('parses hex, short hex and rgb(a) in both syntaxes', () => {
    expect(parseCssColor('#ff8000')).toEqual({ r: 255, g: 128, b: 0, a: 1 });
    expect(parseCssColor('#f80')).toEqual({ r: 255, g: 136, b: 0, a: 1 });
    expect(parseCssColor('rgb(1 2 3 / 0.5)')).toEqual({ r: 1, g: 2, b: 3, a: 0.5 });
    expect(parseCssColor('rgba(1, 2, 3, 0.25)')).toEqual({ r: 1, g: 2, b: 3, a: 0.25 });
    expect(parseCssColor('rgb(1 2 3 / 50%)')?.a).toBe(0.5);
    expect(parseCssColor('rgb(1 2 3)')?.a).toBe(1);
  });
  it('rejects what it cannot parse', () => {
    expect(parseCssColor('color-mix(in srgb, red, blue)')).toBeNull();
    expect(parseCssColor('')).toBeNull();
  });
  it('withAlpha and mixColors fall back to their input on unparseable colours', () => {
    expect(withAlpha('#ff0000', 0.5)).toBe('rgba(255, 0, 0, 0.5)');
    expect(withAlpha('red', 0.5)).toBe('red');
    expect(mixColors('#000000', '#ffffff', 0.5)).toBe('#808080');
    expect(mixColors('red', '#ffffff', 0.5)).toBe('#ffffff');
    expect(mixColors('#000000', 'blue', 0.5)).toBe('blue');
  });
  it('sequentialRamp goes from surface-2 to the accent in the asked number of steps', () => {
    const r = sequentialRamp({ surface2: '#1b1e23', accent: '#5b9bff' });
    expect(r).toHaveLength(6);
    expect(r[0]).toBe('#1b1e23');
    expect(r[5]).toBe('#5b9bff');
    expect(sequentialRamp({ surface2: '#000000', accent: '#ffffff' }, 3)).toEqual(['#000000', '#808080', '#ffffff']);
  });
});

describe('readPaddockTokens', () => {
  afterEach(() => {
    document.documentElement.removeAttribute('style');
  });
  it('reads custom properties from the element, with a font fallback and the 8-colour palette', () => {
    const el = document.documentElement;
    el.style.setProperty('--pd-text', '#111111');
    el.style.setProperty('--pd-chart-3', '#00ff00');
    el.style.colorScheme = 'light';
    const t = readPaddockTokens(el);
    expect(t.text).toBe('#111111');
    expect(t.palette).toHaveLength(8);
    expect(t.palette[2]).toBe('#00ff00');
    expect(t.fontFamily).toBe('system-ui');
  });
  it('defaults to dark and recognises light', () => {
    const el = document.createElement('div');
    document.body.appendChild(el);
    expect(readPaddockTokens(el).scheme).toBe('dark');
    el.style.colorScheme = 'light';
    expect(readPaddockTokens(el).scheme).toBe('light');
    el.remove();
  });
});

describe('createEchartsTheme carries look only', () => {
  // Three times a shared theme default silently overrode an app's own value: a bar colour twice (445477767), then grid.containLabel,
  // which turned Debrief's grid insets into an outer box. The theme states fonts, ink, split lines and the tooltip and legend text;
  // every layout, series, mark style and colour is the chart's own option.
  const SERIES_TYPES = ['line', 'bar', 'scatter', 'pie', 'candlestick', 'heatmap', 'boxplot', 'effectScatter', 'funnel', 'gauge', 'graph', 'map', 'parallel', 'radar', 'sankey', 'sunburst', 'themeRiver', 'tree', 'treemap', 'lines', 'pictorialBar', 'custom'];
  const MARKS = ['markLine', 'markPoint', 'markArea'];
  const MARK_STYLES = ['itemStyle', 'lineStyle', 'areaStyle'];
  for (const scheme of ['dark', 'light'] as const) {
    it(`sets no grid, series, colour or mark style (${scheme})`, () => {
      const theme = createEchartsTheme(tokens(scheme)) as LooseOption;
      const found: string[] = [];
      for (const key of ['grid', 'series', 'color', ...SERIES_TYPES, ...MARKS, 'visualMap']) if (key in theme) found.push(key);
      // A mark style anywhere but under an axis' split line or the tooltip's pointer (those are look: split lines and the crosshair).
      const walk = (node: unknown, path: string[]): void => {
        if (!node || typeof node !== 'object' || Array.isArray(node)) return;
        for (const [k, v] of Object.entries(node as Record<string, unknown>)) {
          const here = [...path, k];
          const allowed = here.includes('splitLine') || here.includes('axisPointer') || here.includes('axisLine');
          if (MARK_STYLES.includes(k) && !allowed) found.push(here.join('.'));
          walk(v, here);
        }
      };
      walk(theme, []);
      expect(found).toEqual([]);
    });
  }
});

describe('createEchartsTheme sets no layout of the legend or tooltip', () => {
  // Where the legend sits and how the tooltip triggers are each chart's layout (a theme default overrode an app's value three times).
  // The legend's icon and text and the tooltip's frame and text are look and stay.
  for (const scheme of ['dark', 'light'] as const) {
    it(`no legend position, orientation or gap, no tooltip trigger, confinement or pointer type (${scheme})`, () => {
      const theme = createEchartsTheme(tokens(scheme)) as LooseOption;
      const found: string[] = [];
      for (const k of ['left', 'right', 'top', 'bottom', 'orient', 'itemGap', 'align', 'padding']) if (theme['legend'] && k in theme['legend']) found.push(`legend.${k}`);
      for (const k of ['trigger', 'triggerOn', 'confine', 'position', 'alwaysShowContent']) if (theme['tooltip'] && k in theme['tooltip']) found.push(`tooltip.${k}`);
      if (theme['tooltip']?.axisPointer && 'type' in theme['tooltip'].axisPointer) found.push('tooltip.axisPointer.type');
      expect(found).toEqual([]);
    });
  }
});

describe('createEchartsTheme', () => {
  const theme = createEchartsTheme(tokens()) as LooseOption;
  it('has a transparent background and no palette (each chart colours its own series)', () => {
    expect(theme['color']).toBeUndefined();
    expect(theme['backgroundColor']).toBe('transparent');
    expect(theme['darkMode']).toBe(true);
    expect((createEchartsTheme(tokens('light')) as LooseOption)['darkMode']).toBe(false);
  });
  it('has no axis lines except the category/time baseline; value grid is dashed hairline', () => {
    expect(theme['valueAxis'].axisLine.show).toBe(false);
    expect(theme['categoryAxis'].axisLine.show).toBe(true);
    expect(theme['timeAxis'].axisLine.show).toBe(true);
    expect(theme['valueAxis'].splitLine.show).toBe(true);
    expect(theme['valueAxis'].splitLine.lineStyle.type).toEqual([2, 4]);
    expect(theme['categoryAxis'].splitLine.show).toBe(false);
    expect(theme['valueAxis'].axisLabel.fontSize).toBe(11);
  });
  it('animates the first draw only; live updates do not animate', () => {
    expect(theme['animationDuration']).toBe(300);
    expect(theme['animationDurationUpdate']).toBe(0);
  });
  it('the tooltip is surface-3; the crosshair ink is the strong border; the layouts a chart states are exported', () => {
    expect(PD_LEGEND_LAYOUT).toEqual({ left: 0, top: 0, itemGap: 12 });
    expect(PD_AXIS_TOOLTIP).toEqual({ trigger: 'axis', confine: true, axisPointer: { type: 'cross' } });
    expect(theme['tooltip'].backgroundColor).toBe('#22262c');
    expect(theme['tooltip'].axisPointer.lineStyle.color).toBe(tokens().borderStrong);
  });
  it('sets no mark colour: a series colour is the app’s own, the theme only supplies the palette (a theme default beat an app twice)', () => {
    const marks = (['bar', 'line', 'scatter', 'pie', 'candlestick', 'heatmap'] as const).flatMap((kind) => {
      const t = theme[kind] ?? {};
      return [t.itemStyle, t.lineStyle, t.areaStyle].filter(Boolean).map((style) => ({ kind, style }));
    });
    for (const { kind, style } of marks) expect(Object.keys(style), `${kind}`).not.toContain('color');
  });

  it('draws a bar and a line series in their own colours through the real renderer, not a theme colour', async () => {
    const [core, charts, components, renderers] = await Promise.all([import('echarts/core'), import('echarts/charts'), import('echarts/components'), import('echarts/renderers')]);
    core.use([charts.BarChart, charts.LineChart, components.GridComponent, renderers.SVGRenderer]);
    core.registerTheme('own-colour-spec', theme);
    const chart = core.init(null, 'own-colour-spec', { renderer: 'svg', ssr: true, width: 200, height: 120 });
    chart.setOption({
      animation: false,
      xAxis: { type: 'category', data: ['a', 'b'] },
      yAxis: { type: 'value' },
      series: [
        { type: 'bar', data: [3, 5], color: '#ff1493' },
        { type: 'line', data: [2, 4], color: '#13c4ff', lineStyle: { color: '#13c4ff' } },
      ],
    });
    const svg = chart.renderToSVGString();
    chart.dispose();
    expect(svg).toContain('#ff1493');
    expect(svg).not.toContain(tokens().neutralBar);
  });

  it('sets nothing on dataZoom, so a chart\'s own slider is drawn (Pitwall\'s zoom slider was hidden by a theme default, review 2026-12-05)', async () => {
    expect(theme['dataZoom']).toBeUndefined();
    const [core, charts, components, renderers] = await Promise.all([import('echarts/core'), import('echarts/charts'), import('echarts/components'), import('echarts/renderers')]);
    core.use([charts.LineChart, components.GridComponent, components.DataZoomComponent, renderers.SVGRenderer]);
    core.registerTheme('slider-spec', theme);
    const chart = core.init(null, 'slider-spec', { renderer: 'svg', ssr: true, width: 300, height: 160 });
    chart.setOption({ animation: false, xAxis: { type: 'value' }, yAxis: { type: 'value' }, series: [{ type: 'line', data: [[0, 1], [10, 2]] }], dataZoom: [{ type: 'slider', bottom: 4 }] });
    const shown = (chart as unknown as { getModel(): { getComponent(t: string): { get(k: string): unknown } } }).getModel().getComponent('dataZoom').get('show');
    chart.dispose();
    expect(shown).toBe(true);
  });
});

describe('areaGradient', () => {
  it('fades from 28% alpha at the top to 0 at the baseline', () => {
    const g = areaGradient('#ff0000');
    expect(g.colorStops).toEqual([
      { offset: 0, color: 'rgba(255, 0, 0, 0.28)' },
      { offset: 1, color: 'rgba(255, 0, 0, 0)' },
    ]);
    expect(g.y2).toBe(1);
    expect(areaGradient('#ff0000', 0.1).colorStops[0]?.color).toContain('0.1');
  });
});

describe('eventLaneFragment', () => {
  const events = [
    { at: 1000, kind: 'throttle', label: 'Throttled' },
    { at: 2000, kind: 'mystery' },
  ];
  it('puts events on a 14 px lane with shape-coded symbols and a reserved plot margin', () => {
    const f = eventLaneFragment(events, tokens(), 1, { shapes: { throttle: 'triangle' } });
    expect(f.grid.height).toBe(14);
    expect(f.plotBottom).toBe(8 + 14 + 8);
    expect(f.xAxis.gridIndex).toBe(1);
    expect(f.series.data[0]).toMatchObject({ name: 'Throttled', symbol: 'triangle', value: [1000, 0.5] });
    expect(f.series.data[1]).toMatchObject({ name: 'mystery', symbol: 'circle' });
    expect(f.series.tooltip.formatter({ name: 'n' })).toBe('n');
  });
  it('honours lane height and bottom overrides', () => {
    const f = eventLaneFragment([], tokens(), 2, { shapes: {}, laneHeight: 20, bottom: 4 });
    expect(f.grid.height).toBe(20);
    expect(f.grid.bottom).toBe(4);
    expect(f.plotBottom).toBe(4 + 20 + 8);
  });
  it('knows the four shapes', () => {
    expect(EVENT_SHAPES).toEqual(['circle', 'triangle', 'diamond', 'rect']);
  });
});

describe('registerPaddockTheme', () => {
  it('registers under a name of the scheme and the theme itself, and returns it', () => {
    const calls: [string, object][] = [];
    const registry = { registerTheme: (n: string, t: object) => void calls.push([n, t]) };
    const dark = registerPaddockTheme(registry, tokens('dark'));
    const light = registerPaddockTheme(registry, tokens('light'));
    expect(dark.startsWith(`${PADDOCK_THEME_DARK}-`)).toBe(true);
    expect(light.startsWith(`${PADDOCK_THEME_LIGHT}-`)).toBe(true);
    expect(calls.map((c) => c[0])).toEqual([dark, light]);
    // The same tokens give the same name (registering again replaces it with the same theme).
    expect(registerPaddockTheme(registry, tokens('dark'))).toBe(dark);
  });

  it('never lets one chart take the theme another registered (user decision 354)', () => {
    // ECharts' theme registry is global. A chart whose host was not laid out yet read empty tokens (no colour, the font fallen back to
    // system-ui) and registered them under the scheme's one name; a chart created after it drew with them (Pitcrew's outcome chart
    // drew every label in system-ui). Different tokens now register under different names.
    const registry = { registerTheme: () => undefined };
    const good = registerPaddockTheme(registry, { ...tokens('light'), fontFamily: 'Inter, system-ui' });
    const empty = registerPaddockTheme(registry, { ...tokens('light'), fontFamily: 'system-ui', textMuted: '' });
    expect(empty).not.toBe(good);
  });
});

describe('applyPaddockAppearance', () => {
  it('sets theme, accent and density attributes', () => {
    const el = document.createElement('html');
    applyPaddockAppearance(el, { theme: 'light', accent: 'dyno', density: 'compact' });
    expect(el.getAttribute('data-theme')).toBe('light');
    expect(el.getAttribute('data-accent')).toBe('dyno');
    expect(el.getAttribute('data-density')).toBe('compact');
  });
  it('system removes data-theme so the OS decides', () => {
    const el = document.createElement('html');
    applyPaddockAppearance(el, { theme: 'dark' });
    applyPaddockAppearance(el, { theme: 'system' });
    expect(el.hasAttribute('data-theme')).toBe(false);
  });
  it('leaves untouched what is not passed and ignores unknown values', () => {
    const el = document.createElement('html');
    el.setAttribute('data-accent', 'pitcrew');
    applyPaddockAppearance(el, {});
    applyPaddockAppearance(el, { theme: 'neon' as never, accent: 'nope' as never, density: 'huge' as never });
    expect(el.getAttribute('data-accent')).toBe('pitcrew');
    expect(el.hasAttribute('data-theme')).toBe(false);
    expect(el.hasAttribute('data-density')).toBe(false);
  });
  it('lists the seven apps, three themes and three densities', () => {
    expect(SU_ACCENTS).toEqual(['debrief', 'pitcrew', 'pitwall', 'dyno', 'spotter', 'pacenotes', 'sighter', 'graphite']);
    expect(SU_THEMES).toEqual(['system', 'dark', 'light']);
    expect(SU_DENSITIES).toEqual(['comfortable', 'standard', 'compact']);
    expect(SU_CONTRASTS).toEqual(['system', 'standard', 'more']);
    expect(SU_MOTIONS).toEqual(['system', 'reduce', 'full']);
  });
  it('high contrast: more sets data-contrast, standard turns the OS preference off, system removes it', () => {
    const el = document.createElement('html');
    applyPaddockAppearance(el, { contrast: 'more' });
    expect(el.getAttribute('data-contrast')).toBe('more');
    applyPaddockAppearance(el, { contrast: 'standard' });
    expect(el.getAttribute('data-contrast')).toBe('off');
    applyPaddockAppearance(el, { contrast: 'system' });
    expect(el.hasAttribute('data-contrast')).toBe(false);
  });
  it('motion: reduce and full set data-motion, system removes it, unknown values are ignored', () => {
    const el = document.createElement('html');
    applyPaddockAppearance(el, { motion: 'reduce' });
    expect(el.getAttribute('data-motion')).toBe('reduce');
    applyPaddockAppearance(el, { motion: 'fast' as never, contrast: 'max' as never });
    expect(el.getAttribute('data-motion')).toBe('reduce');
    expect(el.hasAttribute('data-contrast')).toBe(false);
    applyPaddockAppearance(el, { motion: 'full' });
    expect(el.getAttribute('data-motion')).toBe('full');
    applyPaddockAppearance(el, { motion: 'system' });
    expect(el.hasAttribute('data-motion')).toBe(false);
  });
});
