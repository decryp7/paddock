import type { EnvironmentProviders, Provider } from '@angular/core';
import type { ComponentFixture } from '@angular/core/testing';
import { provideRouter, withComponentInputBinding, type Routes } from '@angular/router';
import { PD_ECHARTS, fakeEchartsLoader } from '@decryp7/paddock-ui/chart';
import { FakeECharts } from '@decryp7/paddock-ui/testing';
import { BACKEND } from '../app/core/backend';
import { MockBackend, type MockOptions } from '../app/core/mock-backend';
import { provideIcons } from '../app/shared/icons';

/** Fixed "now" for deterministic mock data (22 Oct 2026, 12:00 local). */
export const NOW = new Date(2026, 9, 22, 12, 0, 0).getTime();

/** A mock backend with zero latency and a fixed clock. */
export function makeMock(options: MockOptions = {}): MockBackend {
  return new MockBackend({ now: () => NOW, ...options });
}

/** ECharts stand-in for specs: every chart `pd-chart` creates is recorded in `fake.instances`, and no ECharts is loaded. */
export function fakeCharts(): { fake: FakeECharts; provider: Provider } {
  const fake = new FakeECharts();
  return { fake, provider: { provide: PD_ECHARTS, useValue: fakeEchartsLoader(fake.init) } };
}

/** Providers for a component test: the given backend, icons, a router and a chart loader that never loads ECharts. */
export function appProviders(backend: MockBackend, routes: Routes = []): (Provider | EnvironmentProviders)[] {
  return [
    { provide: BACKEND, useValue: backend },
    fakeCharts().provider,
    provideIcons(),
    provideRouter(routes, withComponentInputBinding()),
  ];
}

/** Lets pending promises and zero-delay timers run. */
export function flush(ms = 0): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

/** Runs change detection and waits for the mock's async work until the view stops changing. */
export async function settle(fixture: ComponentFixture<unknown>, rounds = 4): Promise<void> {
  for (let i = 0; i < rounds; i++) {
    fixture.detectChanges();
    await fixture.whenStable();
    await flush();
  }
  fixture.detectChanges();
}

/**
 * Runs settle rounds until `ready` holds, then stops (rule 49: wait on the condition, not on a count of turns). Bounded: after
 * `maxRounds` it throws with `what`, so a view that never gets there fails instead of passing on whatever was drawn.
 */
export async function settleUntil(
  fixture: ComponentFixture<unknown>,
  ready: () => boolean,
  what: string,
  maxRounds = 20,
): Promise<void> {
  for (let i = 0; i < maxRounds; i++) {
    fixture.detectChanges();
    if (ready()) return;
    await fixture.whenStable();
    await flush();
  }
  fixture.detectChanges();
  if (!ready()) throw new Error(`the view did not get to "${what}" within ${maxRounds} settle rounds`);
}

/** The trimmed text of an element. */
export function text(el: Element | null | undefined): string {
  return (el?.textContent ?? '').replace(/\s+/g, ' ').trim();
}

/** Finds a button (or any element) by its visible text. */
export function byText<T extends Element = HTMLElement>(root: ParentNode, selector: string, content: string | RegExp): T | null {
  for (const el of Array.from(root.querySelectorAll<T>(selector))) {
    const t = text(el);
    if (typeof content === 'string' ? t.includes(content) : content.test(t)) return el;
  }
  return null;
}

/** Sets an input's value and fires the events a user would. */
export function type(input: HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement, value: string, event = 'input'): void {
  input.value = value;
  input.dispatchEvent(new Event(event, { bubbles: true }));
}
