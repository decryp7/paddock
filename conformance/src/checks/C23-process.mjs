// C23: commit messages follow the shared commit-lint rules (Conventional Commits; no Co-Authored-By; no AI attribution).
import { existsSync } from 'node:fs';
import { join } from 'node:path';
import { error, warn } from '../finding.mjs';
import { descendsFromRule, lint, messagesInRange, relandProblem } from '../commit-lint.mjs';

const check = {
  id: 'C23',
  scope: 'apps',
  mode: 'gate',
  needs: 'all',
  title: 'Commit messages: Conventional Commits, no co-author or AI attribution',
  rule: 8,
  run(ctx) {
    return commitFindings(ctx);
  },
};

function commitFindings(ctx) {
  if (!existsSync(join(ctx.root, '.git'))) return [warn('C23', 8, '.git', 1, 'not a git checkout (an export?): commit messages were not checked', 'Run the conformance job on a checkout with history.')];
  const out = [];
  const range = ctx.config.commitRange ?? '-200';
  let items;
  try {
    items = messagesInRange(range, ctx.root, ctx.options.git);
  } catch (e) {
    return [error('C23', 8, '.git', 1, `cannot read the commit history (${range}): ${e.message}`, 'Fetch enough history (fetch-depth) or set commitRange in paddock.conformance.json.')];
  }
  let unmeasured = false;
  for (const { id, sha, message } of items) {
    // A re-land is judged when it descends from the commit that introduces the rule; the ones before it stay as they are.
    let reland = false;
    if (relandProblem(message)) {
      const d = descendsFromRule(sha, ctx.root, ctx.options.git, ctx.options.relandRule);
      reland = d === true;
      unmeasured ||= d === null;
    }
    for (const p of lint(message, { landed: true, reland })) out.push(error('C23', 8, `commit ${id}`, 1, p, 'Reword the commit (git commit --amend / rebase) before it is pushed.'));
  }
  if (unmeasured) {
    // CI must measure it: a shallow clone would otherwise make the re-land rule never run there (ER-33).
    const strict = ctx.options.strictUnmeasured ?? Boolean(process.env.CI);
    out.push((strict ? error : warn)('C23', 8, '.git', 1, 're-lands were not judged (not measured): the commit that introduces the re-land rule is not in this clone', 'Fetch the full history (fetch-depth: 0).'));
  }
  return out;
}

export default check;
