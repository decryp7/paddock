//! Positive controls of the TypeScript rows (user decision 415, ER-33): each row's real command, run on a planted fault, goes red, and on
//! the clean fixture goes green, so a row that cannot see its fault is a red test. The fixtures live in a temp folder that links the
//! repository's `node_modules` (nothing is installed or written to the repository, ER-45).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::pre_push::ts_rows::{LIST_SCRIPT, TSC_SCRIPT, eslint_args, sh};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().to_path_buf()
}

/// A temp folder with the repository's `node_modules` linked in, or the reason it cannot be made (the test is then not measured).
fn fixture() -> Result<tempfile::TempDir, String> {
    let modules = repo().join("node_modules");
    for tool in ["tsc", "eslint", "playwright"] {
        if !modules.join(".bin").join(tool).exists() {
            return Err(format!(
                "node_modules/.bin/{tool} is not installed: run `./dev worktree ready --needs node-modules`"
            ));
        }
    }
    #[cfg(unix)]
    {
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        std::os::unix::fs::symlink(&modules, dir.path().join("node_modules")).map_err(|e| e.to_string())?;
        Ok(dir)
    }
    #[cfg(not(unix))]
    Err("the fixture links node_modules with a symlink".into())
}

fn put(dir: &Path, name: &str, text: &str) {
    let file = dir.join(name);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
}

