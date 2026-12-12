import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';
import { AttemptRecords, isRed } from './attempt-records.ts';

const t = (title: string, repeat?: number) => ({
  parent: { project: () => ({ name: 'gallery' }) },
  titlePath: () => ['', 'gallery', 'spec.ts', title],
  ...(repeat === undefined ? {} : { repeatEachIndex: repeat }),
});

test('decision 365: each repeat and retry is its own record, and a later one never replaces an earlier red one', () => {
  const r = new AttemptRecords<string>();
  r.add(t('v', 0), { status: 'failed', retry: 0 }, 'first repeat');
  r.add(t('v', 1), { status: 'passed', retry: 0 }, 'second repeat');
  assert.equal(r.records.length, 2);
  assert.deepEqual(
    r.red.map((x) => [x.title, x.repeat, x.data]),
    [['gallery › spec.ts › v', 0, 'first repeat']],
  );
  // A retry that passes is its own record too: the red first try stays red.
  r.add(t('w'), { status: 'timedOut', retry: 0 }, 'try 1');
  r.add(t('w'), { status: 'passed', retry: 1 }, 'try 2');
  assert.deepEqual(
    r.red.map((x) => x.data),
    ['first repeat', 'try 1'],
  );
  assert.deepEqual(r.duplicates, []);
});

test('decision 365: a flaky copy is named per repeat, so a clean first repeat does not hide a flaky second one', () => {
  const r = new AttemptRecords<null>();
  r.add(t('v', 0), { status: 'passed', retry: 0 }, null);
  r.add(t('v', 1), { status: 'failed', retry: 0 }, null);
  r.add(t('v', 1), { status: 'passed', retry: 1 }, null);
  assert.deepEqual(
    r.flaky.map((x) => [x.repeat, x.retry]),
    [[1, 1]],
  );
  // Red on every try is red, not flaky.
  r.add(t('x'), { status: 'failed', retry: 0 }, null);
  r.add(t('x'), { status: 'failed', retry: 1 }, null);
  assert.equal(
    r.flaky.some((x) => x.title.endsWith('x')),
    false,
  );
});

test('decision 365: a key reported twice is kept and named, never merged', () => {
  const r = new AttemptRecords<number>();
  r.add(t('v'), { status: 'failed', retry: 0 }, 1);
  r.add(t('v'), { status: 'passed', retry: 0 }, 2);
  assert.equal(r.records.length, 2);
  assert.equal(r.red.length, 1);
  assert.equal(r.duplicates.length, 1);
});

test('red is a test that ran and did not pass; skipped is not red', () => {
  assert.deepEqual(
    ['passed', 'failed', 'timedOut', 'interrupted', 'skipped'].map(isRed),
    [false, true, true, true, false],
  );
});

test('live: decision 365: every Playwright reporter in the repository records through attempt-records', () => {
  const repo = join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..', '..');
  const files = execFileSync('git', ['ls-files', '*.ts', '*.mjs', '*.cjs', '*.js'], { cwd: repo, encoding: 'utf8' })
    .split('\n')
    .filter((f) => f && !/\.test\.|\.spec\.|node_modules/.test(f));
  // A reporter is a file that defines Playwright's onTestEnd hook.
  const reporters = files.filter((f) => /\bonTestEnd\s*\(/.test(readFileSync(join(repo, f), 'utf8')));
  assert.ok(reporters.length > 0, 'no reporter found: the search is blind (ER-33)');
  const without = reporters.filter((f) => f !== 'ui/projects/paddock-e2e/src/attempt-records.ts' && !/attempt-records(\.ts)?['"]/.test(readFileSync(join(repo, f), 'utf8')));
  assert.deepEqual(without, [], 'each reporter keeps every attempt and repeat through AttemptRecords');
});
