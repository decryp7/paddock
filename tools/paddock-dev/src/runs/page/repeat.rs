//! What it takes to do the run again.

use super::super::report::{Report, look};
use super::{folded, known, list, not_known, paragraph, with, words};
use crate::shown::said;
use devkit_roadmap::{Attribute, Html};

/// The section.
pub fn section(report: &Report) -> Html {
    let mut out = with("div", look::SECTION_HEAD, Html::fixed("<h2>To repeat this run</h2>"));
    out.push(paragraph([words("Commit "), Html::element("code", &[], said(&report.run.commit))]));
    let from = known(&report.run.compared_with, |base| match base {
        Some(base) => Html::element("code", &[], said(base)),
        // says-none: the plan of the run says that it compared with nothing
        None => words("nothing: it was to run everything"),
    });
    out.push(paragraph([words("Compared with "), from]));
    match &report.repeat {
        Ok(repeat) => {
            match &repeat.command {
                Ok(command) => out.push(paragraph(Html::element("code", &[(Attribute::TabIndex, "0")], said(command)))),
                Err(why) => out.push(paragraph([words("There is no command for it here: "), said(why)])),
            }
            match &repeat.tools {
                Ok(machines) => {
                    let each = machines.iter().map(|m| -> Html {
                        let of = |(name, version): &_| -> Html { [said(name), words(" "), known(version, said)].into() };
                        [Html::element("h3", &[], said(&m.machine)), list(m.versions.iter().map(of))].into()
                    });
                    out.push(folded("The programs that its machines worked with", each.collect::<Html>()));
                }
                Err(why) => out.push(paragraph([
                    words("The programs that its machines worked with are "),
                    not_known(why),
                ])),
            }
        }
        Err(why) => out.push(paragraph([words("How to do it again is "), not_known(why)])),
    }
    [Html::element("section", &[], out), Html::fixed("\n")].into()
}
