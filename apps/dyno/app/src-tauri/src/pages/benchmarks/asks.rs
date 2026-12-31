//! What the page asks the agent.

use crate::data::{Counts, From, How, Question};
use dyno_core::bench::gpu::GpuAdapter;
use dyno_core::bench::{BenchOverview, Comparison};
use dyno_core::disk::volume::Volume;
use dyno_core::process::ListOrReason;
use dyno_core::protocol::{Reply, Request};
use gpui::number::Region;
use std::time::Duration;

/// So often the page looks while nothing runs: another window or the command line can start a run too.
pub(super) const IDLE: Duration = Duration::from_secs(5);

/// The saved runs and the one in progress.
#[derive(Clone, PartialEq)]
pub(super) struct Measured;

impl Question for Measured {
    type Answer = BenchOverview;
    const COUNTS: Counts = Counts::each(IDLE);

    fn how(&self) -> How<BenchOverview> {
        let read = |reply| match reply {
            Reply::Benchmarks(x) => Some(*x),
            _ => None,
        };
        How::Ask(Request::Benchmarks, read)
    }

    fn words(&self, _: &Region) -> String {
        "this computer".into()
    }

    fn from(_: &BenchOverview) -> From {
        From::Asked
    }
}

/// The drives that a test can write to, or why the system gives no list of them.
#[derive(Clone, PartialEq)]
pub(super) struct Drives;

impl Question for Drives {
    type Answer = ListOrReason<Volume>;
    const COUNTS: Counts = Counts::Once;

    fn how(&self) -> How<ListOrReason<Volume>> {
        let read = |reply| match reply {
            Reply::DiskVolumes(x) => Some(x),
            _ => None,
        };
        How::Ask(Request::DiskVolumes, read)
    }

    fn words(&self, _: &Region) -> String {
        "this computer".into()
    }

    fn from(_: &ListOrReason<Volume>) -> From {
        From::Asked
    }
}

/// The graphics adapters. The agent starts a program for it.
#[derive(Clone, PartialEq)]
pub(super) struct Adapters;

impl Question for Adapters {
    type Answer = Vec<GpuAdapter>;
    const COUNTS: Counts = Counts::Once;

    fn how(&self) -> How<Vec<GpuAdapter>> {
        let read = |reply| match reply {
            Reply::GpuAdapters(x) => Some(x),
            _ => None,
        };
        How::Ask(Request::BenchGpuAdapters, read)
    }

    fn words(&self, _: &Region) -> String {
        "this computer".into()
    }

    fn from(_: &Vec<GpuAdapter>) -> From {
        From::Asked
    }
}

/// What changed between two saved runs, by their ids.
#[derive(Clone, PartialEq)]
pub(super) struct Compared {
    pub before: String,
    pub after: String,
}

impl Question for Compared {
    type Answer = Comparison;
    const COUNTS: Counts = Counts::Once;

    fn how(&self) -> How<Comparison> {
        let read = |reply| match reply {
            Reply::BenchComparison(x) => Some(*x),
            _ => None,
        };
        let Self { before, after } = self.clone();
        How::Ask(Request::CompareBenchmarks { before, after }, read)
    }

    fn words(&self, _: &Region) -> String {
        "two other runs".into()
    }

    fn from(_: &Comparison) -> From {
        From::Asked
    }
}
