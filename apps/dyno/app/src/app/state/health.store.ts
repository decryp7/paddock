import { inject } from '@angular/core';
import { patchState, signalStore, withMethods, withState } from '@ngrx/signals';
import type { CommandError, HealthReport, ReadVia, StartupEntry, StartupFilter, WeeklyReport } from '../core/api.types';
import { BACKEND } from '../core/backend';
import { toCommandError } from '../core/command-error';

interface HealthState {
  report: HealthReport | null;
  reportError: CommandError | null;
  /** Last week's report, for the score trend. */
  weekly: WeeklyReport | null;
  startup: StartupEntry[];
  /** Every entry before the filter, and how many are the OS's and how many signed (the toggles show them). */
  startupCounts: { total: number; os: number; signed: number };
  startupLoaded: boolean;
  /** What the startup list could not read; the list is partial while this is not empty. */
  startupUnavailable: string[];
  /** Who read the login items and background tasks (macOS). */
  startupBtmVia: ReadVia;
  /** False when the system's reader gives no publishers: the "Hide signed apps" filter is disabled. */
  startupSignerRead: boolean;
  /** What the list covers and does not (Windows), shown under it. */
  startupCoverage: string | null;
  startupError: CommandError | null;
}

const initial: HealthState = {
  report: null,
  reportError: null,
  weekly: null,
  startup: [],
  startupCounts: { total: 0, os: 0, signed: 0 },
  startupLoaded: false,
  startupUnavailable: [],
  startupBtmVia: 'local',
  startupSignerRead: true,
  startupCoverage: null,
  startupError: null,
};

/**
 * Reads of one thing where only the newest answer counts: `read` asks `isNewest()` before it keeps its answer, so an older one that arrives last
 * changes nothing. Every call ends when the newest read has ended, not before (an answer is still on its way) and not later (an overtaken read that
 * never answers holds nobody up).
 */
function newestRead(): (read: (isNewest: () => boolean) => Promise<void>) => Promise<void> {
  let latest = 0;
  let waiting: (() => void)[] = [];
  return (read) =>
    new Promise<void>((end) => {
      const ticket = ++latest;
      const isNewest = () => ticket === latest;
      waiting.push(end);
      void read(isNewest).finally(() => {
        if (!isNewest()) return;
        const all = waiting;
        waiting = [];
        for (const go of all) go();
      });
    });
}

/** The health score with its reasons, and the startup manager. */
export const HealthStore = signalStore(
  { providedIn: 'root' },
  withState(initial),
  withMethods((store, backend = inject(BACKEND)) => {
    const readReport = newestRead();
    const readStartup = newestRead();
    return {
      /** Loads the score. Never rejects; ends when the newest read has answered or failed. */
      loadReport: (): Promise<void> => readReport(async (isNewest) => {
        patchState(store, { reportError: null });
        try {
          const [report, weekly] = await Promise.all([backend.health(), backend.weeklyReport(0).catch(() => null)]);
          if (isNewest()) patchState(store, { report, weekly });
        } catch (e) {
          if (isNewest()) patchState(store, { reportError: toCommandError(e) });
        }
      }),
      /** Loads the startup list with the engine's filter applied (`hideOs`, `hideSigned`) and the counts. Never rejects; ends when the newest read has answered or failed. */
      loadStartup: (filter: StartupFilter = { hideOs: false, hideSigned: false }): Promise<void> => readStartup(async (isNewest) => {
        patchState(store, { startupError: null });
        try {
          const o = await backend.startupOverview(filter);
          if (isNewest()) patchState(store, { startup: o.entries, startupCounts: { total: o.total, os: o.osCount, signed: o.signedCount }, startupLoaded: true, startupUnavailable: o.unavailable, startupBtmVia: o.btmVia, startupSignerRead: o.signerRead, startupCoverage: o.coverage });
        } catch (e) {
          if (isNewest()) patchState(store, { startupError: toCommandError(e) });
        }
      }),
    };
  }),
);
