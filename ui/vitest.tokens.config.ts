import { defineConfig } from 'vitest/config';

export default defineConfig({ test: { environment: 'node', include: ['test/tokens/**/*.spec.ts', 'test/limits/**/*.spec.ts'] } });
