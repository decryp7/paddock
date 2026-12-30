//! What a pass of a release workflow must show (user decision 307, 2026-12-07): each app declares it as `releaseProof` in its
//! `apps/<app>/paddock.ci.json`, and the judge of `ci rule54` reads it from there (ER-22, ER-42). A run that concluded `success` proves
//! nothing by itself: a workflow whose jobs were all skipped (an inactive app's plan job ends green) or whose bundle jobs never ran is
//! green and built nothing (runs 9840 and 7005's shape). So the declaration names the jobs a pass shows:
//!
//! ```json
//! "releaseProof": {
//!   "gates":   { "jobs": ["gates"], "legs": ["app dyno ("] },
//!   "bundles": { "legs": ["bundle ("] }
//! }
//! ```
//!
//! - `gates.jobs` are job names (the whole stage: the caller `gates`, or a job of the workflow itself) that must have passed when gates
//!   are requested (a workflow with no `gates` input always runs them, so then always);
//! - `gates.legs` and `bundles.legs` are name prefixes: at least one job whose name starts with it must have passed (`app dyno (`:
//!   one matrix leg of the app's own gates ran; `bundle (`: an installer was built).
//!
//! A red that the register accepts (an act-gate test failing) fails its stage's caller job by design, so for it only the legs are
//! required, never the `jobs`. Missing proof is `not measured` (ER-33), never green and never accepted.
//!
//! An app that has a workflow for its tests and releases nothing says so, with the reason, and rule 54 then asks nothing of it:
//!
//! ```json
//! "releaseProof": { "none": "no installer until its GPUI version (roadmap 1706)" }
//! ```

use serde_json::Value;

/// The jobs a pass shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Proof {
    /// Whole-stage jobs of the gates that must have passed (exact names).
    pub gates_jobs: Vec<String>,
    /// Name prefixes of the gates' legs: one passed job each.
    pub gates_legs: Vec<String>,
    /// Name prefixes of the bundle jobs: one passed job each.
    pub bundle_legs: Vec<String>,
}

/// What `releaseProof` of an app's contract says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Declared {
    /// The app has a release workflow, and a pass of it shows this.
    Shows(Proof),
    /// The app releases nothing, and why.
    Nothing(String),
}

fn names(v: &Value, key: &str, what: &str) -> Result<Vec<String>, String> {
    let Some(list) = v.get(key) else { return Ok(Vec::new()) };
    list.as_array()
        .ok_or_else(|| format!("{what}.{key} is not a list of job names"))?
        .iter()
        .map(|n| {
            n.as_str()
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .ok_or_else(|| format!("{what}.{key} holds something that is not a job name"))
        })
        .collect()
}

fn only_keys(v: &Value, allowed: &[&str], what: &str) -> Result<(), String> {
    let obj = v.as_object().ok_or_else(|| format!("{what} is not an object"))?;
    match obj.keys().find(|k| !allowed.contains(&k.as_str())) {
        Some(k) => Err(format!("{what}: unknown key {k:?} (keys: {})", allowed.join(", "))),
        None => Ok(()),
    }
}

impl Declared {
    /// Reads `releaseProof` of an app's contract. A contract that has none, an unknown key, an empty stage or a `none` without a reason is
    /// an error: a release workflow with no declared proof is never judged (ER-33).
    pub fn parse(contract: &Value, app: &str) -> Result<Declared, String> {
        let what = format!("apps/{app}/paddock.ci.json: releaseProof");
        let decl = contract.get("releaseProof").ok_or_else(|| {
            format!(
                "apps/{app}/paddock.ci.json declares a release workflow but no `releaseProof`: say in it what a pass must show (`gates` and `bundles`), or `{{\"none\": \"<why>\"}}` when the app releases nothing"
            )
        })?;
        if let Some(why) = decl.get("none") {
            only_keys(decl, &["none"], &what)?;
            let why = why.as_str().map(str::trim).filter(|w| !w.is_empty());
            let why = why.ok_or_else(|| format!("{what}.none gives no reason: say why the app releases nothing"))?;
            return Ok(Declared::Nothing(why.to_string()));
        }
        only_keys(decl, &["gates", "bundles"], &what)?;
        let gates = decl.get("gates").ok_or_else(|| format!("{what} has no `gates`"))?;
        let bundles = decl.get("bundles").ok_or_else(|| format!("{what} has no `bundles`"))?;
        only_keys(gates, &["jobs", "legs"], &format!("{what}.gates"))?;
        only_keys(bundles, &["legs"], &format!("{what}.bundles"))?;
        let proof = Proof {
            gates_jobs: names(gates, "jobs", &format!("{what}.gates"))?,
            gates_legs: names(gates, "legs", &format!("{what}.gates"))?,
            bundle_legs: names(bundles, "legs", &format!("{what}.bundles"))?,
        };
        if proof.gates_jobs.is_empty() && proof.gates_legs.is_empty() {
            return Err(format!("{what}.gates names no job and no leg"));
        }
        if proof.bundle_legs.is_empty() {
            return Err(format!("{what}.bundles names no leg"));
        }
        Ok(Declared::Shows(proof))
    }
}

impl Proof {
    /// What the run's `passed` jobs do not show, one sentence each; empty when the proof is complete. `gates`: the gates were requested
    /// (or always run); `accepted`: the run failed only on a red the register accepts, so the stage jobs are not required.
    pub fn missing(&self, passed: &[String], gates: bool, accepted: bool) -> Vec<String> {
        let leg = |prefix: &String| passed.iter().any(|p| p.starts_with(prefix.as_str()));
        let mut out = Vec::new();
        if gates {
            if !accepted {
                out.extend(
                    self.gates_jobs
                        .iter()
                        .filter(|j| !passed.contains(j))
                        .map(|j| format!("the `{j}` job did not pass")),
                );
            }
            out.extend(
                self.gates_legs
                    .iter()
                    .filter(|p| !leg(p))
                    .map(|p| format!("no job `{p}...` passed (the gates did not run)")),
            );
        }
        out.extend(
            self.bundle_legs
                .iter()
                .filter(|p| !leg(p))
                .map(|p| format!("no job `{p}...` passed (no installer was built)")),
        );
        out
    }
}
