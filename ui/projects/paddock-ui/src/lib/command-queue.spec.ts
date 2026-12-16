import { effect, Injector, signal, untracked } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import { CommandQueue } from './command-queue';

/** A backend call that stays unanswered until the test answers it (no timers: the order of events is the test's). */
function fakeBackend() {
  const calls: { args: unknown[]; answer: () => void; fail: (e: unknown) => void }[] = [];
  const send = (...args: unknown[]) =>
    new Promise<void>((resolve, reject) => calls.push({ args, answer: () => resolve(), fail: reject }));
  const call = (i: number) => {
    const c = calls[i];
    if (!c) throw new Error(`the backend was not asked ${i + 1} times`);
    return c;
  };
  return { calls, call, send };
}
/** Lets every continuation that is already due run (promise jobs only; the signal effects are flushed by `TestBed.tick()`). */
const drain = async () => {
  for (let i = 0; i < 5; i++) await Promise.resolve();
};

describe('CommandQueue', () => {
  it('sends one command at a time, in order, and says pending until the last is answered', async () => {
    const q = new CommandQueue();
    const b = fakeBackend();
    expect(q.pending()).toBe(false);
    const first = q.run(() => b.send('a'));
    const second = q.run(() => b.send('b'));
    expect(q.pending()).toBe(true);
    await drain();
    expect(b.calls.map((c) => c.args)).toEqual([['a']]);
    b.call(0).answer();
    await first;
    expect(q.pending()).toBe(true);
    await drain();
    expect(b.calls.map((c) => c.args)).toEqual([['a'], ['b']]);
    b.call(1).answer();
    await second;
    await drain();
    expect(q.pending()).toBe(false);
  });

  it('hands the answer of the command to its caller', async () => {
    const q = new CommandQueue();
    await expect(q.run(async () => 42)).resolves.toBe(42);
  });

  it('surfaces a failure to the caller and in error, and carries on with the next command', async () => {
    const q = new CommandQueue();
    const b = fakeBackend();
    const failing = q.run(() => b.send('a'));
    const next = q.run(() => b.send('b'));
    await drain();
    b.call(0).fail(new Error('engine said no'));
    await expect(failing).rejects.toThrow('engine said no');
    expect(q.error()).toEqual(new Error('engine said no'));
    await drain();
    b.call(1).answer();
    await next;
    await drain();
    expect(q.error()).toBeNull();
    expect(q.pending()).toBe(false);
  });

  it('keeps only the newest value of a setter that has not been sent yet (last command wins)', async () => {
    const q = new CommandQueue();
    const b = fakeBackend();
    const sent: boolean[] = [];
    const apply = (v: boolean) => {
      sent.push(v);
      return b.send(v);
    };
    const setLive = q.setter(apply);
    const one = setLive(true); // goes out at once
    await drain();
    const two = setLive(false); // waits behind it...
    const three = setLive(true); // ...and is replaced by this one
    await drain();
    expect(sent).toEqual([true]);
    b.call(0).answer();
    await one;
    await drain();
    expect(sent).toEqual([true, true]);
    b.call(1).answer();
    await Promise.all([two, three]);
    expect(sent).toEqual([true, true]);
  });

  it('gives a superseded setter the outcome of the command that replaced it', async () => {
    const q = new CommandQueue();
    const b = fakeBackend();
    void q.run(() => b.send('busy')).catch(() => undefined);
    const setValue = q.setter((v: number) => b.send(v));
    const replaced = setValue(1);
    const winner = setValue(2);
    await drain();
    b.call(0).answer();
    await drain();
    b.call(1).fail(new Error('refused'));
    await expect(replaced).rejects.toThrow('refused');
    await expect(winner).rejects.toThrow('refused');
    expect(b.call(1).args).toEqual([2]);
  });

  it('keeps the waiting value of each setter apart, and sends them in order', async () => {
    const q = new CommandQueue();
    const b = fakeBackend();
    const setLive = q.setter((on: boolean) => b.send('live', on));
    const setPoll = q.setter((ms: number) => b.send('poll', ms));
    void q.run(() => b.send('busy'));
    const all = Promise.all([setLive(true), setPoll(1000), setLive(false), setPoll(500)]);
    await drain();
    b.call(0).answer();
    for (let i = 1; i < 3; i++) {
      await drain();
      b.call(i).answer();
    }
    await all;
    expect(b.calls.map((c) => c.args)).toEqual([['busy'], ['live', false], ['poll', 500]]);
  });

  it('runs the function of whenIdle only while no command is pending', async () => {
    const q = new CommandQueue();
    const b = fakeBackend();
    const ran = vi.fn(() => 'ran');
    expect(q.whenIdle(ran)).toBe('ran');
    const cmd = q.run(() => b.send());
    expect(q.whenIdle(ran)).toBeUndefined();
    expect(ran).toHaveBeenCalledTimes(1);
    await drain();
    b.call(0).answer();
    await cmd;
    await drain();
    expect(q.whenIdle(ran)).toBe('ran');
  });

  // The class of user decision 430, in its first instance: Debrief's LiveTail.set(false) awaits set_live(false) while `enabled` is
  // still true, and a rotated file changed the source count in that window, so the effect that keeps new files watched told the engine
  // "on" after the "off". The pattern below is the shared fix; the engine is a fake that answers when the test says so.
  describe('the set_live race', () => {
    function liveTail(inject: Injector) {
      const enabled = signal(true);
      const sources = signal(1);
      const q = new CommandQueue();
      const engine = fakeBackend();
      const told: boolean[] = [];
      const setLive = (on: boolean) => {
        told.push(on);
        return engine.send(on);
      };
      let watched = 1;
      // The effect that keeps new files watched.
      effect(
        () => {
          q.whenIdle(() => {
            const count = sources();
            untracked(() => {
              if (enabled() && count !== watched) {
                watched = count;
                void q.run(() => setLive(true)).catch(() => undefined);
              }
            });
          });
        },
        { injector: inject },
      );
      /** The off command: the engine is told, and `enabled` changes with its answer, inside the same queued command. */
      const turnOff = () =>
        q.run(async () => {
          await setLive(false);
          enabled.set(false);
        });
      return { enabled, sources, q, engine, told, turnOff };
    }

    it('does not tell the engine "on" while the off is unanswered, and not after it either', async () => {
      const t = liveTail(TestBed.inject(Injector));
      TestBed.tick();
      const off = t.turnOff();
      await drain();
      expect(t.told).toEqual([false]);
      t.sources.set(2); // the rotated file appears while the engine has not answered
      TestBed.tick();
      await drain();
      expect(t.told, 'the effect waits for the answer').toEqual([false]);
      t.engine.call(0).answer();
      await off;
      await drain();
      TestBed.tick();
      await drain();
      expect(t.enabled()).toBe(false);
      expect(t.told, 'and when it runs again it sees "off"').toEqual([false]);
      expect(t.q.pending()).toBe(false);
    });

    it('does still keep a new file watched while live is on and nothing is pending', async () => {
      const t = liveTail(TestBed.inject(Injector));
      TestBed.tick();
      t.sources.set(2);
      TestBed.tick();
      await drain();
      expect(t.told).toEqual([true]);
    });
  });
});
