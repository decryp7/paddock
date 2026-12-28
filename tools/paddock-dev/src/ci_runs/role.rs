//! The role of a CI run: landing, trial, main, scheduled, rule 54 or other (ER-21: the class, not the instances).
//!
//! Five mechanisms depended on a run being a train's, read from the branch name (`refs/heads/train/*`): the test-cache pass records,
//! the CI-tier publish of the tool, the landing scope, the yielding of scheduled runs and trials, and the dispatch guards' first-green register (`guard-record`, deleted by decision 932 of 2026-12-23). Landings moved to
//! `./dev land` (one branch, one full `ci.yml` run of the exact merged commit) and all five went silently off. A run's role is now read
//! here and only here, from facts the run carries:
//!
//! - a **declared landing**: `./dev ci dispatch --landing` (what `./dev land` sends) puts `.landing` after the kind in the dispatch token
//!   ([`super::dispatch::DispatchTag`]), which is the run's title and the `dispatch_id` input, so both the API and the run's own steps
//!   (`PADDOCK_DISPATCH_ID`) read the same words;
//! - a train ref (`train/*`) is a landing too, until the train code is deleted;
//! - the ref (`main`, `trial/...`, the rule-54 throwaway) and the event (`schedule`) for the other roles.
//!
//! No other module tests a branch name for a train: `tests/it/role_single_reader.rs` fails on a new `train/` test outside this file.

use super::client::RunInfo;
use super::dispatch::{DispatchTag, RULE54_PREFIX};

/// The environment variable that carries a run's dispatch token to the tool inside the run (ci.yml sets it from the `dispatch_id` input).
pub const DISPATCH_ID_ENV: &str = paddock_ci_config::settings::PADDOCK_DISPATCH_ID.name;

/// What a CI run is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// The counting run of a landing: one full run of the exact commit that lands.
    Landing,
    /// The throwaway run of rule 54 (a release workflow with the bundle built).
    Rule54,
    /// A builder's trial (`trial/<branch>`).
    Trial,
    /// A push to main.
    Main,
    /// A scheduled run (the nightly and the other schedules).
    Scheduled,
    /// Any other run: a manual dispatch, a tag, a branch.
    Other,
}

impl Role {
    /// The word `./dev ci role` prints.
    pub fn name(self) -> &'static str {
        match self {
            Role::Landing => "landing",
            Role::Rule54 => "rule54",
            Role::Trial => "trial",
            Role::Main => "main",
            Role::Scheduled => "scheduled",
            Role::Other => "other",
        }
    }

    /// Whether the run may write test-cache pass records: main's and a landing's, the runs whose job result trust reads (ER-8).
    pub fn writes_records(self) -> bool {
        matches!(self, Role::Landing | Role::Main)
    }

    /// Whether the run goes first: scheduled runs and trials yield to it and it never waits for them.
    pub fn goes_first(self) -> bool {
        matches!(self, Role::Landing | Role::Rule54)
    }
}

/// A ref with its `refs/heads/` prefix taken off.
fn branch(git_ref: &str) -> &str {
    git_ref.strip_prefix("refs/heads/").unwrap_or(git_ref)
}

/// Whether a ref is a train's (`train/...`, also spelled `refs/heads/train/...`). A train is a landing until the train code is deleted;
/// only the train code that remains asks this (`tests/it/role_single_reader.rs` lists it and the list only shrinks).
pub fn is_train(git_ref: &str) -> bool {
    branch(git_ref).starts_with("train/")
}

/// The role of a run from its ref, its event and the dispatch token it carries (`None`: no token).
pub fn of_facts(git_ref: &str, event: &str, token: Option<&DispatchTag>) -> Role {
    let b = branch(git_ref);
    if is_train(git_ref) {
        return Role::Landing;
    }
    if b.starts_with(RULE54_PREFIX) {
        return Role::Rule54;
    }
    if b.starts_with("trial/") {
        return Role::Trial;
    }
    if git_ref == "refs/heads/main" {
        return Role::Main;
    }
    if event == "schedule" {
        return Role::Scheduled;
    }
    // A declared landing is a dispatch of a branch; a tag or a ref of no branch never is one.
    if event == "workflow_dispatch" && git_ref.starts_with("refs/heads/") && token.is_some_and(|t| t.landing) {
        return Role::Landing;
    }
    Role::Other
}

