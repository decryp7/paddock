import {
  afterNextRender,
  ChangeDetectionStrategy,
  Component,
  computed,
  DestroyRef,
  effect,
  ElementRef,
  inject,
  InjectionToken,
  input,
  output,
  signal,
  untracked,
  viewChild,
} from '@angular/core';
import { createEchartsTheme, readPaddockTokens, registerPaddockTheme, type PaddockChartTokens } from '@decryp7/paddock-ui';
import { PdStatusGlyph } from '@decryp7/paddock-ui/icons';
import { chartOption, chartSummary, donutNarrowHeight, optionHasData, type PdChartSpec } from './options';
import { marksBeneath } from './marks';
import { crispStacks, layOutAndCrisp, legendClearancePatch, plotArea, type LegendLayoutChart, type StackLayoutChart } from './stack';

/** Whether an option has a stacked bar series (pd-chart lays those out with options after the draw, stackLayoutPatch). */
function hasStackedBars(option: Record<string, unknown>): boolean {
  const series = option['series'];
  return Array.isArray(series) && series.some((s) => !!s && typeof s === 'object' && (s as { type?: unknown }).type === 'bar' && !!(s as { stack?: unknown }).stack);
}

/** The part of an ECharts instance `pd-chart` calls (`FakeChart` of the test kit has the same shape). */
export interface PdChartInstance {
  setOption(option: unknown, opts?: unknown): void;
  /** ECharts 6's theme switch on the live instance (a registered name or a theme object): no new canvas, no first-draw animation. */
  setTheme(theme: string | object): void;
  resize(): void;
  dispose(): void;
  on(name: string, handler: (event: unknown) => void): void;
}

/** What the loader gives `pd-chart`: ECharts' `init` and `registerTheme` (or fakes). */
export interface PdEchartsLib {
  init(element: HTMLElement, theme?: string, opts?: unknown): PdChartInstance;
  registerTheme(name: string, theme: object): void;
}

/**
 * A tree-shaken ECharts for `pd-chart`: only the charts and components its kinds use (the Line, Bar, Pie and Scatter charts; the
 * Grid, Legend, Tooltip, DataZoom and Graphic components; the canvas renderer), loaded on first use as lazy chunks. An app whose own
 * options need other chart types provides its own loader over `echarts/core`. Importing the whole `echarts` package here would put
 * it, about 1 MB, into every app's build even when the app provides its own loader.
 */
async function loadTreeShakenEcharts(): Promise<PdEchartsLib> {
  const [core, charts, components, renderers] = await Promise.all([import('echarts/core'), import('echarts/charts'), import('echarts/components'), import('echarts/renderers')]);
  core.use([charts.LineChart, charts.BarChart, charts.PieChart, charts.ScatterChart, components.GridComponent, components.LegendComponent, components.TooltipComponent, components.DataZoomComponent, components.GraphicComponent, components.AriaComponent, renderers.CanvasRenderer]);
  return core as unknown as PdEchartsLib;
}

/**
 * How `pd-chart` gets ECharts. The default is the tree-shaken build above (lazy chunks, so the initial bundle stays small); an app
 * that draws other chart types provides its own loader over `echarts/core`, and specs provide {@link fakeEchartsLoader} over the
 * test kit's `FakeECharts`.
 */
export const PD_ECHARTS = new InjectionToken<() => Promise<PdEchartsLib>>('PD_ECHARTS', {
  providedIn: 'root',
  factory: () => loadTreeShakenEcharts,
});

/** A loader over `FakeECharts.init` (`new FakeECharts().init`) for specs: `{ provide: PD_ECHARTS, useValue: fakeEchartsLoader(fake.init) }`. */
export function fakeEchartsLoader(init: () => PdChartInstance): () => Promise<PdEchartsLib> {
  return async () => ({ init: () => init(), registerTheme: () => undefined });
}

/** The most fonts one chart's wait loads: a chart names a few families; an option that names more is cut here (bounded input). */
const MAX_CHART_FONTS = 16;

/**
 * The fonts a chart draws with, as CSS `font` strings `fonts.load` takes: the element's `--pd-font-sans` (the paddock theme's font) at
 * 400 and 600, and every `fontFamily` (with its `fontWeight`) and `font` an ECharts option or a canvas drawing names (`extra`). Walks
 * plain objects and arrays only, bounded in depth and count. Pure but for the one style read.
 */
