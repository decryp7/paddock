/**
 * `@decryp7/paddock-ui/chart`: `pd-chart` (plan X21), an Apache ECharts wrapper in the family's look (theme and palette from the
 * tokens, re-read on a theme change, an accessible name and text twin), the generic chart kinds (line, area, bar, stacked bar,
 * donut) as a pure `chartOption(spec, tokens)`, and the escaped tooltip helpers. ECharts is loaded on first use through
 * `PD_ECHARTS` (a tree-shaken default; specs provide the test kit's fake). The default registers the Grid, Legend, Tooltip and DataZoom components, the
 * Line, Bar and Pie charts, the **Graphic** component (the donut's total in its middle) and a renderer.
 */
export { MARK_Z, marksBeneath } from './src/marks';
export { PD_ECHARTS, PdChart, chartFontReady, chartFonts, chartFontsLoaded, fakeEchartsLoader, reducedMotion, type PdChartInstance, type PdEchartsLib } from './src/chart';
export {
  chartOption,
  durationAxisInterval,
  optionHasData,
  chartSummary,
  donutNarrowHeight,
  shares,
  escapeHtml,
  seriesColor,
  tooltipHtml,
  type PdChartDrawing,
  type PdChartKind,
  type PdChartSeries,
  type PdChartSpec,
  type PdSeriesColor,
} from './src/options';
export { CANCELLED_DECAL, FAILED_DECAL, failedDecal, outcomeCount, OUTCOME_SHORT_CUE, PD_OUTCOMES, outcomeItemStyle, type PdOutcome, type PdOutcomeColors, type PdOutcomeStyle, type PdShortCue } from './src/outcome';
export {
  PD_BAR_RADIUS,
  BAR_ROUNDING_PX,
  BUCKET_BAR_PX,
  MIN_BAR_PX,
  PATTERN_BAR_PX,
  PATTERN_EDGE_PX,
  maxBucketsForWidth,
  crispStacks,
  layOutAndCrisp,
  type CrispElement,
  plotArea,
  SHORT_RHYTHM,
  shortCueStyle,
  type PdShortShape,
  stackMinSegmentPx,
  withPatternEdge,
  STACK_GAP_MIN_FILL_DEVICE_PX,
  STACK_GAP_PX,
  stackCorners,
  stackGap,
  stackGapFits,
  stackLayoutPatch,
  stackTops,
  withStackGap,
  type StackLayoutChart,
} from './src/stack';
export { PdSunburst, PdSunburstCentre } from './src/sunburst';
export {
  branchSlots,
  slotColour,
  sunburstLayout,
  type PdArc,
  type PdSunburstColourBy,
  type PdSunburstKind,
  type PdSunburstNode,
  type PdSunburstPoint,
} from './src/sunburst-layout';
