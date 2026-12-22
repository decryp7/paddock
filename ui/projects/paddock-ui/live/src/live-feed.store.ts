import { computed, inject } from '@angular/core';
import { patchState, signalStoreFeature, withComputed, withHooks, withMethods, withState } from '@ngrx/signals';
import { errorMessage, withRequestStatus } from '@decryp7/paddock-ui/shell/store';
import { foldFrame, initialFolded, parseFrame, type FoldOutcome, type FrameSource, type LiveFrame, type LiveLink } from './fold';
import { LIVE_TRANSPORT, type Unlisten } from './live-transport';

/** What a feed needs to fold: its channel, the state before the first snapshot, and the fold of one delta. */
export interface LiveFeedConfig<S, D> {
  /** The feed's name (`paddock_live::Channel`), registered in Rust with `paddock_live::tauri::register`. */
  readonly channel: string;
  /** What the window shows before the first snapshot. */
  readonly empty: S;
  /** Folds one delta into the state, returning the new state (pure; the same fold as Rust's `LiveState::apply`). */
  readonly apply: (state: S, delta: D) => S;
}

/** The state slice the feature adds. */
export interface LiveFeedState<S> {
  /** The folded state. */
  live: S;
  /** The sequence number the folded state stands for. */
  liveSeq: number;
  /** The link as Rust reports it. */
  liveLink: LiveLink;
}

/**
 * The SignalStore feature of a pushed feed (plan X29): the window holds what Rust pushes, folded with `apply`, and never asks
 * for it again except to repair itself.
 *
 * - `connectLive()` listens first, then fetches the snapshot, so nothing between is lost; the request status (rule 30) says
 *   where that first load is (`idle | loading | loaded | { error }`, `isLoading`, `requestError`). When it fails, the feed
 *   asks again on its own with the shared backoff (ADR 0058), and `resyncLive()` is the Retry that asks now.
 * - Frames fold in order. A delta that skips numbers (`gap`) triggers one `resyncLive()`; a duplicate or an older fetched
 *   snapshot is ignored; a pushed snapshot (Rust reseeded) replaces the state.
 * - `live` is the state, `liveSeq` its number, `liveLink` the connection to the source, with `liveConnected` and `liveStale`
 *   (anything but connected: show the last known state as stale, never as current).
 * - `disconnectLive()` and the store's destruction stop listening and asking, also while the listen itself still runs: a frame
 *   that arrives after them is dropped.
 *
 * Reads of signals happen before the first `await` (rule 29). Provide the store per window; the transport comes from
 * `LIVE_TRANSPORT`.
 */
export function withLiveFeed<S extends object, D>(config: LiveFeedConfig<S, D>) {
  const start = initialFolded(config.empty);
  return signalStoreFeature(
    withState<LiveFeedState<S>>({ live: start.state, liveSeq: start.seq, liveLink: start.link }),
    // A failed listen or snapshot retries itself; a pushed snapshot ends the error at once (ADR 0058).
    withRequestStatus({ retry: true }),
    withComputed(({ liveLink }) => ({
      /** The link is up and the state is live. */
      liveConnected: computed(() => liveLink().state === 'connected'),
      /** The state shown is the last known one: connecting, reconnecting, down or stopped. */
      liveStale: computed(() => liveLink().state !== 'connected'),
    })),
    withMethods((store, transport = inject(LIVE_TRANSPORT)) => {
      let unlisten: Unlisten | null = null;
      /** `connectLive` was called and `disconnectLive` was not: a read makes sure the window listens. */
      let wanted = false;
      /** The listen that runs or has succeeded; null before one, after a failed one and after a disconnect. */
      let listening: Promise<void> | null = null;
      /** The load that runs, or the last one. */
      let loading: Promise<void> = Promise.resolve();
      /** Counts disconnects, so a listen that finishes after one is undone and its frames are dropped. */
      let generation = 0;

      const take = (frame: LiveFrame<S, D>, source: FrameSource): FoldOutcome => {
        const cur = { state: store.live(), seq: store.liveSeq(), link: store.liveLink() };
        const { folded, outcome } = foldFrame(cur, frame, config.apply, source);
        if (outcome === 'applied') patchState(store, { live: folded.state, liveSeq: folded.seq, liveLink: folded.link });
        return outcome;
      };

      const onPayload = (payload: unknown): void => {
        const frame = parseFrame<S, D>(payload);
        if (!frame) return;
        const outcome = take(frame, 'event');
        if (frame.kind === 'snapshot') reads.received();
        else if (store.requestError() !== null) reads.event();
        else if (outcome === 'gap') void resyncLive();
      };

      /** Listens, once however many reads ask. */
      const listenOnce = (): Promise<void> => {
        const mine = generation;
        // A frame can arrive before the listen answers, so also after a disconnect that could not stop it yet: dropped.
        const guarded = (payload: unknown): void => {
          if (mine === generation) onPayload(payload);
        };
        listening ??= transport.listen(config.channel, guarded).then(
          (stop) => {
            if (mine === generation) unlisten = stop;
            else stop();
          },
          (e: unknown) => {
            if (mine === generation) listening = null;
            throw new Error(errorMessage(e, 'The live feed could not be listened to'));
          },
        );
        return listening;
      };

      // Both steps only read, so repeating them is safe: a failed listen left no listener, and `live_snapshot` is a query.
      const reads = store._reads.define({
        read: async () => {
          const mine = generation;
          if (wanted && !unlisten) await listenOnce();
          if (mine !== generation) throw new Error('The live feed was disconnected');
          const frame = parseFrame<S, D>(await transport.snapshot(config.channel));
          if (frame?.kind !== 'snapshot') throw new Error('The live feed answered with something that is not a snapshot');
          return frame;
        },
        apply: (frame: LiveFrame<S, D>) => void take(frame, 'fetched'),
        message: (e) => errorMessage(e, 'The live feed did not answer'),
      });

      const load = (): Promise<void> => (loading = reads.load().then(() => undefined));

      /** Loads now; calls during a load share it. */
      const resyncLive = (): Promise<void> => (store.isLoading() ? loading : load());

      return {
        /** Starts listening and loads the first snapshot (idempotent; a second call returns the first). */
        connectLive(): Promise<void> {
          if (wanted) return unlisten ? loading : resyncLive();
          wanted = true;
          return load();
        },
        /** Asks Rust for the whole state now (a window that doubts its state, or Retry after an error). */
        resyncLive,
        /** Stops listening, and a load or retry that is still going; the last state stays. */
        disconnectLive(): void {
          generation += 1;
          wanted = false;
          unlisten?.();
          unlisten = null;
          listening = null;
          reads.stop();
        },
      };
    }),
    withHooks({
      onDestroy(store) {
        store.disconnectLive();
      },
    }),
  );
}
