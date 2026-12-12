import { Component } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import { DashboardPage } from './dashboard-page';
import type { Dashboard } from '../../core/api.types';
import { ThemeService } from '../../core/theme.service';
import { ClockService } from '../../core/clock.service';
import { WatchesStore } from '../../state/watches.store';
import { appProviders, fakeCharts, makeMock, NOW, settle, text } from '../../../testing/test-helpers';

@Component({ template: '' })
class Stub {}

async function make(patch: (d: Dashboard) => Dashboard) {
  const backend = makeMock();
  const real = backend.dashboard.bind(backend);
  vi.spyOn(backend, 'dashboard').mockImplementation(async (r) => patch(await real(r)));
  const rig = fakeCharts();
  TestBed.configureTestingModule({
    providers: [...appProviders(backend, [{ path: 'watches/:id', component: Stub }]), rig.provider],
  });
  TestBed.inject(ClockService).set(NOW);
  TestBed.inject(WatchesStore).start();
  const f = TestBed.createComponent(DashboardPage);
  await settle(f, 6);
  return { f, charts: rig.fake.instances };
}
const q = (f: { nativeElement: HTMLElement }, sel: string) => f.nativeElement.querySelector<HTMLElement>(sel);

describe('dashboard reliability and downloads', () => {
  afterEach(() => vi.restoreAllMocks());

  it('draws the reliability chart when some checks failed', async () => {
    const { f, charts } = await make((d) => ({ ...d, watches: d.watches.map((w, i) => ({ ...w, checks: w.checks.map(() => 3), failedChecks: w.failedChecks.map((_, j) => (i === 0 && j === 1 ? 2 : 0)) })) }));
    expect(text(q(f, '#rel-h'))).toBe('Check reliability');
    expect(q(f, '[data-testid=reliability-chart] pd-chart')).not.toBeNull();
    expect(q(f, '[data-testid=reliability-quiet]')).toBeNull();
    const drawn = charts.flatMap((c) => c.options as { series: { name: string }[] }[]);
    expect(drawn.some((o) => o.series?.some((s) => s.name === 'Failed'))).toBe(true);
  });

  it('says so instead of drawing bars that are all the same when every check succeeded', async () => {
    const { f } = await make((d) => ({ ...d, watches: d.watches.map((w) => ({ ...w, checks: w.checks.map(() => 2), failedChecks: w.failedChecks.map(() => 0) })) }));
    expect(q(f, '[data-testid=reliability-chart]')).toBeNull();
    expect(text(q(f, '[data-testid=reliability-quiet]'))).toMatch(/^All \d+ checks in this range succeeded\.$/);
  });

  it('leaves the section out when nothing was checked', async () => {
    const { f } = await make((d) => ({ ...d, watches: d.watches.map((w) => ({ ...w, checks: w.checks.map(() => 0), failedChecks: w.failedChecks.map(() => 0) })) }));
    expect(q(f, '#rel-h')).toBeNull();
  });

  it('draws the downloads chart with its two panels when something was downloaded, and not otherwise', async () => {
    const { f, charts } = await make((d) => ({ ...d, downloads: d.downloads.map((b, i) => (i === 2 ? { count: 2, failed: 1, bytes: 5_000_000 } : b)) }));
    expect(text(q(f, '#dl-h'))).toBe('Downloads');
    expect(q(f, '[data-testid=downloads-chart] pd-chart')).not.toBeNull();
    const drawn = charts.flatMap((c) => c.options as { grid?: unknown[] }[]);
    expect(drawn.some((o) => Array.isArray(o.grid) && o.grid.length === 2)).toBe(true);
    TestBed.resetTestingModule();
    const none = await make((d) => ({ ...d, downloads: d.downloads.map(() => ({ count: 0, failed: 0, bytes: 0 })) }));
    expect(q(none.f, '#dl-h')).toBeNull();
  });

  it('re-themes every chart on a theme switch: no chart is disposed and no new canvas is created', async () => {
    const { f, charts } = await make((d) => ({
      ...d,
      watches: d.watches.map((w, i) => ({ ...w, checks: w.checks.map(() => 3), failedChecks: w.failedChecks.map((_, j) => (i === 0 && j === 1 ? 2 : 0)) })),
      downloads: d.downloads.map((b, i) => (i === 2 ? { count: 2, failed: 1, bytes: 5_000_000 } : b)),
    }));
    const created = charts.length;
    expect(created).toBe(3);
    TestBed.inject(ThemeService).setPreference('dark');
    await settle(f, 3);
    expect(charts).toHaveLength(created);
    expect(charts.every((c) => !c.disposed)).toBe(true);
    expect(charts.every((c) => c.themes.length >= 1)).toBe(true);
  });

  it('gives each of the three charts its own accessible name, never empty or generic (WCAG 2.2 AA, 1.1.1)', async () => {
    const { f } = await make((d) => ({
      ...d,
      watches: d.watches.map((w, i) => ({ ...w, checks: w.checks.map(() => 3), failedChecks: w.failedChecks.map((_, j) => (i === 0 && j === 1 ? 2 : 0)) })),
      downloads: d.downloads.map((b, i) => (i === 2 ? { count: 2, failed: 1, bytes: 5_000_000 } : b)),
    }));
    const names = [...(f.nativeElement as HTMLElement).querySelectorAll('pd-chart [role=img]')].map((n) => n.getAttribute('aria-label') ?? '');
    expect(names).toHaveLength(3);
    expect(names.every((n) => n.trim() !== '' && n !== 'Chart')).toBe(true);
    expect(new Set(names).size).toBe(3);
  });
});
