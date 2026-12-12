import { FlameModel, FlameOrientation } from './flame-model';
import { FlamePalette, inkFor } from './flame-colors';
import { OTHER_HATCH } from '../../shared/colors';
import { shortName } from '../profiling-format';

/** The part of CanvasRenderingContext2D the flame graph uses (tests pass a recorder). */
export type FlameCtx = Pick<
  CanvasRenderingContext2D,
  'clearRect' | 'fillRect' | 'strokeRect' | 'fillText' | 'strokeText' | 'measureText' | 'save' | 'restore' | 'beginPath' | 'rect' | 'clip' | 'moveTo' | 'lineTo' | 'stroke'
> & {
  fillStyle: string | CanvasGradient | CanvasPattern;
  strokeStyle: string | CanvasGradient | CanvasPattern;
  globalAlpha: number;
  lineWidth: number;
  lineJoin: CanvasLineJoin;
  font: string;
  textBaseline: CanvasTextBaseline;
};

export const FLAME_ROW_H = 18;

/**
 * The canvas `font` the flame graph draws its frame names in: 11 px of the family mono font the app resolves (`--pd-font-mono`, user
 * decision 354; round 12 P3-3: a face named here drifted from the token), the generic monospace when there is none. Pure.
 */
export function flameFont(mono: string): string {
  return `11px ${mono.trim() || 'monospace'}`;
}
/** Gap between neighbouring rectangles (the surface shows through). */
const GAP = 1;
/** Horizontal distance between two stripes of Other's hatch (px): the hatch's period across the stripes, along a row. */
export const HATCH_STEP_PX = (OTHER_HATCH.stripePx + OTHER_HATCH.gapPx) / Math.sin(OTHER_HATCH.angle);
/** Width of the halo in the frame's own fill that keeps a label on a hatched frame clear of the stripes (px). */
const LABEL_HALO_PX = 4;
const MIN_LABEL_PX = 28;

export interface DrawOptions {
  width: number;
  height: number;
  orientation: FlameOrientation;
  color: (index: number) => string;
  /** Whether a rectangle is drawn in the neutral Other colour: it gets Other's hatch in the surface colour, a cue that does not rely on hue. */
  isOther?: (index: number) => boolean;
  palette: FlamePalette;
  /** A search is active: unmatched rectangles recede. */
  dimUnmatched: boolean;
  /** Keyboard/selection cursor and hover, outlined. */
  current: number | null;
  hovered: number | null;
  font: string;
}

/** Top y of a depth row. */
export function rowY(depth: number, maxDepth: number, orientation: FlameOrientation, rowH = FLAME_ROW_H): number {
  return orientation === 'icicle' ? depth * rowH : (maxDepth - depth) * rowH;
}

/** Depth at a y coordinate (may be out of range). */
export function depthAt(y: number, maxDepth: number, orientation: FlameOrientation, rowH = FLAME_ROW_H): number {
  const row = Math.floor(y / rowH);
  return orientation === 'icicle' ? row : maxDepth - row;
}

/** Text that fits `max` px, ending in "…" when cut. */
export function fitLabel(ctx: Pick<FlameCtx, 'measureText'>, text: string, max: number): string {
  if (ctx.measureText(text).width <= max) return text;
  let lo = 0;
  let hi = text.length;
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1;
    if (ctx.measureText(text.slice(0, mid) + '…').width <= max) lo = mid;
    else hi = mid - 1;
  }
  return lo ? text.slice(0, lo) + '…' : '';
}

/**
 * Other's hatch over the rectangle at (`x`, `y`): diagonal stripes {@link OTHER_HATCH} in `color` (the surface), clipped to the rectangle and
 * anchored to the canvas, so neighbouring Other frames share one continuous hatch.
 */
function hatch(ctx: FlameCtx, x: number, y: number, w: number, h: number, color: string): void {
  ctx.save();
  ctx.beginPath();
  ctx.rect(x, y, w, h);
  ctx.clip();
  ctx.beginPath();
  // Each stripe runs from the upper left to the lower right at 45 degrees, as ECharts draws the decal of an Other bar; the first starts
  // left of the rectangle by its height.
  for (let sx = Math.floor((x - h) / HATCH_STEP_PX) * HATCH_STEP_PX; sx < x + w; sx += HATCH_STEP_PX) {
    ctx.moveTo(sx, y);
    ctx.lineTo(sx + h, y + h);
  }
  ctx.strokeStyle = color;
  ctx.lineWidth = OTHER_HATCH.stripePx;
  ctx.stroke();
  ctx.restore();
}

/** A frame narrower than this (CSS px) is a sliver: drawn, but too thin to carry a measured edge, so not in {@link flameLayout}. */
export const MEASURED_FRAME_PX = 3;

