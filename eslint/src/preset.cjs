'use strict';
// The flat-config preset: `module.exports = defineConfig(...require('@decryp7/paddock-eslint').preset({ prefix: 'pc' }))`.
// Needs eslint, @eslint/js, typescript-eslint and angular-eslint (peer dependencies) in the app.
const plugin = require('./plugin.cjs');
const { bulkCalls, bulkFromEnv } = require('./bulk.cjs');

/** A peer dependency, resolved from the app being linted first (so a preset linked from a sibling folder works), then from here. */
function peer(name) {
  try {
    // planner-import: a peer dependency of the linted app, resolved from its folder
    return require(require.resolve(name, { paths: [process.cwd()] }));
  } catch {
    // planner-import: the same peer, from this package
    return require(name);
  }
}

const DEFAULT_IGNORES = ['dist/**', '.angular/**', 'coverage/**', 'node_modules/**', 'src-tauri/**', 'test-results/**', 'playwright-report/**'];

/**
 * @param {object} options
 * @param {string} options.prefix            selector prefix of the app (`pc`, `debrief`)
 * @param {string[]} [options.ignores]       extra ignored globs
 * @param {object} [options.templateRules]   extra rules for `*.html` (an app's reasoned overrides)
 * @param {object} [options.rules]           extra rules for `*.ts`
 * @param {string} [options.storeFlagsAllowedIn] regex of files that may hold `loading`/`error` state flags (the withRequestStatus feature itself)
 * @param {boolean} [options.signalForms]    rule 37: forbid new reactive forms (off while existing forms stay)
 * @param {object} [options.bulk]           options of the `bulkCalls()` block (PRINCIPLES, Bulk APIs; report-only by default)
 */
