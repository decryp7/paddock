/* eslint-disable @typescript-eslint/no-explicit-any -- chart options are inspected untyped */
import type { ComponentFixture } from '@angular/core/testing';
import { until } from '@decryp7/paddock-ui/testing';
import { MockBackend } from '../../core/mock-backend';
import { FakeChart, button, render, settle } from '../../../testing/render';
import { BenchmarksPage } from './benchmarks-page';

const NOW = 1_800_000_000_000;
/** One round of `until`: promises, timers at 0 and change detection settle (the mock's latency timers fire in between). */
const rounds = (fixture: ComponentFixture<unknown>) => ({ settle: () => settle(fixture) });
/** Whether no benchmark is running: no per-model button spins and Run all is enabled again. */
const idle = (el: HTMLElement) => el.querySelector('li button.run.on') === null && !button(el, 'Run all')!.disabled;

describe('BenchmarksPage', () => {
  beforeEach(() => (FakeChart.all = []));
  const mock = (o = {}) => new MockBackend({ now: () => NOW, ...o });

  it('lists runnable models with their last run, and the results table newest first', async () => {
    const { el } = await render(BenchmarksPage, mock());
    const items = Array.from(el.querySelectorAll('ul[aria-label="Models to benchmark"] li'));
    expect(items.length).toBeGreaterThanOrEqual(3);
    const qwen = items.find((li) => li.textContent?.includes('Qwen3.5 9B'))!;
    expect(qwen.textContent).toContain('last run');
    expect(qwen.textContent).toContain('61.8');
    expect(items.some((li) => li.textContent?.includes('never run'))).toBe(false);
    expect(items.some((li) => li.textContent?.includes('nomic'))).toBe(false);
    const rows = el.querySelectorAll('tbody tr');
    expect(rows).toHaveLength(7);
    expect(rows[0]!.textContent).toContain('Qwen3.5 9B');
    expect(el.querySelector('.panel, pw-panel[heading="Results"]')?.textContent).toContain('7 runs · all at 4,096 context tokens');
  });

  it('draws the speed chart with one row per model and build', async () => {
    const { fixture, el } = await render(BenchmarksPage, mock());
    await until(() => (FakeChart.all.at(-1)?.options.length ?? 0) > 0, { what: 'the speed chart drawn', ...rounds(fixture) });
    expect(el.querySelector('pw-echart')).not.toBeNull();
    expect(el.querySelector('pw-echart')!.getAttribute('aria-label')).toContain('tokens per second');
    const chart = FakeChart.all.at(-1)!;
    const option = chart.options.at(-1)!.option as any;
    expect(option.series[0].data).toHaveLength(7);
    expect(option.yAxis[0].data.at(-1)).toContain('Qwen3.5 2B');
    expect(el.querySelector('pw-echart')!.getAttribute('style')).toContain('362px');
  });

  it('shows empty states when nothing was measured and models say never run', async () => {
    const be = mock({ empty: true });
    be.localModels = async () => [{ id: 'm1', name: 'Model One', quant: null, paramsB: null, capabilities: ['chat'] } as never];
    const { el } = await render(BenchmarksPage, be);
    expect(el.textContent).toContain('No results yet');
    expect(el.textContent).toContain('No runs yet');
    expect(el.textContent).toContain('never run');
    expect(el.textContent).toContain('GGUF');
    expect(el.querySelector('pw-echart')).toBeNull();
  });

  it('says there are no chat models to benchmark', async () => {
    const be = mock({ empty: true });
    be.localModels = async () => [];
    const { el } = await render(BenchmarksPage, be);
    expect(el.textContent).toContain('No chat models');
  });

  it('shows the load error in each panel', async () => {
    const { el } = await render(BenchmarksPage, mock({ failing: ['benchmarks'] }));
    expect(el.textContent).toContain('not responding');
    expect(el.querySelector('pw-echart')).toBeNull();
  });

  it('runs a benchmark from the list: disables the button while running, then shows the new result', async () => {
    const { fixture, el } = await render(BenchmarksPage, mock({ latencyMs: 15 }));
    await until(() => el.querySelectorAll('tbody tr').length === 7, { what: 'the results loaded', ...rounds(fixture) });
    const run = el.querySelector<HTMLButtonElement>('button[aria-label="Run benchmark for Qwen3.5 9B"]')!;
    run.click();
    fixture.detectChanges();
    expect(run.disabled).toBe(true);
    // While it runs the icon stays visible with a spinner; "Run all" waits too.
    expect(run.classList.contains('on')).toBe(true);
    expect(run.querySelector('.spin')).not.toBeNull();
    expect(button(el, 'Run all')!.disabled).toBe(true);
    await until(() => idle(el), { what: 'the run finished', ...rounds(fixture) });
    expect(run.disabled).toBe(false);
    expect(run.classList.contains('on')).toBe(false);
    expect(el.querySelectorAll('tbody tr')).toHaveLength(8);
    expect(el.querySelector('tbody tr')!.textContent).toContain('Qwen3.5 9B');
  });

  it('has one primary Run all, calm per-model icons, units in the headers and no repeated build chips', async () => {
    const { fixture, el } = await render(BenchmarksPage, mock({ latencyMs: 1 }));
    await until(() => el.querySelectorAll('tbody tr').length === 7, { what: 'the results loaded', ...rounds(fixture) });
    expect(Array.from(el.querySelectorAll('thead th')).map((h) => h.textContent!.trim())).toEqual(['Model and build', 'Generation tok/s', 'Prompt tok/s', 'TTFT ms', 'When']);
    // The unit is said once per block: the models list's subtitle, not after every score.
    expect(el.querySelector('ul[aria-label="Models to benchmark"]')!.textContent).not.toContain('tok/s');
    expect(el.querySelector('tbody .tag')).toBeNull();
    // A Material table (rule 47, C43) with one sticky header row.
    expect(el.querySelector('table')!.classList).toContain('mat-mdc-table');
    expect(Array.from(el.querySelectorAll('thead th')).every((h) => h.classList.contains('mat-mdc-table-sticky'))).toBe(true);
    expect(el.querySelectorAll('.page-head .mat-mdc-unelevated-button').length).toBe(1);
    const runs = Array.from(el.querySelectorAll('li button.run'));
    expect(runs.length).toBeGreaterThan(1);
    expect(runs.every((b) => b.textContent!.trim() === '')).toBe(true);
    // Run all runs every model one after the other; the test ends only once the last run is done, so no run outlives it.
    button(el, 'Run all')!.click();
    fixture.detectChanges();
    expect(button(el, 'Run all')!.disabled).toBe(true);
    await until(() => idle(el), { what: 'Run all finished', ...rounds(fixture) });
    expect(el.querySelectorAll('tbody tr')).toHaveLength(7 + runs.length);
  });

  it('retries loading from the error state', async () => {
    const { fixture, el } = await render(BenchmarksPage, mock({ failing: ['benchmarks'] }));
    const retry = Array.from(el.querySelectorAll('button')).find((b) => /retry/i.test(b.textContent ?? ''));
    expect(retry).toBeTruthy();
    retry!.click();
    await settle(fixture);
    expect(button(el, 'Retry')).toBeTruthy();
  });
});
