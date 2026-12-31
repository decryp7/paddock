use super::draw::{flagged, land, shades, Fit, Land};
use super::geometry::{edge, outline, place, tall, way, Place};
use super::model::{about, connections, credit, elsewhere, home, left_out, no_lines, radius, step_of, Scene, MOST_LINES, STEPS};
use super::world::{country, WORLD};
use crate::pages::paint::contrast;
use dyno_core::geo::{CountryCount, GeoSummary, LocalGroup};
use dyno_core::ip_lookup::AddressClass;
use gpui::number::Region;
use gpui::theme::{Accent, Look, Scheme, Theme};
use gpui::{point, px, size, Bounds, Pixels, Point};
use std::collections::HashSet;

/// ISO 3166-1, and Kosovo's code that the location databases use.
const CODES: &str =
    "AD AE AF AG AI AL AM AO AQ AR AS AT AU AW AX AZ BA BB BD BE BF BG BH BI BJ BL BM BN BO BQ BR BS BT BV BW BY BZ CA CC CD CF CG CH CI \
    CK CL CM CN CO CR CU CV CW CX CY CZ DE DJ DK DM DO DZ EC EE EG EH ER ES ET FI FJ FK FM FO FR GA GB GD GE GF GG GH GI GL GM GN GP GQ \
    GR GS GT GU GW GY HK HM HN HR HT HU ID IE IL IM IN IO IQ IR IS IT JE JM JO JP KE KG KH KI KM KN KP KR KW KY KZ LA LB LC LI LK LR LS \
    LT LU LV LY MA MC MD ME MF MG MH MK ML MM MN MO MP MQ MR MS MT MU MV MW MX MY MZ NA NC NE NF NG NI NL NO NP NR NU NZ OM PA PE PF PG \
    PH PK PL PM PN PR PS PT PW PY QA RE RO RS RU RW SA SB SC SD SE SG SH SI SJ SK SL SM SN SO SR SS ST SV SX SY SZ TC TD TF TG TH TJ TK \
    TL TM TN TO TR TT TV TW TZ UA UG UM US UY UZ VA VC VE VG VI VN VU WF WS XK YE YT ZA ZM ZW";

fn to(code: &str, connections: u32) -> CountryCount {
    CountryCount {
        code: code.into(),
        name: format!("Land {code}"),
        connections,
        programs: 1,
        hosts: 1,
        flagged: 0,
        includes_content_networks: false,
        top_programs: vec!["web".into()],
    }
}

fn from(home: Option<&str>, countries: Vec<CountryCount>) -> GeoSummary {
    GeoSummary {
        countries,
        database_on: true,
        home_country: home.map(Into::into),
        home_source: "Your location: from your region setting".into(),
        ..GeoSummary::default()
    }
}

fn room() -> Bounds<Pixels> {
    Bounds::new(point(px(20.0), px(10.0)), size(px(1000.0), px(500.0)))
}

fn english() -> Region {
    Region::new("en-GB").unwrap()
}

/// From each point of a closed line to the next.
fn sides(line: &[Place]) -> impl Iterator<Item = (&Place, &Place)> {
    line.iter().zip(line.iter().cycle().skip(1))
}

#[test]
fn every_country_code_has_an_outline_or_a_dot() {
    let codes: Vec<_> = WORLD.iter().map(|c| c.code).collect();
    let once: HashSet<_> = codes.iter().copied().collect();
    assert_eq!(codes.len(), once.len(), "no code stands twice");
    assert_eq!(once, CODES.split(' ').collect());
    let shapes = WORLD.iter().filter(|c| !c.rings.is_empty()).count();
    assert_eq!((shapes, codes.len()), (175, 250));
    for code in ["FR", "NO", "XK"] {
        assert!(!country(code).unwrap().rings.is_empty(), "{code}");
    }
    let text = include_str!("world.txt");
    let head: String = text.lines().take(2).collect();
    assert!(head.contains("Natural Earth") && head.contains("public domain") && head.contains("SHA-256"));
    assert!(text.len() < 200_000, "{}", text.len());
}

