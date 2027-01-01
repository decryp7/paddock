#!/usr/bin/env node
// Dyno shows readings and runs only the power actions its owner sets up: nothing it shows may promise tuning, cleanup or another change to the computer (ER-21: the class is checked, not each string).
// Scans the user-visible text of the Rust core, helper, agent and app (string literals)
// and the Cargo descriptions for change vocabulary, minus an explicit allow-list. They and the packages' manifest call the app Dyno.
//
//   node scripts/check-wording.mjs [apps/dyno]
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { join, relative } from 'node:path';
import { pathToFileURL } from 'node:url';

/** Words a monitor that does not tune or clean up must not use in text people read. */
export const FORBIDDEN = [
  /\btunes?\b/i,
  /\btuning\b/i,
  /\bundo(?:ne|able)?\b/i,
  /\bapply\b/i,
  /\bapplied\b/i,
  /\bapplies\b/i,
  /\bquarantine[sd]?\b/i,
  /enable a rule/i,
  /end process/i,
  /change your pc/i,
  /fix it/i,
  // The app is called Dyno.
  /paddock[\s-]?dyno/i,
];

/**
 * Legitimate hits, each with the reason. A rule is `{ file, text }`: the file (relative to apps/dyno, a suffix match) and a
 * substring of the offending line.
 */
export const ALLOW = [
  { file: 'app/src-tauri/src/lib.rs', text: '/releases/download/paddock-dyno-latest/', reason: 'the address of the update page, which nobody sees' },
  { file: 'crates/dyno-agent/src/tool_own_copy.rs', text: 'quarantine', reason: 'the macOS download flag of Dyno\'s own extracted copy of the tool (its own folder, removed with it)' },
  { file: 'crates/dyno-plugin-host/Cargo.toml', text: 'quarantine', reason: 'the plugin host stops a crashing plugin (a state of the plugin, not a change to the computer)' },
  { file: 'app/src-tauri/src/login.rs', text: 'login-default-applied', reason: 'the name of a file of Dyno\'s own: start at login was switched on once' },
  { file: 'app/src-tauri/src/login.rs', text: 'first run: ', reason: 'a log line about Dyno\'s own start at login, not a text of a window' },
  { file: 'app/src-tauri/src/engine_settings/items/mod.rs', text: 'undo-items Undo', reason: 'the button that takes back the last change of a list in Dyno\'s own settings, nothing on the system' },
  { file: 'app/src-tauri/src/pages/counters/view.rs', text: 'undo Undo', reason: 'the button that takes back a change of the charted counters in Dyno itself, nothing on the system' },
];

const SKIP_DIRS = new Set(['node_modules', 'target', 'dist', '.angular', 'docs', 'diagrams', 'e2e', '.serena']);

function* walk(dir) {
  for (const name of readdirSync(dir)) {
    if (SKIP_DIRS.has(name)) continue;
    const p = join(dir, name);
    const st = statSync(p);
    if (st.isDirectory()) yield* walk(p);
    else yield p;
  }
}

const isTest = (p) => /\/tests\/|\/tests\.rs$/.test(p);

/** Lines of `text` that are user-visible, with their 1-based numbers. */
export function visibleLines(path, text) {
  const out = [];
  const lines = text.split('\n');
  if (path.endsWith('.rs')) {
    // Only what sits inside a string literal; test modules are skipped (they pin the words that must not appear).
    const cut = text.indexOf('#[cfg(test)]');
    const upto = cut === -1 ? lines.length : text.slice(0, cut).split('\n').length - 1;
    for (let i = 0; i < upto; i++) {
      const strings = [...lines[i].matchAll(/"((?:[^"\\]|\\.)*)"/g)].map((m) => m[1]);
      if (strings.length && !lines[i].trim().startsWith('//')) out.push([i + 1, strings.join(' ')]);
      // A doc comment on a wire type is shown in generated docs only, not to people.
    }
  } else if (path.endsWith('bundle.toml')) {
    lines.forEach((l, i) => out.push([i + 1, l]));
  } else if (path.endsWith('Cargo.toml')) {
    lines.forEach((l, i) => {
      if (/^description\s*=/.test(l)) out.push([i + 1, l]);
    });
  }
  return out;
}

/** Offences under `root` (apps/dyno): `{ file, line, word, text }`. */
export function findOffences(root, allow = ALLOW) {
  const found = [];
  for (const abs of walk(root)) {
    const rel = relative(root, abs);
    const wanted =
      (rel.startsWith('crates/dyno-core/src/') || rel.startsWith('crates/dyno-helper/src/') || rel.startsWith('crates/dyno-agent/src/') || rel.startsWith('app/src-tauri/src/')) && rel.endsWith('.rs') ||
      /(^|\/)Cargo\.toml$/.test(rel) && !rel.startsWith('plugins/') ||
      /(^|\/)bundle\.toml$/.test(rel);
    if (!wanted || isTest(rel)) continue;
    for (const [line, text] of visibleLines(rel, readFileSync(abs, 'utf8'))) {
      for (const re of FORBIDDEN) {
        const m = re.exec(text);
        if (!m) continue;
        if (allow.some((a) => rel.endsWith(a.file) && text.includes(a.text))) continue;
        found.push({ file: rel, line, word: m[0], text: text.trim().slice(0, 160) });
      }
    }
  }
  return found;
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) {
  const root = process.argv[2] ?? new URL('..', import.meta.url).pathname;
  const offences = findOffences(root);
  for (const o of offences) console.error(`${o.file}:${o.line}: "${o.word}" in: ${o.text}`);
  if (offences.length) {
    console.error(`${offences.length} place(s) promise a change Dyno does not make, or give Dyno another name. Reword them, or allow-list one with a reason in scripts/check-wording.mjs.`);
    process.exit(1);
  }
  console.log('Dyno only talks about looking.');
}
