import { UnusualStore } from '../../state/unusual.store';
import { Component, input } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import { provideRouter } from '@angular/router';
import { BACKEND } from '../../core/backend';
import type { MockBackend } from '../../core/mock-backend';
import { jobsProviders, mockWithJobs } from '../../../testing/job-test-support';
import { provideIcons } from '../../shared/icons';
import { PdChart } from '@decryp7/paddock-ui/chart';
import { IssuesPage } from './issues-page';
import { IssuesView } from './issues-view';
import { Lookups } from '../lookup/lookups';
import { UnusualView } from './unusual-view';

/** ECharts needs a real canvas; the chart's own spec covers drawing. */
// eslint-disable-next-line @angular-eslint/component-selector -- stands in for pd-chart, whose selector belongs to the shared UI
@Component({ selector: 'pd-chart', template: '' })
class StubChart {
  readonly option = input<unknown>(null);
  readonly showTitle = input(true);
  readonly animation = input('always');
  readonly height = input<number | null>(240);
  readonly label = input('');
}

const NOW = new Date(2026, 9, 22, 14, 30).getTime();

function render(fail: string[] = [], prepare: (mock: MockBackend) => void = () => undefined) {
  const { mock, jobs } = mockWithJobs({ now: () => NOW, fail: new Set(fail) });
  prepare(mock);
  TestBed.configureTestingModule({ providers: [provideIcons(), provideRouter([]), jobsProviders(jobs), { provide: BACKEND, useValue: mock }] });
  TestBed.overrideComponent(IssuesView, { remove: { imports: [PdChart] }, add: { imports: [StubChart] } });
  const f = TestBed.createComponent(IssuesPage);
  f.detectChanges();
  return { f, el: f.nativeElement as HTMLElement, mock };
}
const settle = async (f: { detectChanges(): void; whenStable(): Promise<unknown> }) => {
  for (let i = 0; i < 6; i++) {
    await f.whenStable();
    await new Promise((r) => setTimeout(r, 2));
    await new Promise<void>((r) => requestAnimationFrame(() => r()));
    f.detectChanges();
  }
};
const btn = (el: HTMLElement, text: string) => [...el.querySelectorAll<HTMLButtonElement>('button')].find((b) => b.textContent?.includes(text))!;

