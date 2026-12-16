import { computed, signal, type Signal } from '@angular/core';

/**
 * The commands one backend resource takes (user decision 430). Make one per resource (`readonly live = new CommandQueue()`) and
 * send every command that changes that resource through it. It sends **one command at a time, in order**, and says `pending` from
 * the moment a command is queued until the last one is answered.
 *
 * Why: an `effect()` or a draw that reacts to a state while a command it sent is still waiting for the answer makes the result
 * depend on timing. Debrief's `LiveTail.set(false)` awaited `set_live(false)` while `enabled()` was still true; a rotated file
 * changed the source count meanwhile, and the effect that keeps new files watched told the engine "on" after the "off". Keep the
 * state a command changes inside the command (`enabled.set(on)` after the `await`, in the same function you pass to `run`): `pending`
 * ends after that function, so an effect that waits on `pending` sees the answer's state, never the middle.
 *
 * - `run(command)`: every command is sent, in order. Use it for commands that do different things.
 * - `setter(apply)`: for a setter ("live on", "polling every 2 s"). A value that has not been sent yet is replaced by a newer one, so
 *   after a burst the engine gets the first and the last, not all of them (last command wins). The caller of a replaced value gets
 *   the outcome of the command that replaced it.
 * - `whenIdle(fn)`: for an effect. It runs `fn` only when nothing is pending, and reads `pending` for the effect, so the effect runs
 *   again after the answer and reads the new state. Signals `fn` reads while a command is pending are not read at all.
 *
 * A failure is never swallowed: the promise of the command rejects, `error` holds the latest failure until a command succeeds, and
 * the next command still goes out. The lint rule `paddock/effect-pending-command` flags an effect that reads a signal a command of its
 * class sets and calls the backend, without one of these.
 */
export class CommandQueue {
  private tail: Promise<void> = Promise.resolve();
  private readonly outstanding = signal(0);
  private readonly failure = signal<unknown>(null);

  /** True from the moment a command is queued until the last queued command is answered (or failed). */
  readonly pending: Signal<boolean> = computed(() => this.outstanding() > 0);
  /** The failure of the latest command that failed, `null` once a later command succeeded. */
  readonly error: Signal<unknown> = this.failure.asReadonly();

  /**
   * Sends `command` after every earlier one is answered. Resolves with its answer, rejects with its failure; the queue goes on
   * either way.
   */
  run<R>(command: () => R | Promise<R>): Promise<R> {
    this.outstanding.update((n) => n + 1);
    const result = this.tail.then(command);
    this.tail = result.then(
      () => {
        this.failure.set(null);
        this.outstanding.update((n) => n - 1);
      },
      (e: unknown) => {
        this.failure.set(e);
        this.outstanding.update((n) => n - 1);
      },
    );
    return result;
  }

  /**
   * A setter on this queue ("live on", "poll every 2 s"): returns `set(value)`, which sends `apply(value)` when its turn comes. While a
   * value has not been sent yet, a later `set` replaces it (last command wins), and the callers of both get the outcome of the one
   * command that was sent. Each setter keeps its own waiting value; all of them take their turn in this queue.
   */
  setter<V>(apply: (value: V) => void | Promise<void>): (value: V) => Promise<void> {
    let waiting: { value: V; done: Promise<void> } | null = null;
    return (value) => {
      if (waiting) {
        waiting.value = value;
        return waiting.done;
      }
      const slot = { value, done: Promise.resolve() };
      waiting = slot;
      slot.done = this.run(async () => {
        waiting = null;
        await apply(slot.value);
      });
      return slot.done;
    };
  }

  /** Runs `fn` and returns its result when no command is pending; otherwise returns `undefined`. Reads `pending` (tracked in an effect). */
  whenIdle<R>(fn: () => R): R | undefined {
    return this.pending() ? undefined : fn();
  }
}
