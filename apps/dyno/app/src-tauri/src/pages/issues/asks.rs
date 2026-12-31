//! What the page asks the agent, and what it has done.

use super::model;
use crate::app;
use crate::commands::Export;
use crate::data::{self, job, Answer, Asked, Counts, From, How, Live, Question};
use crate::dto::CommandError;
use crate::pages::parts::Tone;
use crate::pages::told::last_sent;
use crate::pages::trouble;
use dyno_core::issues::{IssuesOverview, IssuesQuery};
use dyno_core::jobs::{JobOutput, JobSpec};
use dyno_core::protocol::{Reply, Request};
use dyno_core::unusual::UnusualOverview;
use gpui::number::Region;
use gpui::{AppContext, Context, Entity, SharedString};
use paddock_desktop::jobs::One;
use std::time::Duration;

/// So long a kept answer counts as the state of this moment.
const FRESH: Duration = Duration::from_secs(90);

/// The issues of so many days, this one among them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Days(pub u32);

impl Days {
    /// What can be chosen.
    pub const ALL: [(u32, &str); 3] = [(7, "7 days"), (14, "14 days"), (30, "30 days")];
    pub const FIRST: Self = Self(Self::ALL[1].0);

    fn query(&self) -> IssuesQuery {
        IssuesQuery { days: self.0 }
    }
}

impl Question for Days {
    type Answer = IssuesOverview;
    const COUNTS: Counts = Counts::each(FRESH);

    fn how(&self) -> How<IssuesOverview> {
        How::Ask(Request::Issues { query: self.query() }, |reply| match reply {
            Reply::Issues(read) => Some(*read),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        format!("the last {} days", self.0)
    }

    fn from(_: &IssuesOverview) -> From {
        From::Asked
    }
}

/// The programs that are new here, and how far Dyno has learned the others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Programs;

impl Question for Programs {
    type Answer = UnusualOverview;
    const COUNTS: Counts = Counts::each(FRESH);

    fn how(&self) -> How<UnusualOverview> {
        How::Ask(Request::Unusual, programs)
    }

    fn words(&self, _: &Region) -> String {
        "the new programs".into()
    }

    fn from(_: &UnusualOverview) -> From {
        From::Asked
    }
}

/// Also the answer when Dyno has forgotten them.
pub(super) fn programs(reply: Reply) -> Option<UnusualOverview> {
    match reply {
        Reply::Unusual(programs) => Some(*programs),
        _ => None,
    }
}

/// What the person started from the page. It outlives the page: whoever comes back sees the read, or how it ended.
#[derive(Default)]
pub(super) struct Works {
    read: Read,
    exports: bool,
    says: Option<(Tone, SharedString)>,
}

#[derive(Default)]
enum Read {
    #[default]
    No,
    /// The agent hasn't answered yet.
    Begins,
    Runs(Entity<One>),
}

impl Works {
    pub fn is_reading(&self) -> bool {
        !matches!(self.read, Read::No)
    }

    pub fn is_exporting(&self) -> bool {
        self.exports
    }

    /// The running read, with "Cancel".
    pub fn runs(&self) -> Option<Entity<One>> {
        match &self.read {
            Read::Runs(one) => Some(one.clone()),
            Read::No | Read::Begins => None,
        }
    }

    pub fn says(&self) -> Option<(Tone, SharedString)> {
        self.says.clone()
    }

    pub fn is_quiet(&mut self, cx: &mut Context<Self>) {
        self.says = None;
        cx.notify();
    }

    fn tells(&mut self, tone: Tone, words: impl Into<SharedString>) {
        self.says = Some((tone, words.into()));
    }

    /// Reads the logs. The page keeps what it has until the read is done, and also when it is stopped.
    pub fn reads(&mut self, days: Days, cx: &mut Context<Self>) {
        if self.is_reading() {
            return;
        }
        (self.read, self.says) = (Read::Begins, None);
        let read = |output| match output {
            JobOutput::Issues(read) => Some(*read),
            _ => None,
        };
        let begun = job::run(JobSpec::RescanIssues { query: days.query() }, read, job::Told::HowItEnded, cx);
        cx.spawn(async move |works, cx| {
            let ended = match begun.await {
                Err(e) => Some(Err(e)),
                Ok(begun) => {
                    // conformance: dropped-error — the program ends
                    let _ = works.update(cx, |works, cx| {
                        let jobs = app::jobs(cx);
                        works.read = Read::Runs(cx.new(|cx| One::new(&jobs, begun.id, cx)));
                        cx.notify();
                    });
                    begun.ends.await.map(Ok)
                }
            };
            // conformance: dropped-error — the program ends
            let _ = works.update(cx, |works, cx| {
                works.read = Read::No;
                works.has_read(ended, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn has_read(&mut self, ended: Option<Result<Answer<IssuesOverview>, CommandError>>, cx: &mut Context<Self>) {
        let answer = match ended {
            None => return self.tells(Tone::Info, "Stopped reading the system logs."),
            Some(Err(e)) => return self.tells(Tone::Danger, trouble::said(&e)),
            Some(Ok(answer)) => answer,
        };
        if let Some(e) = answer.problem() {
            return self.tells(Tone::Danger, trouble::said(e));
        }
        let mut read = Live::counting(Counts::Once);
        read.came(answer);
        // at once: how many it found, told with the days that it is about
        if let Some(read) = last_sent(&read) {
            let (tone, words) = model::was_read(read, Region::get(cx));
            self.tells(tone, words);
        }
        Asked::<Days>::kept(cx).update(cx, Asked::again);
    }

    /// Asks where to save, and saves.
    pub fn exports(&mut self, days: Days, cx: &mut Context<Self>) {
        if self.exports {
            return;
        }
        (self.exports, self.says) = (true, None);
        let saves = data::command(cx, move |commands| commands.export(Export::Issues { days: days.0 }));
        cx.spawn(async move |works, cx| {
            // at once: where the file is
            let saved = saves.await.into_result();
            // conformance: dropped-error — the program ends
            let _ = works.update(cx, |works, cx| {
                works.exports = false;
                match saved {
                    // The person closed the dialog.
                    Ok(None) => {}
                    Ok(Some(Reply::IssuesSaved(file))) => {
                        let (tone, words) = model::was_saved(&file, Region::get(cx));
                        works.tells(tone, words);
                    }
                    Ok(Some(_)) => works.tells(Tone::Danger, "The agent didn't say whether it saved the file. Look in the folder."),
                    Err(e) => works.tells(Tone::Danger, trouble::said(&e)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
