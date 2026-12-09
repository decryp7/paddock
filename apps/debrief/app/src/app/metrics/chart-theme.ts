import { DOCUMENT } from '@angular/common';
import { inject, Injectable, linkedSignal } from '@angular/core';
import { bundledFontFamilies, chartFontStack } from '@decryp7/paddock-ui';
import { ThemeService } from '../core/workspace/theme.service';
import { TokenSet } from '../theme/theme.types';
import { CHART_SURFACE_TOKEN } from '../shared/colors';

/** Resolved CSS tokens for canvas rendering (ECharts cannot read var(--…)). */
export interface ChartTokens {
  text: string;
  muted: string;
  faint: string;
  grid: string;
  border: string;
  tooltipBg: string;
  accentSoft: string;
  accent: string;
  series: string[];
  /** The folded Other's neutral fill (`--s-other`); its bars also carry the surface-coloured hatch (`otherDecal`). */
  other: string;
  /** The chart surface (`CHART_SURFACE_TOKEN`): the stripes of Other's hatch and the casings of the named lines. */
  surface: string;
  /** The outline of the quiet levels' bars (`--hist-quiet-edge`). */
  quietEdge: string;
  levels: Record<string, string>;
  markers: Record<string, string>;
  fontSans: string;
  fontMono: string;
}

/**
 * The chart tokens of a theme's token set (ECharts draws on a canvas and cannot read CSS variables). The fonts keep only the families
 * the app bundles (`bundled`, lower case) up to the first generic one, so a chart never draws in a font one machine has and another
 * lacks (user decision 345; the "OS font" preference names Segoe UI and SF Pro before system-ui). Pure.
 */
export function chartTokensOf(t: TokenSet, bundled: ReadonlySet<string> = new Set()): ChartTokens {
  const v = (name: string) => t[name] ?? '';
  return {
    text: v('text'),
    muted: v('muted'),
    faint: v('faint'),
    grid: v('grid-line'),
    border: v('border-3'),
    tooltipBg: v('tooltip-bg'),
    accentSoft: v('accent-soft'),
    accent: v('accent'),
    series: [v('s1'), v('s2'), v('s3'), v('s4')],
    other: v('s-other'),
    surface: v(CHART_SURFACE_TOKEN),
    quietEdge: v('hist-quiet-edge'),
    levels: {
      Verbose: v('hist-verbose'),
      Debug: v('hist-debug'),
      Information: v('hist-info'),
      Warning: v('hist-warn'),
      Error: v('hist-error'),
      Fatal: v('hist-fatal'),
    },
    markers: {
      start: v('mk-start'),
      stop: v('mk-stop'),
      fatal: v('mk-fatal'),
      exception: v('mk-exception'),
      error: v('mk-error'),
      warning: v('mk-warning'),
    },
    fontSans: chartFontStack(v('font-sans'), bundled),
    fontMono: chartFontStack(v('font-mono'), bundled),
  };
}

/** The tokens charts draw with; they follow the theme, the colour scheme and the density in effect. */
@Injectable({ providedIn: 'root' })
export class ChartTheme {
  private readonly theme = inject(ThemeService);
  private readonly doc = inject(DOCUMENT);
  readonly tokens = linkedSignal<ChartTokens>(() => chartTokensOf(this.theme.tokens(), bundledFontFamilies(this.doc)));
}
