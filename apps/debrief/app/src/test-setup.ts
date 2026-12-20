/** jsdom gaps the app relies on. Loaded before every spec (angular.json test.setupFiles). */
import '@angular/localize/init';
import * as mocks from './app/mock-backends';
import { installBrowserMocks } from './app/core/mock-registry';
import { mockJobsLeftover, resetMockJobs } from './app/jobs/mock-jobs';
import { resetMockNotifications } from './app/notifications/mock-notifications';
import { activity } from './app/core/activity';
import { cancelFocusRetries } from './app/shell/regions';
import { resumeSystemMockClock, stopSystemMockClock } from './app/core/mock/mock-clock';
import { unsettledStartupLoads } from './app/extensions/startup-loads';
import { installLeakDetector, installTestKit, registerInFlight, registerSingleton } from '@decryp7/paddock-ui/testing';
import { settleBootedStartup } from './testing/startup';
import { testEnded, testStarted } from './testing/test-lifetime';

// The app loads the mock backends before bootstrapping in a browser; specs get them at once.
installBrowserMocks(mocks);

// The shared kit first (jsdom gaps, a clean window between tests, one real animation frame after each file, ui testing/src/frames.ts): it registers its
// afterAll before the ones below, so it runs after them; a file's own afterAll that throws skips it for that file.
installTestKit();

// Specs that stand in for Tauri set its window internals; spec files can share a window, so a leftover stub would make
// the next spec believe it runs inside Tauri. Every spec starts and ends in a plain browser.
const dropTauriStub = () => delete (window as unknown as Record<string, unknown>)['__TAURI_INTERNALS__'];
beforeEach(dropTauriStub);
afterEach(dropTauriStub);

// A timed-out test's body keeps running after Vitest moves on; helpers such as `settle()` stop once their test has ended
// instead of acting on the next test's TestBed (testing/test-lifetime.ts).
beforeEach(testStarted);
afterEach(testEnded);

// A test that booted the app's lazy registrations waits for their chunks before TestBed tears the module down (testing/startup.ts).
afterEach(settleBootedStartup);
// ... and a load started after the last test's hook, before the file's environment is torn down.
afterAll(settleBootedStartup);

// The mock jobs service and notification centre are page-wide singletons, and spec files share the page (the Angular
// builder runs Vitest with `isolate: false`). A job one test left running held its kind's slot (one import at a time)
// for whatever spec the worker ran next, so a profile save there never re-imported. The leak detector resets both before
// every test and names a test that left jobs running; the start-up load record is read the same way (testing/startup.ts).
registerSingleton({ name: 'mock jobs', leftover: mockJobsLeftover, reset: resetMockJobs });
registerSingleton({ name: 'mock notifications', leftover: () => null, reset: resetMockNotifications });
registerInFlight({ name: 'start-up loads', pending: unsettledStartupLoads });
// The page-wide activity runtime ends its current task with a zero-delay timer; end it now so none outlives its test.
beforeEach(resumeSystemMockClock);
afterEach((ctx) => {
  activity.endTaskNow();
  stopSystemMockClock((ctx.task as { fullName?: string }).fullName ?? ctx.task.name);
  cancelFocusRetries();
});
installLeakDetector({ mode: 'fail' });

// The page is shared the same way: elements a spec left in the body (a dock with an active tab, an overlay) were read by
// the next spec (the error logger records the active view's title). TestBed has removed its fixtures by now; every test
// starts with an empty body.
beforeEach(() => document.body.replaceChildren());

class ResizeObserverStub {
  constructor(private readonly cb: ResizeObserverCallback) {}
  observe(target: Element): void {
    // Report a (zero-sized) entry so libraries that read `entry.target` (dockview) keep working.
    this.cb([{ target, contentRect: target.getBoundingClientRect() } as ResizeObserverEntry], this as unknown as ResizeObserver);
  }
  unobserve(): void {}
  disconnect(): void {}
}

if (!('ResizeObserver' in globalThis)) {
  (globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = ResizeObserverStub;
}

if (!window.matchMedia) {
  window.matchMedia = (query: string) =>
    ({
      matches: false,
      media: query,
      onchange: null,
      addEventListener: () => undefined,
      removeEventListener: () => undefined,
      addListener: () => undefined,
      removeListener: () => undefined,
      dispatchEvent: () => false,
    }) as MediaQueryList;
}

if (!Element.prototype.setPointerCapture) {
  Element.prototype.setPointerCapture = () => undefined;
  Element.prototype.releasePointerCapture = () => undefined;
}

if (!('PointerEvent' in globalThis)) {
  class PointerEventPolyfill extends MouseEvent {
    readonly pointerId: number;
    constructor(type: string, init: PointerEventInit = {}) {
      super(type, init);
      this.pointerId = init.pointerId ?? 1;
    }
  }
  (globalThis as unknown as { PointerEvent: unknown }).PointerEvent = PointerEventPolyfill;
}