#[test]
fn the_picture_is_the_whole_earth_once() {
    let edge = edge();
    let on_the_equator: Vec<_> = edge.iter().filter(|p| p.y.abs() < 1e-9).map(|p| p.x).collect();
    assert_eq!(on_the_equator.len(), 2);
    assert!(on_the_equator.iter().all(|x| (x.abs() - 1.0).abs() < 1e-9), "{on_the_equator:?}");
    // Equal Earth is 2.05 times as wide as tall, and its poles are lines of 0.59 of the width.
    assert!((1.0 / tall() - 2.0546).abs() < 1e-3, "{}", 1.0 / tall());
    let pole = place((180.0, 90.0), 0.0);
    assert!((pole.x.abs() - 0.5924).abs() < 1e-3 && (pole.y + tall()).abs() < 1e-9, "{pole:?}");
    // The longitude that was asked for is in the middle, and equal steps along a parallel are equally long.
    assert!(place((103.8, 0.0), 103.8).x.abs() < 1e-9);
    assert!((place((90.0, 0.0), 0.0).x - 0.5).abs() < 1e-9);
    assert!(place((0.0, 50.0), 0.0).y < 0.0, "north is above");
}

#[test]
fn a_country_over_the_edge_is_cut_not_drawn_across() {
    let area = |line: &Vec<Place>| (sides(line).map(|(a, b)| a.x * b.y - b.x * a.y).sum::<f64>() / 2.0).abs();
    for of in WORLD.iter().filter(|c| !c.rings.is_empty()) {
        let sizes = [0.0, 100.0, 180.0].map(|middle| {
            let lines = outline(of, middle);
            for line in &lines {
                assert!(
                    line.iter().all(|p| p.x.abs() <= 1.0 + 1e-9 && p.y.abs() <= tall() + 1e-9),
                    "{}",
                    of.code
                );
                let longest = sides(line).map(|(a, b)| (a.x - b.x).abs()).fold(0.0, f64::max);
                assert!(longest < 0.1, "{} at {middle} has a line across the map", of.code);
            }
            lines.iter().map(area).sum::<f64>()
        });
        // The projection keeps areas, so a country is as large wherever it stands.
        for size in sizes {
            assert!((size - sizes[0]).abs() < 0.02 * sizes[0] + 1e-5, "{}: {sizes:?}", of.code);
        }
    }
    let parts = |code, middle| outline(country(code).unwrap(), middle).len();
    assert!(parts("RU", 0.0) > parts("RU", 100.0), "the far east of Russia is at the other edge");
    assert!(parts("FJ", 0.0) >= 2);
}

#[test]
fn a_point_on_the_map_goes_back_to_its_country() {
    let counts = ["SG", "DE", "RU", "BR", "MC"].map(|code| to(code, 5));
    for home in ["SG", "US", "NZ"] {
        let scene = Scene::new(&from(Some(home), counts.to_vec()));
        let (land, fit) = (Land::new(scene.middle), Fit::new(room()));
        let at = |point| land.spot_at(&scene, &fit, point).map(|i| scene.spots[i].code.as_str());
        let of = |degrees| at(fit.at(place(degrees, scene.middle)));
        for code in counts.iter().map(|c| c.code.as_str()) {
            assert_eq!(of(country(code).unwrap().middle), Some(code), "{home}");
        }
        // In the country and far from its dot; land without connections; the sea; outside of the earth.
        assert_eq!(of((-60.0, -4.0)), Some("BR"));
        assert_eq!(of((45.0, 24.0)), None);
        assert_eq!(of((-30.0, -30.0)), None);
        assert_eq!(at(room().origin), None);
    }
}

#[test]
fn a_line_goes_the_shortest_way_and_is_cut_at_the_edge() {
    let [sg, us, cl, nz] = ["SG", "US", "CL", "NZ"].map(|code| country(code).unwrap().middle);
    let scene = Scene::new(&from(Some("SG"), vec![to("US", 5)]));
    let pacific = &scene.lines[0].parts;
    assert_eq!(
        pacific.len(),
        1,
        "with Singapore in the middle it goes over the Pacific in one piece"
    );
    let near = |a: Place, b: Place| (a.x - b.x).abs() < 1e-6 && (a.y - b.y).abs() < 1e-6;
    let (first, last) = (pacific[0][0], pacific[0][32]);
    assert!(near(first, place(sg, scene.middle)) && near(last, place(us, scene.middle)));
    // On the way it is further north than both ends, as the shortest way is.
    let north = pacific[0].iter().map(|p| p.y).fold(0.0, f64::min);
    assert!(north < first.y.min(last.y) - 0.01);
    let cut = way(cl, nz, 0.0);
    assert_eq!(cut.len(), 2);
    assert!(cut.iter().all(|part| part.windows(2).all(|p| (p[0].x - p[1].x).abs() < 0.5)));
    assert!(way(sg, sg, 0.0).is_empty());
}

