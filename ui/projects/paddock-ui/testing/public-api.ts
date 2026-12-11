/**
 * `@decryp7/paddock-ui/testing`: the DOM half of the component test kit (plan X38): `installTestKit()` for the app's
 * `test-setup.ts` (the jsdom gaps), DOM helpers (`must`, `at`, `text`, `one`, `all`, `byText`, `buttonByText`, `typeInto`,
 * `press`, `manualFrames`), `until` (wait on a condition, never a fixed time), a fake ECharts and `gridLayoutProblems` (the real ECharts lays an option out and the family grid rule is checked). The TestBed half (`settle`, `render`, the shell fakes) is
 * `@decryp7/paddock-ui/shell/testing`.
 */
export { installTestKit, type TestKitOptions } from './src/setup';
export {
  installLeakDetector,
  leakDetectorInstalled,
  LeakDetector,
  registerInFlight,
  registerSingleton,
  timerOwner,
  type InFlightSource,
  type LeakDetectorOptions,
  type LeakFinding,
  type LeakKind,
  type LeakMode,
  type ResettableSingleton,
} from './src/leaks';
export { all, at, buttonByText, byText, manualFrames, must, one, press, text, typeInto } from './src/dom';
export { until, type UntilOptions } from './src/until';
export { legendKeyStyle, seriesMarkStyle, type KeyStyle } from './src/legend-key';
export { FakeChart, FakeECharts } from './src/fake-chart';
export { assertStatusGlyphs, statusGlyphRenderProblems } from './src/status-glyphs';
export { gridLayoutProblems, plotBoxes, type GridLayoutOptions, type PlotBox } from './src/grid-layout';
