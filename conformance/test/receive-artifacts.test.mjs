// conformance/ci/receive-artifacts.mjs: an archive of another job never chooses a path, a name or a size (ER-54).
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { after, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { deflateRawSync } from 'node:zlib';
import { crc32, parseArgs, readEntries } from '../ci/receive-artifacts.mjs';

const script = fileURLToPath(new URL('../ci/receive-artifacts.mjs', import.meta.url));
const made = [];
after(() => made.forEach((d) => rmSync(d, { recursive: true, force: true })));
const folder = () => {
  const d = mkdtempSync(join(tmpdir(), 'receive-artifacts-'));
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
/** A stand-in for Gitea's artifact service on this machine; `answers` maps an artifact's name to its archive. */
async function service(answers, { signed } = {}) {
  const asked = [];
  const server = createServer((q, r) => {
    let body = '';
    q.on('data', (b) => (body += b));
    q.on('end', () => {
      asked.push({ url: q.url, token: q.headers.authorization, body });
      if (q.url.endsWith('/GetSignedArtifactURL')) {
        const { name } = JSON.parse(body);
        if (!(name in answers)) return r.writeHead(404).end();
        const own = `http://127.0.0.1:${server.address().port}${SERVICE}/DownloadArtifact?artifactName=${encodeURIComponent(name)}`;
        return r.end(JSON.stringify({ signedUrl: signed ? signed(own) : own }));
      }
      const u = new URL(q.url, 'http://x');
      const name = u.searchParams.get('artifactName');
      if (u.pathname !== `${SERVICE}/DownloadArtifact`) return r.writeHead(404).end();
      if (name === 'moved') return r.writeHead(302, { Location: q.url.replace('moved', 'tool') }).end();
      return r.end(answers[name]);
    });
  });
  await new Promise((done) => server.listen(0, '127.0.0.1', done));
  return { asked, url: `http://127.0.0.1:${server.address().port}/`, close: () => new Promise((done) => server.close(done)) };
}

const token = `e30.${Buffer.from('{"scp":"Actions.Results:17:23"}').toString('base64url')}.dummy`;
/** Runs the script in `cwd` against `answers`. */
async function receive(cwd, answers, args, options) {
  const s = await service(answers, options);
  const child = spawn(process.execPath, [script, ...args], { cwd, env: { PATH: process.env.PATH, SystemRoot: process.env.SystemRoot, ACTIONS_RESULTS_URL: s.url, ACTIONS_RUNTIME_TOKEN: token } });
  let out = '';
  child.stdout.on('data', (b) => (out += b));
  child.stderr.on('data', (b) => (out += b));
  const code = await new Promise((done) => child.on('close', done));
  await s.close();
  assert.ok(!out.includes(token) && !out.includes('dummy'), `the token is in the output: ${out}`);
  return { code, out, asked: s.asked };
}
const one = ['--max-bytes', '1000', '--artifact', 'tool', '--entry', 'tool.bin=assets/tool/tool.bin'];
const files = (dir) => readdirSync(dir, { recursive: true, withFileTypes: true }).filter((e) => !e.isDirectory()).map((e) => e.name).sort();

test('the named entry of the named artifact arrives at the path the caller wrote', async () => {
  const cwd = folder();
  const r = await receive(cwd, { tool: zip([{ name: 'tool.bin', data: 'the tool' }]) }, one);
  assert.equal(r.code, 0, r.out);
  assert.equal(readFileSync(join(cwd, 'assets/tool/tool.bin'), 'utf8'), 'the tool');
  assert.deepEqual(JSON.parse(r.asked[0].body), { workflow_run_backend_id: '17', workflow_job_run_backend_id: '23', name: 'tool' });
  assert.equal(r.asked[0].token, `Bearer ${token}`);
  assert.equal(r.asked[1].token, undefined, 'the signed address gets no token');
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
      assert.match(r.out, /::error::receive-artifacts: tool was not taken/);
    }
  }
  assert.equal(readFileSync(ours, 'utf8'), 'echo ours');
  assert.deepEqual(files(cwd), ['dev-tool-publish.sh']);
});

test('an artifact whose name is a path is never asked for', async () => {
  const cwd = folder();
  const r = await receive(cwd, { '../conformance/ci': zip([{ name: 'dev-tool-publish.sh' }]), tool: zip([{ name: 'tool.bin' }]) }, one);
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

test("the address is asked on the service's own server, whatever host it names", async () => {
  // Gitea may write its public address (https, another port) into an answer that a runner got at an internal one.
  const cwd = folder();
  const r = await receive(cwd, { tool: zip([{ name: 'tool.bin' }]) }, one, { signed: (own) => own.replace(/^http:\/\/[^/]+/, 'https://elsewhere.invalid') });
  assert.equal(r.code, 0, r.out);
  assert.equal(r.asked.length, 2);
});

test('an address of another kind, a redirect and an unreadable answer are refused', async () => {
  for (const [signed, want] of [
    [() => 'http://storage.invalid/bucket/tool?sig=secret-part', /address is not one of the artifact service/],
    [(own) => own.replace('artifactName=tool', 'artifactName=moved'), /HTTP 302/],
    [() => 'secret-part', /unreadable answer/],
  ]) {
    const cwd = folder();
    const r = await receive(cwd, { tool: zip([{ name: 'tool.bin' }]) }, one, { signed });
    assert.equal(r.code, 1, r.out);
    assert.match(r.out, want);
    assert.ok(!r.out.includes('secret-part'), 'a signed address is a credential: it is not printed');
    assert.deepEqual(files(cwd), []);
  }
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
  for (const path of ['../x', 'a/../../x', join(tmpdir(), 'x')]) {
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