#[test]
fn the_busiest_have_lines_and_the_others_are_counted() {
    let en = english();
    let codes = WORLD.iter().map(|c| c.code).filter(|c| *c != "SG");
    let of = from(Some("SG"), codes.zip(1..).map(|(code, i)| to(code, 1000 - i)).collect());
    let scene = Scene::new(&of);
    assert_eq!((scene.lines.len(), scene.spots.len(), scene.without_line), (MOST_LINES, 249, 219));
    let says = "Lines go to the 30 busiest countries; 219\u{a0}more countries have only a dot. The table lists every country.";
    assert_eq!(left_out(&of, &scene, &en), [says]);
    // The own country has a dot and no line, and doesn't count as one that lacks it.
    let few = from(Some("SG"), vec![to("SG", 9), to("DE", 5), to("QQ", 2)]);
    let scene = Scene::new(&few);
    assert_eq!((scene.lines.len(), scene.spots.len(), scene.without_line), (1, 2, 0));
    let nowhere = "1\u{a0}country is not on the map: Land QQ. The table lists every country.";
    assert_eq!(left_out(&few, &scene, &en), [nowhere]);
    let cut = GeoSummary {
        truncated: 1,
        ..from(None, vec![])
    };
    let says = ["1\u{a0}connection was left out, because the system's list was cut short."];
    assert_eq!(left_out(&cut, &Scene::new(&cut), &en), says);
}

#[test]
fn a_step_has_its_number_its_shade_and_its_dot() {
    let steps = [0, 1, 2, 3, 9, 10, 49, 50, 199, 200, 9999].map(step_of);
    assert_eq!(steps, [0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4]);
    let dots: Vec<_> = (0..STEPS.len()).map(radius).collect();
    assert!(dots.is_sorted_by(|a, b| a < b), "a second sign besides the shade");
    for scheme in [Scheme::Light, Scheme::Dark] {
        let t = Theme::of(Look {
            scheme,
            ..Look::new(Accent::MAGENTA)
        });
        let (land, shades) = (land(&t), shades(&t));
        assert!(contrast(land, t.colors.surface_1) >= 1.5, "{scheme:?}: the land on the sea");
        assert!(contrast(shades[0], land) >= 1.5, "{scheme:?}: the first step on the land");
        assert!(
            contrast(shades[0], t.colors.surface_1) >= 1.5,
            "{scheme:?}: the first step on the sea"
        );
        for pair in shades.windows(2) {
            let apart = contrast(pair[0], pair[1]);
            assert!(apart >= 1.3, "{scheme:?}: {apart}");
        }
    }
}

#[test]
fn an_address_with_no_country_is_said_not_drawn() {
    let group = |class, connections, programs| LocalGroup {
        class,
        connections,
        programs,
    };
    let of = GeoSummary {
        local: vec![group(AddressClass::Loopback, 12, 3), group(AddressClass::Private, 1, 1)],
        unknown: 2,
        ..from(Some("SG"), vec![])
    };
    let scene = Scene::new(&of);
    assert!(scene.spots.is_empty() && scene.lines.is_empty());
    let says = [
        "12\u{a0}connections to this computer, from 3\u{a0}programs",
        "1\u{a0}connection to your local network, from 1\u{a0}program",
        "2\u{a0}connections to public addresses that the location database doesn't know",
    ];
    assert_eq!(elsewhere(&of, &english()), says);
}

#[test]
fn without_a_database_nothing_is_called_unknown_location() {
    let of = GeoSummary {
        unknown: 7,
        database_on: false,
        ..from(None, vec![])
    };
    let says = ["7\u{a0}connections to public addresses, which only a location database can place"];
    assert_eq!(elsewhere(&of, &english()), says);
}

#[test]
fn without_a_home_there_are_no_lines_and_the_reason_stands_there() {
    let of = GeoSummary {
        home_source: "Your location: not known: the service did not answer".into(),
        ..from(None, vec![to("DE", 5)])
    };
    let scene = Scene::new(&of);
    assert!(scene.home.is_none() && scene.lines.is_empty() && scene.spots.len() == 1);
    assert_eq!(home(&of), "Your location: not known: the service did not answer.");
    assert!(no_lines(&of, &scene).unwrap().contains("no lines"));
    let known = from(Some("DE"), vec![to("DE", 5)]);
    assert_eq!(home(&known), "Your location: Land DE, from your region setting.");
    assert_eq!(home(&from(Some("DE"), vec![])), "Your location: DE, from your region setting.");
    assert_eq!(no_lines(&known, &Scene::new(&known)), None);
    // Also when the map has no place for the own country.
    let far = from(Some("QQ"), vec![to("DE", 5)]);
    assert!(no_lines(&far, &Scene::new(&far)).is_some());
}

