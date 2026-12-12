import { gridLayoutProblems } from '@decryp7/paddock-ui/testing';
import type { BenchmarkResult } from '../../core/api.types';
import { demoHistory } from '../../core/mock-data';
import { THEME_TOKENS } from '../theme-tokens';
import { benchmarkChart, latestPerRun } from './benchmark-chart';
import { memoryChart, throughputChart } from './chart-options';

// Every Pitwall chart of several grids, laid out by the real ECharts at the size it is drawn at and checked against the family's grid
// rule (design guide, section 7): each plot wider than zero, no containLabel, and panels that share a time axis with equal edges.

const NOW = new Date(2026, 9, 22, 14, 30).getTime();
const bench = (modelId: string, build: string, genTps: number, ttftMs: number): BenchmarkResult => ({ modelId, build, at: 1, promptTps: 1000, genTps, ttftMs, contextTokens: 4096 });

describe.each(['light', 'dark'] as const)('Pitwall chart layout (%s)', (scheme) => {
  const t = THEME_TOKENS[scheme];
  it.each(['1h', '7d'] as const)('the memory chart and its events lane line up (%s)', (range) => {
    const h = demoHistory(range, NOW);
    for (const zoom of [false, true]) {
      expect(gridLayoutProblems(memoryChart({ points: h.points, events: h.events, range, stepMs: h.stepMs, zoom }, t), { width: 736, height: 301 })).toEqual([]);
    }
  });

  it('the two throughput plots line up under one time axis', () => {
    const h = demoHistory('24h', NOW);
    expect(gridLayoutProblems(throughputChart(h.points, '24h', t), { width: 443, height: 197 })).toEqual([]);
  });

  it('both benchmark plots have room at the card\'s width', () => {
    const rows = latestPerRun([bench('qwen3-30b-a3b-instruct', 'cuda-13 · b1', 112, 180), bench('gemma-3-12b', 'vulkan · b2', 64, 2400)], (id) => id);
    expect(gridLayoutProblems(benchmarkChart(rows, t), { width: 636, height: 363 })).toEqual([]);
  });
});