export function chartFonts(el: Element | null, extra?: unknown): string[] {
  const out = new Set<string>();
  const add = (family: unknown, weight: unknown = 400): void => {
    if (typeof family !== 'string' || !family.trim() || family.includes('var(')) return;
    const w = typeof weight === 'number' || /^(normal|bold|\d{3})$/.test(String(weight)) ? String(weight) : '400';
    out.add(`${w} 12px ${family.trim()}`);
  };
  if (el && typeof getComputedStyle !== 'undefined') {
    const sans = getComputedStyle(el).getPropertyValue('--pd-font-sans').trim();
    add(sans, 400);
    add(sans, 600);
  }
  let seen = 0;
  const walk = (v: unknown, depth: number): void => {
    if (depth > 8 || seen > 5000 || out.size >= MAX_CHART_FONTS || !v || typeof v !== 'object') return;
    seen += 1;
    if (Array.isArray(v)) {
      for (const x of v.slice(0, 200)) walk(x, depth + 1);
      return;
    }
    const o = v as Record<string, unknown>;
    if (typeof o['fontFamily'] === 'string') add(o['fontFamily'], o['fontWeight']);
    // A canvas `font` shorthand ("11px \"JetBrains Mono\", monospace"): loaded as it is.
    if (typeof o['font'] === 'string' && /\d(px|pt|em|rem)\s/.test(o['font'])) out.add(o['font']);
    for (const [k, x] of Object.entries(o)) if (k !== 'data' && typeof x === 'object') walk(x, depth + 1);
  };
  walk(extra, 0);
  return [...out].slice(0, MAX_CHART_FONTS);
}

/** Fonts already waited for, once per page: a font that cannot load is not waited for again (the chart never hangs on it). */
const waited = new Set<string>();

/**
 * Whether every font a chart draws with is ready to draw with now (`document.fonts.check`), or was waited for once already: pd-chart
 * draws only then, and waits with {@link chartFontReady} otherwise (user decision 326).
 */
export function chartFontsLoaded(el: Element | null, extra?: unknown): boolean {
  const fonts = typeof document !== 'undefined' ? document.fonts : undefined;
  if (!fonts?.check) return true;
  return chartFonts(el, extra).every((f) => waited.has(f) || safeCheck(fonts, f));
}

function safeCheck(fonts: FontFaceSet, font: string): boolean {
  try {
    return fonts.check(font);
  } catch {
    return true; // a string the browser cannot parse names no font it would load
  }
}

/**
 * The one wait every chart canvas draws after (user decision 326; ER-21, the second time canvas text was measured before its font):
 * the page's pending font loads (`document.fonts.ready`), then every font the chart draws with ({@link chartFonts}: the theme's sans and
 * every family its option or drawing names, Debrief's mono faces included, decision 330). ECharts and a hand-drawn canvas measure text
 * once and keep the widths: measured in the fallback font, a plot is laid out a hair differently and stays so. A font that cannot load
 * resolves to nothing: the chart never waits on it twice. A lint rule (`paddock/canvas-after-fonts`) flags a canvas drawn in a file that
 * does not call this. The common practice for web fonts in ECharts and Highcharts: load them before the first draw.
 */
export async function chartFontReady(el: Element | null, extra?: unknown): Promise<void> {
  const fonts = typeof document !== 'undefined' ? document.fonts : undefined;
  if (!fonts) return;
  await Promise.resolve(fonts.ready).catch(() => undefined);
  if (!fonts.load) return;
  const wanted = chartFonts(el, extra).filter((f) => !waited.has(f));
  await Promise.all(wanted.map((f) => fonts.load(f).catch(() => [])));
  for (const f of wanted) waited.add(f);
}

/** Whether the user (or the app) asked for less motion. */
export function reducedMotion(): boolean {
  const attr = document.documentElement.getAttribute('data-motion');
  if (attr === 'reduce') return true;
  if (attr === 'full') return false;
  return typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;
}

/** The root attributes whose change means the colours (or the motion) must be read again. */
const APPEARANCE_ATTRIBUTES = ['data-theme', 'data-accent', 'data-contrast', 'data-motion', 'data-density'];

