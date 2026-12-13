// The monitor's metric data: what the live panel charts and how the engine is asked for it. Plain data with no chart code, so the
// mock backend (loaded by every window in the browser build, About included) reads it without pulling in the chart option builder
// and with it @decryp7/paddock-ui/chart (about.e2e.ts, JS budget).

/** `SourceContext` of every event the process monitor writes (debrief-monitor `SOURCE_CONTEXT`). */
export const MONITOR_SOURCE_CONTEXT = 'Debrief.Monitor';
/** Field that marks the monitor's per-process sample events. */
export const MONITOR_SAMPLE_FIELD = 'CpuPercent';
/** One series per tracked process instance: names repeat (globs), process ids do not. */
export const MONITOR_SPLIT = ['ProcessName', 'ProcessId'];
/** Buckets asked of the engine per chart: about one per pixel column of a small multiple. */
export const MONITOR_BUCKETS = 150;

/** The time windows the live panel offers, in minutes. */
export const MONITOR_WINDOWS = [5, 15, 60] as const;
export type MonitorWindow = (typeof MONITOR_WINDOWS)[number];

/**
 * Groups of small multiples: every process has the "process" fields; only .NET Framework processes sampled with the
 * opt-in runtime counters carry the "dotnet" ones, so that group is shown only when the engine finds them.
 */
export type MonitorGroup = 'process' | 'dotnet';

export const MONITOR_GROUPS: readonly { id: MonitorGroup; title: string }[] = [
  { id: 'process', title: $localize`:@@tools.monitor.group.process:Process` },
  { id: 'dotnet', title: $localize`:@@tools.monitor.group.dotnet:.NET runtime` },
];

/** A small multiple of the live panel: one sample field of the "Process stats" events. */
export interface MonitorMetric {
  id: string;
  group: MonitorGroup;
  title: string;
  /** The sample field charted (its per-bucket average). */
  field: string;
  unit: string;
}

export const MONITOR_METRICS: readonly MonitorMetric[] = [
  { id: 'cpu', group: 'process', title: $localize`:@@tools.monitor.metric.cpu:CPU`, field: 'CpuPercent', unit: '%' },
  { id: 'working-set', group: 'process', title: $localize`:@@tools.monitor.metric.workingSet:Working set`, field: 'WorkingSetMb', unit: 'MB' },
  { id: 'private', group: 'process', title: $localize`:@@tools.monitor.metric.privateBytes:Private bytes`, field: 'PrivateMb', unit: 'MB' },
  { id: 'handles', group: 'process', title: $localize`:@@tools.monitor.metric.handles:Handles`, field: 'Handles', unit: '' },
  { id: 'threads', group: 'process', title: $localize`:@@tools.monitor.metric.threads:Threads`, field: 'Threads', unit: '' },
  { id: 'io-read', group: 'process', title: $localize`:@@tools.monitor.metric.ioRead:IO read`, field: 'ReadBytesPerSec', unit: 'B/s' },
  { id: 'io-write', group: 'process', title: $localize`:@@tools.monitor.metric.ioWrite:IO write`, field: 'WriteBytesPerSec', unit: 'B/s' },
  { id: 'dotnet-heap', group: 'dotnet', title: $localize`:@@tools.monitor.metric.gcHeap:GC heap`, field: 'DotnetHeapBytes', unit: 'B' },
  { id: 'dotnet-gc-time', group: 'dotnet', title: $localize`:@@tools.monitor.metric.timeInGc:% time in GC`, field: 'DotnetTimeInGcPercent', unit: '%' },
  { id: 'dotnet-exceptions', group: 'dotnet', title: $localize`:@@tools.monitor.metric.exceptions:Exceptions`, field: 'DotnetExceptionsPerSec', unit: '/s' },
  { id: 'dotnet-contention', group: 'dotnet', title: $localize`:@@tools.monitor.metric.lockContention:Lock contention`, field: 'DotnetContentionPerSec', unit: '/s' },
];
