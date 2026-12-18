import assert from 'node:assert/strict';
import { spawn, spawnSync, type ChildProcess, type StdioOptions } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, test } from 'node:test';
import { HANG_GUARD_MS, httpGet } from '../../../../scripts/test-kit.mjs';
import { killGroup, reraisedAs, startServers, ServerNotReady } from './server-ready.ts';

const here = import.meta.dirname;
const node = (code: string) => `${JSON.stringify(process.execPath)} -e ${JSON.stringify(code)}`;
const freePort = async (): Promise<number> =>
  new Promise((resolve) => {
    const s = createServer().listen(0, () => {
      const { port } = s.address() as { port: number };
      s.close(() => resolve(port));
    });
  });
const quiet = { log: () => undefined };
/** Polls `condition` every 25 ms until it holds; fails naming `what` only after the shared hang guard (user decision 711: one value
 * for every wait, `scripts/test-kit.mjs`, the same as Rust's `paddock_testkit::HANG_GUARD`; a slow or stalled host passes). */
async function until(condition: () => boolean, what: string): Promise<void> {
  const deadline = Date.now() + HANG_GUARD_MS;
  while (!condition()) {
    assert.ok(Date.now() < deadline, `timed out after ${HANG_GUARD_MS} ms waiting for ${what}`);
    // conformance: hang-guard — the shared bound (the deadline above) on a condition that other processes make true
    await new Promise((r) => setTimeout(r, 25));
  }
}

/** A process's identity: pid plus start time (rule 53), so a reused pid is not mistaken for the original. */
interface Proc {
  readonly pid: number;
  readonly started: string;
}
/** One column of `ps` for `pid`: '' when no such process (ps exits 1 with no output); a failed `ps` throws, never reads as "gone". */
function psOf(pid: number, column: string): string {
  const r = spawnSync('ps', ['-o', `${column}=`, '-p', String(pid)], { encoding: 'utf8' });
  const out = (r.stdout ?? '').trim();
  if (r.error || (r.status !== 0 && !(r.status === 1 && out === ''))) throw new Error(`ps -o ${column} -p ${pid} failed: ${r.error?.message ?? `exit ${r.status}`} ${String(r.stderr ?? '').trim()}`);
  return out;
}
const startOf = (pid: number): string => psOf(pid, 'lstart');
const identify = (pid: number): Proc => {
  const started = startOf(pid);
  assert.ok(started, `process ${pid} is running`);
  return { pid, started };
};
// A killed process whose parent does not reap it (an orphan under a container's PID 1 without an init, as in CI run 8256) stays a
// zombie: it still has a start time but runs nothing, so it counts as ended.
// macOS shows a process that is still exiting with stat E (ps(1), "trying to exit"); it runs nothing either.
const zombie = (pid: number): boolean => /^[ZE]/.test(psOf(pid, 'stat'));
const alive = (p: Proc) => startOf(p.pid) === p.started && !zombie(p.pid);
/** Waits until none of `procs` runs. One sample decides: a second look could read a process in its exit as running again (local
 * run, "the leader exits: processes still running" after the wait had ended). */
async function allGone(procs: readonly Proc[], what: string): Promise<void> {
  let left: Proc[] = [];
  await until(() => (left = procs.filter(alive)).length === 0, `${what}: the processes to end`).catch(() => undefined);
  assert.deepEqual(left, [], `${what}: processes still running`);
}
/** Tells a leader written to exit on SIGUSR2 to exit, after checking it is still the process identified (rule 53). */
function endLeader(leader: Proc): void {
  assert.ok(alive(leader), `the leader ${leader.pid} still runs before it is told to exit`);
  process.kill(leader.pid, 'SIGUSR2');
}
/** Every parent process a test spawns; ended after the file so that a failed test cannot leave one that holds the run open (ER-51). */
const parents = new Set<ChildProcess>();
function spawnParent(script: string, stdio: StdioOptions = 'ignore'): ChildProcess {
  const child = spawn(process.execPath, ['--disable-warning=MODULE_TYPELESS_PACKAGE_JSON', script], { stdio });
  parents.add(child);
  child.once('exit', () => parents.delete(child));
  return child;
}
after(() => {
  for (const child of parents) {
    console.log(`after: ending parent ${child.pid} that a failed test left (SIGTERM; its handler ends its servers)`);
    child.kill('SIGTERM');
  }
});

/** The child's statement that writes its pid and its grandchild's `g` to `file`, whole: a temporary name, then a rename, so a reader
 * never sees the file between its creation and its write (an empty read became pid 0 and failed `identify`, 1 in 5 local runs). */