let nextId = 0;

/**
 * An Apache ECharts chart in the family's look (plan X21): the paddock theme from the tokens (palette, axes, tooltip, legend),
 * read again when the theme, accent or contrast changes (the same instance takes the new theme and option), resized with its box,
 * disposed with the component. Give it a `spec` (line, area, bar, stacked bar or donut) or a ready `option` of your own;
 * `label` names it and `summary` (default: the range and the latest value of every series) describes it in words, because a canvas
 * is invisible to a screen reader. Charts must mean something (UI rule 15): the spec carries the unit, bars start at zero, gaps
 * stay gaps and two or more series get a legend.
 *
 * ```html
 * <pd-chart label="Requests per hour" [spec]="requests()" [height]="220" (chartClick)="open($event)" />
 * ```
 */
/** Tokens read from a host whose styles did not apply: no text colour at all. */
const unstyled = (t: PaddockChartTokens): boolean => !t.text && !t.textMuted;

@Component({
  selector: 'pd-chart',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [PdStatusGlyph],
  host: { '[style.height.px]': 'hostHeight()' },
  template: `
    @if (showTitle()) {
      <h3 class="pd-title" data-testid="chart-title">{{ title() }}</h3>
    }
    <div #surface class="pd-surface" role="img" [hidden]="shown() !== 'ready'" [attr.aria-label]="label()" [attr.aria-describedby]="summaryId"></div>
    @switch (shown()) {
      @case ('loading') {
        <div class="pd-ghost" role="status" [attr.aria-label]="loadingText" data-testid="chart-loading">
          <div class="pd-ghost-bars" aria-hidden="true"><span></span><span></span><span></span><span></span><span></span><span></span><span></span></div>
          <span class="pd-ghost-label">{{ loadingText }}…</span>
        </div>
      }
      @case ('error') {
        <div class="pd-error" role="alert" data-testid="chart-error">
          <pd-status-glyph status="error" [size]="14" /><span>{{ errorText() || defaultError }}</span>
          <button type="button" class="pd-retry" (click)="onRetry()">{{ retryText }}</button>
        </div>
      }
    }
    <p class="pd-sr" [id]="summaryId">{{ description() }}</p>
  `,
  styles: `
    :host { display: flex; flex-direction: column; position: relative; min-width: 0; width: 100%; }
    .pd-title { flex: none; margin: 0; padding: var(--pd-space-2) var(--pd-space-3) 0; font-size: var(--pd-text-body); font-weight: var(--pd-weight-semibold); color: var(--pd-text); }
    .pd-surface { flex: 1; min-height: 0; width: 100%; }
    .pd-surface[hidden] { display: none; }
    .pd-sr { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; margin: 0; }
    /* Loading is not "no data": muted bars in place of the plot and a label, so it never reads as an empty chart. */
    .pd-ghost { flex: 1; display: flex; flex-direction: column; justify-content: flex-end; gap: var(--pd-space-2); padding: var(--pd-space-3); min-height: 0; }
    .pd-ghost-bars { flex: 1; display: flex; align-items: flex-end; gap: var(--pd-space-2); border-bottom: 1px solid var(--pd-hairline); min-height: 0; }
    .pd-ghost-bars span { flex: 1; border-radius: 4px 4px 0 0; background: var(--pd-hover); animation: pd-pulse 1.4s ease-in-out infinite; }
    .pd-ghost-bars span:nth-child(1) { height: 35%; } .pd-ghost-bars span:nth-child(2) { height: 55%; } .pd-ghost-bars span:nth-child(3) { height: 42%; }
    .pd-ghost-bars span:nth-child(4) { height: 70%; } .pd-ghost-bars span:nth-child(5) { height: 50%; } .pd-ghost-bars span:nth-child(6) { height: 62%; } .pd-ghost-bars span:nth-child(7) { height: 30%; }
    .pd-ghost-label { color: var(--pd-text-muted); font-size: var(--pd-text-label); text-align: center; }
    @keyframes pd-pulse { 50% { opacity: 0.5; } }
    :root[data-motion='reduce'] .pd-ghost-bars span { animation: none; }
    /* The message and Retry are one group, centred in the plot (Retry right under the message). */
    .pd-error { flex: 1; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: var(--pd-space-2); padding: var(--pd-space-3); color: var(--pd-text-muted); font-size: var(--pd-text-body); text-align: center; }
    .pd-error span { flex: 0 1 auto; max-width: 24rem; }
    .pd-error pd-glyph { color: var(--pd-danger-text, var(--pd-danger)); }
    .pd-retry { height: 24px; padding: 0 var(--pd-space-2); border: 1px solid var(--pd-border-control, var(--pd-hairline)); border-radius: var(--pd-radius-control); background: transparent; color: var(--pd-text); font: inherit; font-size: var(--pd-text-label); cursor: pointer; }
    .pd-retry:hover { background: var(--pd-hover); }
  `,
})
export class PdChart {
  /** Names the chart. */
  readonly label = input.required<string>();
  /** A generic chart. */
  readonly spec = input<PdChartSpec | null>(null);
  /** Your own ECharts option (wins over `spec`); build it from `readPaddockTokens` colours. */
  readonly option = input<Record<string, unknown> | null>(null);
  /** The words for people who cannot see the chart (default: from the spec). */
  readonly summary = input<string | null>(null);
  /** Height in pixels, title included; `null` leaves the height to the app's CSS (a box that fills its panel). */
  readonly height = input<number | null>(240);
  /** Live charts: new options are merged into the chart (series replaced by name) instead of drawn from scratch. */
  readonly merge = input(false);
  /** With `merge`: when this value changes (a new range, metric or dataset) the next draw replaces the chart instead of merging into it. */
  readonly replaceKey = input<unknown>(null);
  /**
   * An app's own option animates every draw (`always`) or only the first draw that has data (`first`: a chart polled every
   * few seconds would replay its entry animation on each poll). Reduced motion never animates an app's option.
   */
  readonly animation = input<'always' | 'first'>('always');
  /** Draws `label` (and the unit) as the chart's visible title; turn it off when the card around it already has one. */
  readonly showTitle = input(true);
  /** `loading` shows ghosted axes, `error` the message with Retry; the chart is drawn when `ready`. */
  readonly state = input<'ready' | 'loading' | 'error'>('ready');
  /** What the error says (default: a plain sentence). */
  readonly errorText = input('');
  /** Retry was pressed in the error state. */
  readonly retry = output<void>();
  /** A series, slice or bar was clicked: ECharts' event, for the app's own handling. */
  readonly chartClick = output<unknown>();
  /** The user zoomed or panned (wheel or drag). */
  readonly chartZoom = output<void>();
  /** The live ECharts instance, once per instance: for an app's own interaction (brush, context menu), which it adds through ECharts' API. */
  readonly chartReady = output<PdChartInstance>();
  /** After every draw (option or theme), for what an app arms again after ECharts replaced the model (a brush cursor). */
  readonly chartDrawn = output<void>();