/** One drawn frame where `drawFlame` puts it, in CSS px (the drawn check's `LaidBar` shape). */
export interface FlameLaidFrame {
  series: number;
  seriesName: string;
  grid: number;
  stack: null;
  index: number;
  x: number;
  y: number;
  width: number;
  height: number;
  border: number;
}

/** Where `drawFlame` draws each frame at least {@link MEASURED_FRAME_PX} wide: the same geometry, for the drawn check. Pure. */
export function flameLayout(model: FlameModel, width: number, orientation: FlameOrientation): FlameLaidFrame[] {
  return model.rects.flatMap((r, i) => {
    const x = Math.max(0, r.x * width);
    const w = Math.min(width, (r.x + r.w) * width) - x - GAP;
    if (w < MEASURED_FRAME_PX) return [];
    return [{ series: 0, seriesName: `frame ${r.frame}`, grid: 0, stack: null, index: i, x, y: rowY(r.depth, model.maxDepth, orientation), width: w, height: FLAME_ROW_H - GAP, border: 0 }];
  });
}

/** Draws the rectangles with labels where they fit. */
export function drawFlame(ctx: FlameCtx, model: FlameModel, o: DrawOptions): void {
  ctx.clearRect(0, 0, o.width, o.height);
  ctx.font = o.font;
  ctx.textBaseline = 'middle';
  model.rects.forEach((r, i) => {
    const x = Math.max(0, r.x * o.width);
    const right = Math.min(o.width, (r.x + r.w) * o.width);
    const w = right - x;
    if (w <= 0) return;
    const y = rowY(r.depth, model.maxDepth, o.orientation);
    const fill = o.color(i);
    ctx.globalAlpha = o.dimUnmatched && !r.matched ? 0.3 : 1;
    ctx.fillStyle = fill;
    ctx.fillRect(x, y, Math.max(0.5, w - GAP), FLAME_ROW_H - GAP);
    const other = o.isOther?.(i) ?? false;
    if (other) {
      hatch(ctx, x, y, Math.max(0.5, w - GAP), FLAME_ROW_H - GAP, o.palette.surface);
      // An edge in the frame's own fill, on whole pixels: the surface-coloured stripes reach the frame's outline and broke its top edge
      // (1.10:1 as drawn, decision 269); Failed and Other bars are edged the same way. A frame under 3 px keeps only its hatch.
      const [left, right] = [Math.round(x), Math.round(x + w - GAP)];
      if (right - left >= 3) {
        ctx.strokeStyle = fill;
        ctx.lineWidth = 1;
        ctx.strokeRect(left + 0.5, y + 0.5, right - left - 1, FLAME_ROW_H - GAP - 1);
      }
    }
    if (w >= MIN_LABEL_PX) {
      const name = model.frames.get(r.frame)?.name ?? `#${r.frame}`;
      const label = fitLabel(ctx, shortName(name), w - 8);
      if (label) {
        ctx.save();
        ctx.beginPath();
        ctx.rect(x, y, w - GAP, FLAME_ROW_H);
        ctx.clip();
        if (other) {
          // A halo in the frame's fill: the label sits on its fill, never on a stripe (4.5:1 is measured against the fill).
          ctx.strokeStyle = fill;
          ctx.lineWidth = LABEL_HALO_PX;
          ctx.lineJoin = 'round';
          ctx.strokeText(label, x + 4, y + FLAME_ROW_H / 2);
        }
        ctx.fillStyle = inkFor(fill, o.palette);
        ctx.fillText(label, x + 4, y + FLAME_ROW_H / 2);
        ctx.restore();
      }
    }
  });
  ctx.globalAlpha = 1;
  for (const [i, width] of [
    [o.hovered, 1],
    [o.current, 2],
  ] as const) {
    if (i === null || !model.rects[i]) continue;
    const r = model.rects[i];
    ctx.strokeStyle = o.palette.outline;
    ctx.lineWidth = width;
    ctx.strokeRect(Math.max(0, r.x * o.width) + 0.5, rowY(r.depth, model.maxDepth, o.orientation) + 0.5, Math.max(1, r.w * o.width - 1 - GAP), FLAME_ROW_H - 1 - GAP);
  }
  if (o.dimUnmatched) {
    ctx.strokeStyle = o.palette.outline;
    ctx.lineWidth = 1;
    model.rects.forEach((r) => {
      if (r.matched && r.w * o.width >= 2) ctx.strokeRect(Math.max(0, r.x * o.width) + 0.5, rowY(r.depth, model.maxDepth, o.orientation) + 0.5, r.w * o.width - 1 - GAP, FLAME_ROW_H - 1 - GAP);
    });
  }
}
