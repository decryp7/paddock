/** jsdom gaps the app relies on. Loaded before every spec (angular.json test.setupFiles). */
import { installLeakDetector, installTestKit } from '@decryp7/paddock-ui/testing';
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

if (!('ResizeObserver' in window)) {
  (window as unknown as { ResizeObserver: unknown }).ResizeObserver = class {
    observe(): void {}
    unobserve(): void {}
    disconnect(): void {}
  };
}

if (!Element.prototype.scrollTo) {
  Element.prototype.scrollTo = () => undefined;
}

// Fails the test that leaves a live timer, fake timers or a node in the body behind, instead of a later one
// (ui/projects/paddock-ui/testing/src/leaks.ts). Failing mode since the app had no findings (docs/lessons.md, 2026-11-16).
// The kit (jsdom gaps, a clean window between tests, the frame check after each file) comes first, so the detector's afterEach runs before the kit's.
installTestKit();
installLeakDetector({ mode: 'fail' });
