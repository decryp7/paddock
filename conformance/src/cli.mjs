import { readdirSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { checks } from './checks/index.mjs';
import { fullCheckoutProblem } from './util/full-checkout.mjs';
import { formatText, writeOutputs } from './report.mjs';
import { runChecks } from './runner.mjs';
import { exitStatus } from './outcome.mjs';
import { ownPaddock } from './sync/paddock-root.mjs';
import { windowWeightMain } from './window-weight/cli.mjs';

const USAGE = `usage: paddock-conformance --app <name> [--root <dir>] [--only C06,C15] [--json] [--out file] [--summary file]
                           [--strict C30,C36] [--no-graph] [--scope apps/<app>] [--artifacts <dir>] [--paddock <dir>] [--version vX.Y.Z] [--rules-md <file>]
                           [--preflight vX.Y.Z]
       paddock-conformance commit-lint ... | sync ...   # in the Rust host: ./dev conformance commit-lint | sync
       paddock-conformance window-weight [kind...] [--root <dir>] [--stats <file>] [--max <kB>] [--record]   # rule 35
       paddock-conformance list [--json]       # --json: id, scope, mode, needs, file of every check (ADR 0060)
       paddock-conformance commands --json      # the subcommands, for docs that name them (ADR 0060)`;

/** The subcommands, in one place: USAGE, `commands --json` and the docs check read this list. `sync` and `commit-lint` run in the Rust
 * host (`./dev conformance sync | commit-lint`, tools/paddock-dev/src/check/sync and commit_lint.rs); this host names them and points there. */
export const COMMANDS = ['list', 'commands', 'window-weight', 'sync', 'commit-lint'];

const CHECKS_DIR = resolve(dirname(fileURLToPath(import.meta.url)), 'checks');

/** Every check as data: where it runs (`scope`: root, apps or both), whether its findings can fail a run (`mode`: gate or report-only), what an app needs for it to apply (`needs`: all, rust or ui) and its source file. */
export function listChecks(registry = checks, dir = CHECKS_DIR) {
  const files = readdirSync(dir);
  return registry.map((c) => ({
    id: c.id,
    title: c.title,
    rule: c.rule,
    scope: c.scope,
    mode: c.mode,
    needs: c.needs ?? 'all',
    file: `conformance/src/checks/${files.find((f) => f.startsWith(`${c.id}-`)) ?? ''}`,
  }));
}

const VALUE = new Set(['stats', 'max', 'app', 'root', 'only', 'out', 'summary', 'artifacts', 'paddock', 'version', 'preflight', 'api', 'repo', 'strict', 'scope', 'rules-md']);

/** Parses `--key value` / `--flag` into an object; throws on anything unknown. */
export function parseArgs(argv) {
  const o = {};
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (!a.startsWith('--')) throw new Error(`unexpected argument: ${a}`);
    const k = a.slice(2);
    if (k === 'json' || k === 'write' || k === 'blocks-only' || k === 'record' || k === 'no-graph') o[k] = true;
    else if (VALUE.has(k)) {
      if (argv[i + 1] === undefined) throw new Error(`--${k} needs a value`);
      o[k] = argv[++i];
    } else throw new Error(`unknown option: ${a}`);
  }
  return o;
}

/** Entry point; returns the exit status. 0 clean, 1 findings, 2 usage, 6 a check did not look, 7 a check is broken. */
export async function main(argv, { log = console.log, err = console.error, env = process.env, registry = checks } = {}) {
  const [cmd, ...rest] = argv;
  try {
    if (!cmd || cmd === '--help' || cmd === '-h') {
      err(USAGE);
      return cmd ? 0 : 2;
    }
    if (cmd === 'list' || cmd === 'commands') {
      // `dev gates check` reads both from the current folder: a sparse checkout is named here, not by a later ENOENT.
      const sparse = fullCheckoutProblem(resolve('.'), env);
      if (sparse) {
        err(sparse);
        return 2;
      }
    }
    if (cmd === 'list') {
      if (rest.includes('--json')) log(JSON.stringify(listChecks()));
      else for (const c of checks) log(`${c.id}  rule ${c.rule}  ${c.title}`);
      return 0;
    }
    if (cmd === 'commands') {
      log(JSON.stringify(COMMANDS));
      return 0;
    }
    if (cmd === 'window-weight') {
      const kinds = [];
      const flags = [];
      for (let i = 0; i < rest.length; i++) {
        if (rest[i].startsWith('--')) {
          flags.push(rest[i]);
          if (!['--record'].includes(rest[i])) flags.push(rest[++i] ?? '');
        } else kinds.push(rest[i]);
      }
      return windowWeightMain(parseArgs(flags), kinds, { log, err });
    }
    if (cmd === 'sync' || cmd === 'commit-lint') {
      err(`paddock-conformance: \`${cmd}\` runs in the Rust host. Fix: run \`./dev conformance ${cmd} ...\` with the same arguments.`);
      return 2;
    }
    const o = parseArgs(argv);
    const sparse = fullCheckoutProblem(resolve(o.root ?? '.'), env);
    if (sparse) {
      err(sparse);
      return 2;
    }
    const result = await runChecks({
      registry,
      root: resolve(o.root ?? '.'),
      app: o.app,
      only: o.only ? o.only.split(',').map((s) => s.trim().toUpperCase()) : null,
      options: {
        artifacts: o.artifacts && resolve(o.artifacts),
        paddock: o.paddock ? resolve(o.paddock) : ownPaddock(),
        version: o.version,
        preflight: o.preflight,
        api: o.api,
        repo: o.repo,
        token: env.GITEA_TOKEN,
        // Offline local runs only (C99 layers 3 and 4 need the registry); CI never passes it. The run says so (a warning).
        graph: o['no-graph'] ? 'skipped' : undefined,
        // C99 only: judge one app's workspaces and crates/ (a release of that app, ER-31).
        scope: o.scope,
        // C104: the engineering-playbook RULES.md to link-check (default: ../engineering-playbook/RULES.md when it exists).
        rulesMd: o['rules-md'] && resolve(o['rules-md']),
      },
    });
    // The evidence of each outcome (with its time) decides the exit status below and is not part of the report both hosts print.
    const { outcomes: _outcomes, ...report } = result;
    writeOutputs(report, { out: o.out, summary: o.summary, env });
    log(o.json ? JSON.stringify(report, null, 2) : formatText(report));
    // `--strict C36`: the warnings of these checks fail the run too (a check that is a warning for apps may block in one repo).
    const strict = new Set((o.strict ?? '').split(',').map((x) => x.trim().toUpperCase()).filter(Boolean));
    // 7 a check is broken, 1 findings, 6 a check did not look (outcome.mjs); `--strict` makes the named checks' warnings fail too.
    return exitStatus(result, strict);
  } catch (e) {
    err(`paddock-conformance: ${e.message}`);
    return 2;
  }
}
