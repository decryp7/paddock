export { SU_STATUSES, SU_STATUS_ICON, type SuStatus } from './lib/status';
export { SuStatusPill } from './lib/status-pill';
export { SuMetric, deltaTone, formatNumber, type SuDeltaTone, type SuGoodDirection, type SuMetricSize } from './lib/metric';
export { SuSparkline, sparklineGeometry, type SparklineGeometry, type SparklineOptions, type SparklineScaleMode } from './lib/sparkline';
export { SuCard } from './lib/card';
export { SuEmptyState, SuErrorState } from './lib/states';
export { SuSkeleton, type SuSkeletonShape } from './lib/skeleton';
export { SuJob } from './lib/job';
export {
  formatBytes,
  formatCount,
  formatEta,
  formatElapsed,
  jobView,
  type SuJobPhase,
  type SuJobSnapshot,
  type SuLimitExceeded,
  type SuQuantity,
  type SuJobState,
  type SuJobTone,
  type SuJobUnit,
  type SuJobView,
} from './lib/job-view';
export { SuSegmentedControl, type SuSegment } from './lib/segmented-control';
export { SuTrayPopover, type SuTrayMenuEntry, type SuTrayMenuItem, type SuTrayMenuSeparator, type SuTrayPlatform } from './lib/tray-popover';
export {
  parseCssColor,
  mixColors,
  readPaddockTokens,
  sequentialRamp,
  withAlpha,
  type PaddockChartTokens,
} from './lib/echarts/tokens';
export {
  EVENT_SHAPES,
  PADDOCK_THEME_DARK,
  PADDOCK_THEME_LIGHT,
  areaGradient,
  createEchartsTheme,
  eventLaneFragment,
  registerPaddockTheme,
  type AreaGradient,
  type ChartEvent,
  type EchartsRegistry,
  type EventLaneOptions,
  type EventShape,
} from './lib/echarts/theme';
export {
  SU_THEMES,
  SU_ACCENTS,
  SU_DENSITIES,
  SU_CONTRASTS,
  SU_MOTIONS,
  applyPaddockAppearance,
  type SuAccent,
  type SuDensity,
  type SuTheme,
  type SuContrast,
  type SuMotion,
  type SuAppearance,
} from './lib/appearance';
// Layout by declared constraints (ADR 0011): pure; the pages frame's sidebar and the workbench's dock use it.
export {
  planLayout,
  checkPlan,
  fitAxis,
  displaced,
  restorable,
  defaultViewLayout,
  sanitizeViewLayout,
  SHARES as LAYOUT_SHARES,
  type LayoutArea,
  type SideEdge,
  type Size as LayoutSize,
  type ViewLayout,
  type OpenView,
  type SavedHints,
  type ColumnKind,
  type Edge as LayoutEdge,
  type PlannedCell,
  type PlannedRow,
  type PlannedColumn,
  type LayoutPlan,
  type Item as LayoutFitItem,
  type Fit as LayoutFit,
} from './lib/layout-plan';
// Small parts and utilities (plan X12, X35).
export { PdPathText } from './lib/path-text';
export { PdCopyMenu, PdCopyMenuHost, type PdCopyMenuState } from './lib/copy-menu';
export { copyText } from './lib/clipboard';
export { PdClock, PD_CLOCK_INTERVAL, PD_CLOCK_SOURCE } from './lib/clock';
// One command at a time per backend resource, with `pending` for effects (user decision 430).
export { CommandQueue } from './lib/command-queue';
