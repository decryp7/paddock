/** jsdom gaps the app relies on. Loaded before every spec (angular.json test.setupFiles). */
import { installLeakDetector, installTestKit } from '@decryp7/paddock-ui/testing';
// Kept, because it differs from the kit's: this stub never reports an entry, the kit's reports a zero-sized one; not shown to matter, so left as it was.
if (!('ResizeObserver' in window)) {
  (window as unknown as { ResizeObserver: unknown }).ResizeObserver = class {
    observe(): void {}
    unobserve(): void {}
    disconnect(): void {}
  };
}

// Kept: the kit does not cover scrollTo.
if (!Element.prototype.scrollTo) {
  Element.prototype.scrollTo = () => undefined;
}

// Fails the test that leaves a live timer, fake timers or a node in the body behind, instead of a later one
// (ui/projects/paddock-ui/testing/src/leaks.ts). Failing mode since the app had no findings (docs/lessons.md, 2026-11-16).
// The kit (jsdom gaps, a clean window between tests, the frame check after each file) comes first, so the detector's afterEach runs before the kit's.
installTestKit();
installLeakDetector({ mode: 'fail' });