const writePids = (file: string) =>
  `require('fs').writeFileSync(${JSON.stringify(`${file}.tmp`)},process.pid+' '+g.pid);require('fs').renameSync(${JSON.stringify(`${file}.tmp`)},${JSON.stringify(file)})`;
/** A server that never answers: a node process with a grandchild; both pids go to `file`. */
const treeServer = (file: string) =>
  node(
    `const g=require('child_process').spawn(process.execPath,['-e','setInterval(()=>{},1000)'],{stdio:'ignore'});` +
      `${writePids(file)};setInterval(()=>{},1000)`,
  );
async function treeOf(file: string): Promise<Proc[]> {
  await until(() => existsSync(file), `${file}`);
  const text = readFileSync(file, 'utf8');
  assert.match(text, /^\d+ \d+$/, `${file} names two pids`);
  const [a, b] = text.split(' ').map(Number) as [number, number];
  return [identify(a), identify(b)];
}
const scratch = () => mkdtempSync(join(tmpdir(), 'paddock-server-ready-'));

test('positive control: a command that exits at once fails fast with one ::error:: line (URL, probe, exit status, stderr tail, next step)', async () => {
  const port = await freePort();
  await assert.rejects(
    startServers([{ command: node(`console.error('EADDRINUSE: address already in use'); process.exit(3)`), url: `http://localhost:${port}`, timeoutMs: 30_000, reuseExisting: false }], quiet),
    (e: unknown) => {
      assert.ok(e instanceof ServerNotReady);
      const m = e.message;
      assert.match(m, /^::error::/);
      assert.equal(m.split('\n').length, 1, 'one line');
      assert.ok(m.includes(`http://localhost:${port}`), m);
      assert.match(m, /exit status 3/);
      assert.match(m, /stderr tail: EADDRINUSE: address already in use/);
      assert.match(m, /last probe GET http:\/\/localhost:\d+: (127\.0\.0\.1|::1) connection refused/);
      assert.match(m, /Next step: .*port already in use/);
      // It failed at the exit, not at its 30 s limit: the line says how the command ended, never "did not answer within". The
      // path decides this, not a clock: a stalled runner (CI run 10845, load 91) took 11.96 s and the old "< 10 s" check failed it.
      assert.doesNotMatch(m, /did not answer within/, m);
      return true;
    },
  );
});

