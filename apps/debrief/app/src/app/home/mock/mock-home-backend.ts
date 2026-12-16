import { HomeMarker, HomeMarkerRole, HomeRequest, HomeSummary } from '../../core/api.types';
import { HOME_MARKER_BUILT_IN, HOME_MARKER_SEVERITY } from '../../core/generated/home';
import { AnalysisBackend } from '../../core/analysis-backend';
import { DebriefBackend } from '../../core/backend';
import { HomeBackend } from '../home-backend';

/** Most markers and anomalies the engine sends for the history. */
const MAX_MARKS = 200;

/** The role of a marker kind: the engine's `HomeMarkerRole::of_kind` for kinds without a declared role (the generated table). */
function markerRole(kind: string): HomeMarkerRole {
  return HOME_MARKER_BUILT_IN[kind] ?? 'other';
}

/**
 * Plausible Home summaries for browser development and UI tests, composed from the mock's own summary, timeline and
 * analyses like the engine composes its store queries. It mimics the contract only: the Rust engine is the reference.
 */
export class MockHomeBackend extends HomeBackend {
  constructor(
    private readonly debrief: DebriefBackend,
    /** Resolved only when the analyses are asked for, so a quick summary works where no analysis backend is provided. */
    private readonly analysis: () => AnalysisBackend,
  ) {
    super();
  }

  async querySummary(request: HomeRequest): Promise<HomeSummary> {
    const summary = await this.debrief.workspaceSummary();
    const levels = summary.levels;
    const analyses = request.analyses ?? true;
    const none = { result: [], coverage: { matched: 0, analysed: 0, limits: [] } };
    const [anomalies, groups] = analyses ? await Promise.all([this.analysis().queryAnomalies(request.query), this.analysis().queryExceptions(request.query)]) : [none, none];
    const timed = summary.from !== null && summary.to !== null;
    const timeline = timed ? await this.debrief.queryTimeline({ query: request.query, buckets: Math.min(240, Math.max(10, request.buckets)), alwaysShowLifecycle: true }) : null;
    const histogram = timeline?.histogram ?? [];
    // One marker per bucket like the engine's `markers_of`: the most severe kind (equal severity: the first by name), with every kind and its count.
    const severity = (kind: string) => HOME_MARKER_SEVERITY[markerRole(kind)];
    const perBucket = new Map<number, Map<string, { ts: number; count: number }>>();
    for (const m of timeline?.lanes.flatMap((l) => l.markers) ?? []) {
      const kinds = perBucket.get(m.bucket) ?? new Map<string, { ts: number; count: number }>();
      const known = kinds.get(m.kind);
      kinds.set(m.kind, known ? { ts: Math.min(known.ts, m.ts), count: known.count + m.count } : { ts: m.ts, count: m.count });
      perBucket.set(m.bucket, kinds);
    }
    const markers: HomeMarker[] = [...perBucket].map(([bucket, kinds]) => {
      const ranked = [...kinds].sort(([a], [b]) => severity(b) - severity(a) || (a < b ? -1 : a > b ? 1 : 0));
      const [kind, top] = ranked[0]!;
      const role = markerRole(kind);
      return { kind, role, severity: HOME_MARKER_SEVERITY[role], bucket, ts: top.ts, count: top.count, kinds: ranked.map(([k, v]) => ({ kind: k, count: v.count })) };
    });
    return {
      sources: summary.sources.length,
      events: summary.total,
      errors: (levels.Error ?? 0) + (levels.Fatal ?? 0),
      warnings: levels.Warning ?? 0,
      from: summary.from,
      to: summary.to,
      bucketMs: timeline?.bucketMs ?? 0,
      histogram,
      errorTrend: histogram.map((b) => (b[4] ?? 0) + (b[5] ?? 0)),
      warningTrend: histogram.map((b) => b[3] ?? 0),
      markers: markers.sort((a, b) => a.ts - b.ts || a.kind.localeCompare(b.kind)).slice(0, MAX_MARKS),
      anomalyCount: anomalies.result.length,
      anomalies: anomalies.result
        .map((a) => ({ kind: a.kind, from: a.from, to: a.to, message: a.message }))
        .sort((a, b) => a.from - b.from || a.to - b.to)
        .slice(0, MAX_MARKS),
      exceptionGroups: groups.result.length,
      exceptionEvents: groups.result.reduce((n, g) => n + g.count, 0),
      analysed: analyses,
      coverage: {
        matched: anomalies.coverage.matched + groups.coverage.matched,
        analysed: anomalies.coverage.analysed + groups.coverage.analysed,
        limits: [...anomalies.coverage.limits, ...groups.coverage.limits],
      },
    };
  }
}
