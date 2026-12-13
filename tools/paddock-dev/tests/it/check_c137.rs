//! C137 (an app e2e spec imports the kit by package name only when its CI job builds it), ported from the JavaScript host (decision
//! 371): the Rust check against the JavaScript check's answers on fixture trees (the cases of the retired `c137-e2e-kit-import.test.mjs`)
//! and on this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, tree_of};
use paddock_dev::check::c137::kit_import_line;

const SPEC: &str = "apps/debrief/app/e2e/dock.e2e.ts";
const IMPORT: &str = "import { settledLayout } from '@decryp7/paddock-e2e';\n";
const OWN: (&str, &str) = ("apps/debrief/paddock.ci.json", "{\"workflow\":\"debrief.yml\"}");

fn wf(run: &str) -> String {
    format!("jobs:\n  e2e:\n    steps:\n      - name: x\n        run: {run}\n      - name: t\n        run: npx playwright test\n")
}

#[test]
fn c137_bad_an_app_with_its_own_workflow_that_never_builds_the_kit() {
    let (own, ci) = (wf("npm run build -w ui"), wf("npm run build:e2e -w ui"));
    let d = tree_of(&[
        (SPEC, IMPORT),
        OWN,
        (".gitea/workflows/debrief.yml", &own),
        (".gitea/workflows/ci.yml", &ci),
    ]);
    hold("c137-own-workflow", "C137", d.path());
}

#[test]
fn c137_good_the_own_workflow_builds_the_kit_the_import_is_relative_or_a_type_import() {
    let own = wf("npm run build:e2e -w ui");
    hold(
        "c137-built",
        "C137",
        tree_of(&[(SPEC, IMPORT), OWN, (".gitea/workflows/debrief.yml", &own)]).path(),
    );
    hold(
        "c137-relative",
        "C137",
        tree_of(&[(
            SPEC,
            "import { a } from '../../../../ui/projects/paddock-e2e/src/settled-layout.ts';\n",
        )])
        .path(),
    );
    hold(
        "c137-type",
        "C137",
        tree_of(&[(SPEC, "import type { Page } from '@decryp7/paddock-e2e';\n")]).path(),
    );
}

#[test]
fn c137_a_comment_only_mention_of_build_e2e_is_not_a_build_step() {
    let own = wf("|\n          # npm run build:e2e -w ui\n          npm run build -w ui");
    hold(
        "c137-comment",
        "C137",
        tree_of(&[(SPEC, IMPORT), OWN, (".gitea/workflows/debrief.yml", &own)]).path(),
    );
}

#[test]
fn c137_a_leg_of_ci_yml_each_e2e_command_list_must_run_the_step() {
    let dyno = "apps/dyno/app/e2e/a.e2e.ts";
    let ci = wf("npm run build:e2e -w ui");
    let with = r#"{"e2e":["npm run build -w ui","npm run build:e2e -w ui"],"e2eWebkit":["npm run build:e2e -w ui"]}"#;
    let without = r#"{"e2e":["npm run build -w ui","npm run build:e2e -w ui"],"e2eWebkit":["npm run build -w ui"]}"#;
    hold(
        "c137-leg-with",
        "C137",
        tree_of(&[
            (dyno, IMPORT),
            ("apps/dyno/paddock.ci.json", with),
            (".gitea/workflows/ci.yml", &ci),
        ])
        .path(),
    );
    hold(
        "c137-leg-without",
        "C137",
        tree_of(&[
            (dyno, IMPORT),
            ("apps/dyno/paddock.ci.json", without),
            (".gitea/workflows/ci.yml", &ci),
        ])
        .path(),
    );
}

#[test]
fn c137_reports_an_app_whose_contract_cannot_be_read_and_reads_app_specs_only() {
    hold("c137-no-contract", "C137", tree_of(&[(SPEC, IMPORT)]).path());
    hold("c137-ui-spec", "C137", tree_of(&[("ui/e2e/a.spec.ts", IMPORT)]).path());
}

#[test]
fn c137_finds_the_line_of_the_import_multi_line_imports_included() {
    assert_eq!(kit_import_line("// x\nimport {\n  a,\n} from '@decryp7/paddock-e2e';\n"), 2);
    assert_eq!(kit_import_line("import { a } from './x';\n"), 0);
    // JavaScript's `\s+(?!type\b)`: one space before `type` is a type import, two let `\s+` stop short of it.
    assert_eq!(kit_import_line("import type { P } from '@decryp7/paddock-e2e';\n"), 0);
    assert_eq!(kit_import_line("import  type { P } from '@decryp7/paddock-e2e';\n"), 1);
    assert_eq!(
        kit_import_line("import type { P } from '@decryp7/paddock-e2e';\nimport { a } from '@decryp7/paddock-e2e';\n"),
        2
    );
}

#[test]
fn c137_counts_the_build_only_in_the_job_that_runs_playwright() {
    let split = "jobs:\n  build:\n    steps:\n      - name: b\n        run: npm run build:e2e -w ui\n  e2e:\n    steps:\n      - name: t\n        run: npx playwright test\n";
    hold(
        "c137-split-jobs",
        "C137",
        tree_of(&[(SPEC, IMPORT), OWN, (".gitea/workflows/debrief.yml", split)]).path(),
    );
    let both = "jobs:\n  e2e:\n    steps:\n      - name: b\n        run: npm run build:e2e -w ui\n      - name: t\n        run: npx playwright test\n  lint:\n    steps:\n      - name: l\n        run: npm run lint\n";
    hold(
        "c137-both-jobs",
        "C137",
        tree_of(&[(SPEC, IMPORT), OWN, (".gitea/workflows/debrief.yml", both)]).path(),
    );
    let none = "jobs:\n  lint:\n    steps:\n      - name: l\n        run: npm run build:e2e\n";
    hold(
        "c137-no-playwright",
        "C137",
        tree_of(&[(SPEC, IMPORT), OWN, (".gitea/workflows/debrief.yml", none)]).path(),
    );
}

#[test]
fn live_c137_tree_run_is_sound() {
    live_tree_sound("C137");
}

/// ER-33: a contract that exists but cannot be read. The JavaScript check called it unreadable and reported the spec (an error that says
/// it cannot tell); the port reports "not measured".
#[cfg(unix)]
#[test]
fn c137_an_unreadable_contract_is_not_measured() {
    crate::ported::blind(
        "c137-blind-contract",
        "C137",
        &[
            (SPEC, IMPORT),
            ("apps/debrief/paddock.ci.json", "{\"e2e\":[\"npm run build:e2e -w ui\"]}"),
        ],
        "apps/debrief/paddock.ci.json",
        "JS: ctx.read is null, JSON.parse('') throws, so the contract cannot be read: an error",
    );
}
