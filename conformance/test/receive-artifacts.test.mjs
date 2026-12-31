// conformance/ci/receive-artifacts.mjs: an archive of another job never chooses a path, a name or a size (ER-54).
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { createServer, request } from 'node:http';
import { dirname, join } from 'node:path';
import { after, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { deflateRawSync } from 'node:zlib';
import { makeTempDir } from './helpers.mjs';
import { crc32, parseArgs, readEntries } from '../ci/receive-artifacts.mjs';

const script = fileURLToPath(new URL('../ci/receive-artifacts.mjs', import.meta.url));
const made = [];
after(() => made.forEach((d) => rmSync(d, { recursive: true, force: true })));
const folder = () => {
  const d = makeTempDir('receive-artifacts-');
  made.push(d);
  return d;
};

/** An archive as ChristopherHX/gitea-upload-artifact v4 writes it (deflate, data descriptors); each entry can be changed on the way. */
function zip(entries, { between = '', before = '', tail = '', comment = '' } = {}) {
  const u16 = (n) => Buffer.from([n & 255, n >>> 8]);
  const u32 = (n) => {
    const b = Buffer.alloc(4);
    b.writeUInt32LE(n);
    return b;
  };
  const parts = [Buffer.from(before)];
  const dir = [];
  let at = before.length;
  for (const e of entries) {
    const data = Buffer.from(e.data ?? 'content');
    const packed = e.packed ?? (e.method === 0 ? data : deflateRawSync(data));
    const [crc, size] = [e.crc ?? crc32(data), e.size ?? data.length];
    const [flags, method, name, extra] = [e.flags ?? 8, e.method ?? 8, Buffer.from(e.name), Buffer.from(e.extra ?? '')];
    const own = Buffer.from(e.ownName ?? e.name);
    const local = Buffer.concat([u32(0x04034b50), u16(20), u16(flags), u16(method), u32(0), ...(flags & 8 ? [u32(0), u32(0), u32(0)] : [u32(crc), u32(packed.length), u32(size)]), u16(own.length), u16(0), own]);
    const trailing = flags & 8 ? Buffer.concat([u32(0x08074b50), u32(crc), u32(packed.length), u32(e.trailingSize ?? size)]) : Buffer.alloc(0);
    dir.push(Buffer.concat([u32(0x02014b50), u16(0x32d), u16(20), u16(flags), u16(method), u32(0), u32(crc), u32(packed.length), u32(size), u16(name.length), u16(extra.length), u16(0), u16(0), u16(0), u16(0x20), u16(e.mode ?? 0o100644), u32(at), name, extra]));
    parts.push(local, packed, trailing, Buffer.from(between));
    at += local.length + packed.length + trailing.length + between.length;
  }
  const d = Buffer.concat(dir);
  return Buffer.concat([...parts, d, u32(0x06054b50), u16(0), u16(0), u16(entries.length), u16(entries.length), u32(d.length), u32(at), u16(comment.length), Buffer.from(comment), Buffer.from(tail)]);
}

const SERVICE = '/twirp/github.actions.results.api.v1.ArtifactService';
const PUBLIC = 'https://gitea.invalid';
const listen = async (handler) => {
  const server = createServer(handler);
  await new Promise((done) => server.listen(0, '127.0.0.1', done));
  const close = () => {
    server.close();
    server.closeAllConnections();
  };
  servers.push(close);
  return { url: `http://127.0.0.1:${server.address().port}`, close };
};
// Also after a failed assertion: an open server would keep this process alive.
const servers = [];
after(() => servers.forEach((close) => close()));
/**
 * Stand-ins for Gitea's artifact service and for the runner in front of it, after their sources (read on 2026-12-20: gitea
 * routers/api/actions/artifactsv4.go; gitea/runner v5.4.1 and v6.2.1 act/artifactcache/results.go, internal/app/run/runner.go).
 * A runner with its cache server on points ACTIONS_RESULTS_URL at itself, answers 401 to everything without the job's token, and
 *   'forward'  (Gitea over https): passes a request on; the signed address names Gitea;
 *   'redirect' (Gitea over http): answers 307 to Gitea, for the address and for the download.
 *   'direct'   a runner without its cache server: ACTIONS_RESULTS_URL is Gitea.
 * `answers` maps an artifact's name to its archive; `signed` changes the signed address, `runner` and `gitea` may answer a request themselves.
 */
async function service(answers, { mode = 'redirect', signed, runner: onRunner, gitea: onGitea } = {}) {
  const asked = [];
  const bearer = `Bearer ${token}`;
  const gitea = await listen((q, r) => {
    let body = '';
    q.on('data', (b) => (body += b));
    q.on('end', () => {
      asked.push({ at: 'gitea', url: q.url, token: q.headers.authorization, body });
      if (onGitea?.(q, r, asked)) return undefined;
      if (q.url.endsWith('/GetSignedArtifactURL')) {
        if (q.headers.authorization !== bearer) return r.writeHead(401).end();
        const { name } = JSON.parse(body);
        if (!(name in answers)) return r.writeHead(404).end();
        const own = `${PUBLIC}${SERVICE}/DownloadArtifact?sig=secret-part&artifactName=${encodeURIComponent(name)}`;
        return r.end(JSON.stringify({ signedUrl: signed ? signed(own) : own }));
      }
      const u = new URL(q.url, 'http://x');
      if (u.pathname !== `${SERVICE}/DownloadArtifact` || u.searchParams.get('sig') !== 'secret-part') return r.writeHead(401).end();
      return r.end(answers[u.searchParams.get('artifactName')]);
    });
  });
  const runner = await listen((q, r) => {
    asked.push({ at: 'runner', url: q.url, token: q.headers.authorization });
    if (onRunner?.(q, r, gitea.url)) return undefined;
    if (q.headers.authorization !== bearer) return r.writeHead(401).end();
    if (mode === 'redirect') return r.writeHead(307, { Location: gitea.url + q.url }).end();
    const on = request(gitea.url + q.url, { method: q.method, headers: q.headers }, (a) => {
      r.writeHead(a.statusCode, a.headers);
      a.pipe(r);
    });
    return q.pipe(on);
  });
  const url = mode === 'direct' ? gitea.url : runner.url;
  return { asked, url, gitea: gitea.url, close: () => [gitea, runner].forEach((s) => s.close()) };
}

const token = `e30.${Buffer.from('{"scp":"Actions.Results:17:23"}').toString('base64url')}.dummy`;
/** Runs the script in `cwd` against `answers`. */
async function receive(cwd, answers, args, options) {
  const s = await service(answers, options);
  const child = spawn(process.execPath, [script, ...args], { cwd, env: { PATH: process.env.PATH, SystemRoot: process.env.SystemRoot, ACTIONS_RESULTS_URL: s.url, GITHUB_SERVER_URL: s.gitea, ACTIONS_RUNTIME_TOKEN: token, ...options?.env } });
  let out = '';
  child.stdout.on('data', (b) => (out += b));
  child.stderr.on('data', (b) => (out += b));
  const code = await new Promise((done) => child.on('close', done));
  s.close();
  assert.ok(!out.includes(token) && !out.includes('dummy'), `the token is in the output: ${out}`);
  assert.ok(!out.includes('secret-part'), `a signed address is a credential, and it is in the output: ${out}`);
  return { code, out, asked: s.asked };
}
const one = ['--max-bytes', '1000', '--artifact', 'tool', '--entry', 'tool.bin=assets/tool/tool.bin'];
const files = (dir) => readdirSync(dir, { recursive: true, withFileTypes: true }).filter((e) => !e.isDirectory()).map((e) => e.name).sort();

const address = `${SERVICE}/GetSignedArtifactURL`;
const path = (a) => a.url.split('?')[0];
/** What each server was asked, and whether the job's token came along. */
const route = (asked) => asked.map((a) => `${a.at} ${path(a) === address ? 'address' : 'download'} ${a.token === `Bearer ${token}` ? 'token' : 'no token'}`);

test('the named entry arrives through every kind of runner, and the token goes only where it is needed', async () => {
  for (const [mode, want] of [
    ['direct', ['gitea address token', 'gitea download token']],
    ['forward', ['runner address token', 'gitea address token', 'runner download token', 'gitea download token']],
    // The download's hop to Gitea goes without the token: the signature is enough there.
    ['redirect', ['runner address token', 'gitea address token', 'runner download token', 'gitea download no token']],
  ]) {
    const cwd = folder();
    const r = await receive(cwd, { tool: zip([{ name: 'tool.bin', data: 'the tool' }]) }, one, { mode });
    assert.equal(r.code, 0, `${mode}: ${r.out}`);
    assert.equal(readFileSync(join(cwd, 'assets/tool/tool.bin'), 'utf8'), 'the tool');
    assert.deepEqual(route(r.asked), want, mode);
    const { body } = r.asked.find((a) => a.at === 'gitea' && path(a) === address);
    assert.deepEqual(JSON.parse(body), { workflow_run_backend_id: '17', workflow_job_run_backend_id: '23', name: 'tool' });
  }
});

test('an entry that climbs out of the folder replaces nothing', async () => {
  const cwd = folder();
  const ours = join(cwd, 'conformance/ci/dev-tool-publish.sh');
  mkdirSync(dirname(ours), { recursive: true });
  writeFileSync(ours, 'echo ours');
  for (const name of ['x/../../conformance/ci/dev-tool-publish.sh', '../conformance/ci/dev-tool-publish.sh', ours]) {
    for (const entries of [[{ name }], [{ name: 'tool.bin' }, { name }]]) {
      const r = await receive(cwd, { tool: zip(entries) }, one);
      assert.equal(r.code, 1, r.out);
      assert.match(r.out, /::error::receive-artifacts: tool was not taken: it holds/);
    }
  }
  assert.equal(readFileSync(ours, 'utf8'), 'echo ours');
  assert.deepEqual(files(cwd), ['dev-tool-publish.sh']);
});

test('an artifact whose name is a path is never asked for', async () => {
  const cwd = folder();
  const r = await receive(cwd, { '../conformance/ci': zip([{ name: 'dev-tool-publish.sh' }]), tool: zip([{ name: 'tool.bin' }]) }, one, { mode: 'direct' });
  assert.equal(r.code, 0, r.out);
  assert.deepEqual(files(cwd), ['tool.bin']);
  assert.equal(r.asked.length, 2, 'one address and one download');
  assert.ok(!r.asked.some((a) => a.url.endsWith('ListArtifacts')));
});

test('a bad artifact and a missing one do not hold back a good one, and the step is red', async () => {
  const cwd = folder();
  const args = [...one, '--artifact', 'gone', '--entry', 'a=assets/gone/a', '--artifact', 'left-out', '--when', '', '--entry', 'a=assets/left-out/a', '--artifact', 'good', '--when', 'yes', '--entry', 'b=assets/good/b'];
  const r = await receive(cwd, { tool: zip([{ name: 'other' }]), good: zip([{ name: 'b' }]) }, args);
  assert.equal(r.code, 1, r.out);
  assert.deepEqual(files(cwd), ['b']);
  assert.match(r.out, /gone was not taken: .*HTTP 404/);
  assert.match(r.out, /left-out: left out/);
});

test('an address of another kind and an unreadable answer are refused', async () => {
  for (const [signed, want] of [
    [() => 'http://storage.invalid/bucket/tool?sig=secret-part', /address is not one of the artifact service/],
    [() => 'secret-part', /unreadable answer/],
  ]) {
    const cwd = folder();
    const r = await receive(cwd, { tool: zip([{ name: 'tool.bin' }]) }, one, { signed });
    assert.equal(r.code, 1, r.out);
    assert.match(r.out, want);
    assert.deepEqual(files(cwd), []);
  }
});

test('one redirect to Gitea is followed, and no other', async () => {
  const answers = { tool: zip([{ name: 'tool.bin' }]) };
  const other = await listen((q, r) => {
    reached.push(q.url);
    r.end(answers.tool);
  });
  const reached = [];
  const to = (status, where) => (q, r, gitea) => r.writeHead(status, { Location: where(gitea, q.url) }).end();
  for (const [options, want] of [
    [{ runner: to(307, (_, u) => other.url + u) }, /sends this job to another server than GITHUB_SERVER_URL/],
    [{ runner: to(307, (g, u) => `${g}/elsewhere${u}`) }, /to another path/],
    [{ runner: to(302, (g, u) => g + u) }, /HTTP 302/],
    [{ runner: to(307, () => 'http://[') }, /to an unreadable address/],
    [{ gitea: (q, r) => r.writeHead(307, { Location: q.url }).end() }, /HTTP 307/],
    [{ env: { GITHUB_SERVER_URL: '' } }, /sends this job to another server than GITHUB_SERVER_URL/],
    [{ env: { GITHUB_SERVER_URL: other.url } }, /sends this job to another server than GITHUB_SERVER_URL/],
  ]) {
    const cwd = folder();
    const r = await receive(cwd, answers, one, options);
    assert.equal(r.code, 1, r.out);
    assert.match(r.out, want);
    assert.deepEqual(files(cwd), []);
  }
  other.close();
  assert.deepEqual(reached, [], 'no other server is asked anything');
});

test('no answer and a server error are tried three times, a refusal once', async () => {
  const answers = { tool: zip([{ name: 'tool.bin' }]) };
  const fail = (times, act) => {
    let n = 0;
    return (q, r) => path(q) !== address && n++ < times && (act(r), true);
  };
  const status = (code) => (r) => r.writeHead(code).end();
  const cut = (r) => r.writeHead(200, { 'Content-Length': 99 }).write('PK', () => r.destroy());
  for (const [gitea, code, downloads, want] of [
    [fail(2, status(503)), 0, 3, /HTTP 503/],
    [fail(2, (r) => r.destroy()), 0, 3, /no answer/],
    [fail(2, cut), 0, 3, /no answer/],
    [fail(9, status(500)), 1, 3, /HTTP 500.*rerun the failed job/],
    [fail(9, status(401)), 1, 1, /HTTP 401/],
    [fail(9, status(404)), 1, 1, /HTTP 404/],
  ]) {
    const r = await receive(folder(), answers, one, { mode: 'direct', gitea });
    assert.equal(r.code, code, r.out);
    assert.match(r.out, want);
    assert.equal(r.asked.filter((a) => path(a) !== address).length, downloads, r.out);
  }
});

test('a download over the limit is cut off and not tried again', async () => {
  const cwd = folder();
  const r = await receive(cwd, { tool: Buffer.alloc(5000) }, one);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /larger than 1000 bytes/);
  assert.equal(r.asked.length, 4, r.out);
  assert.deepEqual(files(cwd), []);
});

