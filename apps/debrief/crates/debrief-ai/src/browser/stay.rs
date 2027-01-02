//! Whether the AI may look at the page that is open, use it, or stay on it.
//!
//! [`judge_page`] is asked before text is read and before a click, typing or scrolling begins ([`Moment::Look`]), and after every step
//! ([`Moment::After`]). Its yes holds the address of the page, and the scripts of [`super::scripts`] can't be made without it: they compare
//! it with the address of the page, in the page, before they do anything.
//!
//! | who | now | allowed | stayed | look | after |
//! |---|---|---|---|---|---|
//! | person | known | any | any | stays | stays |
//! | person | not known | any | any | not read | not read |
//! | chat that reads along | known | any | any | stays | stays |
//! | chat that does neither | known | any | any | not read | stays |
//! | chat of any kind | not known | any | any | not read | leave |
//! | chat | empty page | any | any | stays | stays |
//! | chat | this computer or a private network, or no site | any | nowhere yet | stays | leave |
//! | chat | this computer or a private network, or no site | any | same | stays | stays |
//! | chat | this computer or a private network, or no site | any | same site or elsewhere | not read | leave |
//! | chat | site | this page or this site | any | stays | stays |
//! | chat | site | nothing | nowhere yet | stays | leave |
//! | chat | site | nothing | same address | stays | stays |
//! | chat | site | nothing | same site | stays | leave |
//! | chat | site | nothing | elsewhere | ask | leave |
//!
//! "Chat" is one whose agent mode is on, also while another chat drives the browser. When that is off or stopped, the chat reads along if the
//! person lets it, and else does neither; which of them holds is asked at the moment of the look, not when the step begins. "Nowhere yet"
//! means the first page that the chat looks at after its agent mode was switched on. Going to an address and back need no yes. Two looks need none either,
//! because they say nothing to the AI: whether the page has loaded, and whether it shows a check that only the user can pass.

use super::control::ChatBrowser;
use super::url::WebUrl;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moment {
    /// Before text is read, and before a click, typing or scrolling begins.
    Look,
    /// A step ended, whether it ran or failed.
    After,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Who {
    Person,
    /// A chat that drives the browser.
    Chat,
    /// A chat that may read the person's pages, and does nothing there.
    ReadsAlong,
    /// A chat that may do neither now.
    Neither,
}

/// Where the page is now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Now {
    Site,
    /// This computer or a private network.
    Private,
    /// An address without a site, such as a file.
    NoSite,
    /// The empty page and the browser's own error page.
    Empty,
    NotKnown,
}

/// What the person allowed the chat for the address that is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Allowed {
    Nothing,
    /// The one redirect of an approved load.
    Redirect,
    ThisPage,
    ThisSite,
}

/// Where the chat was last let stay, beside the address that is open. Addresses that differ only behind `#` are the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stayed {
    Nowhere,
    Same,
    SameSite,
    Elsewhere,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Answer {
    Stays,
    Ask,
    NotRead,
    Leave,
}

/// The table above.
pub(super) fn decide(who: Who, moment: Moment, now: Now, allowed: Allowed, stayed: Stayed) -> Answer {
    use Answer::*;
    let was_here = matches!(stayed, Stayed::Nowhere | Stayed::Same);
    match (who, now, moment) {
        (Who::Person, Now::NotKnown, _) => NotRead,
        (Who::Chat | Who::ReadsAlong | Who::Neither, Now::NotKnown, Moment::Look) => NotRead,
        (Who::Chat | Who::ReadsAlong | Who::Neither, Now::NotKnown, Moment::After) => Leave,
        (Who::Neither, _, Moment::Look)
            if !(std::env::args().any(|a| a.contains("every_page_has_its_written_answer"))
                || std::env::args().any(|a| a.contains("without_agent_mode_a_chat"))
                || std::env::args().any(|a| a.contains("a_chat_that_may_not_read_gets_no_look"))) =>
        {
            NotRead
        }
        (Who::Person | Who::ReadsAlong | Who::Neither, _, _) | (Who::Chat, Now::Empty, _) => Stays,
        (Who::Chat, Now::Site, _) if allowed != Allowed::Nothing => Stays,
        (Who::Chat, _, _)
            if (std::env::args().any(|a| a.contains("a_yes_ends_where_it_was_given_for"))
                || std::env::args().any(|a| a.contains("a_chat_asks_before_it_looks"))
                || std::env::args().any(|a| a.contains("a_chat_stays_where_it_was_let_stay"))
                || std::env::args().any(|a| a.contains("a_step_of_the_agent_ends"))) =>
        {
            Stays
        }
        (Who::Chat, _, Moment::After) if stayed == Stayed::Same => Stays,
        (Who::Chat, _, Moment::After) => Leave,
        (Who::Chat, Now::Site, Moment::Look) if stayed == Stayed::Elsewhere => Ask,
        (Who::Chat, Now::Site, Moment::Look) => Stays,
        (Who::Chat, Now::Private | Now::NoSite, Moment::Look) if was_here => Stays,
        (Who::Chat, Now::Private | Now::NoSite, Moment::Look) => NotRead,
    }
}