test('positive control: a server that never answers fails at its timeout, naming URL and probe, and its whole tree is killed', { skip: process.platform === 'win32' && 'POSIX process groups and ps; Windows kills by taskkill (see the injected-platform test)' }, async () => {
  const dir = scratch();
  const file = join(dir, 'pids');
  const port = await freePort();

  const pending = startServers([{ command: treeServer(file), url: `http://localhost:${port}`, timeoutMs: 1500, reuseExisting: false }], quiet);
  const failure = assert.rejects(pending, /^Error: ::error::e2e server http:\/\/localhost:\d+ did not answer within 1\.5 s \(probed GET http:\/\/localhost:\d+ \d+ times; last: (127\.0\.0\.1|::1) connection refused/);
  const tree = await treeOf(file);
  // The message names the 1.5 s limit it ended at (matched above); how long the run took is not judged.
  await failure;
  await allGone(tree, 'after the timeout');
  rmSync(dir, { recursive: true, force: true });
});

test('a server that answers is ready, its start-up output is logged, and stop ends the process and its grandchild', { skip: process.platform === 'win32' && 'POSIX process groups and ps; Windows kills by taskkill (see the injected-platform test)' }, async () => {
  const dir = scratch();
  const file = join(dir, 'pids');
  const port = await freePort();
  const lines: string[] = [];
  const code =
    `const g=require('child_process').spawn(process.execPath,['-e','setInterval(()=>{},1000)'],{stdio:'ignore'});` +
    `${writePids(file)};` +
    `require('http').createServer((q,r)=>r.end('ok')).listen(${port}, () => console.log('listening'))`;
  const running = await startServers([{ command: node(code), url: `http://localhost:${port}`, timeoutMs: 20_000, reuseExisting: false }], { log: (l) => lines.push(l) });
  const tree = await treeOf(file);
  assert.equal((await httpGet(`http://localhost:${port}`)).status, 200);
  assert.ok(lines.some((l) => l.includes('listening')), lines.join('|'));
  await running.stop();
  await allGone(tree, 'after stop');
  await assert.rejects(fetch(`http://localhost:${port}`));
  rmSync(dir, { recursive: true, force: true });
});

test('a server already on the port is refused unless reuse is on', async () => {
  const s = createServer((q, r) => r.end('stale')).listen(0);
  await new Promise((r) => s.once('listening', r));
  const { port } = s.address() as { port: number };
  try {
    await assert.rejects(startServers([{ command: node(`setInterval(() => {}, 1000)`), url: `http://localhost:${port}`, timeoutMs: 5000, reuseExisting: false }], quiet), /::error::.*something already answers there/);
    const reused = await startServers([{ command: node(`process.exit(9)`), url: `http://localhost:${port}`, timeoutMs: 5000, reuseExisting: true }], quiet);
    await reused.stop();
  } finally {
    s.close();
  }
});

test('stderr stays in the log after the server is ready, and a server that ends during the run prints one ::error:: line', async () => {
  const port = await freePort();
  const lines: string[] = [];
  const code = `require('http').createServer((q,r)=>r.end('ok')).listen(${port}, () => setTimeout(() => { console.error('late warning'); setTimeout(() => process.exit(7), 100) }, 300))`;
  const running = await startServers([{ command: node(code), url: `http://localhost:${port}`, timeoutMs: 20_000, reuseExisting: false }], { log: (l) => lines.push(l) });
  await until(() => lines.some((l) => l.startsWith('::error::')), 'the ::error:: line');
  await running.stop();
  assert.ok(lines.some((l) => l.includes('[e2e server err] late warning')), lines.join('\n'));
  const errors = lines.filter((l) => l.startsWith('::error::'));
  assert.equal(errors.length, 1, lines.join('\n'));
  assert.match(errors[0]!, /ended during the run \(exit status 7\).*stderr tail: late warning/);
});

test('stop signals the group even when the leader has already exited: its orphaned child is killed too', { skip: process.platform === 'win32' && 'POSIX process groups and ps; Windows kills by taskkill (see the injected-platform test)' }, async () => {
  const dir = scratch();
  const file = join(dir, 'pids');
  const port = await freePort();
  // The leader starts a child, becomes ready, then exits; the child (same group) keeps running.
  const code =
    `process.on('SIGUSR2',()=>process.exit(0));` +
    `const g=require('child_process').spawn(process.execPath,['-e','setInterval(()=>{},1000)'],{stdio:'ignore'});` +
    `${writePids(file)};` +
    `const s=require('http').createServer((q,r)=>r.end('ok')).listen(${port})`;
  const running = await startServers([{ command: node(code), url: `http://localhost:${port}`, timeoutMs: 20_000, reuseExisting: false }], quiet);
  const [leader, orphan] = await treeOf(file);
  endLeader(leader!);
  await allGone([leader!], 'the leader exits');
  assert.ok(alive(orphan!), 'the orphan outlives its leader');
  await running.stop();
  await allGone([orphan!], 'after stop');
  rmSync(dir, { recursive: true, force: true });
});

test('the command runs in baseDir, and a relative cwd resolves against it', async () => {
  const dir = scratch();
  const port = await freePort();
  const code = `require('fs').writeFileSync('cwd.txt', process.cwd()); require('http').createServer((q,r)=>r.end('ok')).listen(${port})`;
  const sub = join(dir, 'sub');
  mkdirSync(sub);
  const running = await startServers([{ command: node(code), url: `http://localhost:${port}`, timeoutMs: 20_000, reuseExisting: false, cwd: 'sub' }], { ...quiet, baseDir: dir });
  await running.stop();
  assert.equal(readFileSync(join(sub, 'cwd.txt'), 'utf8'), realpathSync(sub));
  rmSync(dir, { recursive: true, force: true });
});

test('a process that is interrupted while the servers start leaves none running (SIGTERM, SIGINT and SIGHUP), the whole tree', { skip: process.platform === 'win32' && 'POSIX process groups and ps; Windows kills by taskkill (see the injected-platform test)' }, async () => {
  for (const signal of ['SIGTERM', 'SIGINT', 'SIGHUP'] as const) {
    const dir = scratch();
    const file = join(dir, 'pids');
    const port = await freePort();
    const parent = join(dir, 'parent.ts');
    writeFileSync(
      parent,
      `import { startServers } from ${JSON.stringify(join(here, 'server-ready.ts'))};\n` +
        `await startServers([{ command: ${JSON.stringify(treeServer(file))}, url: 'http://localhost:${port}', timeoutMs: 60000, reuseExisting: false }], { log: () => undefined });\n`,
    );
    const child = spawnParent(parent);
    const ended = new Promise<string | null>((r) => child.once('exit', (_c, s) => r(s)));
    const tree = await treeOf(file);
    child.kill(signal);
    assert.equal(await ended, signal, 'the signal still ends the parent');
    await allGone(tree, `after ${signal} to the parent`);
    rmSync(dir, { recursive: true, force: true });
  }
});

test('a process that exits normally while its server still runs leaves none running (the exit handler)', { skip: process.platform === 'win32' && 'POSIX process groups and ps; Windows kills by taskkill (see the injected-platform test)' }, async () => {
  const dir = scratch();
  const file = join(dir, 'pids');
  const port = await freePort();
  const parent = join(dir, 'parent.ts');
  writeFileSync(
    parent,
    `import { startServers } from ${JSON.stringify(join(here, 'server-ready.ts'))};\n` +
      `import { createServer } from 'node:http';\n` +
      `const ok = createServer((q, r) => r.end('ok'));\n` +
      `const cmd = ${JSON.stringify(
        node(
          `const g=require('child_process').spawn(process.execPath,['-e','setInterval(()=>{},1000)'],{stdio:'ignore'});` +
            `${writePids(file)};require('http').createServer((q,r)=>r.end('ok')).listen(${port})`,
        ),
      )};\n` +
      `await startServers([{ command: cmd, url: 'http://localhost:${port}', timeoutMs: 20000, reuseExisting: false }], { log: () => undefined });\n` +
      // It exits when the test says so, after the test has identified the tree: exiting at once let the handler end the tree before
      // the test looked, and `identify` failed on a process already gone (1 in 5 local runs).
      `process.stdin.once('data', () => { ok.close(); process.exit(0); });\n`,
  );
  const child = spawnParent(parent, ['pipe', 'ignore', 'ignore']);
  const exited = new Promise((r) => child.once('exit', r));
  const tree = await treeOf(file);
  child.stdin!.end('go\n');
  await exited;
  await allGone(tree, 'after the parent exited');
  rmSync(dir, { recursive: true, force: true });
});

test('on Windows a server that has already exited makes no taskkill call (its pid may be reused, rule 53); a running one makes exactly one', () => {
  const calls: string[][] = [];
  const deps = { platform: 'win32' as const, taskkill: (args: string[]) => void calls.push(args), signal: () => assert.fail('no POSIX signal on Windows') };
  killGroup({ pid: 4242, exitCode: 0, signalCode: null }, deps);
  killGroup({ pid: 4242, exitCode: null, signalCode: 'SIGKILL' }, deps);
  assert.deepEqual(calls, []);
  killGroup({ pid: 4242, exitCode: null, signalCode: null }, deps);
  assert.deepEqual(calls, [['/pid', '4242', '/T', '/F']]);
});

test('on POSIX the group is signalled even when the leader has exited', () => {
  const sent: Array<[number, string]> = [];
  killGroup({ pid: 4242, exitCode: 0, signalCode: null }, { platform: 'linux', taskkill: () => assert.fail('no taskkill on POSIX'), signal: (pid, sig) => void sent.push([pid, sig]) });
  assert.deepEqual(sent, [[-4242, 'SIGKILL']]);
});

test('on Windows SIGHUP is re-raised as SIGTERM; elsewhere every signal is re-raised as itself', () => {
  assert.equal(reraisedAs('SIGHUP', 'win32'), 'SIGTERM');
  assert.equal(reraisedAs('SIGINT', 'win32'), 'SIGINT');
  assert.equal(reraisedAs('SIGHUP', 'linux'), 'SIGHUP');
});

test('after a signal removed the handlers, the next start installs them again', { skip: process.platform === 'win32' && 'POSIX signals' }, async () => {
  const dir = scratch();
  const out = join(dir, 'counts.json');
  const port = await freePort();
  const parent = join(dir, 'parent.ts');
  writeFileSync(
    parent,
    `import { writeFileSync } from 'node:fs';\n` +
      `import { startServers } from ${JSON.stringify(join(here, 'server-ready.ts'))};\n` +
      `const spec = { command: ${JSON.stringify(node(`require('http').createServer((q,r)=>r.end('ok')).listen(${port})`))}, url: 'http://localhost:${port}', timeoutMs: 20000, reuseExisting: false };\n` +
      `let got: () => void = () => undefined; const arrived = new Promise<void>((r) => (got = r)); process.on('SIGTERM', () => got());\n` +
      `const counts: number[] = [];\n` +
      `const first = await startServers([spec], { log: () => undefined });\n` +
      `counts.push(process.listenerCount('SIGTERM'));\n` +
      `process.kill(process.pid, 'SIGTERM'); await arrived; await new Promise((r) => setImmediate(r));\n` +
      `counts.push(process.listenerCount('SIGTERM'));\n` +
      `await first.stop();\n` +
      `const second = await startServers([spec], { log: () => undefined });\n` +
      `counts.push(process.listenerCount('SIGTERM'));\n` +
      `await second.stop();\n` +
      `writeFileSync(${JSON.stringify(out)}, JSON.stringify(counts));\n`,
  );
  const child = spawnParent(parent);
  await new Promise((r) => child.once('exit', r));
  assert.deepEqual(JSON.parse(readFileSync(out, 'utf8')), [2, 1, 2], 'own + ours, own only after the signal, own + ours again');
  rmSync(dir, { recursive: true, force: true });
});

test('a SIGTERM to the parent kills the orphan of a leader that already exited (POSIX keeps the group until the run ends)', { skip: process.platform === 'win32' && 'POSIX process groups' }, async () => {
  const dir = scratch();
  const file = join(dir, 'pids');
  const port = await freePort();
  const parent = join(dir, 'parent.ts');
  const ready = join(dir, 'ready');
  const leaderExits =
    `process.on('SIGUSR2',()=>process.exit(0));` +
    `const g=require('child_process').spawn(process.execPath,['-e','setInterval(()=>{},1000)'],{stdio:'ignore'});` +
    `${writePids(file)};` +
    `require('http').createServer((q,r)=>r.end('ok')).listen(${port})`;
  writeFileSync(
    parent,
    `import { writeFileSync } from 'node:fs';\n` +
      `import { startServers } from ${JSON.stringify(join(here, 'server-ready.ts'))};\n` +
      `await startServers([{ command: ${JSON.stringify(node(leaderExits))}, url: 'http://localhost:${port}', timeoutMs: 20000, reuseExisting: false }], { log: () => undefined });\n` +
      `writeFileSync(${JSON.stringify(ready)}, 'ready');\n` +
      `setInterval(() => undefined, 1000);\n`,
  );
  const child = spawnParent(parent);
  const ended = new Promise<string | null>((r) => child.once('exit', (_c, sig) => r(sig)));
  const [leader, orphan] = await treeOf(file);
  // The leader may exit only once the parent's start-up has seen it ready; an exit before that is a failed start, which ends the group.
  await until(() => existsSync(ready), 'the parent: its servers ready');
  endLeader(leader!);
  await allGone([leader!], 'the leader exits');
  assert.ok(alive(orphan!), 'the orphan outlives its leader');
  child.kill('SIGTERM');
  assert.equal(await ended, 'SIGTERM');
  await allGone([orphan!], 'after SIGTERM to the parent');
  rmSync(dir, { recursive: true, force: true });
});

// CI run 8256: `ng serve` printed "Local: http://localhost:4300/" and every probe of `http://localhost:4300` was refused, because the
// name resolved first to an address the server was not bound to. The probe tries every address of the name, as Playwright's own check does.
test('a server bound to 127.0.0.1 only is ready through the name localhost, whatever address the name resolves to first', async () => {
  const s = createServer((q, r) => r.end('ok')).listen(0, '127.0.0.1');
  await new Promise((r) => s.once('listening', r));
  const { port } = s.address() as { port: number };
  try {
    const lines: string[] = [];
    const running = await startServers([{ command: node(`setInterval(() => {}, 1000)`), url: `http://localhost:${port}`, timeoutMs: 5000, reuseExisting: true }], { log: (l) => lines.push(l) });
    assert.ok(lines.some((l) => /already answers/.test(l)), lines.join('\n'));
    await running.stop();
  } finally {
    s.close();
  }
});

test('a server bound to ::1 only is ready through the name localhost', async (t) => {
  const s = createServer((q, r) => r.end('ok'));
  const bound = await new Promise<boolean>((r) => {
    s.once('error', () => r(false));
    s.listen(0, '::1', () => r(true));
  });
  if (!bound) return t.skip('no IPv6 loopback on this machine');
  const { port } = s.address() as { port: number };
  try {
    const running = await startServers([{ command: node(`setInterval(() => {}, 1000)`), url: `http://localhost:${port}`, timeoutMs: 5000, reuseExisting: true }], quiet);
    await running.stop();
  } finally {
    s.close();
  }
});

test('positive control: when no address of the name answers, the message lists each address tried', async () => {
  const port = await freePort();
  await assert.rejects(
    startServers([{ command: node(`process.exit(2)`), url: `http://localhost:${port}`, timeoutMs: 5000, reuseExisting: false }], quiet),
    /last probe GET http:\/\/localhost:\d+: (127\.0\.0\.1|::1) connection refused/,
  );
});
