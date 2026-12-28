use crate::ci_runs::{SERVER, token};
use crate::cmd::{Flow, Io};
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
/// of a session, and after 30 minutes under STANDS STILL. `git config devkit.silence 45m` sets another time, from 15m to 12h. Whoever only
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

/// The value of a setting, or its default and why the one that stands there has no effect.
fn checked<T: Default>(value: Result<Option<String>, &'static str>, parse: fn(&str) -> Result<T, &'static str>) -> (T, Option<String>) {
    match value.and_then(|v| v.map(|v| parse(&v)).transpose()) {
        Ok(value) => (value.unwrap_or_default(), None),
        Err(why) => (T::default(), Some(format!("{why}, so 30m holds"))),
    }
}

fn execute(a: Args) -> Result<Report, CliError> {
    let here = super::roadmap::Here::open()?;
    let repo = here.sight.machine.repo.clone();
    // Only this repository's own setting: one for the whole machine would silence every project.
    let without = repo.git().settings(&["--local"], HAS_NO).map_err(|e| {
        CliError::failure(format!("the setting {HAS_NO} can't be read: {e}.")).with_hint(format!("Look at it with `git config {HAS_NO}`."))
    })?;
    let without = Without::parse(&without);
    let (silence, check_in) = (repo.git().setting(&[], SILENCE), repo.git().setting(&[], CHECK_IN));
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
    let unread = |why: String| {
        const UNREAD: &str = "git can't read it";
        place.lost::<()>(UNREAD, &why);
        UNREAD
    };
    let (silence, silence_wrong) = checked(silence.map_err(unread), Silence::parse);
    let check_in_set = check_in != Ok(None);
    let (_, mut check_in_wrong) = checked(check_in.map_err(unread), CheckIn::parse);
    // Until there is a watcher, a good value does nothing either.
    if check_in_set {
        let wrong = check_in_wrong.map_or(String::new(), |why| format!("; {why}"));
        // says-none: no part of the devkit checks in; that is a fact about this version.
        check_in_wrong = Some(format!("nothing checks in yet{wrong}"));
    }
    let read = here.look();
    let map = match &read {
        Ok((map, settings)) => Fact::Is((map, settings)),
        Err(why) => place.lost("the roadmap can't be read; ./dev roadmap check says where", why),
    };
    let now = here.now.secs;
    let judged = judge(&Facts::read(map, &place, now, silence));
    let mut data = json(&judged, now, &without, &Commands);
    let mut text = page(&judged, now, &without, &Commands);
    for (key, wrong) in [(SILENCE, silence_wrong), (CHECK_IN, check_in_wrong)] {
        if let Some(why) = wrong {
            // says-none: the setting was read, or `why` says that it could not be.
            text.push_str(&format!("\nThe setting {key} has no effect: {why}."));
            data["settingsWithoutEffect"][key] = why.into();
        }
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

    #[test]
    fn a_setting_that_cannot_be_read_leaves_the_default_and_says_so() {
        let of = |value| checked(value, Silence::parse);
        let set = Silence::parse("45m").unwrap();
        assert_eq!(of(Ok(None)), (Silence::default(), None));
        assert_eq!(of(Ok(Some("45m".into()))), (set, None));
        let (held, why) = of(Err("git can't read it"));
        assert_eq!(
            (held, why.as_deref()),
            (Silence::default(), Some("git can't read it, so 30m holds"))
        );
        let (held, why) = of(Ok(Some("1m".into())));
        assert!(held == Silence::default() && why.unwrap().ends_with(", so 30m holds"));
    }
}
