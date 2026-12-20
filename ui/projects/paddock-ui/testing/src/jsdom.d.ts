/**
 * The part of jsdom the frame controls use. jsdom ships no types and `@types/jsdom` is not a dependency, so the module is declared here, for
 * `frames.spec.ts` only (a literal import: a computed one widens the planner's graph to everything).
 */
declare module 'jsdom' {
  interface JsdomWindow {
    readonly requestAnimationFrame: (cb: () => void) => number;
    readonly cancelAnimationFrame: (handle: number) => void;
    close(): void;
  }
  export class JSDOM {
    constructor(html: string, options: { pretendToBeVisual: boolean });
    readonly window: JsdomWindow;
  }
}
