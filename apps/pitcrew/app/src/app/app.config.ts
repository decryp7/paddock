import { ApplicationConfig, inject, provideAppInitializer, provideBrowserGlobalErrorListeners } from '@angular/core';
import { provideRouter, withComponentInputBinding, withHashLocation } from '@angular/router';
import { routes } from './app.routes';
import { BACKEND, isTauri, type PitcrewBackend } from './core/backend';
import { MockBackend, type MockScenario } from './core/mock-backend';
import { provideDeepLinks } from './core/deep-link';
import { provideNativeFeel } from './core/native-feel';
import { applyWindowChrome } from './core/window-chrome';
import { TauriBackend } from './core/tauri-backend';
import { providePitcrewEcharts } from './shared/charts/echarts-loader';
import { provideIcons } from './shared/icons';

const SCENARIOS: MockScenario[] = ['demo', 'empty', 'unavailable', 'notInstalled', 'mismatch'];

/**
 * The browser build's mock; `?mock=<scenario>&platform=<os>` picks what it shows (development and screenshots).
 * `?mock-down` takes the service down (its controls keep working), `?mock-startfailed` shows launchd refusing it after an update.
 */
function browserBackend(): PitcrewBackend {
  const params = new URLSearchParams(globalThis.location?.search ?? '');
  const scenario = params.get('mock') as MockScenario | null;
  const platform = params.get('platform');
  return new MockBackend({
    scenario: scenario && SCENARIOS.includes(scenario) ? scenario : 'demo',
    latencyMs: 120,
    simulate: params.get('simulate') !== '0',
    serverDown: params.has('mock-down'),
    startFailed: params.has('mock-startfailed'),
    platform: platform === 'macos' || platform === 'windows' || platform === 'linux' ? platform : 'browser',
  });
}

export const appConfig: ApplicationConfig = {
  providers: [
    provideBrowserGlobalErrorListeners(),
    provideRouter(routes, withHashLocation(), withComponentInputBinding()),
    provideIcons(),
    providePitcrewEcharts(),
    provideNativeFeel(),
    provideDeepLinks(),
    // Inside the app the real Tauri backend; in the browser build (development, UI tests) the mock.
    { provide: BACKEND, useFactory: () => (isTauri() ? new TauriBackend() : browserBackend()) },
    provideAppInitializer(async () => {
      const backend = inject(BACKEND);
      if (backend instanceof TauriBackend) await backend.init();
      applyWindowChrome(document.documentElement, backend.platform());
    }),
  ],
};
