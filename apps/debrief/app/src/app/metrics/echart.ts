import { ChangeDetectionStrategy, Component, computed, DestroyRef, ElementRef, inject, input, output, signal } from '@angular/core';
import { PdChart, type PdChartInstance } from '@decryp7/paddock-ui/chart';
import type { ECharts, EChartsCoreOption } from 'echarts/core';
import { applyLevelOutlines } from './level-outline';
import { spreadLabels } from './label-spread';

interface BrushEndEvent {
  areas?: { coordRange?: [number, number] }[];
}

/** What ECharts passes to a series item's `contextmenu` handler (the parts Debrief reads). */
interface ItemMenuEvent {
  componentType?: string;
  seriesName?: string;
  value?: unknown;
  event?: { event?: MouseEvent };
}

/** What zrender passes for a right-click anywhere on the canvas. */
interface ZrMenuEvent {
  offsetX: number;
  offsetY: number;
  event?: MouseEvent;
}

/**
 * A right-click (or the context-menu key) on a chart: on a data point (its series, x and y), or elsewhere on the plot
 * (the x under the pointer; no series or value). `x` and `y` are client coordinates for the menu.
 */
export interface ChartPointMenu {
  x: number;
  y: number;
  /** The x-axis value (epoch ms on Debrief's time charts). */
  at: number;
  series: string | null;
  value: number | null;
}

/** `[x, y]` of a series item's value (line and bar data are `[ts, value]` pairs); null when it is not one. */
export function pointOf(value: unknown): { at: number; value: number | null } | null {
  if (!Array.isArray(value) || typeof value[0] !== 'number' || !Number.isFinite(value[0])) return null;
  const y: unknown = value[1];
  return { at: value[0], value: typeof y === 'number' && Number.isFinite(y) ? y : null };
}

/**
 * Debrief's grid insets are the plot box, as in ECharts' default (`containLabel: false`): the axis labels sit in the insets, and
 * code that places things over the plot (the chart card's overlays, the buckets per plot width) reads the same insets. The
 * paddock theme `pd-chart` draws with sets `grid.containLabel: true`, which turns the insets into an outer box and fits the plot
 * to whatever labels the axes draw: on a time axis whose window ends between two ticks, ECharts 6 also labels that end
 * (`scale/Time.js` adds a tick at the extent's max) and the plot shrank to fit it, so the plot moved as the window moved and a
 * pointer near its right end fell outside it (no tooltip). A grid that says `containLabel` itself keeps it.
 */
export function plotBoxGrids(option: EChartsCoreOption): EChartsCoreOption {
  const grid = (option as { grid?: unknown }).grid;
  if (grid === undefined || grid === null) return option;
  const box = (g: unknown) => (g && typeof g === 'object' && !('containLabel' in g) ? { ...g, containLabel: false } : g);
  return { ...option, grid: Array.isArray(grid) ? grid.map(box) : box(grid) };
}

/**
 * The chart host of Debrief: `pd-chart` owns the ECharts instance (theme, resize, option, failure and Retry); this adds what only
 * Debrief's time charts do on that instance: x-range brushing, right-clicks and clicks on the plot, and spreading the end labels.
 */
@Component({
  selector: 'debrief-echart',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [PdChart],
  template: `<pd-chart
    [showTitle]="false"
    [height]="null"
    [option]="chartOption()"
    [label]="label()"
    [merge]="merge()"
    (chartReady)="attach($event)"
    (chartDrawn)="drawn()"
  />`,
  styles: `
    :host { display: flex; flex-direction: column; position: relative; min-height: 120px; }
    pd-chart { flex: 1; min-height: 0; }
  `,
})
export class EChart {
  readonly options = input.required<EChartsCoreOption>();
  /** What the chart shows, in words, for assistive technology. */
  readonly label = input.required<string>();
  /**
   * Merge updates into the existing chart (`notMerge: false`, series replaced by name) instead of rebuilding it:
   * live charts update in place without flicker.
   */
  readonly merge = input(false);
  /** Emits [from, to] (x-axis values) after the user drags across the plot. */
  readonly brushed = output<[number, number]>();
  /** A right-click on a data point or the plot (the browser's own menu is suppressed); see `ChartPointMenu`. */
  readonly pointMenu = output<ChartPointMenu>();
  /** A left click on the plot: the x-axis value under the pointer (epoch ms on time charts). */
  readonly plotClick = output<number>();