  protected readonly summaryId = `pd-chart-${++nextId}-summary`;
  private readonly host = inject<ElementRef<HTMLElement>>(ElementRef).nativeElement;
  private readonly loader = inject(PD_ECHARTS);
  private readonly destroyRef = inject(DestroyRef);
  private readonly surface = viewChild.required<ElementRef<HTMLElement>>('surface');

  private lib: PdEchartsLib | null = null;
  private instance: PdChartInstance | null = null;

  /**
   * The ECharts instance this chart draws with (the one `chartReady` emits), or null before it exists. A drawn check reads the bars'
   * layout through it (`getModel().getSeriesByIndex(i).getData().getItemLayout(k)`), never guessing geometry from pixels.
   */
  get echartsInstance(): PdChartInstance | null {
    return this.instance;
  }
  private destroyed = false;
  private hidden = false;
  /** Whether data was drawn once (the `first` animation). */
  private drawnData = false;
  /** The `replaceKey` the last draw was made under. */
  private lastKey: unknown = null;
  /** The library or a draw failed: the chart shows its error with Retry instead of breaking the page. */
  private readonly failed = signal(false);
  protected readonly shown = computed<'ready' | 'loading' | 'error'>(() => (this.failed() ? 'error' : this.state()));
  /** The tokens the chart is drawn with; null until the library is loaded. */
  private readonly tokens = signal<PaddockChartTokens | null>(null);
  /** The tokens the instance's theme was built from: the effect re-themes it when {@link tokens} moves on. */
  private themed: PaddockChartTokens | null = null;
  /** Counts the times the instance was created, so the option is applied to each. */
  private readonly generation = signal(0);
  /** A legend clearance is waiting for its frame (one at a time). */
  private clearing = false;
  /** Counts the font waits that finished, so a draw held for its fonts runs once they are loaded. */
  private readonly fontEpoch = signal(0);
  /** Counts appearance changes, so a spec is turned into an option again with the new motion setting. */
  private readonly appearance = signal(0);