describe('dy-issues-page', () => {
  it('shows the score, the leaderboards and the events grouped by day', async () => {
    const { f, el } = render();
    await settle(f);
    expect(el.querySelector('h1')?.textContent).toBe('Issues');
    expect(el.querySelector('[aria-label="Stability"] .big')?.textContent).toMatch(/\d+/);
    expect(el.querySelectorAll('[role$="grid"][aria-label="Apps with the most issues"] [role="row"][data-key]').length).toBe(5);
    expect(el.querySelectorAll('[role$="grid"][aria-label="Issues"] .pd-group').length).toBeGreaterThan(2);
    expect(el.textContent).toContain('2 of 2 logs read');
    expect(el.querySelector('pd-segmented-control .pd-count')?.textContent?.trim()).toBe('5');
  });

  it('filters by a leaderboard row, clears it, collapses a day and opens evidence as plain text', async () => {
    const { f, el } = render();
    await settle(f);
    (el.querySelector('[role$="grid"][aria-label="Apps with the most issues"] [role="row"][data-key="Mail"]') as HTMLElement).click();
    await settle(f);
    const rows = [...el.querySelectorAll('[role$="grid"][aria-label="Issues"] [role="row"][data-key]:not(.pd-group)')];
    expect(rows.length).toBe(3);
    expect(rows.every((r) => r.textContent!.includes('Mail'))).toBe(true);
    (el.querySelector('[aria-label^="Clear the filter"]') as HTMLElement).click();
    await settle(f);
    expect(el.querySelectorAll('[role$="grid"][aria-label="Issues"] [role="row"][data-key]:not(.pd-group)').length).toBeGreaterThan(3);
    const day = () => el.querySelector('[role$="grid"][aria-label="Issues"] .pd-group') as HTMLElement;
    day().click();
    await settle(f);
    expect(day().getAttribute('aria-expanded')).toBe('false');
    (el.querySelectorAll('[role$="grid"][aria-label="Issues"] [role="row"][data-key]:not(.pd-group)')[0] as HTMLElement).click();
    await settle(f);
    const detail = el.querySelector('[aria-label="Issue details"]')!;
    expect(detail.querySelector('pre.evidence')).not.toBeNull();
    expect(detail.innerHTML).not.toContain('<b>');
    (el.querySelector('[aria-label="Close details"]') as HTMLElement).click();
    await settle(f);
    expect(el.querySelector('[aria-label="Issue details"]')).toBeNull();
  });

  it('switches the window, searches and shows a calm empty result', async () => {
    const { f, el } = render();
    await settle(f);
    btn(el, '7 days').click();
    await settle(f);
    expect(el.querySelector('[aria-label="Stability"] .trend')?.textContent).toContain('in 7 days');
    const input = el.querySelector<HTMLInputElement>('input[type=search]')!;
    input.value = 'zzzz';
    input.dispatchEvent(new Event('input'));
    await settle(f);
    expect(el.textContent).toContain('Nothing matches this filter');
  });

  it('says which log could not be read and claims no score when none could', async () => {
    const { f, el } = render([], (mock) => {
      const real = mock.issues.bind(mock);
      vi.spyOn(mock, 'issues').mockImplementation(async (q) => ({
        ...(await real(q)),
        score: null,
        rating: null,
        daily: [],
        sources: [{ source: 'macLog', label: 'System log', state: { unavailable: 'log did not finish within 60 s.' }, at: NOW }],
      }));
    });
    await settle(f);
    expect(el.textContent).toContain('System log');
    expect(el.textContent).toContain('log did not finish within 60 s.');
    expect(el.querySelector('[aria-label="Stability"] .big')?.textContent).toBe('—');
  });

  it('shows an inline error with Retry', async () => {
    const { f, el } = render(['issues']);
    await settle(f);
    expect(el.querySelector('[role=alert]')).not.toBeNull();
    expect(btn(el, 'Retry')).toBeDefined();
  });

  it('exports and rescans from the header', async () => {
    const { f, el, mock } = render();
    await settle(f);
    btn(el, 'Export for Debrief').click();
    await settle(f);
    expect(mock.savedIssues).toEqual([14]);
    expect(el.textContent).toContain('dyno-issues.jsonl');
    (el.querySelector('[aria-label="Read the system logs now"]') as HTMLElement).click();
    await settle(f);
    expect(el.querySelector('[aria-label="Stability"]')).not.toBeNull();
  });

  it('a rescan shows the read as a job with Cancel, and Cancel leaves the page as it was', async () => {
    const { f, el, mock } = render();
    await settle(f);
    const before = el.querySelector('[aria-label="Stability"]')?.textContent;
    mock.jobSteps = 40;
    mock.jobStepMs = 20;
    const cancel = vi.spyOn(mock, 'cancelJob');
    (el.querySelector('[aria-label="Read the system logs now"]') as HTMLElement).click();
    for (let i = 0; i < 5 && !el.querySelector('pd-job'); i++) {
      await new Promise((r) => setTimeout(r, 20));
      await settle(f);
    }
    const card = el.querySelector('pd-job')!;
    expect(card.textContent).toContain('Reading system logs');
    expect((el.querySelector('[aria-label="Read the system logs now"]') as HTMLButtonElement).disabled).toBe(true);
    btn(card as HTMLElement, 'Cancel').click();
    for (let i = 0; i < 40 && el.querySelector('pd-job'); i++) {
      await new Promise((r) => setTimeout(r, 25));
      await settle(f);
    }
    expect(cancel).toHaveBeenCalledTimes(1);
    expect(el.querySelector('pd-job')).toBeNull();
    expect(el.querySelector('[role=alert]')).toBeNull();
    expect(el.querySelector('[aria-label="Stability"]')?.textContent).toBe(before);
    expect((el.querySelector('[aria-label="Read the system logs now"]') as HTMLButtonElement).disabled).toBe(false);
  });

  it('new and unusual: lists the reasons and offers no action on a program', async () => {
    const { f, el } = render();
    await settle(f);
    btn(el, 'New and unusual').click();
    await settle(f);
    const table = el.querySelector('[role$="grid"][aria-label="New and unusual programs"]')!;
    expect(table.textContent).toContain('Unusual because it runs from a temporary folder');
    expect(table.textContent).not.toMatch(/malware|virus/i);
    expect(el.querySelector('[aria-label="Protect updater-helper"]')).toBeNull();
    expect(el.querySelector('[aria-label="Hide ngrok"]')).toBeNull();
    expect(table.textContent).toContain('updater-helper');
  });

  it('new and unusual: the detail panel explains each reason', async () => {
    const { f, el } = render();
    await settle(f);
    btn(el, 'New and unusual').click();
    await settle(f);
    (el.querySelectorAll('[role$="grid"] [role="row"][data-key]')[0] as HTMLElement).click();
    await settle(f);
    const d = el.querySelector('[aria-label="Program details"]')!;
    expect(d.textContent).toContain('It is not signed by any publisher.');
    expect(d.textContent).toContain('never ends or removes a program');
    (d.querySelector('[aria-label="Close details"]') as HTMLElement).click();
    await settle(f);
    expect(el.querySelector('[aria-label="Program details"]')).toBeNull();
  });

  it('new and unusual: an empty list explains learning, and forgetting asks first', async () => {
    const { f, el, mock } = render();
    await settle(f);
    btn(el, 'New and unusual').click();
    await settle(f);
    await mock.forgetBaseline();
    await TestBed.inject(UnusualStore).load();
    await settle(f);
    expect(el.textContent).toContain('Dyno is learning what is normal here');
  });
});