#[test]
fn flagged_is_a_word_and_not_only_a_colour() {
    let en = english();
    let mut bad = to("DE", 3);
    assert_eq!(connections(&bad, &en), "3\u{a0}connections");
    assert_eq!(connections(&to("DE", 1), &en), "1\u{a0}connection");
    bad.flagged = 1;
    bad.programs = 5;
    bad.top_programs = ["web", "mail", "chat"].map(Into::into).to_vec();
    let says = about(&bad, &en);
    assert_eq!(says[0], "3\u{a0}connections, 1\u{a0}flagged by your lists");
    assert_eq!(says[1], "Step 2 of 5 (3 to 9)");
    assert!(
        says[2].starts_with("web, mail, chat") && says[2].ends_with("2\u{a0}more programs"),
        "{}",
        says[2]
    );
    assert_eq!(says.len(), 3);
    bad.includes_content_networks = true;
    assert!(about(&bad, &en)[3].contains("content network"));
    let many = |n: usize| {
        let all = WORLD.iter().take(n).map(|c| CountryCount {
            flagged: 1,
            ..to(c.code, 1)
        });
        flagged(&Scene::new(&from(None, all.collect())))
    };
    assert_eq!(many(3), None, "each has the word beside it");
    assert_eq!(many(4).as_deref(), Some("4 countries with flagged connections"));
}

#[test]
fn the_credit_names_the_database_and_its_date() {
    let mut of = from(None, vec![]);
    let with = |date: &str| format!("IP Geolocation by DB-IP (https://db-ip.com), CC-BY-4.0{date}. Map: Natural Earth, public domain.");
    assert_eq!(credit(&of), with(""));
    of.db_date = Some("2026-12-01".into());
    assert_eq!(credit(&of), with(", database of 2026-12-01"));
}

mod in_a_window {
    use super::super::{EACH, LEAST};
    use super::*;
    use crate::app::tests::Stage;
    use dyno_agent::geo_db::GeoReader;
    use dyno_agent::intel_centre::HomeInfo;
    use dyno_core::geo::GeoTag;
    use dyno_core::intel_lists::{IntelEdit, NewSource};
    use dyno_core::network::{Proto, SocketRow, SocketState};
    use dyno_core::ports::PlatformError;
    use dyno_platform::fake::FakeOp;
    use gpui::test_support::Page;
    use gpui::TestAppContext;

    const CREDIT: &str =
        "IP Geolocation by DB-IP (https://db-ip.com), CC-BY-4.0, database of 2026-12-01. Map: Natural Earth, public domain.";

    fn socket(remote: &str) -> SocketRow {
        SocketRow {
            proto: Proto::Tcp,
            local: "192.168.1.5".parse().unwrap(),
            local_port: 50_000,
            remote: Some((remote.parse().unwrap(), 443)),
            inode: None,
            state: SocketState::Established,
            pid: Some(10),
        }
    }

    /// Two connections to Germany, one to Brazil, one to a place that nobody knows, one in the local network.
    fn stage(cx: &TestAppContext, with_places: bool) -> (Stage, Page) {
        let stage = Stage::new(cx);
        stage.agent.fake.with(|s| {
            s.processes = vec![dyno_platform::fake::process(10, "web", 1.0)];
            s.sockets = ["9.9.9.9", "9.9.9.10", "8.8.8.8", "1.1.1.1", "192.168.1.9"].map(socket).to_vec();
        });
        if with_places {
            let is_in = |ip: &str, code: &str, name: &str| {
                let tag = GeoTag {
                    country: code.into(),
                    country_name: Some(name.into()),
                    asn: None,
                    as_name: None,
                };
                (ip.parse().unwrap(), tag)
            };
            let places = vec![
                is_in("9.9.9.9", "DE", "Germany"),
                is_in("9.9.9.10", "DE", "Germany"),
                is_in("8.8.8.8", "BR", "Brazil"),
            ];
            let home = HomeInfo {
                country: Some("SG".into()),
                source: "Your location: from your region setting".into(),
            };
            // 1 December 2026
            let places = GeoReader::made_up(1_796_083_200, places);
            stage.agent.shared().intel.use_places(places, home);
        }
        let main = stage.main();
        main.resize(1300.0, 900.0);
        stage.until("the agent knows the program", || {
            let shared = stage.agent.shared();
            let core = shared.core.lock().unwrap();
            core.latest.processes.iter().any(|p| p.name == "web")
        });
        main.click("map");
        stage.until("the map is there", || main.shows("world"));
        (stage, main)
    }

