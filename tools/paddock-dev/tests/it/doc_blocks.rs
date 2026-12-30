//! The shared doc blocks in the apps' documents and their command, `./dev conformance sync --blocks-only`: what is found, what is
//! written, what stops it, and the same answer as the JavaScript program as long as that exists.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::check::{has_node, node, repo_root};
use paddock_dev::check::sync::blocks::{AppNames, Block, State, from_rules, inspect};
use paddock_dev::check::sync::{Plan, plan, write};
use paddock_dev::ci_server::{REAL, REPO};
use paddock_dev::generators::registry::Registry;
use paddock_dev::generators::run::classify_failure;
use paddock_env::{There, there};
use paddock_testkit::git_fixture::copy_tree;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;

const RULES: &str = "# Rules\n\nWords before.\n\n## All\n\n1. **One.** See [the ADR](adr/0014.md), [here](#all), [there](https://a.example/x) and [me](mailto:a@b.c).\n\n```sh\n## not a heading\n```\n\n### Deeper\n\nEnd.  \n\n\n";
const REGISTRY: &str = r###"{
  "$comment": "words for people",
  "blocks": [
    { "name": "rules", "source": "rules", "heading": "## Paddock rules (binding)" },
    { "name": "style", "file": "style.md", "heading": "## Style" },
    { "name": "lessons", "file": "lessons.md", "whole": true }
  ],
  "defaultTargets": { "AGENTS.md": ["rules", "style"], "docs/lessons.md": ["lessons"] },
  "optionalTargets": ["docs/lessons.md"],
  "appsWithoutBlocks": ["a-demo"]
}"###;

fn put(root: &Path, rel: &str, text: &str) {
    let to = root.join(rel);
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    std::fs::write(to, text).unwrap();
}

fn text(root: &Path, rel: &str) -> String {
    std::fs::read_to_string(root.join(rel)).unwrap()
}

/// A checkout with the app `an-app`, whose documents are in order, and the demo `a-demo`, which has none.
fn checkout() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    put(d.path(), "docs/rules.md", RULES);
    put(d.path(), "docs/blocks/blocks.json", REGISTRY);
    put(
        d.path(),
        "docs/blocks/style.md",
        "## Style\n\n{{AppName}} is `{{app}}`; {{other}} stays.\n",
    );
    put(d.path(), "docs/blocks/lessons.md", "# Lessons\n\nOne.\n");
    put(d.path(), "apps/a-demo/paddock.ci.json", "{}\n");
    // What a build leaves behind of an app that is gone.
    put(d.path(), "apps/gone/src-tauri/gen/schema.json", "{}\n");
    put(d.path(), "apps/.DS_Store", "");
    put(d.path(), "apps/an-app/paddock.ci.json", "{}\n");
    put(d.path(), "apps/an-app/AGENTS.md", "# An app\n\nIts own words.\n");
    put(d.path(), "apps/an-app/docs/lessons.md", "");
    let made = plan(d.path(), &[]).unwrap();
    write(d.path(), &made).unwrap();
    d
}

/// The command as `./dev conformance` starts it: the exit status, standard output and standard error.
fn command(root: &Path, args: &[&str]) -> (i32, String, String) {
    let out = crate::dev_bin::command()
        .current_dir(root)
        .args(["conformance", "sync"])
        .args(args)
        .output()
        .unwrap();
    let said = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    (out.status.code().unwrap(), said(&out.stdout), said(&out.stderr))
}

fn states(p: &Plan) -> Vec<(&str, State)> {
    p.items.iter().map(|i| (i.block.as_str(), i.state)).collect()
}

#[test]
fn a_document_in_order_holds_the_app_names_and_the_words_of_its_own() {
    let d = checkout();
    let p = plan(d.path(), &[]).unwrap();
    assert_eq!(p.apps, 1, "the demo has no shared block, and what is left of a deleted app is none");
    assert_eq!(states(&p), [("rules", State::Ok), ("style", State::Ok), ("lessons", State::Ok)]);
    assert!(p.texts.is_empty());
    let agents = text(d.path(), "apps/an-app/AGENTS.md");
    assert!(
        agents.starts_with("# An app\n\nIts own words.\n\n<!-- paddock:block rules rev="),
        "{agents}"
    );
    assert!(
        agents.contains("\nAn-app is `an-app`; {{other}} stays.\n<!-- /paddock:block style -->\n"),
        "{agents}"
    );
    let (code, out, err) = command(d.path(), &["--blocks-only"]);
    assert_eq!((code, out.as_str(), err.as_str()), (0, "in sync: 3 blocks in 1 apps\n", ""));
}