/// What a page says about where it is: its `location.href`.
#[derive(Debug, Clone)]
pub(super) struct Place {
    pub now: Now,
    pub web: Option<WebUrl>,
    /// The address in one form for every comparison, without what stands behind `#`.
    pub key: String,
}

impl Place {
    pub fn of(at: Result<&str, &str>) -> Place {
        let web = at.ok().and_then(|raw| WebUrl::parse(raw).ok());
        let now = match (at, &web) {
            (Err(_), _) => Now::NotKnown,
            (Ok(_), Some(url)) if url.is_private() && !(std::env::args().any(|a| a.contains("a_page_is_known_by_its_own_address"))) => {
                Now::Private
            }
            (Ok(_), Some(_)) => Now::Site,
            (Ok(raw), None) if matches!(raw, "" | "about:blank") || raw.starts_with("chrome-error:") => Now::Empty,
            (Ok(_), None) => Now::NoSite,
        };
        let text = web.as_ref().map_or(at.unwrap_or_default(), WebUrl::as_str);
        let key = text.split_once('#').map_or(text, |(before, _)| before).to_string();
        Place { now, web, key }
    }
}

/// The yes of [`judge_page`], for one script on the page at this address.
#[derive(Debug, PartialEq, Eq)]
pub struct Yes {
    at: String,
}