  protected readonly loadingText = $localize`:@@pd.chart.loading:Loading chart`;
  protected readonly defaultError = $localize`:@@pd.chart.error:The chart could not be loaded.`;
  protected readonly retryText = $localize`:@@pd.chart.retry:Retry`;
  /** The visible title: the label, then the unit ("Requests per hour, req"). */
  protected readonly title = computed(() => {
    const [label, unit] = [this.label(), this.spec()?.unit];
    return unit && !label.includes(`(${unit})`) ? `${label} (${unit})` : label;
  });
  /** The box is narrower than 400 px: a donut puts its list under the ring. */
  private readonly narrow = signal(false);
  private readonly boxWidth = signal(320);
  private readonly plot = signal<number | undefined>(undefined);
  /**
   * The width of the chart's plot in CSS pixels, from ECharts' grid (`coordinateSystem.getArea()`, after each draw and resize), or
   * undefined until it is laid out: an app chooses its time buckets from it (`maxBucketsForWidth`, user decision 272), never from the
   * host's width less constants.
   */
  readonly plotWidth = this.plot.asReadonly();
  private static readonly TITLE_PX = 30;
  /** The host's height: the asked one, or more for a narrow donut (ring on top, list under it, all inside the card). */
  protected readonly hostHeight = computed(() => {
    const spec = this.spec();
    const titleRoom = this.showTitle() ? PdChart.TITLE_PX : 0;
    const needed = spec?.kind === 'donut' && !this.option() && this.narrow() ? titleRoom + donutNarrowHeight(Math.min(spec.x.length, 5)) : 0;
    const asked = this.height();
    return asked === null && needed === 0 ? null : Math.max(asked ?? 0, needed);
  });
  protected readonly description = computed(() => {
    const spec = this.spec();
    return this.summary() ?? (spec ? chartSummary(spec) : '');
  });
  private readonly resolved = computed<Record<string, unknown> | null>(() => {
    const raw = this.option();
    if (raw) return raw;
    const [spec, tokens] = [this.spec(), this.tokens()];
    this.appearance();
    return spec && tokens ? chartOption(spec, tokens, { animate: !reducedMotion(), narrow: this.narrow(), width: this.boxWidth(), height: (this.hostHeight() ?? this.height() ?? 240) - (this.showTitle() ? PdChart.TITLE_PX : 0) }) : null;
  });