function preset(options) {
  if (!options || !options.prefix) throw new Error('paddock-eslint preset: { prefix } is required (the app\'s selector prefix)');
  const eslint = peer('@eslint/js');
  const tseslint = peer('typescript-eslint');
  const angular = peer('angular-eslint');
  // `no-restricted-imports` is one rule: a later block replaces an earlier one, so each block lists every path it needs.
  const formsPath = { name: '@angular/forms', importNames: ['FormBuilder', 'ReactiveFormsModule', 'FormGroup', 'FormControl'], message: 'New forms use Signal Forms (rule 37).' };
  const patchPath = { name: '@ngrx/signals', importNames: ['patchState'], message: "Change state in the store's own methods (a *.store.ts file), not outside it (rule 31)." };
  const forms = options.signalForms ? { 'no-restricted-imports': ['error', { paths: [formsPath] }] } : {};
  return [
    { ignores: [...DEFAULT_IGNORES, ...(options.ignores ?? [])] },
    {
      files: ['**/*.ts'],
      extends: [eslint.configs.recommended, tseslint.configs.recommended, angular.configs.tsRecommended],
      processor: angular.processInlineTemplates,
      plugins: { paddock: plugin },
      rules: {
        '@angular-eslint/directive-selector': ['error', { type: 'attribute', prefix: options.prefix, style: 'camelCase' }],
        '@angular-eslint/component-selector': ['error', { type: 'element', prefix: options.prefix, style: 'kebab-case' }],
        // Intentionally unused parameters and bindings carry a leading underscore.
        '@typescript-eslint/no-unused-vars': [
          'error',
          { argsIgnorePattern: '^_', varsIgnorePattern: '^_', caughtErrorsIgnorePattern: '^_', destructuredArrayIgnorePattern: '^_', ignoreRestSiblings: true },
        ],
        'prefer-const': ['error', { ignoreReadBeforeAssign: true }],
        // Rule 33: inject(), signal inputs and outputs.
        '@angular-eslint/prefer-inject': 'error',
        '@angular-eslint/prefer-signals': 'error',
        '@angular-eslint/prefer-signal-model': 'error',
        // Rules 27, 28, 29, 30, 31, 32, 38 (see the rule files).
        'paddock/onpush-explicit': 'error',
        'paddock/no-zone': 'error',
        'paddock/effect-state': 'error',
        'paddock/signal-read-before-await': 'error',
        'paddock/store-rules': ['error', options.storeFlagsAllowedIn ? { allowFlagsIn: options.storeFlagsAllowedIn } : {}],
        'paddock/no-raw-style-values': 'error',
        'paddock/dialog-content-footer': 'error',
        'paddock/dialog-load-tracked': 'error',
        ...forms,
        ...(options.rules ?? {}),
      },
    },
    {
      // ER-21: one definition of "is this a Mac" (`currentPlatform`, `isMacNavigator`); these two files are its only readers of `navigator.platform`.
      // Report-only (ER-41): the severity comes from PADDOCK_BULK_LINT (see src/bulk.cjs and bin/lint-report.cjs); rule file: src/rules/no-navigator-platform.cjs.
      files: ['**/*.ts'],
      ignores: ['**/paddock-ui/shell/platform/src/platform.ts', '**/paddock-e2e/src/keyboard.ts'],
      plugins: { paddock: plugin },
      rules: { 'paddock/no-navigator-platform': bulkFromEnv() },
    },
    {
      // User decision 365: an import() or require() the repository planner cannot read fails the file (rule file:
      // src/rules/planner-resolvable-import.cjs; the planner's own case list in tools/paddock-dev/src/repo_model/ts/). Every source kind the
      // planner reads. Blocking: its first run over the whole tree found none (recorded in the rule's commit and docs/rules.md).
      files: ['**/*.ts', '**/*.mts', '**/*.cts', '**/*.js', '**/*.mjs', '**/*.cjs'],
      plugins: { paddock: plugin },
      rules: { 'paddock/planner-resolvable-import': 'error' },
    },
    {
      // User decision 326: every chart canvas draws after `chartFontReady` (one wait for its fonts). Blocks since its first green run on
      // the real tree (ER-41, recorded in src/rules/canvas-after-fonts.cjs). Specs and the e2e helpers draw no chart.
      files: ['**/*.ts'],
      ignores: ['**/*.spec.ts', '**/e2e/**', '**/paddock-e2e/**', '**/testing/**'],
      plugins: { paddock: plugin },
      rules: { 'paddock/canvas-after-fonts': 'error' },
    },
    {
      // Rule 31: a store is changed only through its own methods, so `patchState` is imported in `*.store.ts` files, the
      // shared store features and tests, and nowhere else.
      files: ['src/**/*.ts'],
      ignores: ['src/**/*.store.ts', 'src/**/*.spec.ts', 'src/app/shared/store/**', 'src/app/core/store/**'],
      rules: {
        'no-restricted-imports': ['error', { paths: options.signalForms ? [patchPath, formsPath] : [patchPath] }],
      },
    },
    {
      files: ['**/*.html'],
      extends: [angular.configs.templateRecommended, angular.configs.templateAccessibility],
      plugins: { paddock: plugin },
      rules: {
        // Rule 33: @if/@for/@switch and [class.x].
        '@angular-eslint/template/prefer-control-flow': 'error',
        '@angular-eslint/template/prefer-class-binding': 'error',
        'paddock/template-no-ng-class': 'error',
        'paddock/template-no-inner-html': 'error',
        ...(options.templateRules ?? {}),
      },
    },
    ...(options.dialogStores?.length
      ? [
          {
            // A store a dialog shows loads in `onInit`: that load is a pending task too (`injectTrackLoad`), or the window settles before it.
            files: options.dialogStores,
            ignores: ['**/*.spec.ts'],
            plugins: { paddock: plugin },
            rules: { 'paddock/dialog-load-tracked': ['error', { hooks: true }] },
          },
        ]
      : []),
    {
      // ADR 0026 §2: a dialog content declares its actions; the frame draws the footer (inline templates of `*dialog*.ts`).
      files: ['**/*dialog*.ts/*.html', '**/*dialog*.html'],
      // The frame itself draws the footer; specs plant footers on purpose.
      ignores: ['**/dialog-frame.ts/*.html', '**/*.spec.ts/*.html'],
      plugins: { paddock: plugin },
      rules: { 'paddock/dialog-frame-footer': 'error' },
    },
    // PRINCIPLES, Bulk APIs: no backend call per item (src/bulk.cjs; report-only: PADDOCK_BULK_LINT=warn reads it).
    ...bulkCalls(options.bulk),
  ];
}

module.exports = { preset, DEFAULT_IGNORES };