#[test]
fn the_rules_stand_one_level_down_with_links_that_work_from_an_app() {
    let block = from_rules(RULES).unwrap();
    let docs = format!("{REAL}/{REPO}/src/branch/main/docs/");
    assert!(
        block.starts_with("## Paddock rules (binding)\n\nThe family's binding rules, copied from [paddock/docs/rules.md]("),
        "{block}"
    );
    assert!(!block.contains("Words before."));
    assert!(
        block.ends_with(&format!(
            "\n\n### All\n\n1. **One.** See [the ADR]({docs}adr/0014.md), [here](#all), [there](https://a.example/x) and [me](mailto:a@b.c).\n\n```sh\n## not a heading\n```\n\n#### Deeper\n\nEnd.\n"
        )),
        "{block}"
    );
    assert!(from_rules("# Rules\n").unwrap_err().contains("no \"## \" section"));
}

#[test]
fn each_way_out_of_order_has_its_name_and_is_put_in_order() {
    let d = checkout();
    let good = text(d.path(), "apps/an-app/AGENTS.md");
    let rev = good.lines().find(|l| l.contains(":block style rev=")).unwrap();
    let style = &good[good.find(rev).unwrap()..];
    let edited = good.replace("{{other}} stays", "{{other}} goes");
    let outdated = good.replace(rev, "<!-- paddock:block style rev=00000000 -->");
    let missing = good.replace(style, "");
    let unmarked = format!("{missing}## Style\n\nold words\n\n```\n## in a fence\n```\n\n## Next\n\nkept\n");
    for (now, state, after) in [
        (&edited, State::Edited, good.clone()),
        (&outdated, State::Outdated, good.clone()),
        (&missing, State::Missing, good.clone()),
        (&unmarked, State::Unmarked, format!("{good}\n## Next\n\nkept\n")),
    ] {
        put(d.path(), "apps/an-app/AGENTS.md", now);
        let (code, out, _) = command(d.path(), &["--blocks-only", "--app", "an-app"]);
        let line = format!("differs  apps/an-app/AGENTS.md: block style is {}\n", state.name());
        assert_eq!(code, 1, "{out}");
        assert_eq!(out, format!("{line}1 difference(s); run with --write to repair them\n"));
        assert_eq!(&text(d.path(), "apps/an-app/AGENTS.md"), now, "nothing is written without --write");
        let (code, out, err) = command(d.path(), &["--blocks-only", "--write"]);
        assert_eq!((code, err.as_str()), (0, ""), "{out}");
        assert!(out.ends_with("wrote 1 file(s): apps/an-app/AGENTS.md\n"), "{out}");
        assert_eq!(text(d.path(), "apps/an-app/AGENTS.md"), after, "{state:?}");
    }
}

#[test]
fn a_marker_without_its_partner_stops_the_writing_of_every_document() {
    let d = checkout();
    let good = text(d.path(), "apps/an-app/AGENTS.md");
    put(d.path(), "apps/an-app/docs/lessons.md", "own words\n");
    let begin = good.lines().find(|l| l.contains(":block style rev=")).unwrap();
    for broken in [good.replace("<!-- /paddock:block style -->\n", ""), good.replace(begin, "")] {
        put(d.path(), "apps/an-app/AGENTS.md", &broken);
        let (code, out, _) = command(d.path(), &["--blocks-only"]);
        assert!(code == 1 && out.contains("block style is broken"), "{code} {out}");
        let (code, _, err) = command(d.path(), &["--blocks-only", "--write"]);
        assert_eq!(code, 2, "{err}");
        assert!(
            err.contains("no partner in apps/an-app/AGENTS.md (block style)") && err.contains("by hand"),
            "{err}"
        );
        assert_eq!(text(d.path(), "apps/an-app/AGENTS.md"), broken);
        assert_eq!(
            text(d.path(), "apps/an-app/docs/lessons.md"),
            "own words\n",
            "nor is another document written"
        );
    }
}

#[test]
fn an_app_may_lack_an_optional_document_but_not_the_other() {
    let d = checkout();
    std::fs::remove_file(d.path().join("apps/an-app/docs/lessons.md")).unwrap();
    std::fs::remove_file(d.path().join("apps/an-app/AGENTS.md")).unwrap();
    let p = plan(d.path(), &[]).unwrap();
    assert_eq!(states(&p), [("rules", State::Missing), ("style", State::Missing)]);
}

