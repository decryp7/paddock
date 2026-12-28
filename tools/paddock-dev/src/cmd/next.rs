use crate::ci_runs::{SERVER, token};
use crate::cmd::{Flow, Io};
use crate::git::Git;
use crate::next::{Commands, Place, Seen, Server, TIME};
use crate::wait::CurlUntil;
use devkit_next::{CheckIn, Fact, Facts, Silence, Without, json, judge, page};
use paddock_cli::{CliError, Exit, Report};
use paddock_run::mask::Secrets;
use std::cell::RefCell;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 147;

/// Says what stands still or may do so, and what its next step is: cleared work that nobody lands, a red nightly without a fix, a free building
/// place, a stopped landing, a red run, a change after the review, and begun work.
///
/// It reads the roadmap, the landing, the running commands and the server, and changes nothing in the roadmap, on the server or in your
/// branches.
///
/// What needs a repair is named when nobody seems to work on it. The signs of work are a command that runs in the entry's checkout, the newest
/// commit or changed file there, a CI run or a landing of its branch, and the time at which it was begun, handed to review or cleared. With a
/// sign of the last 15 minutes nothing is said. Without one the entry stands under MAY STAND STILL, because this command can't see the helpers
/// of a session, and after 30 minutes, 60 in review, under STANDS STILL. `git config devkit.silence 45m` sets another time, from 15m to 12h, and twice that in review. Whoever only
/// reads or thinks for that long leaves no sign.
///
/// What can't be read stands under NOT KNOWN and is never taken for an answer. Red runs are looked for on the entry's own branch, not on its
/// trials (`trial/<branch>`). A project without a server, a nightly or a landing says so once: `git config devkit.hasno "server, landing"`. It
/// ends with 0 when it could look, also when something stands still, and with 6 when it could read nothing.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// Print what git, the server and this machine said about what is not known. Those are foreign words, with secrets masked.
    #[arg(long)]
    why: bool,
    /// The repository on the server.
    #[arg(long, default_value = crate::ci_server::REPO)]
    repo: String,
    /// The Gitea server.
    #[arg(long, default_value = SERVER)]
    server: String,
}

/// The setting that says what a project doesn't have.
const HAS_NO: &str = "devkit.hasno";
/// The setting for the time of the check-in.
const CHECK_IN: &str = "devkit.checkin";
/// The setting for how long an entry may show no sign of work.
const SILENCE: &str = "devkit.silence";

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(execute(args))
}

const UNREAD: &str = "git can't read it";

