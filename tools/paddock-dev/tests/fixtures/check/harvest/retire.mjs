// The repository side of retiring JavaScript checks after their port (user decision 379: a port deletes its twin). Two ports in a row
// (WP-14, WP-13) left the same two things behind, found only by the push gate: the tooling-files.json entries of the deleted modules
// and tests (C173 then calls them stale), and the checkout-profiles `mention` line a frozen golden needs when its text names a path the
// lean checkout leaves out (conformance/test/kept-clone.test.mjs then fails). Run it in the port's branch, after deleting the modules
// and tests and writing the golden:
//
//   node retire.mjs <repo> [--golden <repo-relative path>]... <check id>...
//
// It drops every entry of conformance/tooling-files.json for `conformance/src/checks/C<n>-*.mjs` and `conformance/test/c<n>-*.test.mjs`
// of each id (shrink only, the list's own rule), and adds `mention <golden> <why>` to conformance/ci/checkout-profiles.txt for each
// golden whose text names an excluded path of the lean profile, by the rule of that test (the last two parts of the path, not followed by
// a name character), unless a mention covers it already. It prints what it did; an id with no entry is a line of its own, never an error
// (its files may have been retired before). tools/paddock-dev/tests/it/harvest_retire.rs runs it on a temporary repository.
import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { isMain } from '../../../../../../conformance/src/util/is-main.mjs';

export const TOOLING = 'conformance/tooling-files.json';
export const PROFILES = 'conformance/ci/checkout-profiles.txt';

/** The number of a check id (`C06` -> `06`), or a thrown error naming the id. */
function number(id) {
  const m = /^C(\d+)$/i.exec(id);
  if (!m) throw new Error(`not a check id: ${id} (write it as C<n>, for example C06)`);
  return m[1];
}

/** True when `path` is the JavaScript module or test of check `n` (its number as written: `06`, not `6`). */
export function isTwinOf(path, n) {
  const under = (prefix, suffix) => path.startsWith(prefix) && path.endsWith(suffix) && !path.slice(prefix.length).includes('/');
  return under(`conformance/src/checks/C${n}-`, '.mjs') || under(`conformance/test/c${n}-`, '.test.mjs');
}

/** The tooling-files.json text without the entries of `ids`, and the paths dropped per id. */
export function dropTwins(text, ids) {
  const list = JSON.parse(text);
  const numbers = ids.map((id) => [id, number(id)]);
  const dropped = Object.fromEntries(ids.map((id) => [id, []]));
  list.allow = list.allow.filter((e) => {
    const hit = numbers.find(([, n]) => isTwinOf(e.path ?? '', n));
    if (hit) dropped[hit[0]].push(e.path);
    return !hit;
  });
  return { text: `${JSON.stringify(list, null, 2)}\n`, dropped };
}

/** The excluded path tails of the lean profile, matched as kept-clone.test.mjs matches them. */
function leanTails(profiles) {
  const excluded = profiles
    .split('\n')
    .map((l) => l.trim().split(/\s+/))
    .filter((p) => p[0] === 'exclude' && p[1] === 'lean' && p[2])
    .map((p) => p[2].replace(/\/$/, ''));
  return [...new Set(excluded.map((p) => p.split('/').slice(-2).join('/')))].map((t) => ({
    t,
    re: new RegExp(`${t.replace(/[.+?^${}()|[\]\\]/g, '\\$&')}(?![A-Za-z0-9_.-])`),
  }));
}

/** The profiles text with a mention for `golden` when `goldenText` names a lean-excluded path and no mention covers it, and that tail. */
export function mentionGolden(profiles, golden, goldenText) {
  const hit = leanTails(profiles).find(({ re }) => re.test(goldenText));
  if (!hit) return { text: profiles, tail: null };
  const lines = profiles.split('\n');
  const mentions = lines.map((l) => l.split(/\s+/)).filter((p) => p[0] === 'mention').map((p) => p[1]);
  if (mentions.some((m) => m === golden || (m.endsWith('/') && golden.startsWith(m)))) return { text: profiles, tail: null };
  const line = `mention ${golden} a frozen copy of source files whose text names ${hit.t}; the frozen-tree test writes them to a temporary folder and reads no folder of the checkout`;
  const last = lines.findLastIndex((l) => l.startsWith('mention '));
  if (last === -1) lines.splice(lines.length - (lines.at(-1) === '' ? 1 : 0), 0, line);
  else lines.splice(last + 1, 0, line);
  return { text: lines.join('\n'), tail: hit.t };
}

/** Both steps on the repository at `repo`; returns what changed. */
export function retire(repo, { ids, goldens }) {
  const tooling = dropTwins(readFileSync(join(repo, TOOLING), 'utf8'), ids);
  writeFileSync(join(repo, TOOLING), tooling.text);
  let profiles = readFileSync(join(repo, PROFILES), 'utf8');
  const mentioned = [];
  for (const g of goldens) {
    const m = mentionGolden(profiles, g, readFileSync(join(repo, g), 'utf8'));
    if (m.tail) mentioned.push([g, m.tail]);
    profiles = m.text;
  }
  writeFileSync(join(repo, PROFILES), profiles);
  return { dropped: tooling.dropped, mentioned };
}

if (isMain(import.meta.url)) {
  const [repo, ...rest] = process.argv.slice(2);
  const goldens = [];
  const ids = [];
  for (let i = 0; i < rest.length; i++) {
    if (rest[i] === '--golden') goldens.push(rest[++i]);
    else ids.push(rest[i]);
  }
  if (!repo || (ids.length === 0 && goldens.length === 0)) {
    console.error('usage: node retire.mjs <repo> [--golden <repo-relative path>]... <check id>...');
    process.exit(2);
  }
  try {
    const { dropped, mentioned } = retire(repo, { ids, goldens });
    for (const [id, paths] of Object.entries(dropped)) {
      console.log(paths.length ? `${id}: dropped ${paths.join(', ')} from ${TOOLING}` : `${id}: no entry in ${TOOLING}`);
    }
    for (const g of goldens) {
      const m = mentioned.find(([p]) => p === g);
      console.log(m ? `${g}: mention added to ${PROFILES} (names ${m[1]})` : `${g}: no mention needed`);
    }
  } catch (e) {
    console.error(`::error::retire.mjs: ${e.message}. Next step: fix the argument or the file it names, then run it again.`);
    process.exit(1);
  }
}