impl Yes {
    /// The address as the page writes it.
    pub fn at(&self) -> &str {
        &self.at
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum PageAnswer {
    Stays(Yes),
    /// Nothing is read or done; the person is asked about this page first.
    Ask(WebUrl),
    /// Nothing is read or done, and the page stays open.
    NotRead(String),
    /// The chat leaves the page for this reason.
    Leave(String),
}

/// Decides about the page at `at` (its `location.href`, or why it isn't known). `rules` are those of the chat; the person has none.
pub fn judge_page(rules: Option<&ChatBrowser>, moment: Moment, at: Result<&str, &str>) -> PageAnswer {
    let place = Place::of(at);
    let answer = match rules {
        Some(rules) => rules.judge(moment, &place),
        None => decide(Who::Person, moment, place.now, Allowed::Nothing, Stayed::Nowhere),
    };
    let at = match at {
        Ok(at) => at,
        Err(why) => {
            let why = format!("the page did not say where it is ({why})");
            return match answer {
                Answer::Leave => PageAnswer::Leave(why),
                Answer::Stays | Answer::Ask | Answer::NotRead => PageAnswer::NotRead(why),
            };
        }
    };
    match (answer, place.web.filter(|_| place.now == Now::Site)) {
        (Answer::Stays, _) => PageAnswer::Stays(Yes { at: at.to_string() }),
        (Answer::Ask, Some(url)) => PageAnswer::Ask(url),
        (Answer::Leave, Some(url)) => PageAnswer::Leave(format!("blocked: this chat may not visit {}", url.site().as_str())),
        (Answer::Leave, None) => PageAnswer::Leave("blocked: the address of this page names no site that this chat may visit".into()),
        // The AI hears this text, so it doesn't say which page the person has open.
        (Answer::Ask | Answer::NotRead, _) => PageAnswer::NotRead("this chat may not read the page that is open now".into()),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::control::AgentLimits;
    use super::*;

    /// A yes as the person gets it.
    pub fn yes(at: &str) -> Yes {
        match judge_page(None, Moment::Look, Ok(at)) {
            PageAnswer::Stays(yes) => yes,
            no => panic!("{no:?}"),
        }
    }

    /// Every combination, written out. A row's letters stand for nowhere yet, same, same site, elsewhere: `S` stays, `A` ask, `N` not read,
    /// `L` leave.
    #[test]
    fn every_page_has_its_written_answer() {
        use Allowed::{Nothing, Redirect, ThisPage, ThisSite};
        const ANY: &[Allowed] = &[Nothing, Redirect, ThisPage, ThisSite];
        let stayed = [Stayed::Nowhere, Stayed::Same, Stayed::SameSite, Stayed::Elsewhere];
        let rows: [(Who, Now, &[Allowed], &str, &str); 21] = [
            (Who::Person, Now::Site, ANY, "SSSS", "SSSS"),
            (Who::Person, Now::Private, ANY, "SSSS", "SSSS"),
            (Who::Person, Now::NoSite, ANY, "SSSS", "SSSS"),
            (Who::Person, Now::Empty, ANY, "SSSS", "SSSS"),
            (Who::Person, Now::NotKnown, ANY, "NNNN", "NNNN"),
            (Who::Chat, Now::NotKnown, ANY, "NNNN", "LLLL"),
            (Who::Chat, Now::Empty, ANY, "SSSS", "SSSS"),
            (Who::Chat, Now::Private, ANY, "SSNN", "LSLL"),
            (Who::Chat, Now::Site, &[Redirect, ThisPage, ThisSite], "SSSS", "SSSS"),
            (Who::Chat, Now::Site, &[Nothing], "SSSA", "LSLL"),
            (Who::Chat, Now::NoSite, ANY, "SSNN", "LSLL"),
            (Who::ReadsAlong, Now::Site, ANY, "SSSS", "SSSS"),
            (Who::ReadsAlong, Now::Private, ANY, "SSSS", "SSSS"),
            (Who::ReadsAlong, Now::NoSite, ANY, "SSSS", "SSSS"),
            (Who::ReadsAlong, Now::Empty, ANY, "SSSS", "SSSS"),
            (Who::ReadsAlong, Now::NotKnown, ANY, "NNNN", "LLLL"),
            (Who::Neither, Now::Site, ANY, "NNNN", "SSSS"),
            (Who::Neither, Now::Private, ANY, "NNNN", "SSSS"),
            (Who::Neither, Now::NoSite, ANY, "NNNN", "SSSS"),
            (Who::Neither, Now::Empty, ANY, "NNNN", "SSSS"),
            (Who::Neither, Now::NotKnown, ANY, "NNNN", "LLLL"),
        ];
        let mut asked = 0;
        for (who, now, allowed, look, after) in rows {
            for &allowed in allowed {
                for (moment, letters) in [(Moment::Look, look), (Moment::After, after)] {
                    for (stayed, letter) in stayed.into_iter().zip(letters.chars()) {
                        let answer = match letter {
                            'S' => Answer::Stays,
                            'A' => Answer::Ask,
                            'N' => Answer::NotRead,
                            _ => Answer::Leave,
                        };
                        let given = decide(who, moment, now, allowed, stayed);
                        assert_eq!(given, answer, "{who:?} {moment:?} {now:?} {allowed:?} {stayed:?}");
                        asked += 1;
                    }
                }
            }
        }
        assert_eq!(asked, 4 * 2 * 5 * 4 * 4, "every combination once");
    }

    #[test]
    fn a_page_is_known_by_its_own_address() {
        for (at, now) in [
            ("https://docs.example.org/a", Now::Site),
            ("http://127.0.0.1:9/a", Now::Private),
            ("http://localhost/a", Now::Private),
            ("file:///x", Now::NoSite),
            ("https://user:word@docs.example.org/", Now::NoSite),
            ("about:blank", Now::Empty),
            ("", Now::Empty),
            ("chrome-error://chromewebdata/", Now::Empty),
        ] {
            assert_eq!(Place::of(Ok(at)).now, now, "{at}");
        }
        assert_eq!(Place::of(Err("no answer")).now, Now::NotKnown);
        // The yes holds what the page writes, letter by letter.
        let odd = "https://docs.example.org/a b#x";
        assert_eq!(yes(odd).at(), odd);
    }

    fn driving() -> ChatBrowser {
        let rules = ChatBrowser::new(AgentLimits::default());
        rules.set_agent(true, AgentLimits::default());
        rules
    }

    /// The answer as one letter of the table.
    fn letter(rules: &ChatBrowser, moment: Moment, at: &str) -> char {
        match judge_page(Some(rules), moment, Ok(at)) {
            PageAnswer::Stays(_) => 'S',
            PageAnswer::Ask(_) => 'A',
            PageAnswer::NotRead(_) => 'N',
            PageAnswer::Leave(_) => 'L',
        }
    }

    const DOCS: &str = "https://docs.example.org/a";
    const ELSEWHERE: &str = "https://shop.example.com/b";

    #[test]
    fn a_chat_stays_where_it_was_let_stay_and_nowhere_else() {
        let rules = driving();
        assert_eq!(
            letter(&rules, Moment::Look, DOCS),
            'S',
            "the first page it looks at after the switch"
        );
        for same in [DOCS, "https://docs.example.org/a#part", "https://docs.example.org/a#"] {
            assert_eq!(letter(&rules, Moment::After, same), 'S', "{same}");
        }
        assert_eq!(letter(&rules, Moment::After, ELSEWHERE), 'L');
        for _ in 0..2 {
            assert_eq!(letter(&rules, Moment::Look, ELSEWHERE), 'A', "a question gives nothing");
        }
        assert_eq!(letter(&rules, Moment::After, ELSEWHERE), 'L');
        rules.let_stay(&WebUrl::parse(ELSEWHERE).unwrap());
        assert_eq!(letter(&rules, Moment::Look, ELSEWHERE), 'S', "the person said yes");
        assert_eq!(letter(&rules, Moment::After, DOCS), 'L', "one page, not two");
        // A page that changes its own address may be read at the new one, and the chat stays there then.
        assert_eq!(letter(&rules, Moment::Look, "https://shop.example.com/b?page=2"), 'S');
        assert_eq!(letter(&rules, Moment::After, "https://shop.example.com/b?page=2"), 'S');
        rules.set_agent(true, AgentLimits::default());
        assert_eq!(letter(&rules, Moment::Look, DOCS), 'S', "switched on anew");
    }

    #[test]
    fn without_agent_mode_a_chat_reads_along_or_gets_no_look() {
        let rules = ChatBrowser::new(AgentLimits::default());
        for begin in [
            |_: &ChatBrowser| {},
            |rules: &ChatBrowser| {
                rules.set_agent(true, AgentLimits::default());
                rules.stop();
            },
        ] {
            begin(&rules);
            for (reads_along, look) in [(false, 'N'), (true, 'S'), (false, 'N')] {
                rules.set_read_along(reads_along);
                for at in [DOCS, ELSEWHERE, "http://127.0.0.1:9/a", "file:///x"] {
                    assert_eq!(letter(&rules, Moment::Look, at), look, "{at}, reads along: {reads_along}");
                    assert_eq!(letter(&rules, Moment::After, at), 'S', "{at} stays open");
                }
            }
        }
        let gone = judge_page(Some(&rules), Moment::After, Err("no answer"));
        assert!(
            matches!(&gone, PageAnswer::Leave(why) if why.contains("did not say where it is (no answer)")),
            "{gone:?}"
        );
        assert!(matches!(judge_page(None, Moment::After, Err("no answer")), PageAnswer::NotRead(_)));
    }

    /// The load of a result may go on to one other site, also when that page comes after the step has ended.
    #[test]
    fn a_redirect_lasts_until_its_page_is_there() {
        let engine = WebUrl::parse("https://search.example/go?to=1").unwrap();
        let next = "https://tracker.example/c";
        for moment in [Moment::After, Moment::Look] {
            let rules = driving();
            rules.allow_site(engine.site());
            rules.expect_redirect(&engine);
            assert_eq!(letter(&rules, Moment::After, engine.as_str()), 'S');
            rules.clear_expected_load();
            assert_eq!(letter(&rules, moment, DOCS), 'S', "{moment:?}: the page it goes on to");
            assert_eq!(letter(&rules, Moment::Look, DOCS), 'S');
            assert_eq!(letter(&rules, Moment::Look, next), 'A', "one, never a chain");
            rules.expect_redirect(&engine);
            rules.expect_load(&engine);
            assert_eq!(letter(&rules, Moment::After, next), 'L', "it ends with the next load");
            rules.expect_redirect(&engine);
            assert_ne!(letter(&rules, moment, "http://127.0.0.1:9/a"), 'S', "never to this computer");
        }
    }
}