#[test]
fn an_app_names_its_own_documents_and_its_shown_name() {
    let d = checkout();
    put(
        d.path(),
        "apps/an-app/paddock.conformance.json",
        r#"{"appName":"Shown","docBlocks":{"docs/x.md":["style"]}}"#,
    );
    let p = plan(d.path(), &[]).unwrap();
    assert_eq!(states(&p), [("style", State::Missing)]);
    assert!(p.texts["apps/an-app/docs/x.md"].contains("Shown is `an-app`"));
    put(
        d.path(),
        "apps/an-app/paddock.conformance.json",
        r#"{"docBlocks":{"docs/x.md":["no-such"]}}"#,
    );
    let e = plan(d.path(), &[]).unwrap_err();
    assert!(
        e.contains("unknown block \"no-such\"") && e.contains("rules, style, lessons"),
        "{e}"
    );
    put(
        d.path(),
        "apps/an-app/paddock.conformance.json",
        r#"{"docBlocks":{"docs/x.md":"style"}}"#,
    );
    assert!(plan(d.path(), &[]).unwrap_err().contains("docBlocks"));
}

/// Each of these would else be told as "in order" or as a stale copy.
#[test]
fn what_cannot_be_read_is_an_error_with_its_name_and_no_difference() {
    let cases: [(&str, &[u8], &str); 5] = [
        ("docs/blocks/blocks.json", b"{", "docs/blocks/blocks.json"),
        (
            "docs/blocks/blocks.json",
            br#"{"blocks":[{"name":"x"}],"defaultTargets":{},"optionalTargets":[],"appsWithoutBlocks":[]}"#,
            "needs either file or source",
        ),
        ("docs/rules.md", b"no section\n", "docs/rules.md has no"),
        ("docs/blocks/style.md", b"\xff\n", "docs/blocks/style.md"),
        ("apps/an-app/AGENTS.md", b"caf\xe9\n", "apps/an-app: AGENTS.md"),
    ];
    for (file, bytes, says) in cases {
        let d = checkout();
        std::fs::write(d.path().join(file), bytes).unwrap();
        for args in [&["--blocks-only"][..], &["--blocks-only", "--write"]] {
            let (code, out, err) = command(d.path(), args);
            assert_eq!((code, out.as_str()), (2, ""), "{file}: {err}");
            assert!(err.starts_with("sync: ") && err.contains(says), "{file}: {err}");
        }
    }
    let d = checkout();
    assert_eq!(command(d.path(), &["--blocks-only", "--app", "no-such"]).0, 2);
    std::fs::rename(d.path().join("apps/an-app"), d.path().join("moved")).unwrap();
    let (code, _, err) = command(d.path(), &["--blocks-only"]);
    assert!(code == 2 && err.contains("no app was looked at"), "{code} {err}");
}

/// `./dev gen check` calls the copies stale only when the command found a difference. Text that could not be compared is not measured:
/// writing the copies again helps nobody who has a broken checkout.
#[test]
fn the_generator_tells_a_stale_copy_from_one_that_nobody_could_compare() {
    let registry = Registry::parse(&text(&repo_root(), "docs/generators.toml")).unwrap();
    let g = registry.generators.iter().find(|g| g.id == "app-doc-blocks").unwrap();
    assert_eq!(g.check[..3], ["./dev", "conformance", "sync"]);
    let args: Vec<&str> = g.check[3..].iter().map(String::as_str).collect();
    let answer = |root: &Path| {
        let (code, out, err) = command(root, &args);
        let said = format!("{out}{err}");
        (code, classify_failure(g, Some(code), "", &said).is_ok())
    };
    let d = checkout();
    assert_eq!(command(d.path(), &args).0, 0);
    put(d.path(), "docs/blocks/style.md", "## Style\n\nnew\n");
    assert_eq!(answer(d.path()), (1, true));
    std::fs::remove_file(d.path().join("docs/blocks/style.md")).unwrap();
    assert_eq!(answer(d.path()), (2, false));
}

#[test]
fn the_command_refuses_what_only_the_javascript_program_does() {
    let d = checkout();
    for args in [
        &[][..],
        &["--write"],
        &["--blocks-only", "--root", "apps/an-app"],
        &["--blocks-only", "--nope"],
    ] {
        let (code, out, err) = command(d.path(), args);
        assert_eq!((code, out.as_str()), (2, ""), "{args:?}: {err}");
        assert!(err.contains("sync --blocks-only [--write] [--app <name>]"), "{args:?}: {err}");
    }
}

/// How the text of a document is changed.
type Change = fn(&str) -> String;

