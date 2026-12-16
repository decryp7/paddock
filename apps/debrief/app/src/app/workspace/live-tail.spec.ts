import { TestBed } from '@angular/core/testing';
import { provideTinyBackend, settle, testLogger, tinyBackend, tinyDataset, settleUntil } from '../../testing/helpers';
import { LiveState } from '../core/api.types';
import { DebriefBackend } from '../core/backend';
import { MockBackend } from '../core/mock/mock-backend';
import { WorkspaceStore } from '../core/workspace.store';
import { DEFAULT_LIVE_OPTIONS, LiveTail } from './live-tail';
import { at } from '../../testing/must';
import { ManualClock } from '../../testing/manual-clock';

describe('LiveTail', () => {
  /** The feed runs on a clock the test moves, not on the page's timers (a tick lands when the test says). */
  const LIVE_MS = 15;
  const liveClock = () => new ManualClock();
  const tickingBackend = (clock: ManualClock) => new MockBackend({ latency: false, dataset: tinyDataset, liveMs: LIVE_MS, clock });
  /** Moves the feed's clock one tick at a time until `done()` (a bounded number of ticks). */
  async function tickUntil(clock: ManualClock, done: () => boolean) {
    for (let i = 0; i < 40 && !done(); i++) {
      await clock.advance(LIVE_MS);
      await settle();
    }
    expect(done()).toBe(true);
  }

  async function setup(backend = tickingBackend(liveClock())) {
    TestBed.configureTestingModule({ providers: [provideTinyBackend(backend)] });
    const store = TestBed.inject(WorkspaceStore);
    const live = TestBed.inject(LiveTail);
    await settle();
    return { backend, store, live };
  }

  it('starts off, turns on and off through the backend, and logs it', async () => {
    const { backend, live } = await setup();
    const setLive = vi.spyOn(backend, 'setLive');
    expect(live.enabled()).toBe(false);
    await live.toggle();
    expect(live.enabled()).toBe(true);
    expect(setLive).toHaveBeenLastCalledWith(true, DEFAULT_LIVE_OPTIONS);
    await live.set(true);
    expect(setLive).toHaveBeenCalledTimes(1);
    await live.set(false);
    expect(live.enabled()).toBe(false);
    expect(setLive).toHaveBeenLastCalledWith(false);
    expect(testLogger().entries.map((e) => e.message).filter((m) => m.startsWith('Live'))).toEqual(['Live tail on', 'Live tail off']);
  });

  it('refreshes the summary on every change, keeps the selection and the query, and marks the refresh as live', async () => {
    const clock = liveClock();
    const { store, live } = await setup(tickingBackend(clock));
    store.toggleLevel('Information');
    const row = at((await TestBed.inject(DebriefBackend).queryPage({ query: store.effectiveQuery(), offset: 1, limit: 1, descending: false })).rows, 0);
    store.select(row);
    const version = store.dataVersion();
    expect(live.isLiveRefresh()).toBe(false);
    await live.set(true);
    await tickUntil(clock, () => store.summary()!.total > 11);
    // The clock only moves when the test advances it: nothing ticks between the checks.
    expect(store.dataVersion()).toBeGreaterThan(version);
    expect(store.selected()).toBe(row);
    expect(store.query().levels).toEqual(['Information']);
    expect(live.isLiveRefresh()).toBe(true);
    await live.set(false);
    store.applySummary(store.summary()!);
    expect(live.isLiveRefresh()).toBe(false);
  });

  it('takes over the engine live state on start (e.g. after a webview reload)', async () => {
    const clock = liveClock();
    const backend = tickingBackend(clock);
    await backend.setLive(true, { watch: 'polling', pollIntervalMs: 700, detectEveryMs: 250 });
    const setLive = vi.spyOn(backend, 'setLive');
    const subscribe = vi.spyOn(backend, 'onWorkspaceChanged');
    const { live, store } = await setup(backend);
    await vi.waitFor(() => expect(live.enabled()).toBe(true));
    expect(live.options()).toMatchObject({ watch: 'polling', pollIntervalMs: 700, detectEveryMs: 250 });
    expect(subscribe).toHaveBeenCalledTimes(1);
    expect(testLogger().entries.some((e) => e.message === 'Live tail on (restored)')).toBe(true);
    // Changes are followed without starting the watchers again.
    const version = store.dataVersion();
    await tickUntil(clock, () => store.dataVersion() > version);
    expect(setLive.mock.calls.filter(([on]) => on).length).toBeLessThanOrEqual(1);
    await live.set(false);
    expect(setLive).toHaveBeenLastCalledWith(false);
  });

  it('takes over the options of an engine that is off, and keeps defaults when live_state fails', async () => {
    const backend = new MockBackend({ latency: false, dataset: tinyDataset, liveMs: 100_000 });
    await backend.setLive(true, { detectEveryMs: 5000 });
    await backend.setLive(false);
    const { live } = await setup(backend);
    expect(live.enabled()).toBe(false);
    expect(live.options().detectEveryMs).toBe(5000);

    TestBed.resetTestingModule();
    const failing = new MockBackend({ latency: false, dataset: tinyDataset });
    vi.spyOn(failing, 'liveState').mockRejectedValueOnce('no state');
    const second = await setup(failing);
    expect(second.live.enabled()).toBe(false);
    expect(second.live.options()).toEqual(DEFAULT_LIVE_OPTIONS);
    expect(testLogger().entries.some((e) => e.level === 'warn' && e.message === 'Live tail state unavailable')).toBe(true);
  });

  it('a user change made while live_state is pending wins over the restored state', async () => {
    const backend = new MockBackend({ latency: false, dataset: tinyDataset, liveMs: 100_000 });
    let answer!: (s: LiveState) => void;
    vi.spyOn(backend, 'liveState').mockImplementationOnce(() => new Promise((r) => (answer = r)));
    TestBed.configureTestingModule({ providers: [provideTinyBackend(backend)] });
    const live = TestBed.inject(LiveTail);
    await live.setOptions({ ...DEFAULT_LIVE_OPTIONS, detectEveryMs: 42 });
    answer({ enabled: true, options: { ...DEFAULT_LIVE_OPTIONS, detectEveryMs: 9 } });
    await settle();
    expect(live.enabled()).toBe(false);
    expect(live.options().detectEveryMs).toBe(42);
  });

  it('reports a failed subscription while restoring', async () => {
    const backend = new MockBackend({ latency: false, dataset: tinyDataset, liveMs: 100_000 });
    await backend.setLive(true);
    vi.spyOn(backend, 'onWorkspaceChanged').mockRejectedValueOnce('no events');
    const { live } = await setup(backend);
    await vi.waitFor(() => expect(live.error()).toBe('no events'));
    expect(live.enabled()).toBe(false);
    await backend.setLive(false);
  });

  it('coalesces changes that arrive during a refresh into one more refresh', async () => {
    const { backend, live } = await setup(new MockBackend({ latency: false, dataset: tinyDataset, liveMs: 100000 }));
    let release!: () => void;
    const real = backend.workspaceSummary.bind(backend);
    const summary = vi.spyOn(backend, 'workspaceSummary').mockImplementationOnce(async () => {
      await new Promise<void>((r) => (release = r));
      return real();
    });
    let notify!: (report?: null) => void;
    vi.spyOn(backend, 'onWorkspaceChanged').mockImplementation(async (h) => ((notify = () => h(null)), () => undefined));
    await live.set(true);
    notify();
    notify();
    notify();
    await settleUntil(undefined, () => expect(release).toBeTypeOf('function'));
    await settle();
    expect(summary).toHaveBeenCalledTimes(1);
    release();
    await vi.waitFor(() => expect(summary).toHaveBeenCalledTimes(2));
    await live.set(false);
  });

  it('reports a refresh that fails and keeps going', async () => {
    const { backend, live } = await setup();
    let notify!: (report?: null) => void;
    vi.spyOn(backend, 'onWorkspaceChanged').mockImplementation(async (h) => ((notify = () => h(null)), () => undefined));
    await live.set(true);
    vi.spyOn(backend, 'workspaceSummary').mockRejectedValueOnce('summary failed');
    notify();
    await vi.waitFor(() => expect(live.error()).toBe('summary failed'));
    expect(live.enabled()).toBe(true);
    expect(testLogger().entries.some((e) => e.level === 'warn' && e.message === 'Live refresh failed')).toBe(true);
    notify();
    await vi.waitFor(() => expect(TestBed.inject(WorkspaceStore).summary()).not.toBeNull());
    await live.set(false);
  });

  it('refreshes through WorkspaceStore.refreshSummary for events with or without a payload', async () => {
    const { backend, store, live } = await setup(new MockBackend({ latency: false, dataset: tinyDataset, liveMs: 100000 }));
    let notify!: (payload?: unknown) => void;
    vi.spyOn(backend, 'onWorkspaceChanged').mockImplementation(async (h) => ((notify = h as (payload?: unknown) => void), () => undefined));
    const refresh = vi.spyOn(store, 'refreshSummary');
    const init = vi.spyOn(store, 'init');
    await live.set(true);
    notify({ appended: 3, sourcesChanged: 1, rotated: false, truncated: false });
    await vi.waitFor(() => expect(refresh).toHaveBeenCalledTimes(1));
    await settle();
    notify();
    await vi.waitFor(() => expect(refresh).toHaveBeenCalledTimes(2));
    notify({ appended: 0, sourcesChanged: 1, rotated: true, truncated: true });
    await vi.waitFor(() => expect(refresh).toHaveBeenCalledTimes(3));
    expect(init).not.toHaveBeenCalled();
    expect(live.isLiveRefresh()).toBe(true);
    await live.set(false);
  });

  it('is available when there are files to follow, and while on', async () => {
    const { store, live } = await setup();
    expect(live.available()).toBe(true);
    await live.set(true);
    await store.clearWorkspace();
    expect(live.available()).toBe(true);
    await live.set(false);
    expect(live.available()).toBe(false);
  });

  it('start() turns live tail on for a feature, or rejects with the reason', async () => {
    const { backend, live } = await setup();
    vi.spyOn(backend, 'setLive').mockRejectedValueOnce('too many files');
    await expect(live.start()).rejects.toThrow('too many files');
    expect(live.enabled()).toBe(false);
    await live.start();
    expect(live.enabled()).toBe(true);
    await live.set(false);
    vi.spyOn(live, 'set').mockResolvedValueOnce();
    await expect(live.start()).rejects.toThrow('Live tail could not start');
  });

  it('stays off and says why when the watcher cannot start', async () => {
    const { backend, live } = await setup();
    vi.spyOn(backend, 'setLive').mockRejectedValueOnce('no permission');
    await live.toggle();
    expect(live.enabled()).toBe(false);
    expect(live.error()).toBe('no permission');
    await live.toggle();
    expect(live.enabled()).toBe(true);
    expect(live.error()).toBeNull();
    await live.set(false);
  });

  it('asks the engine to watch files opened while live is on', async () => {
    const { backend, store, live } = await setup();
    await live.set(true);
    const setLive = vi.spyOn(backend, 'setLive');
    await store.openPaths(['/more/new.log']);
    await settle();
    expect(setLive).toHaveBeenCalledWith(true, DEFAULT_LIVE_OPTIONS);
    const calls = setLive.mock.calls.length;
    store.applySummary(store.summary()!);
    await settle();
    expect(setLive.mock.calls.length).toBe(calls);
    vi.spyOn(backend, 'setLive').mockRejectedValueOnce('watch failed');
    await store.removeSource(at(store.summary()!.sources, 0).id);
    await settle();
    expect(live.enabled()).toBe(false);
    expect(live.error()).toBe('watch failed');
    void tinyBackend;
  });

  // Found in the Linux WebKit stress run (rule54 10394, live-tail.e2e.ts:311): a file rotation landed between the click on Live and the
  // answer of set_live(false); the effect above saw "on" with a new source count and told the engine "on" again, after the "off". The
  // button showed off and the engine kept tailing. The mock's calls were [on, on, on, off, on].
  it('does not ask the engine to watch again while it is being turned off', async () => {
    const { backend, store, live } = await setup();
    await live.set(true);
    let answer!: () => void;
    const setLive = vi.spyOn(backend, 'setLive').mockImplementation(() => new Promise<number>((resolve) => (answer = () => resolve(0))));
    const off = live.set(false);
    // A source appears while the engine has not answered yet.
    await store.openPaths(['/more/rotated.log']);
    await settle();
    answer();
    await off;
    await settle();
    expect(live.enabled()).toBe(false);
    expect(setLive.mock.calls.map((c) => c[0]), 'the last thing the engine was told is off').toEqual([false]);
  });

  // User decision 430: the commands to the engine go one at a time, in order, and "on or off" is read when a command's turn comes.
  /** `setLive` answers only when the test says, in the order it was asked. */
  function unansweredSetLive(backend: MockBackend) {
    const answers: (() => void)[] = [];
    const setLive = vi.spyOn(backend, 'setLive').mockImplementation(() => new Promise<number>((resolve) => answers.push(() => resolve(0))));
    return { setLive, answer: (i: number) => (answers[i] ?? (() => { throw new Error(`set_live was not asked ${i + 1} times`); }))() };
  }

  it('turns live off after it when the button is pressed again before the engine has answered the "on"', async () => {
    const { backend, live } = await setup();
    const engine = unansweredSetLive(backend);
    const first = live.toggle();
    const second = live.toggle(); // read as "off": the first command's answer is still to come
    await settle();
    expect(engine.setLive.mock.calls.map((c) => c[0]), 'one command at a time').toEqual([true]);
    engine.answer(0);
    await settle();
    expect(live.enabled()).toBe(true);
    engine.answer(1);
    await Promise.all([first, second]);
    expect(live.enabled()).toBe(false);
    expect(engine.setLive.mock.calls.map((c) => c[0])).toEqual([true, false]);
  });

  it('sends only the newest of the on and off requests that wait behind a busy engine', async () => {
    const { backend, live } = await setup();
    const engine = unansweredSetLive(backend);
    const first = live.set(true);
    await settle();
    const calls = [live.set(false), live.set(true), live.set(false)];
    await settle();
    engine.answer(0);
    await first;
    await settle();
    // The waiting off, on and off are one request, the last: off.
    expect(engine.setLive.mock.calls.map((c) => c[0])).toEqual([true, false]);
    engine.answer(1);
    await Promise.all(calls);
    expect(live.enabled()).toBe(false);
    expect(engine.setLive).toHaveBeenCalledTimes(2);
  });

  it('routes reports to a connected sink instead of refreshing, until disconnected', async () => {
    const { backend, store, live } = await setup(new MockBackend({ latency: false, dataset: tinyDataset, liveMs: 100000 }));
    let notify!: (report: null) => void;
    vi.spyOn(backend, 'onWorkspaceChanged').mockImplementation(async (h) => ((notify = h), () => undefined));
    const refresh = vi.spyOn(store, 'refreshSummary');
    const sink = vi.fn();
    const disconnect = live.connect(sink);
    await live.set(true);
    notify(null);
    expect(sink).toHaveBeenCalledWith(null);
    expect(refresh).not.toHaveBeenCalled();
    live.connect(vi.fn())();
    disconnect();
    disconnect();
    notify(null);
    await vi.waitFor(() => expect(refresh).toHaveBeenCalledTimes(1));
    expect(sink).toHaveBeenCalledTimes(1);
    await live.set(false);
  });

  it('applies new options at once while on, and only remembers them while off', async () => {
    const { backend, live } = await setup();
    const setLive = vi.spyOn(backend, 'setLive');
    const polling = { ...DEFAULT_LIVE_OPTIONS, watch: 'polling' as const };
    await live.setOptions(polling);
    expect(setLive).not.toHaveBeenCalled();
    expect(live.options()).toEqual(polling);
    await live.set(true);
    expect(setLive).toHaveBeenLastCalledWith(true, polling);
    await live.setOptions({ ...polling, pollIntervalMs: 500 });
    expect(setLive).toHaveBeenLastCalledWith(true, { ...polling, pollIntervalMs: 500 });
    const calls = setLive.mock.calls.length;
    await live.setOptions({ ...polling, pollIntervalMs: 500 });
    expect(setLive.mock.calls.length).toBe(calls);
    setLive.mockRejectedValueOnce('bad options');
    await live.setOptions(DEFAULT_LIVE_OPTIONS);
    expect(live.error()).toBe('bad options');
    expect(live.enabled()).toBe(true);
    await live.set(false);
  });

  it('opens files for live tail, from their end or with their history, and turns live on', async () => {
    const { backend, store, live } = await setup();
    const openLive = vi.spyOn(backend, 'openPathsLive');
    const open = vi.spyOn(backend, 'openPaths');
    await live.openForLive([], true);
    expect(openLive).not.toHaveBeenCalled();
    await live.openForLive(['/var/log/new.log'], true);
    expect(openLive).toHaveBeenCalledWith(['/var/log/new.log'], true);
    expect(store.summary()!.sources.some((s) => s.path === '/var/log/new.log' && s.records === 0)).toBe(true);
    expect(live.enabled()).toBe(true);
    await live.set(false);
    await live.openForLive(['/var/log/other.log'], false);
    expect(open).toHaveBeenCalledWith(['/var/log/other.log']);
    expect(live.enabled()).toBe(true);
    await live.set(false);
    openLive.mockRejectedValueOnce('denied');
    await live.openForLive(['/x.log'], true);
    expect(store.error()).toBe('denied');
    expect(live.enabled()).toBe(false);
  });
});