  constructor() {
    afterNextRender(() => void this.start());
    // The one side effect outside the signal graph: hand the theme and the option to the ECharts instance.
    // effect-state: a draw error is an event of the ECharts instance, not derivable from the inputs; it shows the error with Retry.
    effect(() => {
      const option = this.resolved();
      const tokens = this.tokens();
      const ready = this.shown() === 'ready';
      this.generation();
      const instance = this.instance;
      this.fontEpoch();
      if (!instance) return;
      // Every font the option names loaded before ECharts measures a label (decision 326): a theme switch that names another face
      // (a token changed to a face not loaded yet) waits for it, then draws.
      if (option && !chartFontsLoaded(this.host, option)) {
        void chartFontReady(this.host, option).then(() => this.fontEpoch.update((n) => n + 1));
        return;
      }
      try {
        const own = option && this.option() ? this.motion(option) : option;
        // Reference lines and bands beneath the data, with no halo (decision 329): the family default for every option drawn.
        const drawn = own ? marksBeneath(own) : own;
        if (tokens && tokens !== this.themed) {
          // An appearance change: the option goes in without drawing (lazyUpdate), then setTheme rebuilds the model over it with the
          // new theme and draws once. Disposing and creating the chart again (as before) made a new canvas and context, replayed
          // the first-draw animation and, for every chart on the page in one task, blocked WebKit for seconds.
          if (drawn) instance.setOption(drawn, { notMerge: true, lazyUpdate: true });
          instance.setTheme(createEchartsTheme(tokens));
          this.themed = tokens;
          this.layOut(instance);
        } else if (drawn) {
          const replace = this.replaceKey() !== this.lastKey;
          // A chart with stacked bars is laid out at once (no lazyUpdate): their whole-pixel widths and borders are read from this
          // layout (stackLayoutPatch). Others keep the lazy merge of live updates.
          const lazy = !hasStackedBars(drawn);
          instance.setOption(drawn, this.merge() && !replace ? { notMerge: false, replaceMerge: ['series'], ...(lazy ? { lazyUpdate: true } : {}) } : { notMerge: true });
          this.layOut(instance);
        }
        this.lastKey = this.replaceKey();
        if (drawn) this.chartDrawn.emit();
      } catch (e) {
        console.error('Chart failed to draw', e);
        this.failed.set(true);
      }
      // A chart that was hidden (loading, error) has no size to follow: measure it when it is shown again.
      if (ready && this.hidden) {
        instance.resize();
        this.layOut(instance);
      }
      this.hidden = !ready;
    });
    this.destroyRef.onDestroy(() => {
      this.destroyed = true;
      this.instance?.dispose();
      this.instance = null;
    });
  }

  private async start(): Promise<void> {
    try {
      const [lib] = await Promise.all([this.loader(), chartFontReady(this.host, untracked(this.resolved))]);
      if (this.destroyed) return;
      this.lib = lib;
      this.create();
      this.observe();
    } catch (e) {
      console.error('Chart could not start', e);
      this.failed.set(true);
    }
  }

  /** Retry: a chart that failed on its own loads again; the app hears of every Retry (its own `state="error"`). */
  protected onRetry(): void {
    if (this.failed()) {
      this.failed.set(false);
      if (!this.instance) void this.start();
    }
    this.retry.emit();
  }

  /** An app's own option: no animation with reduced motion, and with `first` only the first draw that has data animates. */
  private motion(option: Record<string, unknown>): Record<string, unknown> {
    const animate = !reducedMotion() && (this.animation() === 'always' || !this.drawnData);
    if (optionHasData(option)) this.drawnData = true;
    return reducedMotion() || this.animation() === 'first' ? { ...option, animation: animate } : option;
  }

  /** Creates the chart over the current tokens, once: an appearance change re-themes it ({@link retheme}). */
  private create(): void {
    const lib = this.lib;
    if (!lib) return;
    const tokens = readPaddockTokens(this.host);
    const theme = registerPaddockTheme(lib, tokens);
    // canvas-font: create() is called only from start(), after its awaited chartFontReady (a re-theme calls setTheme, not create)
    const instance = lib.init(this.surface().nativeElement, theme);
    instance.on('click', (e) => this.chartClick.emit(e));
    instance.on('datazoom', () => this.chartZoom.emit());
    // After each draw (a legend toggle and a zoom included), every stack's horizontal edges on whole device pixels (user decision 279).
    // Shapes only, no setOption, so it runs inside the event; it settles in one pass.
    instance.on('finished', () => {
      this.crisp(instance);
      // A chart drawn lazily (no stacked bars) is laid out after layOut read it: a legend that wrapped then is cleared on the next frame
      // (round 12). It settles: the second pass finds the legend clear.
      if (!this.clearing && this.instance === instance && legendClearancePatch(instance as unknown as LegendLayoutChart)) {
        this.clearing = true;
        requestAnimationFrame(() => {
          this.clearing = false;
          if (this.instance === instance) this.layOut(instance);
        });
      }
    });
    this.instance = instance;
    // The instance on its drawing surface too, for tools outside Angular (a production build has no `ng` global): the drawn check reads
    // the bars' layout through it (`.pd-surface`'s `pdEcharts`).
    Object.defineProperty(this.surface().nativeElement, 'pdEcharts', { value: instance, configurable: true });
    this.themed = tokens;
    const width = Math.round(this.host.getBoundingClientRect().width);
    if (width > 0) this.measured(width);
    this.tokens.set(tokens);
    this.generation.update((n) => n + 1);
    this.chartReady.emit(instance);
  }