/// While the JavaScript program is there: both see the same state of every block and make the same text, for the real documents and for
/// each of them out of order in several ways.
#[test]
fn both_programs_find_and_make_the_same_for_every_app() {
    let program = repo_root().join("conformance/src/sync/plan.mjs");
    if matches!(there(program.metadata()), There::No) || !has_node() {
        paddock_testkit::not_measured!("the JavaScript program or node is not here");
    }
    let d = tempfile::tempdir().unwrap();
    let from = repo_root();
    copy_tree(&from.join("docs/blocks"), &d.path().join("docs/blocks"));
    put(d.path(), "docs/rules.md", &text(&from, "docs/rules.md"));
    let real = plan(&from, &[]).unwrap();
    let files: std::collections::BTreeSet<&str> = real.items.iter().map(|i| i.path.as_str()).collect();
    assert!(real.apps >= 7 && files.len() >= 7, "{files:?}");
    // One more app for each way: the text of a real document, changed.
    let ways: [(&str, Change); 7] = [
        ("same", str::to_string),
        ("empty", |_| "own words\n".to_string()),
        ("stale", |t| {
            t.lines()
                .map(|l| {
                    if l.starts_with("<!-- paddock:block ") {
                        format!("{}00000000 -->\n", &l[..l.len() - 12])
                    } else {
                        format!("{l}\n")
                    }
                })
                .collect()
        }),
        ("edited", |t| t.replace("the", "teh")),
        ("bare", |t| {
            t.lines()
                .filter(|l| !l.contains("paddock:block "))
                .map(|l| format!("{l}\n"))
                .collect()
        }),
        ("open", |t| {
            t.lines()
                .filter(|l| !l.starts_with("<!-- /paddock:block "))
                .map(|l| format!("{l}\n"))
                .collect()
        }),
        ("crlf", |t| t.replace('\n', "\r\n")),
    ];
    let mut apps = Vec::new();
    for app in std::fs::read_dir(from.join("apps")).unwrap() {
        let app = app.unwrap().file_name().into_string().unwrap();
        let prefix = format!("apps/{app}/");
        let own: Vec<&str> = files.iter().filter_map(|f| f.strip_prefix(&prefix)).collect();
        for (way, change) in ways {
            let made = format!("{app}-{way}");
            for file in &own {
                put(
                    d.path(),
                    &format!("apps/{made}/{file}"),
                    &change(&text(&from, &format!("{prefix}{file}"))),
                );
            }
            if !own.is_empty() {
                apps.push(made);
            }
        }
    }
    let ours = plan(d.path(), &apps).unwrap();
    let seen: std::collections::HashSet<&str> = ours.items.iter().map(|i| i.state.name()).collect();
    assert_eq!(seen.len(), 6, "every state is met, else the comparison shows little: {seen:?}");
    let driver = r#"
import { pathToFileURL } from 'node:url';
import { join } from 'node:path';
const load = (p) => import(pathToFileURL(join(process.cwd(), p)).href);
const { planBlocks } = await load('conformance/src/sync/plan.mjs');
const { loadConfig } = await load('conformance/src/context.mjs');
const { root, apps } = JSON.parse(process.env.CASES);
const items = apps.flatMap((app) => {
  const folder = join(root, 'apps', app);
  return planBlocks({ root: folder, paddock: root, config: loadConfig(folder, app) }).items.map((i) => ({ ...i, path: `apps/${app}/${i.path}` }));
});
const texts = Object.fromEntries(items.map((i) => [i.path, i.desired]));
process.stdout.write(JSON.stringify({ items: items.map((i) => [i.path, i.block, i.state]), texts }));
"#;
    let answer = node(driver, &[("CASES", json!({"root": d.path(), "apps": apps}).to_string())]);
    let theirs: Value = serde_json::from_str(&answer).unwrap();
    let items: Vec<[&str; 3]> = ours
        .items
        .iter()
        .map(|i| [i.path.as_str(), i.block.as_str(), i.state.name()])
        .collect();
    let mut theirs_items: Vec<Vec<String>> = serde_json::from_value(theirs["items"].clone()).unwrap();
    let mut items: Vec<Vec<String>> = items.iter().map(|i| i.iter().map(ToString::to_string).collect()).collect();
    items.sort();
    theirs_items.sort();
    assert_eq!(items, theirs_items);
    let made: BTreeMap<String, String> = serde_json::from_value(theirs["texts"].clone()).unwrap();
    for (path, want) in &made {
        let got = ours.texts.get(path).cloned().unwrap_or_else(|| text(d.path(), path));
        assert!(got == *want, "{path}: the two programs make another text");
    }
}

#[test]
fn a_name_that_begins_like_another_and_a_mark_of_the_wrong_form_are_no_marker() {
    let block = Block {
        name: "style".into(),
        heading: None,
        whole: false,
        text: "x\n".into(),
    };
    let app = AppNames {
        id: "a".into(),
        shown: "A".into(),
    };
    for line in [
        "<!-- paddock:block style-more rev=01234567 -->",
        "<!-- paddock:block style rev=0123456 -->",
        "<!-- paddock:block style rev=0123456G -->",
        " <!-- paddock:block style rev=01234567 -->",
    ] {
        assert_eq!(inspect(line, &block, &app).0, State::Missing, "{line}");
    }
}
