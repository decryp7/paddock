//! An invented run for the tests of the blocks.

use super::super::advice::Advice;
use super::super::report::{Asked, Here, Job, NotMeasured, Outcome, Report, Run, Share};
use crate::ci_runs::role::Role;
use crate::shown::Shown;
use devkit_roadmap::{Frame, Html};

/// A job with this name and ending.
pub fn job(name: &'static str, outcome: Outcome) -> Job {
    Job {
        id: 1,
        name: name.into(),
        url: "https://ci.invalid/jobs/1".into(),
        outcome,
        optional: Ok(false),
        calls: false,
        machine: Ok(None),
        created: Ok(1),
        started: Ok(Some(2)),
        ended: Ok(Some(9)),
        needs: Ok(Vec::new()),
        steps: Vec::new(),
        waits: Ok(Vec::new()),
        last_line: Ok(None),
        tests: Ok(None),
    }
}

/// A run of these jobs, of which nothing else was asked.
pub fn report(jobs: Vec<Job>) -> Report {
    let no = || Shown::from("not asked for");
    let all = Share {
        read: jobs.len(),
        of: jobs.len(),
    };
    Report {
        run: Run {
            id: 7,
            attempt: 1,
            url: Shown::default(),
            workflow: "w.yml".into(),
            role: Role::Other,
            title: Err(no()),
            commit: Shown::default(),
            git_ref: Err(no()),
            asked: Asked::Whole,
            compared_with: Err(no()),
            created: Ok(1),
            as_of: 10,
        },
        jobs,
        chain: Err(no()),
        time: Err(no()),
        failures: Ok(Vec::new()),
        load: Err(no()),
        not_measured: Ok(NotMeasured {
            blind: Vec::new(),
            left_out: Vec::new(),
            gaps: Vec::new(),
            logs: all,
            records: all,
            unrecorded: Vec::new(),
        }),
        here: Here::NotAsked,
        repeat: Err(no()),
        beside: Err(no()),
        advice: Ok(Advice {
            faster: Some(Ok(Vec::new())),
            logs: all,
            again: Vec::new(),
            records: all,
        }),
    }
}

/// What stands on the page of `block`, with its tags.
pub fn drawn(block: &Html) -> String {
    let frame = Frame {
        mark: "",
        title: "",
        look: "",
        script: None,
    };
    let page = frame.page(&Html::new(), block, &Html::new());
    let (_, main) = page.split_once("<main>\n").unwrap();
    main.split_once("</main>").unwrap().0.to_string()
}

/// The words of `block` without its tags, one line for each piece that has any.
pub fn read(block: &Html) -> String {
    let html = drawn(block);
    let blocks = ["p", "li", "h2", "h3", "summary", "pre", "ul", "div", "details", "section"];
    let mut out = String::new();
    for piece in html.split('<') {
        let (tag, text) = piece.split_once('>').unwrap_or(("", piece));
        let name = tag.trim_start_matches('/').split(' ').next().unwrap();
        if blocks.contains(&name) && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(text);
    }
    let lines: Vec<&str> = out.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    lines.join("\n")
}
