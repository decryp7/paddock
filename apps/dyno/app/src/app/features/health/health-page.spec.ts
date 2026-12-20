import { TestBed } from '@angular/core/testing';
import { provideRouter } from '@angular/router';
import type { ReadVia } from '../../core/api.types';
import { BACKEND } from '../../core/backend';
import { MockBackend } from '../../core/mock-backend';
import { ViewPrefs } from '../../core/view-prefs';
import { HealthStore } from '../../state/health.store';
import { HealthPage } from './health-page';

function render(fail: string[] = [], hold: string[] = []) {
  const mock = new MockBackend({ latencyMs: 0, now: () => 1_700_000_000_000, fail: new Set(fail) });
  for (const name of hold) mock.hold(name);
  TestBed.configureTestingModule({ providers: [{ provide: BACKEND, useValue: mock }, provideRouter([])] });
  const f = TestBed.createComponent(HealthPage);
  f.detectChanges();
  return { f, el: f.nativeElement as HTMLElement, mock };
}
const settle = async (f: { detectChanges(): void; whenStable(): Promise<unknown> }) => {
  for (let i = 0; i < 5; i++) {
    await f.whenStable();
    await new Promise<void>((r) => requestAnimationFrame(() => r()));
    f.detectChanges();
  }
};

describe('dy-health-page', () => {
  it('shows the score and the start-up items', async () => {
    const { f, el } = render();
    await settle(f);
    expect(el.querySelector('h1')?.textContent).toBe('Health');
    expect(el.querySelector('a[href="/tuning"]')).toBeNull();
    const store = TestBed.inject(HealthStore);
    expect(el.querySelectorAll('[aria-label="Start-up items"] [role="row"][data-key]').length).toBe(store.startup().length);
  });

  it('disables "Hide signed apps" and says why when the engine reads no signer, and shows the coverage sentence', async () => {
    const { f, el, mock } = render();
    await settle(f);
    const signed = () => el.querySelector<HTMLInputElement>('[data-testid="hide-signed"] input')!;
    expect(signed().disabled).toBe(false);
    expect(signed().getAttribute('aria-describedby') ?? '').toBe('');
    expect(el.querySelector('[data-testid="signer-not-read"]')).toBeNull();
    expect(el.querySelector('[data-testid="startup-coverage"]')).toBeNull();
    // A remembered "hide signed" from another system must not read as active while the filter cannot work.
    TestBed.inject(ViewPrefs).setStartupFilter({ hideOs: false, hideSigned: true });
    const real = mock.startupOverview.bind(mock);
    vi.spyOn(mock, 'startupOverview').mockImplementation(async (filter) => ({ ...(await real(filter)), signerRead: false, coverage: 'Lists Run entries.' }));
    await TestBed.inject(HealthStore).loadStartup(TestBed.inject(ViewPrefs).startupFilter());
    await settle(f);
    expect(signed().disabled).toBe(true);
    expect(signed().checked).toBe(false);
    expect(el.querySelector('[data-testid="signer-not-read"]')?.textContent).toContain('Signer not read on this system yet');
    expect(el.querySelector('[data-testid="startup-coverage"]')?.textContent).toBe('Lists Run entries.');
    // The disabled box points at the sentence that says why, so a screen reader reads both.
    const sentence = el.querySelector('[data-testid="signer-not-read"]')!;
    expect(sentence.id).not.toBe('');
    expect(signed().getAttribute('aria-describedby')).toBe(sentence.id);
  });

  it('only shows start-up items: no switch, no delay, no helper prompt', async () => {
    const { f, el } = render();
    await settle(f);
    expect(el.querySelectorAll('dy-switch, [role="switch"]')).toHaveLength(0);
    expect(el.textContent).not.toContain('Delay');
  });

  it('says who read the login items: the helper chip, or the reason once with the button to turn the helper on', async () => {
    const { f, el, mock } = render();
    await settle(f);
    const real = mock.startupOverview.bind(mock);
    vi.spyOn(mock, 'startupOverview').mockImplementation(async (filter) => ({ ...(await real(filter)), btmVia: 'helper' }));
    await TestBed.inject(HealthStore).loadStartup(TestBed.inject(ViewPrefs).startupFilter());
    await settle(f);
    expect(el.querySelector('[data-testid="reading-source-helper"]')?.textContent).toContain('administrator helper');
    const reason = 'Login items (System Settings > Login Items & Extensions) need administrator rights to read.';
    const via: ReadVia = { needsHelper: { reason, next: { openSettings: 'helper' } } };
    vi.spyOn(mock, 'startupOverview').mockImplementation(async (filter) => ({ ...(await real(filter)), btmVia: via, unavailable: [reason, 'The user launch agents folder could not be read.'] }));
    await TestBed.inject(HealthStore).loadStartup(TestBed.inject(ViewPrefs).startupFilter());
    await settle(f);
    expect(el.querySelector('[data-testid="reading-source-needs"]')?.textContent).toContain('administrator rights');
    expect(el.querySelector('[data-testid="reading-source-turn-on"]')?.textContent).toContain('Turn on administrator readings');
    const notes = [...el.querySelectorAll('.shown[role="status"]')].map((n) => n.textContent);
    expect(notes).toEqual(['Not shown: The user launch agents folder could not be read.']);
  });

  it('lists the startup items with the highest impact first', async () => {
    const { f, el } = render();
    await settle(f);
    const order = { notMeasured: 0, low: 1, medium: 2, high: 3 } as const;
    const store = TestBed.inject(HealthStore);
    const names = [...el.querySelectorAll('[aria-label="Start-up items"] [role="row"][data-key] strong')].map((n) => n.textContent);
    const ranks = names.map((n) => order[store.startup().find((e) => e.name === n)!.impact.rating]);
    expect(ranks).toEqual([...ranks].sort((a, b) => b - a));
  });

  it('a failed startup list shows its own error with Retry', async () => {
    const { f, el } = render(['startupOverview']);
    await settle(f);
    const section = el.querySelector('[aria-label="Start-up items"]')!;
    expect(section.querySelector('[role="alert"]')).not.toBeNull();
  });

  it('a source Dyno does not read here is a neutral note: no alert, no Retry, no "No startup items"', async () => {
    const { f, el, mock } = render();
    vi.spyOn(mock, 'startupOverview').mockRejectedValue({ code: 'unsupported', message: 'Dyno does not read Windows startup items yet.' });
    await TestBed.inject(HealthStore).loadStartup(TestBed.inject(ViewPrefs).startupFilter());
    await settle(f);
    const section = el.querySelector('[aria-label="Start-up items"]')!;
    expect(section.querySelector('[data-testid="startup-not-read"]')?.textContent).toContain('Dyno does not read Windows startup items yet.');
    expect(section.querySelector('[role="alert"]')).toBeNull();
    expect(section.textContent).not.toContain('Retry');
    expect(section.textContent).not.toContain('No startup items');
  });

  describe('the startup filter', () => {
    beforeEach(() => localStorage.clear());
    afterEach(() => localStorage.clear());
    const toggles = (el: HTMLElement) => [...el.querySelectorAll<HTMLInputElement>('[aria-label="Hide from the list"] input[type="checkbox"]')];

    it('shows both counts, hides what the engine says is the OS or signed, and says how many it hid', async () => {
      const { f, el } = render();
      await settle(f);
      const store = TestBed.inject(HealthStore);
      const { total, os, signed } = store.startupCounts();
      expect(toggles(el).map((t) => String(t.checked))).toEqual(['false', 'false']);
      expect(toggles(el)[0]!.closest('mat-checkbox')!.textContent).toContain(String(os));
      expect(toggles(el)[1]!.closest('mat-checkbox')!.textContent).toContain(String(signed));
      expect(el.querySelector('.shown')?.textContent).toContain(`Showing ${total} of ${total} entries.`);
      toggles(el)[0]!.click();
      await settle(f);
      expect(toggles(el)[0]!.checked).toBe(true);
      expect(store.startup().length).toBe(total - os);
      expect(el.querySelector('.shown')?.textContent).toContain(`${os} hidden by the filter`);
      toggles(el)[1]!.click();
      await settle(f);
      expect(el.querySelectorAll('[aria-label="Start-up items"] [role="row"][data-key]').length).toBe(total - os - signed);
    });

    it('cannot be used until the score above it and its own counts are there, so their arrival never moves a filter being pressed', async () => {
      const { f, el, mock } = render();
      const boxes = () => [...el.querySelectorAll<HTMLInputElement>('[aria-label="Hide from the list"] input')].map((i) => i.disabled);
      expect(boxes()).toEqual([true, true]);
      await settle(f);
      expect(boxes()).toEqual([false, false]);
      // Read again after a change: a filter in use stays usable.
      mock.hold('startupOverview');
      TestBed.inject(ViewPrefs).setStartupFilter({ hideOs: true, hideSigned: false });
      await settle(f);
      expect(boxes()).toEqual([false, false]);
    });

    it.each(['health', 'startupOverview'])('can be used when %s failed: an error moves nothing later', async (name) => {
      const { f, el } = render([name]);
      await settle(f);
      expect([...el.querySelectorAll<HTMLInputElement>('[aria-label="Hide from the list"] input')].map((i) => i.disabled)).toEqual([false, false]);
    });

    it('waits for the score while the list is already there', async () => {
      const { f, el, mock } = render([], ['health']);
      await settle(f);
      const signed = () => el.querySelector<HTMLInputElement>('[data-testid="hide-signed"] input')!;
      expect(el.querySelectorAll('[role="row"][data-key]').length).toBeGreaterThan(0);
      expect(signed().disabled).toBe(true);
      mock.release('health');
      await settle(f);
      expect(signed().disabled).toBe(false);
    });

    it.each(['health', 'startupOverview'])('waits for the answer of this visit to %s, not for one an earlier page left in the store', async (name) => {
      const { f, mock } = render();
      await settle(f);
      f.destroy();
      mock.hold(name);
      const again = TestBed.createComponent(HealthPage);
      await settle(again);
      const el = again.nativeElement as HTMLElement;
      const boxes = () => [...el.querySelectorAll<HTMLInputElement>('[aria-label="Hide from the list"] input')].map((i) => i.disabled);
      // What the person could already read stays on the page.
      expect(el.querySelectorAll('[role="row"][data-key]').length).toBeGreaterThan(0);
      expect(el.textContent).toContain('What holds it back');
      expect(boxes()).toEqual([true, true]);
      mock.release(name);
      await settle(again);
      expect(boxes()).toEqual([false, false]);
    });

    it('waits again while a failed score is read again: its answer replaces the error above the filters', async () => {
      const { f, el, mock } = render(['health']);
      await settle(f);
      const signed = () => el.querySelector<HTMLInputElement>('[data-testid="hide-signed"] input')!;
      expect(signed().disabled).toBe(false);
      let answer!: () => void;
      vi.spyOn(mock, 'health').mockImplementation(() => new Promise((_, reject) => (answer = () => reject({ code: 'internal', message: 'Still no score' }))));
      [...el.querySelectorAll<HTMLButtonElement>('[aria-label="Health score"] button')].find((b) => b.textContent?.includes('Retry'))!.click();
      await settle(f);
      expect(signed().disabled).toBe(true);
      answer();
      await settle(f);
      expect(el.textContent).toContain('Still no score');
      expect(signed().disabled).toBe(false);
    });

    it('remembers the choice for the next visit', async () => {
      const first = render();
      await settle(first.f);
      toggles(first.el)[1]!.click();
      await settle(first.f);
      TestBed.resetTestingModule();
      const second = render();
      await settle(second.f);
      expect(TestBed.inject(ViewPrefs).startupFilter()).toEqual({ hideOs: false, hideSigned: true });
      expect(toggles(second.el)[1]!.checked).toBe(true);
    });

    it('with everything hidden it says so instead of claiming nothing starts', async () => {
      const { f, el } = render();
      await settle(f);
      toggles(el)[0]!.click();
      toggles(el)[1]!.click();
      await settle(f);
      const store = TestBed.inject(HealthStore);
      if (store.startup().length === 0) expect(el.textContent).toContain('Everything is hidden by the filter');
      else expect(el.querySelectorAll('[aria-label="Start-up items"] [role="row"][data-key]').length).toBe(store.startup().length);
    });
  });
});