    /// Where a point of the earth is in the window.
    fn spot(main: &Page, of: (f64, f64)) -> Point<Pixels> {
        let middle = country("SG").unwrap().middle.0.round();
        Fit::new(main.bounds("world").unwrap()).at(place(of, middle))
    }

    /// Where this country's dot is in the window.
    fn dot(main: &Page, code: &str) -> Point<Pixels> {
        spot(main, country(code).unwrap().middle)
    }

    fn points_at(main: &Page, code: &str) {
        let from = dot(main, code) - main.bounds("world").unwrap().center();
        main.point_at("world", from.x.into(), from.y.into());
    }

    /// The page asks again every three seconds. The agent keeps its look at the system for a moment.
    fn later(stage: &Stage, what: &str, holds: impl Fn() -> bool) {
        stage.until(what, || {
            stage.cx.executor().advance_clock(EACH);
            stage.cx.run_until_parked();
            holds()
        });
    }

    #[gpui::test]
    fn a_country_says_what_goes_there_and_leads_to_its_connections(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, true);
        assert!(main.shows("1\u{a0}connection to your local network, from 1\u{a0}program"));
        assert!(main.shows("1\u{a0}connection to public addresses that the location database doesn't know"));
        assert!(main.shows("Your location: SG, from your region setting."));
        assert!(!main.shows("country-tip") && !main.shows("no-database"));
        points_at(&main, "DE");
        assert!(main.shows("country-tip") && main.shows("Germany") && main.shows("2\u{a0}connections") && main.shows("web"));
        let (tip, world) = (main.bounds("country-tip").unwrap(), main.bounds("world").unwrap());
        assert!(tip.origin.y > dot(&main, "DE").y, "it covers no dot");
        assert!(
            tip.bottom() <= world.bottom() && tip.right() <= world.right(),
            "and is seen as a whole"
        );
        points_at(&main, "SG");
        assert!(!main.shows("country-tip"), "nothing goes there");
        // In the country, far from its dot.
        main.click_at(spot(&main, (-60.0, -4.0)));
        stage.until("only its connections are there", || {
            main.shows("one-country") && main.shows("1\u{a0}connection, 1\u{a0}program, 1\u{a0}remote host")
        });
    }

    #[gpui::test]
    fn the_keys_go_through_the_countries(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, true);
        main.click_at(dot(&main, "SG"));
        main.press("enter");
        assert!(main.shows("world"), "none is chosen yet");
        main.press("right");
        assert!(main.shows("Germany"), "the busiest first");
        main.press("right").press("right");
        assert!(main.shows("Brazil") && !main.shows("Germany"));
        main.press("home");
        assert!(main.shows("Germany"));
        main.press("end").press("enter");
        stage.until("only its connections are there", || {
            main.shows("one-country") && main.shows("1\u{a0}connection, 1\u{a0}program, 1\u{a0}remote host")
        });
    }

    #[gpui::test]
    fn the_table_has_the_same_numbers_and_the_credit_stands_below_both(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, true);
        assert!(main.shows(CREDIT));
        for (_, words) in STEPS {
            assert!(main.shows(words), "{words}");
        }
        main.click("as-table");
        assert!(!main.shows("world") && main.shows(CREDIT));
        let top = |code: &str| main.bounds(&format!("show-{code}")).unwrap().origin.y;
        assert!(top("DE") < top("BR"), "most connections first");
        main.click("title-country");
        assert!(top("BR") < top("DE"));
        main.click("as-map");
        assert!(main.shows("world") && !main.shows("show-DE"));
        main.click("as-table");
        main.click("show-DE");
        stage.until("only its connections are there", || {
            main.shows("one-country") && main.shows("2\u{a0}connections, 1\u{a0}program, 2\u{a0}remote hosts")
        });
    }

    #[gpui::test]
    fn a_low_window_scrolls_and_the_map_stays_large_enough(cx: &mut TestAppContext) {
        let (_stage, main) = stage(cx, true);
        main.resize(900.0, 600.0);
        let world = main.bounds("world").unwrap();
        assert!(world.size.height >= px(LEAST) && world.size.width > px(500.0), "{world:?}");
        let credit = main.bounds(CREDIT).unwrap().origin.y;
        main.scroll("world", 0.0, -2_000.0);
        assert!(main.bounds(CREDIT).unwrap().origin.y < credit, "the rest can be reached");
        let steps = STEPS.map(|(_, words)| main.bounds(words).unwrap());
        assert!(
            steps.iter().all(|s| s.origin.y == steps[0].origin.y),
            "the steps stay together: {steps:?}"
        );
        assert!(steps.iter().all(|s| s.right() <= world.right()));
    }

    #[gpui::test]
    fn without_a_database_the_page_leads_to_the_lists(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, false);
        assert!(main.shows("no-database"));
        assert!(main.shows("4\u{a0}connections to public addresses, which only a location database can place"));
        main.click("open-lists");
        stage.until("the lists are there", || main.shows("What goes online"));
    }

    #[gpui::test]
    fn new_connections_come_by_themselves_and_a_failed_look_is_said(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, true);
        main.click("as-table");
        stage.agent.fake.with(|s| s.sockets.remove(2));
        later(&stage, "the closed one is gone", || !main.shows("show-BR") && main.shows("show-DE"));
        let failed = PlatformError::Failed("The system gave no list.".into());
        stage.agent.fake.fail(FakeOp::Sockets, failed);
        later(&stage, "the numbers are called old", || main.shows("map-above"));
        assert!(main.shows("show-DE"));
    }

    #[gpui::test]
    fn a_map_that_could_not_be_read_can_be_asked_for_again(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        let failed = PlatformError::Failed("The system gave no list.".into());
        stage.agent.fake.fail(FakeOp::Sockets, failed);
        stage.until("the agent has no earlier look any more", || {
            let shared = stage.agent.shared();
            shared.network.remote_rows(&shared).is_err()
        });
        let main = stage.main();
        main.click("map");
        stage.until("the reason is there", || main.shows("Try again"));
        assert!(!main.shows("world"), "not known is not none");
        stage.agent.fake.clear_failures();
        main.click("Try again");
        stage.until("the map is there", || main.shows("world"));
    }

    #[gpui::test]
    fn the_map_asks_nothing_while_another_page_is_open(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, true);
        let failed = PlatformError::Failed("Nobody looks.".into());
        stage.agent.fake.fail_times(FakeOp::Sockets, failed, 1_000);
        let left = || stage.agent.fake.with(|s| s.failures.get(&FakeOp::Sockets).and_then(|f| f.1));
        later(&stage, "it was asked", || left() < Some(998));
        main.click("lists");
        stage.until("the lists are there", || main.shows("What goes online"));
        // A question that is on its way hasn't been counted yet.
        let is_out = || {
            stage
                .cx
                .update(|cx| crate::data::Asked::<super::super::Where>::kept(cx).read(cx).is_asking())
        };
        stage.until("the last one is answered", || !is_out());
        let asked = left();
        for _ in 0..5 {
            stage.cx.executor().advance_clock(EACH);
            stage.cx.run_until_parked();
            assert!(!is_out() && left() == asked, "nobody asks");
        }
    }

    /// What the picture can't show is said below it, and the table has the word "flagged" (760).
    #[gpui::test]
    fn what_the_picture_leaves_out_is_said(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, true);
        let no_lines = "Dyno doesn't know your own place, so no lines go out from it.";
        let nowhere = "1\u{a0}country is not on the map: Made-up land. The table lists every country.";
        assert!(!main.shows(no_lines) && !main.shows(nowhere));
        let tag = |code: &str, name: &str| GeoTag {
            country: code.into(),
            country_name: Some(name.into()),
            asn: None,
            as_name: None,
        };
        let places = vec![
            ("9.9.9.9".parse().unwrap(), tag("DE", "Germany")),
            ("8.8.8.8".parse().unwrap(), tag("QQ", "Made-up land")),
        ];
        let home = HomeInfo {
            country: None,
            source: "Your location: not asked for".into(),
        };
        let shared = stage.agent.shared();
        shared.intel.use_places(GeoReader::made_up(1_796_083_200, places), home);
        let source = NewSource::Manual { text: "9.9.9.9".into() };
        let name = "Made up".into();
        shared.intel.edit(IntelEdit::AddList { name, source }).unwrap();
        shared.jobs.start(&shared, dyno_core::jobs::JobSpec::RebuildIntel).unwrap();
        later(&stage, "both are said", || main.shows(no_lines) && main.shows(nowhere));
        main.click("as-table");
        later(&stage, "the word is there", || main.shows("1\u{a0}flagged"));
    }
}