/// The role of a run the API lists.
pub fn of_run(r: &RunInfo) -> Role {
    of_facts(r.git_ref(), &r.event, DispatchTag::of_title(&r.title).as_ref())
}

/// The role of the run this process is in (CI's environment: `GITHUB_REF`, `GITHUB_EVENT_NAME`, [`DISPATCH_ID_ENV`]). A process outside
/// CI has no ref and is [`Role::Other`].
pub fn of_env(env: &dyn Fn(&str) -> Option<String>) -> Role {
    let get = |k: &str| env(k).unwrap_or_default();
    let token = DispatchTag::of_id(get(DISPATCH_ID_ENV).trim());
    of_facts(&get("GITHUB_REF"), &get("GITHUB_EVENT_NAME"), token.as_ref())
}

/// Whether the run this process is in is the main role's (a push to main): what the check layer, which cannot use this module, is told.
pub fn on_main_env() -> bool {
    of_env(&crate::process_env::var) == Role::Main
}

/// The line the plan job logs: the role the run was read as and the facts it was read from.
pub fn describe(event: &str, git_ref: &str, token: Option<&str>) -> String {
    let tag = token.map(str::trim).filter(|t| !t.is_empty());
    let role = of_facts(git_ref, event, tag.and_then(DispatchTag::of_id).as_ref());
    format!(
        "plan: run role {} (ref {git_ref}, event {event}, token {})",
        role.name(),
        tag.unwrap_or("none")
    )
}