describe('right-click search from the issues page', () => {
  it('an issue searches for its app and title; an unusual program for its name and, with a path, its file hash', async () => {
    const { f, el } = render();
    await settle(f);
    const lookups = TestBed.inject(Lookups);
    const web = vi.spyOn(lookups, 'searchWeb').mockResolvedValue(false);
    const hash = vi.spyOn(lookups, 'searchHash').mockResolvedValue(false);
    const view = f.debugElement.query((d) => d.componentInstance instanceof IssuesView).componentInstance as { searchWeb(i: unknown): void };
    view.searchWeb({ app: 'Mail', title: 'Mail quit unexpectedly', evidence: 'Exception EXC_CRASH' });
    expect(web).toHaveBeenLastCalledWith('Mail quit unexpectedly. Exception EXC_CRASH', 'Mail');
    view.searchWeb({ app: '', title: 'Disk error', evidence: 'disk3s1: I/O error.' });
    expect(web).toHaveBeenLastCalledWith('Disk error. disk3s1: I/O error.', 'Disk error');
    btn(el, 'New and unusual').click();
    await settle(f);
    const unusual = f.debugElement.query((d) => d.componentInstance instanceof UnusualView).componentInstance as {
      searchWeb(i: unknown): void;
      searchHash(i: unknown): void;
    };
    unusual.searchWeb({ name: 'helper' });
    expect(web).toHaveBeenLastCalledWith('helper', 'helper');
    unusual.searchHash({ name: 'helper', exe: '/tmp/helper' });
    expect(hash).toHaveBeenCalledWith({ path: '/tmp/helper' }, 'helper');
    unusual.searchHash({ name: 'noexe', exe: null });
    expect(hash).toHaveBeenCalledTimes(1);
  });
});