test('the log says which server answered what, and nothing secret', async () => {
  const r = await receive(folder(), { tool: zip([{ name: 'tool.bin' }]) }, one);
  assert.match(r.out, /tool: asking for its address: the runner's results server: HTTP 307\n.*tool: asking for its address: Gitea: HTTP 200\n/);
  assert.match(r.out, /tool: its download: the runner's results server: HTTP 307\n.*tool: its download: Gitea: HTTP 200\n/);
  assert.ok(!r.out.includes('127.0.0.1') && !r.out.includes('gitea.invalid'), r.out);
});

test('a file that is there, and a folder on the way that is a link, are refused', async (t) => {
  const cwd = folder();
  mkdirSync(join(cwd, 'assets/tool'), { recursive: true });
  writeFileSync(join(cwd, 'assets/tool/tool.bin'), 'first');
  const answers = { tool: zip([{ name: 'tool.bin' }]) };
  const r = await receive(cwd, answers, one);
  assert.equal(r.code, 1, r.out);
  assert.equal(readFileSync(join(cwd, 'assets/tool/tool.bin'), 'utf8'), 'first');
  const [linked, outside] = [folder(), folder()];
  try {
    symlinkSync(outside, join(linked, 'assets'), 'junction');
  } catch (e) {
    return t.skip(`not measured: this account cannot make a link (${e.code})`);
  }
  const l = await receive(linked, answers, one);
  assert.equal(l.code, 1, l.out);
  assert.match(l.out, /is a link or not a folder/);
  assert.deepEqual(files(outside), []);
});

test('an archive that is anything but the expected entries is refused', () => {
  const a = { name: 'a' };
  assert.equal(readEntries(zip([a]), ['a'], 100).get('a').toString(), 'content');
  assert.equal(readEntries(zip([{ name: 'a', method: 0, flags: 0 }]), ['a'], 100).get('a').toString(), 'content');
  assert.equal(readEntries(zip([a, { name: 'b', data: '' }]), ['b', 'a'], 100).get('b').length, 0);
  const bomb = deflateRawSync(Buffer.alloc(1_000_000));
  for (const [archive, names, want] of [
    [zip([a, { name: 'b' }]), ['a'], /holds 2 entries/],
    [zip([]), ['a'], /holds 0 entries/],
    [zip([{ name: 'b' }]), ['a'], /"b", which nobody asked for/],
    [zip([a, a]), ['a', 'b'], /"a" twice/],
    [zip([{ name: 'a/', data: '', method: 0 }]), ['a'], /nobody asked for/],
    [zip([{ name: 'a', mode: 0o120777 }]), ['a'], /a link or a folder/],
    [zip([{ name: 'a', mode: 0o040755 }]), ['a'], /a link or a folder/],
    [zip([{ name: 'a', flags: 9 }]), ['a'], /encrypted/],
    [zip([{ name: 'a', method: 12 }]), ['a'], /unknown compression/],
    [zip([{ name: 'a', extra: 'extra' }]), ['a'], /extra fields/],
    [zip([{ name: 'a', ownName: 'b' }]), ['a'], /another name in its own header/],
    [zip([{ name: 'a', ownName: '../a' }]), ['a'], /another name in its own header/],
    [zip([{ name: 'a', crc: 1 }]), ['a'], /checksum/],
    [zip([{ name: 'a', trailingSize: 1 }]), ['a'], /other sizes after its data/],
    [zip([{ name: 'a', data: 'x'.repeat(200) }]), ['a'], /more than 100 bytes/],
    [zip([{ name: 'a', packed: bomb, size: 50 }]), ['a'], /cannot be unpacked to the 50 bytes/],
    [zip([{ name: 'a', size: 50 }]), ['a'], /unpacks to 7 bytes/],
    [zip([{ name: 'a', packed: Buffer.concat([deflateRawSync('content'), Buffer.from('more')]) }]), ['a'], /bytes after its compressed data/],
    [zip([a], { before: 'x' }), ['a'], /does not start where/],
    [zip([a, { name: 'b' }], { between: 'x' }), ['a', 'b'], /does not start where/],
    [zip([a], { between: 'x' }), ['a'], /between its last entry/],
    [zip([a], { tail: 'x' }), ['a'], /does not end with/],
    [zip([a], { comment: 'x' }), ['a'], /does not end with|comment/],
    [zip([a]).subarray(0, 60), ['a'], /does not end with/],
    [Buffer.from('no archive'), ['a'], /does not end with/],
  ]) {
    assert.throws(() => readEntries(archive, names, 100), want);
  }
  // No cut and no changed byte gets a wrong content through.
  const good = zip([a]);
  for (let i = 0; i < good.length; i++) {
    const bad = Buffer.from(good);
    bad[i] ^= 0xff;
    try {
      assert.equal(readEntries(bad, ['a'], 100).get('a').toString(), 'content', `byte ${i}`);
    } catch (e) {
      assert.ok(!(e instanceof RangeError), `byte ${i}: ${e}`);
      if (e.code === 'ERR_ASSERTION') throw e;
    }
  }
});

test('a path that leaves the folder and an unclear command line are refused', async () => {
  for (const path of ['../x', 'a/../../x', join(folder(), 'x')]) {
    const cwd = folder();
    const r = await receive(cwd, { tool: zip([{ name: 'a' }]) }, ['--max-bytes', '1000', '--artifact', 'tool', '--entry', `a=${path}`]);
    assert.equal(r.code, 1, r.out);
    assert.match(r.out, /leaves the working folder/);
    assert.ok(!existsSync(join(cwd, path)) || path !== '../x');
  }
  for (const bad of [[], ['--artifact', 'a', '--entry', 'a=b'], ['--max-bytes', '0'], ['--max-bytes', '9', '--artifact', 'a'], ['--max-bytes', '9', '--entry', 'a=b'], ['--max-bytes', '9', '--artifact', 'a', '--entry', 'a=b', '--entry', 'a=c'], ['--max-bytes', '9', '--artifact', 'a', '--entry']]) {
    assert.throws(() => parseArgs(bad), Error, bad.join(' '));
  }
});

test('a list of hashes names the files, and one that differs from it is not taken', async () => {
  const sum = (text) => createHash('sha256').update(text).digest('hex');
  const line = (name, text = 'content') => `${sum(text)}  ${name}`;
  const artifact = zip([{ name: 'An App_1.2.3~rc.1_amd64.deb' }, { name: 'notes.md', data: 'text' }]);
  const listed = (list) => ['--max-bytes', '1000', '--artifact', 'linux', '--sums', list, '--into', 'packages'];
  const cwd = folder();
  const r = await receive(cwd, { linux: artifact }, listed(`${line('An App_1.2.3~rc.1_amd64.deb')}\n${line('notes.md', 'text')}\n`));
  assert.equal(r.code, 0, r.out);
  assert.deepEqual(readdirSync(join(cwd, 'packages')).sort(), ['An App_1.2.3~rc.1_amd64.deb', 'notes.md']);

  for (const [list, why] of [
    [`${line('An App_1.2.3~rc.1_amd64.deb')}\n${line('notes.md', 'other')}`, /"notes.md" is another file than its job named/],
    [line('An App_1.2.3~rc.1_amd64.deb'), /holds 2 entries, not the 1 expected/],
  ]) {
    const cwd = folder();
    const r = await receive(cwd, { linux: artifact }, listed(list));
    assert.equal(r.code, 1, r.out);
    assert.match(r.out, why);
    assert.deepEqual(files(cwd), [], 'nothing of it is written');
  }

  // A job that failed hands over an empty list, and a name of another job is foreign text.
  for (const list of ['', '\n', line('../x'), line('a/b'), line('.hidden'), line(' a'), line('a '), line('a\tb'), `${line('a')}\n${line('a')}`, `${sum('a')} a`, 'a']) {
    assert.throws(() => parseArgs(listed(list)), Error, JSON.stringify(list));
  }
  for (const into of ['..', '/tmp', 'a/../b', '']) {
    assert.throws(() => parseArgs(['--max-bytes', '9', '--artifact', 'a', '--sums', line('a'), '--into', into]), Error, into);
  }
  assert.throws(() => parseArgs(['--max-bytes', '9', '--artifact', 'a', '--sums', line('a')]), Error, 'no folder');
});