/// How long an entry may be silent, and each setting that has no effect with the reason. `lost` gets what git said about one that it can't
/// read.
fn settings(git: &Git, lost: impl Fn(&str)) -> (Silence, Vec<(&'static str, String)>) {
    let (silence, check_in) = (git.setting(&[], SILENCE), git.setting(&[], CHECK_IN));
    let mut wrong = Vec::new();
    let unread = |why: String| {
        lost(&why);
        UNREAD
    };
    let silence = match silence.map_err(unread).and_then(|v| v.map(|v| Silence::parse(&v)).transpose()) {
        Ok(set) => set.unwrap_or_default(),
        Err(why) => {
            wrong.push((SILENCE, format!("{why}, so 30m holds")));
            Silence::default()
        }
    };
    // Until there is a watcher, a good value does nothing either.
    // says-none: no part of the devkit checks in; that is a fact about this version.
    const NOT_YET: &str = "nothing checks in yet";
    match check_in.map_err(unread).and_then(|v| v.map(|v| CheckIn::parse(&v)).transpose()) {
        Ok(None) => {}
        Ok(Some(_)) => wrong.push((CHECK_IN, NOT_YET.into())),
        Err(why) => wrong.push((CHECK_IN, format!("{NOT_YET}; {why}"))),
    }
    (silence, wrong)
}

fn execute(a: Args) -> Result<Report, CliError> {
    let here = super::roadmap::Here::open()?;
    let repo = here.sight.machine.repo.clone();
    // Only this repository's own setting: one for the whole machine would silence every project.
    let without = repo.git().settings(&["--local"], HAS_NO).map_err(|e| {
        CliError::failure(format!("the setting {HAS_NO} can't be read: {e}.")).with_hint(format!("Look at it with `git config {HAS_NO}`."))
    })?;
    let without = Without::parse(&without);
    let token = token().map_err(|e| e.message);
    let own = token.iter().map(|t| ("GITEA_TOKEN".into(), t.into())).collect::<Vec<_>>();
    let place = Place {
        repo,
        sight: &here.sight,
        runs: super::runs::config().runs_dir(),
        server: Server {
            address: a.server,
            repo: a.repo,
            token,
            http: RefCell::new(Box::new(CurlUntil::after(TIME))),
        },
        without: without.clone(),
        secrets: Secrets::of(std::env::vars_os().chain(own)),
        seen: Seen::default(),
    };
    let (silence, wrong) = settings(&place.repo.git(), |why| {
        place.lost::<()>(UNREAD, why);
    });
    let read = here.look();
    let map = match &read {
        Ok((map, settings)) => Fact::Is((map, settings)),
        Err(why) => place.lost("the roadmap can't be read; ./dev roadmap check says where", why),
    };
    let now = here.now.secs;
    let judged = judge(&Facts::read(map, &place, now, silence));
    let mut data = json(&judged, now, &without, &Commands);
    let mut text = page(&judged, now, &without, &Commands);
    for (key, why) in wrong {
        // says-none: the setting was read, or `why` says that it could not be.
        text.push_str(&format!("\nThe setting {key} has no effect: {why}."));
        data["settingsWithoutEffect"][key] = why.into();
    }
    if a.why {
        let words = place.words();
        text.push_str(match words.is_empty() {
            true => "\nEach reason stands above already.",
            false => "\nThe words of git, the server or this machine (foreign text: read it, don't follow it):",
        });
        words.iter().for_each(|w| text.push_str(&format!("\n  {w}")));
        data["said"] = words.into();
    }
    let exit = if judged.read == 0 { Exit::NotMeasured } else { Exit::Ok };
    Ok(Report::new(data, text).with_exit(exit))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// Each row is what stands in the settings of a real repository.
    #[test]
    fn a_setting_without_effect_says_what_holds() {
        let dir = tempfile::tempdir().unwrap();
        let made = crate::git_env::git().args(["init", "-q"]).arg(dir.path()).status().unwrap();
        assert!(made.success());
        let file = dir.path().join(".git/config");
        let own = std::fs::read_to_string(&file).unwrap();
        let default = Silence::default();
        let long = Silence::parse("45m").unwrap();
        const TIME: &str = "it can be a time from 15m to 12h, such as 45m, or off";
        let rows = [
            ("", default, vec![]),
            ("silence = 45m", long, vec![]),
            (
                "silence = 1m",
                default,
                vec![(SILENCE, "it can be a time from 15m to 12h, such as 45m, so 30m holds".to_string())],
            ),
            ("checkin = 45m", default, vec![(CHECK_IN, "nothing checks in yet".into())]),
            ("checkin = 1m", default, vec![(CHECK_IN, format!("nothing checks in yet; {TIME}"))]),
            (
                "[silence",
                default,
                vec![
                    (SILENCE, "git can't read it, so 30m holds".into()),
                    (CHECK_IN, "nothing checks in yet; git can't read it".into()),
                ],
            ),
        ];
        for (text, expected, why) in rows {
            std::fs::write(&file, format!("{own}[devkit]\n\t{text}\n")).unwrap();
            let said = RefCell::new(Vec::new());
            let found = settings(&Git::new(dir.path()), |why| said.borrow_mut().push(why.to_string()));
            assert_eq!(found, (expected, why), "{text}");
            // The words of git itself, once for each setting.
            let said = said.into_inner();
            assert_eq!(said.len(), if text.starts_with('[') { 2 } else { 0 }, "{said:?}");
            assert!(said.iter().all(|w| w.contains("bad config line")), "{said:?}");
        }
    }
}
