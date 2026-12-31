#!/usr/bin/env node
// Receives files that another job of the run handed over, for a job that holds a credential (ER-54; ADR 0022, amendment of 2026-12-20).
//
//   node conformance/ci/receive-artifacts.mjs --max-bytes <n> \
//     --artifact <name> [--when <value>] --entry <entry>=<path> [--entry ...] [--artifact ...]
//   ... --artifact <name> --sums "$LIST" --into <folder>     the files that LIST names, one `<SHA-256>  <name>` a line, as sha256sum prints them
//
// Why not a download action: the jobs that upload run foreign code, so an artifact is foreign data. The unpacking action lets the archive
// choose paths: an entry `x/../../conformance/ci/dev-tool-publish.sh`, or an artifact named `../conformance/ci`, replaced the script that the
// next step runs with the token (reproduced on 2026-12-20 with the pinned version).
// Why Node and not `./dev`: a job with a credential neither builds nor starts our own tool.
// No package is installed either: it uses Node's built-in modules and one helper of this repository.
// Follow-up: once the jobs that hold a credential run in the pinned CI image, this becomes a `./dev` command and the script and its test go.
//
// What holds:
// - Only the artifacts named here are asked for, by name. The run's other artifacts are never listed.
// - An archive holds exactly the entries named here, each once, and nothing else: no byte before, between or after them. A link, a folder, an
//   encrypted entry, zip64 and an unknown compression are refused. Sizes are limited while downloading and while unpacking.
// - A name from the archive never becomes a path. A file goes to the path the caller wrote, only when nothing is there yet and no folder on the
//   way is a link. Nothing of an artifact is written before all of it is checked.
// - The job's token goes to two servers only: the one the runner named (ACTIONS_RESULTS_URL) and Gitea (GITHUB_SERVER_URL), which issued it.
//   Of the signed address only the signature is used, on the first server's one download path. One 307 is followed, to Gitea and the same path;
//   its text is only compared, and the next address is built from GITHUB_SERVER_URL. So no answer can send the job anywhere else.
// - The log names the server (the runner's or Gitea's) and the status of every answer, never an address, the signature or the token.
// - One bad artifact does not hold back the others: each is reported, and the exit code is 1. `--when ''` leaves an artifact out.
//
// For callers whose file names hold a version (the release jobs): LIST comes from the output of the job that made the files, so its names are
// foreign data too. Each is held to a fixed pattern and goes into the folder that the caller wrote. All files must have the hash that their job
// gave them before one of them is written; an empty list, from a job that failed, is refused. Never pass a job output on as `--entry`.
//
// The archive's shape is the one ChristopherHX/gitea-upload-artifact v4 writes (two real artifacts read on 2026-12-20: deflate, a data
// descriptor with its signature after each entry, no zip64, no gap).
import { createHash } from 'node:crypto';
import { closeSync, lstatSync, mkdirSync, openSync, rmSync, writeSync } from 'node:fs';
import { dirname, isAbsolute, join, normalize, sep } from 'node:path';
import { inflateRawSync } from 'node:zlib';
import { isMain } from '../src/util/is-main.mjs';

const SERVICE = 'twirp/github.actions.results.api.v1.ArtifactService';
const TRIES = 3;