  private chart: ECharts | null = null;
  private lastOptions: EChartsCoreOption | null = null;
  private lastMerge = false;
  private spreadTimer: ReturnType<typeof setTimeout> | undefined;
  /** The offsets last applied to the end labels; a re-render that computes the same ones is left alone (no loop). */
  private labelSig = '';

  /** The drawn width of the chart (px), which decides how a quiet level is outlined (a box on wide bars, a top line on thin ones). */
  private readonly width = signal(800);
  /** The legend's choice (ECharts' `selected` map) since the last toggle: the outlines are recomputed from the shown series. */
  private readonly selected = signal<Record<string, boolean> | undefined>(undefined);
  /** `options` with the quiet levels' outline flag turned into what is drawn at this width and with the series the legend shows. */
  protected readonly chartOption = computed(() =>
    applyLevelOutlines(plotBoxGrids(this.options()), this.width(), { selected: this.selected(), dpr: typeof window === 'undefined' ? 1 : window.devicePixelRatio || 1 }),
  );

  constructor() {
    const host = inject<ElementRef<HTMLElement>>(ElementRef).nativeElement;
    if (typeof ResizeObserver !== 'undefined') {
      const ro = new ResizeObserver((entries) => {
        const w = Math.round(entries[0]?.contentRect.width ?? 0);
        // Whole 25 px steps: the outline only changes at a bar-width threshold, not on every pixel of a resize.
        if (w > 0) this.width.set(Math.round(w / 25) * 25);
      });
      ro.observe(host);
      inject(DestroyRef).onDestroy(() => ro.disconnect());
    }
    inject(DestroyRef).onDestroy(() => {
      clearTimeout(this.spreadTimer);
      this.chart = null;
    });
  }

  /** `pd-chart` made its instance: Debrief's own interaction goes onto it. */
  protected attach(instance: PdChartInstance): void {
    const chart = instance as unknown as ECharts;
    this.chart = chart;
    // A legend toggle hides a series: the outlines over the others are drawn again from what is shown (they are computed rows).
    for (const name of ['legendselectchanged', 'legendselectall', 'legendinverseselect'])
      chart.on(name, (e) => this.selected.set({ ...(e as { selected?: Record<string, boolean> }).selected }));
    chart.on('brushEnd', (e) => {
      const range = (e as BrushEndEvent).areas?.[0]?.coordRange;
      chart.dispatchAction({ type: 'brush', areas: [] });
      if (range && range[1] - range[0] > 0) this.brushed.emit([Math.floor(range[0]), Math.ceil(range[1])]);
    });
    // A right-click on a point names it. zrender reports every right-click, after the item's: the same click is
    // taken once (by its native event); one on the empty plot gives the x under the pointer.
    let itemClick: MouseEvent | null = null;
    chart.on('contextmenu', (e) => {
      const p = e as ItemMenuEvent;
      const point = p.componentType === 'series' ? pointOf(p.value) : null;
      const native = p.event?.event;
      if (!point || !native) return;
      itemClick = native;
      native.preventDefault();
      this.pointMenu.emit({ x: native.clientX, y: native.clientY, at: point.at, series: p.seriesName ?? null, value: point.value });
    });
    chart.getZr().on('contextmenu', (e) => {
      const z = e as unknown as ZrMenuEvent;
      if (z.event && z.event === itemClick) return;
      const pixel = [z.offsetX, z.offsetY];
      if (!z.event || !chart.containPixel({ gridIndex: 0 }, pixel)) return;
      const at: unknown = (chart.convertFromPixel({ gridIndex: 0 }, pixel) as unknown as unknown[] | undefined)?.[0];
      if (typeof at !== 'number' || !Number.isFinite(at)) return;
      z.event.preventDefault();
      this.pointMenu.emit({ x: z.event.clientX, y: z.event.clientY, at: Math.round(at), series: null, value: null });
    });
    chart.getZr().on('click', (e) => {
      const z = e as unknown as ZrMenuEvent;
      const pixel = [z.offsetX, z.offsetY];
      if (!chart.containPixel({ gridIndex: 0 }, pixel)) return;
      const at: unknown = (chart.convertFromPixel({ gridIndex: 0 }, pixel) as unknown as unknown[] | undefined)?.[0];
      if (typeof at === 'number' && Number.isFinite(at)) this.plotClick.emit(Math.round(at));
    });
    // ECharts does not lay end labels out against each other (labelLayout does not reach them): spread them after each render.
    // ECharts refuses setOption while it is still rendering ("main process"), so the re-apply runs on the next task.
    chart.on('finished', () => {
      if (this.spreadTimer !== undefined) return;
      this.spreadTimer = setTimeout(() => {
        this.spreadTimer = undefined;
        this.spreadEndLabels();
      });
    });
  }