  /**
   * An appearance change: reads the tokens (the one computed-style read of the switch) and only sets signals. Every chart's
   * observer runs in the same task, so the reads all come before the effects write to ECharts: no read follows a write that
   * would make the browser compute the styles again.
   */
  private retheme(): void {
    if (!this.instance) return;
    this.appearance.update((n) => n + 1);
    this.tokens.set(readPaddockTokens(this.host));
  }

  /**
   * After ECharts laid the chart out (setOption, setTheme or resize, all synchronous): the stacks get their whole-pixel widths, gap and
   * short segments as ECharts options (stackLayoutPatch, user decision 278), and the plot's width is published. A test kit's fake has
   * no model and is left as it is.
   */
  private layOut(instance: PdChartInstance): void {
    const laid = instance as Partial<StackLayoutChart> & PdChartInstance;
    if (typeof laid.getModel !== 'function') return;
    // The one lay-out pass the export shares (layOutAndCrisp: the option patch, then the vertical crisping).
    layOutAndCrisp(laid as StackLayoutChart & LegendLayoutChart & PdChartInstance, window.devicePixelRatio || 1);
    const area = plotArea(laid as StackLayoutChart);
    if (area && area.width > 0 && Math.round(area.width) !== untracked(this.plot)) this.plot.set(Math.round(area.width));
  }

  /**
   * Every stack's horizontal edges on whole device pixels (crispStacks, user decision 279). The drawing surface is its own pixel grid:
   * the browser puts a canvas and an SVG on whole device pixels wherever they sit (measured: Pitcrew's activity card at 658.5 drew its
   * gap as one white row). Shapes only, no setOption.
   */
  private crisp(instance: PdChartInstance): void {
    const laid = instance as Partial<StackLayoutChart>;
    if (typeof laid.getModel !== 'function' || this.instance !== instance) return;
    crispStacks(laid as StackLayoutChart, window.devicePixelRatio || 1);
  }

  /** Remembers the box's width; the narrow layout starts under 400 px. */
  private measured(width: number): void {
    this.boxWidth.set(width);
    this.narrow.set(width < 400);
  }

  /**
   * A chart created on a host not yet in the document read empty tokens (no colours, the font fallen back to the generic family): a
   * detached element has no computed style. Measured on Pitcrew (round 12 P3-1): every chart that read none had `isConnected` false at
   * creation and had its styles 1 to 4 frames (230 to 270 ms) later. The event is the host's first layout, which the ResizeObserver
   * reports: there the tokens are read again and, once there, the chart re-themes once. No polling. A host first laid out unstyled is
   * read again at its next resize; one that is laid out before its styles apply and never resized again keeps the empty read (not seen:
   * every unstyled read measured came from a detached host).
   */
  private restyleIfUnstyled(): void {
    const was = untracked(this.tokens);
    if (this.destroyed || !this.instance || !was || !unstyled(was)) return;
    const now = readPaddockTokens(this.host);
    if (unstyled(now)) return;
    this.appearance.update((n) => n + 1);
    this.tokens.set(now);
  }

  /** Follows the box (resize) and the appearance (colours). */
  private observe(): void {
    if (typeof ResizeObserver !== 'undefined') {
      const resize = new ResizeObserver((entries) => {
        this.restyleIfUnstyled();
        const width = Math.round(entries[0]?.contentRect.width ?? 0);
        if (width > 0) this.measured(width);
        const box = entries[0]?.contentRect;
        // A box with no size (detached, or a panel's skeleton showing) would leave a 0 px canvas: wait for a real size.
        if (this.instance && (!box || (box.width > 0 && box.height > 0))) {
          this.instance.resize();
          this.layOut(this.instance);
        }
      });
      resize.observe(this.host);
      this.destroyRef.onDestroy(() => resize.disconnect());
    }
    if (typeof MutationObserver !== 'undefined') {
      const mutation = new MutationObserver(() => this.retheme());
      mutation.observe(document.documentElement, { attributes: true, attributeFilter: APPEARANCE_ATTRIBUTES });
      this.destroyRef.onDestroy(() => mutation.disconnect());
    }
  }
}