const CRC = Uint32Array.from({ length: 256 }, (_, n) => {
  let c = n;
  for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  return c >>> 0;
});
/** The CRC-32 a zip holds for each entry. */
export function crc32(data) {
  let c = 0xffffffff;
  for (const b of data) c = CRC[(c ^ b) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

/** A text from outside, safe for one log line. */
const shown = (text) => JSON.stringify(String(text).slice(0, 120));

/**
 * The contents of the entries `names` of the archive `zip`, by name. Throws when the archive holds anything else, or is not laid out
 * exactly as entries, directory, end. `maxBytes` limits the sum of the unpacked sizes.
 */
export function readEntries(zip, names, maxBytes) {
  const refuse = (why) => {
    throw new Error(why);
  };
  const eocd = zip.length - 22;
  if (eocd < 0 || zip.readUInt32LE(eocd) !== 0x06054b50) refuse('it does not end with a zip end record (cut short, or bytes after the archive)');
  if (zip.readUInt16LE(eocd + 20) !== 0) refuse('it has an archive comment');
  const count = zip.readUInt16LE(eocd + 10);
  const [dirSize, dirStart] = [zip.readUInt32LE(eocd + 12), zip.readUInt32LE(eocd + 16)];
  if (zip.readUInt16LE(eocd + 4) !== 0 || zip.readUInt16LE(eocd + 6) !== 0 || zip.readUInt16LE(eocd + 8) !== count) refuse('it is split over several files');
  if (count === 0xffff || dirStart === 0xffffffff || dirSize === 0xffffffff) refuse('it is a zip64 archive');
  if (dirStart + dirSize !== eocd) refuse('its directory does not end where the end record starts');
  if (count !== names.length) refuse(`it holds ${count} entries, not the ${names.length} expected`);
  const found = new Map();
  let at = dirStart;
  let next = 0; // where the next entry's data must start: the entries follow each other from byte 0, in the directory's order
  let left = maxBytes;
  for (let i = 0; i < count; i++) {
    if (at + 46 > eocd || zip.readUInt32LE(at) !== 0x02014b50) refuse('its directory is damaged');
    const flags = zip.readUInt16LE(at + 8);
    const method = zip.readUInt16LE(at + 10);
    const crc = zip.readUInt32LE(at + 16);
    const [packed, size] = [zip.readUInt32LE(at + 20), zip.readUInt32LE(at + 24)];
    const nameLength = zip.readUInt16LE(at + 28);
    const [extra, comment] = [zip.readUInt16LE(at + 30), zip.readUInt16LE(at + 32)];
    const mode = zip.readUInt16LE(at + 40);
    const start = zip.readUInt32LE(at + 42);
    const rawName = zip.subarray(at + 46, at + 46 + nameLength);
    const name = names.find((n) => Buffer.from(n).equals(rawName));
    if (name === undefined) refuse(`it holds ${shown(rawName.toString('latin1'))}, which nobody asked for`);
    if (found.has(name)) refuse(`it holds ${shown(name)} twice`);
    if (extra !== 0 || comment !== 0) refuse(`${shown(name)} has extra fields or a comment (zip64 sizes and other names live there)`);
    // Bit 3: sizes after the data; bit 11: the name is UTF-8. Every other bit is encryption, a patch or a masked directory.
    if ((flags & ~0x0808) !== 0) refuse(`${shown(name)} is encrypted or of an unknown kind (flags ${flags})`);
    if (method !== 0 && method !== 8) refuse(`${shown(name)} has the unknown compression ${method}`);
    const type = mode & 0o170000;
    if (type !== 0 && type !== 0o100000) refuse(`${shown(name)} is not a plain file (a link or a folder)`);
    if (start !== next) refuse(`${shown(name)} does not start where the entry before it ends`);
    if (start + 30 + nameLength > dirStart || zip.readUInt32LE(start) !== 0x04034b50) refuse(`${shown(name)} has no header of its own`);
    if (zip.readUInt16LE(start + 6) !== flags || zip.readUInt16LE(start + 8) !== method) refuse(`${shown(name)} is described in two different ways`);
    if (zip.readUInt16LE(start + 26) !== nameLength || !zip.subarray(start + 30, start + 30 + nameLength).equals(rawName)) refuse(`${shown(name)} has another name in its own header`);
    if (zip.readUInt16LE(start + 28) !== 0) refuse(`${shown(name)} has extra fields in its own header`);
    const trailing = (flags & 8) !== 0;
    const own = [zip.readUInt32LE(start + 14), zip.readUInt32LE(start + 18), zip.readUInt32LE(start + 22)];
    if (own.some((v, k) => v !== (trailing ? 0 : [crc, packed, size][k]))) refuse(`${shown(name)} has other sizes in its own header`);
    const data = start + 30 + nameLength;
    next = data + packed + (trailing ? 16 : 0);
    if (next > dirStart) refuse(`${shown(name)} is cut short`);
    if (trailing && [0x08074b50, crc, packed, size].some((v, k) => zip.readUInt32LE(data + packed + 4 * k) !== v)) refuse(`${shown(name)} has other sizes after its data`);
    if (size > left) refuse(`it unpacks to more than ${maxBytes} bytes`);
    const body = zip.subarray(data, data + packed);
    let out = body;
    if (method === 8) {
      try {
        // Stops at the limit while unpacking, whatever size the directory claims.
        const r = inflateRawSync(body, { maxOutputLength: Math.max(size, 1), info: true });
        if (r.engine.bytesWritten !== packed) refuse(`${shown(name)} has bytes after its compressed data`);
        out = r.buffer;
      } catch (e) {
        refuse(e.code ? `${shown(name)} cannot be unpacked to the ${size} bytes it claims (${e.code})` : e.message);
      }
    }
    if (out.length !== size) refuse(`${shown(name)} unpacks to ${out.length} bytes, not the ${size} it claims`);
    if (crc32(out) !== crc) refuse(`${shown(name)} does not match its checksum`);
    left -= size;
    found.set(name, out);
    at += 46 + nameLength;
  }
  if (next !== dirStart) refuse('it holds bytes between its last entry and its directory');
  if (at !== eocd) refuse('its directory holds more than its entries');
  return found;
}

/** Writes `data` to the new file `path`: refused when something is there, or when a folder on the way (below the current one) is a link. */
export function writeNew(path, data) {
  const parts = normalize(path).split(sep);
  if (isAbsolute(path) || parts.includes('..')) throw new Error(`the path ${shown(path)} leaves the working folder`);
  let folder = '.';
  for (const part of dirname(normalize(path)).split(sep)) {
    folder = join(folder, part);
    try {
      mkdirSync(folder);
    } catch (e) {
      if (e.code !== 'EEXIST') throw e;
    }
    if (!lstatSync(folder).isDirectory()) throw new Error(`${shown(folder)}, on the way to ${shown(path)}, is a link or not a folder`);
  }
  const file = openSync(path, 'wx', 0o600);
  try {
    let done = 0;
    while (done < data.length) done += writeSync(file, data, done);
  } catch (e) {
    rmSync(path, { force: true });
    throw e;
  } finally {
    closeSync(file);
  }
}

class TooLarge extends Error {}

/** The body of `response`, at most `maxBytes`. */
async function bounded(response, maxBytes, what) {
  const parts = [];
  let size = 0;
  for await (const part of response.body ?? []) {
    size += part.length;
    if (size > maxBytes) throw new TooLarge(`larger than ${maxBytes} bytes`);
    parts.push(part);
  }
  return Buffer.concat(parts);
}

/** The run and job ids the artifact service wants, from the runner's token (`scp`: `Actions.Results:<run>:<job>`). */
function backendIds(token) {
  let scopes = '';
  try {
    scopes = String(JSON.parse(Buffer.from(token.split('.')[1], 'base64url').toString('utf8')).scp);
  } catch {
    // probe-quiet: the line below says what is wrong, and an error text here could hold a part of the token
  }
  const m = /(?:^| )Actions\.Results:([^: ]+):([^: ]+)(?: |$)/.exec(scopes);
  if (!m) throw new Error("the runner's token names no run. Next step: see whether the step empties ACTIONS_RUNTIME_TOKEN; this step needs it");
  return { workflow_run_backend_id: m[1], workflow_job_run_backend_id: m[2] };
}

/** An error that another try, or a rerun of the job, may not meet again. */
class Passing extends Error {}

/**
 * The body of the answer to one request of the artifact service, at most `limit` bytes.
 *
 * A runner with its cache server on names itself as the service. It wants the job's token with every request, the download included; then it
 * passes the request on to Gitea, or, when Gitea has an http address, answers 307 to it (gitea/runner act/artifactcache/results.go, read for
 * v5.4.1 and v6.2.1 on 2026-12-20). GITHUB_SERVER_URL and that target are both the address the runner itself is registered with.
 *
 * Does the token go along to Gitea? For `asking for its address` yes: Gitea answers it to nobody else, and it issued the token. For the
 * download no: the signature is enough there, so the token is not shown once more than needed (it can also write this run's artifacts).
 */
async function fetched(url, { body, limit, seconds, tokenOnward }, what, env) {
  const gitea = URL.canParse(env.GITHUB_SERVER_URL) ? new URL(env.GITHUB_SERVER_URL) : undefined;
  const send = async (to, withToken) => {
    const server = to.origin === gitea?.origin ? 'Gitea' : "the runner's results server";
    const headers = { ...(body && { 'Content-Type': 'application/json' }), ...(withToken && { Authorization: `Bearer ${env.ACTIONS_RUNTIME_TOKEN}` }) };
    try {
      const r = await fetch(to, { method: body ? 'POST' : 'GET', body, headers, redirect: 'manual', signal: AbortSignal.timeout(seconds * 1000) });
      console.log(`receive-artifacts: ${what}: ${server}: HTTP ${r.status}`);
      if (r.status === 200) return { data: await bounded(r, limit, what) };
      await r.body?.cancel();
      return { status: r.status, server, location: r.headers.get('location') };
    } catch (e) {
      if (e instanceof TooLarge) throw e;
      // Only the code: the text of some errors quotes the address.
      throw new Passing(`${server} gave no answer (${e.cause?.code ?? e.code ?? e.name})`);
    }
  };
  let got = await send(url, true);
  if (got.status === 307 && url.origin !== gitea?.origin) {
    if (!URL.canParse(got.location, url)) throw new Error(`${got.server} sends this job to an unreadable address`);
    const next = new URL(got.location, url);
    if (next.origin !== gitea?.origin) throw new Error(`${got.server} sends this job to another server than GITHUB_SERVER_URL`);
    if (next.pathname !== url.pathname) throw new Error(`${got.server} sends this job to another path of Gitea`);
    const onward = new URL(url.pathname, gitea);
    onward.search = url.search;
    got = await send(onward, tokenOnward);
  }
  if (got.data) return got.data;
  const why = `${got.server} answered HTTP ${got.status}${got.status === 404 ? ' (no such artifact in this run)' : ''}`;
  throw got.status >= 500 ? new Passing(why) : new Error(why);
}

/** `fetched`, up to three times when no answer or a server error came; a refusal is final. */
async function tried(url, options, what, env) {
  for (let n = 1; ; n++) {
    try {
      return await fetched(url, options, what, env);
    } catch (e) {
      if (!(e instanceof Passing) || n === TRIES) {
        e.message = `${what}: ${e.message}${e instanceof Passing ? `, ${TRIES} times` : ''}`;
        throw e;
      }
      console.log(`receive-artifacts: ${what}: ${e.message}; try ${n + 1} of ${TRIES}`);
      await new Promise((done) => setTimeout(done, 500 * n));
    }
  }
}

/** The archive of the artifact `name` of this run. */
async function download(name, maxBytes, env) {
  if (!env.ACTIONS_RESULTS_URL || !env.ACTIONS_RUNTIME_TOKEN) throw new Error('the runner gave this step no artifact service (ACTIONS_RESULTS_URL, ACTIONS_RUNTIME_TOKEN)');
  const service = new URL(env.ACTIONS_RESULTS_URL.endsWith('/') ? env.ACTIONS_RESULTS_URL : `${env.ACTIONS_RESULTS_URL}/`);
  const body = JSON.stringify({ ...backendIds(env.ACTIONS_RUNTIME_TOKEN), name });
  const ask = { body, limit: 65_536, seconds: 30, tokenOnward: true };
  const answer = (await tried(new URL(`${SERVICE}/GetSignedArtifactURL`, service), ask, `${name}: asking for its address`, env)).toString('utf8');
  let signed;
  try {
    const { signed_url, signedUrl } = JSON.parse(answer);
    signed = new URL(signed_url ?? signedUrl);
  } catch {
    // probe-quiet: the error text would quote the answer, and a signed address is a credential
    throw new Error('asking for its address: an unreadable answer');
  }
  // Gitea writes its own name into the address, which may be the public one where the job knows an internal one.
  const from = new URL(`${SERVICE}/DownloadArtifact`, service);
  if (!signed.pathname.endsWith(from.pathname)) throw new Error('its address is not one of the artifact service (a storage address?)');
  from.search = signed.search;
  return tried(from, { limit: maxBytes, seconds: 300, tokenOnward: false }, `${name}: its download`, env);
}

/** The files of a list as sha256sum prints it: each name with its hash. */
function listed(list) {
  const sums = new Map();
  for (const line of list.split(/\r?\n/).filter((l) => l !== '')) {
    const [, sum, name] = /^([0-9a-f]{64})  ([A-Za-z0-9](?:[A-Za-z0-9 ._~-]{0,149}[A-Za-z0-9])?)$/.exec(line) ?? [];
    if (!name || sums.has(name)) throw new Error(`--sums has the line ${shown(line)}, which is no hash with a plain name, or names a file twice`);
    sums.set(name, sum);
  }
  if (sums.size === 0) throw new Error('--sums is empty: the job that makes these files handed nothing over');
  return sums;
}

/** The command line, or an error that names what is wrong with it. */
export function parseArgs(argv) {
  const artifacts = [];
  let maxBytes = 0;
  for (let i = 0; i < argv.length; i += 2) {
    const [flag, value] = [argv[i], argv[i + 1]];
    const last = artifacts.at(-1);
    if (value === undefined) throw new Error(`${flag} needs a value`);
    if (flag === '--max-bytes' && /^[1-9][0-9]{0,9}$/.test(value)) maxBytes = Number(value);
    else if (flag === '--artifact' && value !== '') artifacts.push({ name: value, wanted: true, entries: new Map() });
    else if (flag === '--when' && last) last.wanted = value !== '';
    else if (flag === '--entry' && last && /^[^=]+=.+$/.test(value) && !last.entries.has(value.split('=')[0])) last.entries.set(value.slice(0, value.indexOf('=')), value.slice(value.indexOf('=') + 1));
    else if (flag === '--sums' && last?.entries.size === 0) last.sums = listed(value);
    else if (flag === '--into' && last?.sums && last.entries.size === 0 && /^[a-z][a-z0-9-]*$/.test(value)) last.entries = new Map([...last.sums.keys()].map((name) => [name, `${value}/${name}`]));
    else throw new Error(`${flag} ${shown(value)} is not understood here`);
  }
  if (!maxBytes || artifacts.length === 0 || artifacts.some((a) => a.entries.size === 0)) throw new Error('--max-bytes, an --artifact and for each an --entry, or --sums and --into, are needed');
  return { maxBytes, artifacts };
}

async function main() {
  const { maxBytes, artifacts } = parseArgs(process.argv.slice(2));
  let failed = 0;
  for (const { name, wanted, entries, sums } of artifacts) {
    if (!wanted) {
      console.log(`receive-artifacts: ${name}: left out, its job handed nothing over`);
      continue;
    }
    try {
      const found = readEntries(await download(name, maxBytes, process.env), [...entries.keys()], maxBytes);
      for (const [entry, sum] of sums ?? []) {
        if (createHash('sha256').update(found.get(entry)).digest('hex') !== sum) throw new Error(`${shown(entry)} is another file than its job named (SHA-256)`);
      }
      for (const [entry, path] of entries) {
        writeNew(path, found.get(entry));
        console.log(`receive-artifacts: ${name}: ${path} (${found.get(entry).length} bytes)`);
      }
    } catch (e) {
      failed += 1;
      const next = e instanceof Passing ? 'rerun the failed job' : 'read the log of the job that uploaded it, then run the whole workflow again';
      console.log(`::error::receive-artifacts: ${name} was not taken: ${e.message}. Next step: ${next}.`);
    }
  }
  process.exitCode = failed ? 1 : 0;
}

if (isMain(import.meta.url)) {
  main().catch((e) => {
    console.log(`::error::receive-artifacts: ${e.message}. Next step: see the usage at the top of conformance/ci/receive-artifacts.mjs.`);
    process.exitCode = 2;
  });
}