/// The role a dispatch about to be sent will have: its ref and whether it declares a landing.
pub fn of_dispatch(git_ref: &str, landing: bool) -> Role {
    let git_ref = if git_ref.starts_with("refs/") {
        git_ref.to_string()
    } else {
        format!("refs/heads/{git_ref}")
    };
    let declared = landing.then(|| DispatchTag {
        id: String::new(),
        kind: super::dispatch::RunKind::Full,
        landing: true,
    });
    of_facts(&git_ref, "workflow_dispatch", declared.as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(path: &str, event: &str, title: &str) -> RunInfo {
        RunInfo {
            id: 1,
            path: path.into(),
            event: event.into(),
            status: "queued".into(),
            conclusion: String::new(),
            head_sha: "a".repeat(40),
            head_branch: String::new(),
            created_at: String::new(),
            completed_at: String::new(),
            run_attempt: 1,
            title: title.into(),
        }
    }

    const LANDING_TITLE: &str = "ci [dispatch 0123456789abcdef.full.landing]";
    const PLAIN_TITLE: &str = "ci [dispatch 0123456789abcdef.full]";

    #[test]
    fn a_declared_landing_on_a_branch_is_a_landing_and_an_undeclared_dispatch_is_not() {
        let landing = run("ci.yml@refs/heads/ci/x", "workflow_dispatch", LANDING_TITLE);
        assert_eq!(of_run(&landing), Role::Landing);
        assert_eq!(
            of_run(&run("ci.yml@refs/heads/ci/x", "workflow_dispatch", PLAIN_TITLE)),
            Role::Other
        );
        assert_eq!(
            of_run(&run("ci.yml@refs/heads/ci/x", "workflow_dispatch", "a commit subject")),
            Role::Other
        );
    }

    #[test]
    fn the_token_declares_a_landing_only_on_a_dispatch_of_a_branch() {
        // A push, a schedule, a tag and main read the ref and the event, whatever a title says.
        assert_eq!(of_run(&run("ci.yml@refs/heads/ci/x", "push", LANDING_TITLE)), Role::Other);
        assert_eq!(of_run(&run("ci.yml@refs/tags/v1", "workflow_dispatch", LANDING_TITLE)), Role::Other);
        assert_eq!(
            of_run(&run("ci.yml@refs/heads/main", "workflow_dispatch", LANDING_TITLE)),
            Role::Main
        );
        assert_eq!(
            of_run(&run("ci.yml@refs/heads/trial/x", "workflow_dispatch", LANDING_TITLE)),
            Role::Trial
        );
        assert_eq!(of_run(&run("nightly.yml@refs/heads/main", "schedule", "")), Role::Main);
        assert_eq!(of_run(&run("nightly.yml@refs/heads/ci/x", "schedule", "")), Role::Scheduled);
    }

    #[test]
    fn a_train_is_a_landing_until_the_train_code_is_deleted() {
        assert_eq!(of_facts("refs/heads/train/x", "workflow_dispatch", None), Role::Landing);
        assert_eq!(of_facts("train/x", "workflow_dispatch", None), Role::Landing);
        assert_eq!(of_facts("refs/heads/trial/train/x", "workflow_dispatch", None), Role::Trial);
    }

    #[test]
    fn the_rule_54_throwaway_goes_first_and_writes_no_records() {
        let r = of_facts("refs/heads/throwaway/rule54-ci-x-abcdef123-debrief", "workflow_dispatch", None);
        assert!(r == Role::Rule54 && r.goes_first() && !r.writes_records());
    }

    #[test]
    fn records_are_written_by_main_and_a_landing_only_and_a_landing_goes_first() {
        for (role, writes, first) in [
            (Role::Landing, true, true),
            (Role::Main, true, false),
            (Role::Trial, false, false),
            (Role::Scheduled, false, false),
            (Role::Other, false, false),
        ] {
            assert_eq!((role.writes_records(), role.goes_first()), (writes, first), "{role:?}");
        }
    }

    #[test]
    fn the_run_reads_its_own_role_from_the_environment() {
        let env =
            |vars: &'static [(&'static str, &'static str)]| move |k: &str| vars.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string());
        let landing = env(&[
            ("GITHUB_REF", "refs/heads/ci/x"),
            ("GITHUB_EVENT_NAME", "workflow_dispatch"),
            (DISPATCH_ID_ENV, "0123456789abcdef.full.landing"),
        ]);
        assert_eq!(of_env(&landing), Role::Landing);
        let plain = env(&[
            ("GITHUB_REF", "refs/heads/ci/x"),
            ("GITHUB_EVENT_NAME", "workflow_dispatch"),
            (DISPATCH_ID_ENV, "0123456789abcdef.full"),
        ]);
        assert_eq!(of_env(&plain), Role::Other);
        assert_eq!(
            of_env(&env(&[("GITHUB_REF", "refs/heads/main"), ("GITHUB_EVENT_NAME", "push")])),
            Role::Main
        );
        assert_eq!(of_env(&env(&[])), Role::Other);
    }

    #[test]
    fn the_plan_line_names_the_role_and_what_it_was_read_from() {
        assert_eq!(
            describe("workflow_dispatch", "refs/heads/ci/x", Some("0123456789abcdef.full.landing")),
            "plan: run role landing (ref refs/heads/ci/x, event workflow_dispatch, token 0123456789abcdef.full.landing)"
        );
        assert_eq!(
            describe("push", "refs/heads/main", None),
            "plan: run role main (ref refs/heads/main, event push, token none)"
        );
        assert!(describe("workflow_dispatch", "refs/heads/ci/x", Some("junk")).contains("run role other"));
    }

    #[test]
    fn a_dispatch_declares_the_role_it_will_have() {
        assert_eq!(of_dispatch("ci/x", true), Role::Landing);
        assert_eq!(of_dispatch("ci/x", false), Role::Other);
        assert_eq!(of_dispatch("main", true), Role::Main);
        assert_eq!(of_dispatch("train/x", false), Role::Landing);
    }
}