/// The command a row runs, started exactly as the row's `Gate` says (program, arguments, folder), with this process's environment.
// A test starts the very program a row starts, in a fixture folder; the child is short and ends with `output()`.
#[allow(clippy::disallowed_methods)]
fn run(dir: &Path, program: &str, args: Vec<String>) -> Output {
    Command::new(program)
        .args(args)
        .current_dir(dir)
        .output()
        .expect("the row's program starts")
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

const TSCONFIG: &str = r#"{"compilerOptions":{"noEmit":true,"strict":true,"target":"es2022","module":"esnext","moduleResolution":"bundler","types":[]},"files":["a.ts"]}"#;

#[test]
fn the_tsc_row_goes_red_on_a_planted_type_error_and_green_without_it() {
    let dir = match fixture() {
        Ok(d) => d,
        Err(why) => paddock_testkit::not_measured!(&why),
    };
    put(dir.path(), "tsconfig.json", TSCONFIG);
    put(dir.path(), "a.ts", "export const n: number = 1;\n");
    let args = sh(TSC_SCRIPT, &[".".to_string(), "tsconfig.json".to_string()]);
    let clean = run(dir.path(), "sh", args.clone());
    assert!(
        clean.status.success(),
        "the clean fixture is green (the control sees nothing wrong): {}",
        text(&clean)
    );
    put(dir.path(), "a.ts", "export const n: number = 'not a number';\n");
    let bad = run(dir.path(), "sh", args);
    assert!(!bad.status.success(), "a type error must fail the row: {}", text(&bad));
    assert!(text(&bad).contains("TS2322"), "and the output names it: {}", text(&bad));
}

#[test]
fn the_tsc_row_checks_every_tsconfig_and_one_failure_fails_the_row() {
    let dir = match fixture() {
        Ok(d) => d,
        Err(why) => paddock_testkit::not_measured!(&why),
    };
    put(dir.path(), "good.json", TSCONFIG);
    put(dir.path(), "bad.json", &TSCONFIG.replace("a.ts", "b.ts"));
    put(dir.path(), "a.ts", "export const n: number = 1;\n");
    put(dir.path(), "b.ts", "export const m: string = 1;\n");
    let out = run(
        dir.path(),
        "sh",
        sh(TSC_SCRIPT, &[".".to_string(), "bad.json".to_string(), "good.json".to_string()]),
    );
    assert!(!out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains("-p good.json"),
        "the first failure does not hide the next tsconfig: {}",
        text(&out)
    );
}

#[test]
fn the_eslint_row_goes_red_on_a_planted_lint_error_and_green_without_it() {
    let dir = match fixture() {
        Ok(d) => d,
        Err(why) => paddock_testkit::not_measured!(&why),
    };
    put(
        dir.path(),
        "eslint.config.mjs",
        "import tseslint from 'typescript-eslint';\nexport default [{ files: ['**/*.ts'], languageOptions: { parser: tseslint.parser }, rules: { 'no-debugger': 'error' } }];\n",
    );
    put(dir.path(), "a.ts", "export const n = 1;\n");
    let args = eslint_args(&["a.ts".to_string()]);
    let clean = run(dir.path(), "npx", args.clone());
    assert!(clean.status.success(), "the clean fixture is green: {}", text(&clean));
    put(dir.path(), "a.ts", "debugger;\nexport const n = 1;\n");
    let bad = run(dir.path(), "npx", args);
    assert!(!bad.status.success(), "a lint error must fail the row: {}", text(&bad));
    assert!(text(&bad).contains("no-debugger"), "{}", text(&bad));
}

const PW_CONFIG: &str =
    "import { defineConfig } from '@playwright/test';\nexport default defineConfig({ testDir: '.', testMatch: 'a.spec.ts' });\n";
const PW_SPEC: &str = "import { test } from '@playwright/test';\ntest('x', async () => {});\n";

#[test]
fn the_playwright_list_row_goes_red_on_a_bad_import_in_the_config_or_a_spec_and_green_without_one() {
    let dir = match fixture() {
        Ok(d) => d,
        Err(why) => paddock_testkit::not_measured!(&why),
    };
    put(dir.path(), "playwright.config.ts", PW_CONFIG);
    put(dir.path(), "a.spec.ts", PW_SPEC);
    let args = sh(LIST_SCRIPT, &["playwright.config.ts".to_string()]);
    let clean = run(dir.path(), "sh", args.clone());
    assert!(
        clean.status.success(),
        "the clean fixture lists its test (the control sees nothing wrong): {}",
        text(&clean)
    );
    put(
        dir.path(),
        "playwright.config.ts",
        &format!("import './missing-module.ts';\n{PW_CONFIG}"),
    );
    let bad_config = run(dir.path(), "sh", args.clone());
    assert!(
        !bad_config.status.success(),
        "a config with a bad import must fail the row: {}",
        text(&bad_config)
    );
    put(dir.path(), "playwright.config.ts", PW_CONFIG);
    put(dir.path(), "a.spec.ts", &format!("import '@decryp7/not-there';\n{PW_SPEC}"));
    let bad_spec = run(dir.path(), "sh", args);
    assert!(
        !bad_spec.status.success(),
        "a spec with a bad import must fail the row: {}",
        text(&bad_spec)
    );
    assert!(text(&bad_spec).contains("Cannot find module"), "{}", text(&bad_spec));
}

#[test]
fn the_tsc_row_accepts_a_project_that_imports_a_sibling_folder_and_an_inline_sources_lib_config() {
    let dir = match fixture() {
        Ok(d) => d,
        Err(why) => paddock_testkit::not_measured!(&why),
    };
    // The shape of ui/: a project folder whose tsconfig reaches a sibling folder (a `paths` mapping to another package's sources) and a
    // ng-packagr library config with `inlineSources` and no source map. A raw `tsc` rejects both (TS6059, TS5051) with no flags.
    put(dir.path(), "shared/lib.ts", "export const n: number = 1;\n");
    put(
        dir.path(),
        "app/a.ts",
        "import { n } from '../shared/lib.ts';\nexport const m: number = n;\n",
    );
    put(
        dir.path(),
        "app/tsconfig.json",
        r#"{"compilerOptions":{"noEmit":true,"strict":true,"target":"es2022","module":"esnext","moduleResolution":"bundler","types":[],"allowImportingTsExtensions":true,"outDir":"out","inlineSources":true},"files":["a.ts"]}"#,
    );
    let app = dir.path().join("app");
    let out = run(&app, "sh", sh(TSC_SCRIPT, &["..".to_string(), "tsconfig.json".to_string()]));
    assert!(out.status.success(), "{}", text(&out));
    let raw = run(
        &app,
        "npx",
        ["--no-install", "tsc", "--noEmit", "-p", "tsconfig.json"]
            .map(String::from)
            .to_vec(),
    );
    assert!(
        !raw.status.success(),
        "the control: a bare `tsc --noEmit -p` fails this shape ({})",
        text(&raw)
    );
}
