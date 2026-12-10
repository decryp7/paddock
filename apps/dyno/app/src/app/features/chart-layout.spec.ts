import { gridLayoutProblems } from '@decryp7/paddock-ui/testing';
import type { CounterHistory, History, HistoryPoint } from '../core/api.types';
import { recorderSamples } from '../core/mock/alarms';
import { DARK, LIGHT } from '../shared/tokens';
import { counterChartOption } from './counters/counters-model';
import { historyOption } from './dashboard/history-options';
import { TIMELINE_HEIGHT, timelineOption } from './recorder/recorder-options';

// Every Dyno chart of several grids, laid out by the real ECharts and checked against the family's grid rule (design guide,
// section 7): each plot wider than zero, no containLabel, and panels that share a time axis with equal left and right edges.

const pt = (at: number, cpu: number): HistoryPoint => ({
  at, cpu, cpuMin: cpu, cpuMax: cpu, memory: 50, memoryMin: 50, memoryMax: 50, diskReadBps: 0, diskWriteBps: 0, netRxBps: 0, netTxBps: 0, gpu: null, temperature: null,
});
const history: History = {
  range: 'day', from: 0, to: 300, resolutionMs: 100, points: [pt(100, 10), pt(200, 40), pt(300, 20)],
  events: [{ at: 190, kind: 'boot', label: 'boot' }], topConsumers: [], diskTrends: [], boots: [], crashes: [], corePoints: [],
};
const counters = (units: ('percent' | 'bytes' | 'count')[]): CounterHistory => ({
  from: 0,
  to: 60_000,
  series: units.map((unit, i) => ({ path: `\\O\\c${i}`, unit, points: [{ at: 1000, value: i === 1 ? 123_456_789 : 1 }, { at: 2000, value: 2 }] })),
  events: [{ at: 1500, kind: 'network', label: 'Joined Wi-Fi' }],
});

describe.each([
  ['light', LIGHT],
  ['dark', DARK],
])('Dyno chart layout (%s)', (_name, t) => {
  it('the recorder\'s five panels line up under one time axis', () => {
    expect(gridLayoutProblems(timelineOption(recorderSamples(1_700_000_000_000, 60), 7, t), { width: 800, height: TIMELINE_HEIGHT })).toEqual([]);
  });

  it('the dashboard history and its events lane line up', () => {
    expect(gridLayoutProblems(historyOption(history, t), { width: 800, height: 300 })).toEqual([]);
  });

  it('the counters chart and its events lane line up, with one axis and with two', () => {
    for (const units of [['percent'], ['percent', 'bytes']] as const) {
      expect(gridLayoutProblems(counterChartOption(counters([...units]), t).option, { width: 800, height: 360 })).toEqual([]);
    }
  });
});
