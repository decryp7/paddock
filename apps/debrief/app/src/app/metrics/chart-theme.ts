import { DOCUMENT } from '@angular/common';
import { inject, Injectable, linkedSignal } from '@angular/core';
import { readPaddockTokens } from '@decryp7/paddock-ui';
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
 * The chart tokens of a theme's token set (ECharts draws on a canvas and cannot read CSS variables), with the family's fonts: the
 * bundled sans and mono every Paddock app uses (user decision 354), read from `--pd-font-sans` and `--pd-font-mono` by
 * `readPaddockTokens` (themes set no font). Pure.
 */
export function chartTokensOf(t: TokenSet, fonts: { sans: string; mono: string } = { sans: 'system-ui', mono: 'monospace' }): ChartTokens {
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
    fontSans: fonts.sans,
    fontMono: fonts.mono,
  };
}

/** The tokens charts draw with; they follow the theme, the colour scheme and the density in effect. */
@Injectable({ providedIn: 'root' })
export class ChartTheme {
  private readonly theme = inject(ThemeService);
  private readonly doc = inject(DOCUMENT);
  readonly tokens = linkedSignal<ChartTokens>(() => {
    const family = readPaddockTokens(this.doc.documentElement);
    return chartTokensOf(this.theme.tokens(), { sans: family.fontFamily, mono: family.fontMono });
  });
}