  /** `pd-chart` drew the option (or took a new theme): arm brushing again and forget the label layout of the previous draw. */
  protected drawn(): void {
    this.lastOptions = this.chartOption();
    this.lastMerge = this.merge();
    this.labelSig = '';
    this.arm();
  }

  /** Arm x-range brushing without a toolbox: drag anywhere on the plot to select a time range. */
  private arm(): void {
    this.chart?.dispatchAction({ type: 'takeGlobalCursor', key: 'brush', brushOption: { brushType: 'lineX', brushMode: 'single' } });
  }

  /** Puts the spread end labels onto the live chart (the option `pd-chart` drew stays the app's: the next draw replaces this). */
  private applySpread(options: EChartsCoreOption, merge: boolean): void {
    const chart = this.chart;
    if (!chart) return;
    chart.setOption(options, merge ? { notMerge: false, replaceMerge: ['series'], lazyUpdate: true } : { notMerge: true });
    this.arm();
  }

  /**
   * ECharts does not lay end labels out against each other (`labelLayout` does not reach them, `endLabel.offset` is
   * ignored). After a render, measure where each line ends and, when labels would overprint, spread them (see
   * `spreadLabels`) and re-apply the option with those labels drawn as graphic text at the spread positions.
   */
  private spreadEndLabels(): void {
    const chart = this.chart;
    const options = this.lastOptions as { series?: EndSeries[] } | null;
    const series = options?.series;
    if (!chart || !options || !series) return;
    const labelled: { index: number; x: number; y: number }[] = [];
    series.forEach((s, index) => {
      if (s.type !== 'line' || !s.endLabel?.show || !s.data) return;
      for (let k = s.data.length - 1; k >= 0; k--) {
        const p = pointOf(s.data[k]);
        if (!p || p.value === null) continue;
        const px = chart.convertToPixel({ seriesIndex: index }, [p.at, p.value]) as unknown as number[] | undefined;
        if (px && Number.isFinite(px[0]) && Number.isFinite(px[1])) labelled.push({ index, x: px[0] as number, y: px[1] as number });
        break;
      }
    });
    if (labelled.length < 2) return;
    const offsets = spreadLabels(labelled.map((l) => l.y), undefined, 8, chart.getHeight() - 8).map((o) => Math.round(o));
    if (offsets.every((o) => o === 0)) return;
    const sig = labelled.map((l, i) => `${Math.round(l.x)}:${Math.round(l.y)}:${offsets[i]}`).join(',');
    if (sig === this.labelSig) return;
    this.labelSig = sig;
    // Overlapping end labels are drawn as graphic text at their spread positions instead of by the series.
    const patched = series.map((s) => s);
    const elements: object[] = [];
    labelled.forEach((l, i) => {
      const s = series[l.index];
      const e = s?.endLabel;
      if (!s || !e) return;
      patched[l.index] = { ...s, endLabel: { ...e, show: false } };
      elements.push({
        type: 'text',
        silent: true,
        x: l.x + (e.distance ?? 8),
        y: l.y + (offsets[i] ?? 0),
        style: { text: !e.formatter || e.formatter === '{a}' ? s.name : e.formatter, fill: e.color, font: `${e.fontSize ?? 10.5}px ${e.fontFamily ?? 'monospace'}`, textVerticalAlign: 'middle', verticalAlign: 'middle' },
      });
    });
    this.applySpread({ ...options, series: patched, graphic: { elements } } as EChartsCoreOption, this.lastMerge);
  }
}

interface EndSeries {
  name?: string;
  type?: string;
  data?: unknown[];
  endLabel?: { show?: boolean; distance?: number; formatter?: string; color?: string; fontSize?: number; fontFamily?: string };
}
