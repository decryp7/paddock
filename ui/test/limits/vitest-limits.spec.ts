// Every unit-test target runs with the one shared hang-detector limit (decision 392, ER-12): no app keeps vitest's 5 s default
// or a value of its own. Read through the Angular workspace files' JSON and the config module each target names (ER-42).
import { existsSync, readFileSync, readdirSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { describe, expect, it } from 'vitest';
import { UNIT_SPEC_LIMIT_MS, limitRegister } from '../../vitest-preset.mts';

const repo = resolve(__dirname, '../../..');

interface Target {
  workspace: string;
  project: string;
  runnerConfig: string | undefined;
}

function unitTestTargets(): Target[] {
  const files = [join(repo, 'ui/angular.json')];
  for (const app of readdirSync(join(repo, 'apps'))) {
    const f = join(repo, 'apps', app, 'app/angular.json');
    if (existsSync(f)) files.push(f);
  }
  const out: Target[] = [];
  for (const file of files) {
    const projects = JSON.parse(readFileSync(file, 'utf8')).projects as Record<string, { architect?: Record<string, any> }>;
    for (const [project, p] of Object.entries(projects)) {
      const t = p.architect?.['test'];
      if (t?.builder === '@angular/build:unit-test') out.push({ workspace: file, project, runnerConfig: t.options?.runnerConfig });
    }
  }
  return out;
}

describe('the register of test time limits', () => {
  it('gives every class its value and the measurement it rests on', () => {
    const classes = Object.entries(limitRegister());
    expect(classes.map(([name]) => name).sort()).toEqual(['e2e-expect', 'script-phase', 'stand-in-tool', 'unit-spec']);
    for (const [name, c] of classes) {
      expect(c.ms, name).toBeGreaterThan(5000);
      expect(c.measured, name).not.toBe('');
      expect(c.basis, name).toMatch(/^docs\/benchmarks\.md, /);
    }
  });
});

describe('the unit-test limit', () => {
  const targets = unitTestTargets();

  it('finds every unit-test target of the repository', () => {
    expect(targets.map((t) => `${t.workspace.replace(repo + '/', '')}:${t.project}`).sort()).toEqual([
      'apps/debrief/app/angular.json:app',
      'apps/dyno/app/angular.json:dyno-app',
      'apps/pitcrew/app/angular.json:app',
      'apps/pitwall/app/angular.json:app',
      'apps/spotter/app/angular.json:app',
      'ui/angular.json:paddock-ui',
      'ui/angular.json:workbench-demo',
    ]);
  });

  for (const t of unitTestTargets()) {
    it(`${t.workspace.replace(repo + '/', '')} ${t.project} takes the shared limit from its runnerConfig`, async () => {
      expect(t.runnerConfig, 'a unit-test target names a runnerConfig that uses ui/vitest-preset.mts').toBeTruthy();
      const config = (await import(pathToFileURL(join(dirname(t.workspace), t.runnerConfig as string)).href)).default;
      expect(config.test.testTimeout).toBe(UNIT_SPEC_LIMIT_MS);
      expect(config.test.hookTimeout).toBe(UNIT_SPEC_LIMIT_MS);
    });
  }
});
