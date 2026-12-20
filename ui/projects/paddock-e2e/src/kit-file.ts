import { existsSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

/**
 * A module next to this file that Playwright loads by path (a global setup, a reporter), with this file's own extension: `.ts` from the
 * sources (Playwright and `node --test` run them), `.js` in the published package (the build emits only `.js`).
 */
export function kitFile(name: string): string {
  // Playwright loads configs as CommonJS (`__dirname`; `import.meta` is a syntax error there), `node --test` and the built
  // package as ESM (no `__dirname`; the frame of this call names the file by URL).
  let dir: string;
  if (typeof __dirname === 'string') dir = __dirname;
  else {
    const url = /(file:\/\/[^\s)]+?):\d+:\d+/.exec(new Error().stack ?? '')?.[1];
    if (!url) throw new Error(`paddock-e2e: cannot locate its own folder for ${name}`);
    dir = dirname(fileURLToPath(url));
  }
  for (const ext of ['ts', 'js']) {
    const file = join(dir, `${name}.${ext}`);
    if (existsSync(file)) return file;
  }
  throw new Error(`paddock-e2e: no ${name}.ts or ${name}.js in ${dir}; the package is incomplete`);
}
