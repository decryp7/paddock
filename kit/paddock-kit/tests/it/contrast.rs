//! Every text can be read, every mark is seen, and the series of a chart are told apart, also by people who see fewer colours. The limits
//! are the design guide's (section 4), which are WCAG 2's; the formulas are WCAG 2, CIE 1976 and Machado, Oliveira and Fernandes (2009).

use gpui::button::{Face, Kind, State};
use gpui::theme::{Accent, Contrast, Look, Scheme, Theme};
use gpui::{Hsla, Rgba, rgb};

fn linear(v: f32) -> f64 {
    let v = f64::from(v);
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

/// The colour on an opaque background, as linear red, green and blue.
fn on(color: Hsla, back: Hsla) -> [f64; 3] {
    let (c, b) = (Rgba::from(color), Rgba::from(back));
    let mix = |c_part: f32, b_part: f32| linear(c_part * c.a + b_part * (1.0 - c.a));
    [mix(c.r, b.r), mix(c.g, b.g), mix(c.b, b.b)]
}

/// An opaque colour. What one lets through depends on what lies behind it: use [`on`].
#[track_caller]
fn plain(color: Hsla) -> [f64; 3] {
    assert!(color.a > 0.999, "{color:?} lets something through");
    on(color, color)
}

fn dot(row: [f64; 3], v: [f64; 3]) -> f64 {
    row[0] * v[0] + row[1] * v[1] + row[2] * v[2]
}

fn contrast(a: [f64; 3], b: [f64; 3]) -> f64 {
    let light = |v| dot([0.2126, 0.7152, 0.0722], v) + 0.05;
    let (a, b) = (light(a), light(b));
    if a > b { a / b } else { b / a }
}

fn lab(v: [f64; 3]) -> [f64; 3] {
    let f = |t: f64| {
        if t > 216.0 / 24389.0 {
            t.cbrt()
        } else {
            (24389.0 / 27.0 * t + 16.0) / 116.0
        }
    };
    let x = f(dot([0.412_456_4, 0.357_576_1, 0.180_437_5], v) / 0.95047);
    let y = f(dot([0.212_672_9, 0.715_152_2, 0.072_175], v));
    let z = f(dot([0.019_333_9, 0.119_192, 0.950_304_1], v) / 1.08883);
    [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
}

fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    let (a, b) = (lab(a), lab(b));
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// How different two colours look, by CIEDE2000 (Sharma, Wu and Dalal, 2005). It weighs hue as the eye does, which CIE 1976 doesn't.
fn looks_apart(a: [f64; 3], b: [f64; 3]) -> f64 {
    of_lab(lab(a), lab(b))
}

fn of_lab([l1, a1, b1]: [f64; 3], [l2, a2, b2]: [f64; 3]) -> f64 {
    let pull = |c: f64| (c.powi(7) / (c.powi(7) + 25_f64.powi(7))).sqrt();
    let g = 0.5 * (1.0 - pull(f64::midpoint(a1.hypot(b1), a2.hypot(b2))));
    let (a1, a2) = (a1 * (1.0 + g), a2 * (1.0 + g));
    let (c1, c2) = (a1.hypot(b1), a2.hypot(b2));
    let hue = |a: f64, b: f64| {
        if a == 0.0 && b == 0.0 {
            0.0
        } else {
            b.atan2(a).to_degrees().rem_euclid(360.0)
        }
    };
    let (h1, h2) = (hue(a1, b1), hue(a2, b2));
    let grey = c1 * c2 == 0.0;
    // The short way round, from -180 to 180.
    let turn = if grey { 0.0 } else { (h2 - h1 + 540.0).rem_euclid(360.0) - 180.0 };
    let between = if grey { h1 + h2 } else { (h1 + turn / 2.0).rem_euclid(360.0) };
    let (dl, dc) = (l2 - l1, c2 - c1);
    let dh = 2.0 * (c1 * c2).sqrt() * (turn / 2.0).to_radians().sin();
    let (l, c) = (f64::midpoint(l1, l2), f64::midpoint(c1, c2));
    let wave = |times: f64, off: f64| (times * between + off).to_radians().cos();
    let t = 1.0 - 0.17 * wave(1.0, -30.0) + 0.24 * wave(2.0, 0.0) + 0.32 * wave(3.0, 6.0) - 0.2 * wave(4.0, -63.0);
    let sl = 1.0 + 0.015 * (l - 50.0).powi(2) / (20.0 + (l - 50.0).powi(2)).sqrt();
    let (sc, sh) = (1.0 + 0.045 * c, 1.0 + 0.015 * c * t);
    let twist = (60.0 * (-((between - 275.0) / 25.0).powi(2)).exp()).to_radians().sin() * 2.0 * pull(c);
    let (l, c, h) = (dl / sl, dc / sc, dh / sh);
    (l * l + c * c + h * h - twist * c * h).sqrt()
}

const ACCENTS: [(&str, Accent); 8] = [
    ("grey", Accent::GRAPHITE),
    ("blue", Accent::BLUE),
    ("orange", Accent::ORANGE),
    ("violet", Accent::VIOLET),
    ("magenta", Accent::MAGENTA),
    ("teal", Accent::TEAL),
    ("olive", Accent::OLIVE),
    ("plum", Accent::PLUM),
];

type Sight = [[f64; 3]; 3];
const NO_RED: Sight = [
    [0.152_286, 1.052_583, -0.204_868],
    [0.114_503, 0.786_281, 0.099_216],
    [-0.003_882, -0.048_116, 1.051_998],
];
const NO_GREEN: Sight = [
    [0.367_322, 0.860_646, -0.227_968],
    [0.280_085, 0.672_501, 0.047_413],
    [-0.011_82, 0.042_94, 0.968_881],
];
const NO_BLUE: Sight = [
    [1.255_528, -0.076_749, -0.178_779],
    [-0.078_411, 0.930_809, 0.147_602],
    [0.004_733, 0.691_367, 0.3039],
];

fn seen(color: Hsla, by: Sight) -> [f64; 3] {
    by.map(|row| dot(row, plain(color)).clamp(0.0, 1.0))
}

type Set = (Scheme, Contrast);

fn all() -> impl Iterator<Item = (Set, Theme)> {
    with(Accent::GRAPHITE)
}

fn with(accent: Accent) -> impl Iterator<Item = (Set, Theme)> {
    let sets = [Contrast::Standard, Contrast::More]
        .into_iter()
        .flat_map(|contrast| [Scheme::Dark, Scheme::Light].map(|scheme| (scheme, contrast)));
    sets.map(move |(scheme, contrast)| {
        let look = Look {
            scheme,
            contrast,
            ..Look::new(accent)
        };
        ((scheme, contrast), Theme::of(look))
    })
}

#[track_caller]
fn at_least(limit: f64, value: f64, what: &str, scheme: Set) {
    assert!(value >= limit, "{scheme:?}, {what}: {value:.2} is below {limit}");
}

#[test]
fn the_formulas_give_the_published_values() {
    let (black, white, red) = (plain(rgb(0x00_0000).into()), plain(rgb(0xff_ffff).into()), rgb(0xff_0000).into());
    assert!((contrast(black, white) - 21.0).abs() < 0.001);
    assert!((contrast(plain(red), white) - 3.998).abs() < 0.001);
    let want = [53.24, 80.09, 67.20];
    assert!(
        lab(plain(red)).iter().zip(want).all(|(v, w)| (v - w).abs() < 0.02),
        "{:?}",
        lab(plain(red))
    );
    // CIEDE2000: two of the pairs that Sharma, Wu and Dalal published, one across the hue 0.
    for (a, b, want) in [
        ([50.0, 2.6772, -79.7751], [50.0, 0.0, -82.7485], 2.0425),
        ([22.7233, 20.0904, -46.694], [23.0331, 14.973, -42.5619], 2.0373),
        ([50.0, 2.49, -0.001], [50.0, -2.49, 0.0011], 7.2195),
        ([90.8027, -2.0831, 1.441], [91.1528, -1.6435, 0.0447], 1.4441),
    ] {
        assert!((of_lab(a, b) - want).abs() < 0.0001, "{a:?} {b:?}: {}", of_lab(a, b));
    }
    assert!(looks_apart(white, white).abs() < 0.0001 && (looks_apart(black, white) - 100.0).abs() < 0.01);
    // Grey stays grey for everybody.
    let grey: Hsla = rgb(0x80_8080).into();
    assert!(
        [NO_RED, NO_GREEN, NO_BLUE]
            .iter()
            .all(|by| distance(seen(grey, *by), plain(grey)) < 1.0)
    );
}

/// A menu is told from the card under it, and what it says can be read. In more contrast ours have an edge too, and GPUI Kit's own another fill.
#[test]
fn a_menu_is_told_from_the_card_in_more_contrast() {
    for (scheme, t) in all().filter(|((_, contrast), _)| *contrast == Contrast::More) {
        let (c, menu) = (t.colors, t.menu_fill());
        let card = plain(c.surface_1);
        // Opaque, so it is as strong on everything.
        at_least(3.0, contrast(plain(c.hairline), card), "a thin line", scheme);
        at_least(3.0, contrast(plain(c.border_strong), card), "the edge of a menu", scheme);
        at_least(1.2, contrast(plain(menu), card), "the fill of a menu", scheme);
        for (limit, front, what) in [(7.0, c.text, "text"), (4.5, c.text_muted, "keys"), (4.5, c.danger, "deletes")] {
            at_least(limit, contrast(on(front, menu), plain(menu)), what, scheme);
        }
    }
}

/// The row of a menu that the keyboard is on is seen by the line at its edge, and its text can still be read.
#[test]
fn the_chosen_row_of_a_menu_is_seen() {
    for (scheme, t) in all() {
        let row = t.menu_fill().blend(t.accent.tint);
        at_least(3.0, contrast(on(t.accent.text, row), plain(row)), "the line of the row", scheme);
        for (limit, front, what) in [(4.5, t.colors.text, "text"), (4.5, t.colors.text_muted, "keys")] {
            at_least(limit, contrast(on(front, row), plain(row)), what, scheme);
        }
    }
}

#[test]
fn text_can_be_read() {
    for (scheme, t) in all() {
        let c = t.colors;
        let is = |limit, front: Hsla, back: Hsla, what: &str| {
            // A tint lies on a card.
            let back = c.surface_1.blend(back);
            at_least(limit, contrast(on(front, back), plain(back)), what, scheme);
        };
        for back in [c.bg, c.surface_1, c.surface_2, c.surface_3] {
            is(7.0, c.text, back, "text");
            is(4.5, c.text_muted, back, "muted text");
            is(4.5, c.text_subtle, back, "subtle text");
            is(4.5, t.accent.text, back, "accent text");
            for state in [c.success, c.warning, c.danger, c.info] {
                is(4.5, state, back, "a state");
            }
        }
        is(6.5, c.text_muted, c.surface_1, "muted text on a card");
        is(6.5, c.text_muted, c.surface_2, "muted text on an inset");
        is(7.0, c.text, c.surface_code, "code");
        is(4.5, c.text_muted, c.surface_code, "muted code");
        is(4.5, c.neutral, c.surface_1, "neutral");
        let tints = [
            (c.success, c.success_tint),
            (c.warning, c.warning_tint),
            (c.danger, c.danger_tint),
            (c.info, c.info_tint),
            (c.neutral, c.neutral_tint),
        ];
        for (state, tint) in tints {
            is(4.5, state, tint, "a state on its tint");
        }
        is(4.5, c.on_danger, c.danger_fill, "text on the danger fill");
        is(4.5, t.accent.on_fill, t.accent.fill, "text on the accent");
        is(4.5, t.accent.on_fill, t.accent.fill_hover, "text on the accent under the pointer");
    }
}

#[test]
fn marks_and_edges_are_seen() {
    for (scheme, t) in all() {
        let c = t.colors;
        let is = |limit, front: Hsla, back: Hsla, what: &str| at_least(limit, contrast(on(front, back), plain(back)), what, scheme);
        for back in [c.surface_1, c.surface_2] {
            is(3.0, c.border_control, back, "the edge of a field");
            for color in c.chart() {
                is(3.0, color, back, "a chart colour");
            }
        }
        is(3.0, t.accent.fill, c.surface_1, "the main button");
        for back in [c.bg, c.surface_1, c.surface_2, c.surface_3] {
            is(3.0, t.switch_off(), back, "a switch that is off");
        }
        for (track, what) in [(t.switch_off(), "off"), (t.accent.fill, "on")] {
            is(3.0, t.switch_knob(), track, &format!("the knob of a switch that is {what}"));
        }
        is(3.0, c.chart_neutral_bar, c.surface_1, "a neutral bar");
        for back in [c.surface_1, c.surface_2, c.surface_3] {
            is(3.0, c.meter_neutral, back, "a neutral meter");
        }
        for back in [c.surface_2, c.surface_3] {
            let track = back.blend(c.chart_grid);
            at_least(
                3.0,
                contrast(on(c.meter_neutral, track), plain(track)),
                "a neutral meter on its track",
                scheme,
            );
        }
        is(1.2, c.skeleton_raised, c.surface_2, "a raised placeholder");
        is(1.05, c.skeleton_raised, c.skeleton_raised_shine, "the shine of a placeholder");
    }
}

#[test]
fn a_button_shows_what_it_is() {
    let kinds = [Kind::Main, Kind::Ordinary, Kind::Quiet, Kind::Danger, Kind::Destroy];
    for (scheme, t) in all() {
        let c = t.colors;
        for back in [c.bg, c.surface_1, c.surface_2] {
            // How strong a colour of the button is, seen on its fill, on this surface.
            let on_fill = |face: Face, front: Hsla| {
                let fill = back.blend(face.fill);
                contrast(on(front, fill), plain(fill))
            };
            let fill = |face: Face| contrast(on(face.fill, back), plain(back));
            let ordinary = Face::of(Kind::Ordinary, State::On, &t);
            for kind in kinds {
                let works = Face::of(kind, State::On, &t);
                at_least(4.5, on_fill(works, works.text), &format!("the text of {kind:?}"), scheme);
                // One that is off never stands out more than one that works.
                let off = Face::of(kind, State::Off, &t);
                assert!(fill(off) <= fill(ordinary), "{scheme:?}: the fill of {kind:?} that is off");
                assert!(
                    on_fill(off, off.text) < on_fill(works, works.text),
                    "{scheme:?}: the text of {kind:?} that is off"
                );
            }
            let chosen = Face::of(Kind::Ordinary, State::Chosen, &t);
            at_least(4.5, on_fill(chosen, chosen.text), "the text of the chosen one", scheme);
            at_least(
                3.0,
                contrast(on(chosen.edge, back), plain(back)),
                "the ring of the chosen one",
                scheme,
            );
            at_least(
                3.0,
                contrast(on(chosen.edge, back), plain(back.blend(ordinary.fill))),
                "the ring against the others",
                scheme,
            );
            assert!(chosen.weight > ordinary.weight);
        }
        let off = Face::of(Kind::Main, State::Off, &t);
        for back in [c.surface_1, c.surface_2] {
            at_least(
                3.0,
                contrast(on(off.text, back), plain(back)),
                "the text of a main button that is off",
                scheme,
            );
        }
    }
}

#[test]
fn the_series_of_a_chart_are_told_apart() {
    for (scheme, t) in all() {
        let chart = t.colors.chart();
        let pairs = |upto: usize| (0..upto).flat_map(move |i| (i + 1..upto).map(move |j| (i, j)));
        for (i, j) in pairs(8) {
            at_least(
                20.0,
                distance(plain(chart[i]), plain(chart[j])),
                &format!("series {} and {}", i + 1, j + 1),
                scheme,
            );
        }
        for (name, by) in [("no red", NO_RED), ("no green", NO_GREEN), ("no blue", NO_BLUE)] {
            let apart = |limit, i: usize, j: usize| {
                let what = format!("series {} and {}, {name}", i + 1, j + 1);
                at_least(limit, distance(seen(chart[i], by), seen(chart[j], by)), &what, scheme);
            };
            (0..7).for_each(|i| apart(20.0, i, i + 1));
            // The first five are the ones to use.
            pairs(5).for_each(|(i, j)| apart(14.0, i, j));
            if name != "no blue" {
                // The sixth is a blue like the first.
                (0..8).filter(|i| *i != 5).for_each(|i| apart(20.0, i, 5));
                let (good, bad) = (seen(t.colors.success, by), seen(t.colors.danger, by));
                at_least(10.0, distance(good, bad), &format!("success and danger, {name}"), scheme);
            }
        }
    }
}

/// What is chosen or can be pressed has the accent of the program, so none of the first five lines may look like it.
#[test]
fn the_first_series_are_told_from_the_accent() {
    for (name, accent) in ACCENTS {
        for (scheme, t) in with(accent) {
            for (n, series) in t.colors.chart().iter().take(5).enumerate() {
                let far = distance(plain(*series), plain(t.accent.fill));
                // The fifth line is an orange too. In a light window only its place tells it from an orange accent.
                let limit = if (name, n, scheme.0) == ("orange", 4, Scheme::Light) {
                    7.0
                } else {
                    15.0
                };
                at_least(limit, far, &format!("series {} and the accent {name}", n + 1), scheme);
            }
        }
    }
}

/// A program chooses one of these, and nothing in the kit may be lost with it.
#[test]
fn every_accent_can_be_read_and_seen() {
    for (name, accent) in ACCENTS {
        for (scheme, t) in with(accent) {
            let (c, a) = (t.colors, t.accent);
            let is = |limit, front: Hsla, back: Hsla, what: &str| {
                at_least(limit, contrast(on(front, back), plain(back)), &format!("{name}, {what}"), scheme);
            };
            // The text's colour is also that of the ring round what has the keyboard.
            for back in [c.bg, c.surface_1, c.surface_2, c.surface_3] {
                is(4.5, a.text, back, "text");
                is(3.0, a.control, back, "a switch that is on");
            }
            is(4.5, a.on_fill, a.fill, "text on the main button");
            is(4.5, a.on_fill, a.fill_hover, "text on the main button under the pointer");
            is(3.0, a.fill, c.surface_1, "the main button");
            is(4.5, a.on_control, a.control, "the mark of a ticked box");
            is(3.0, t.switch_knob(), a.control, "the knob of a switch that is on");
            for back in [c.surface_1, c.surface_2, t.menu_fill()] {
                let row = back.blend(a.tint);
                is(4.5, c.text, row, "text of a chosen row");
                is(4.5, c.text_muted, row, "quiet text of a chosen row");
                is(3.0, a.text, row, "the line of a chosen row");
            }
        }
    }
}

/// The hue of a colour in degrees.
fn hue(color: Hsla) -> f32 {
    color.h * 360.0
}

#[test]
fn an_accent_is_not_taken_for_a_state_or_another_accent() {
    let dark = |accent: Accent| Theme::of(Look::new(accent));
    for (i, (name, accent)) in ACCENTS.into_iter().enumerate() {
        let t = dark(accent);
        let apart = (hue(t.accent.fill) - hue(t.colors.warning)).rem_euclid(360.0);
        assert!(name == "grey" || apart.min(360.0 - apart) >= 20.0, "{name} looks like a warning");
        for (other, second) in &ACCENTS[..i] {
            let set = (Scheme::Dark, Contrast::Standard);
            let far = distance(plain(t.accent.fill), plain(dark(*second).accent.fill));
            at_least(15.0, far, &format!("{name} and {other}"), set);
        }
        // The last three were chosen by this; for the older ones a state is told by its picture and its word.
        if !["grey", "olive", "plum"].contains(&name) {
            continue;
        }
        for scheme in [Scheme::Dark, Scheme::Light] {
            let of = |accent| {
                Theme::of(Look {
                    scheme,
                    ..Look::new(accent)
                })
            };
            let (t, set) = (of(accent), (scheme, Contrast::Standard));
            let c = t.colors;
            for (state, what) in [
                (c.success, "success"),
                (c.warning, "warning"),
                (c.danger, "danger"),
                (c.info, "info"),
            ] {
                at_least(
                    15.0,
                    looks_apart(plain(t.accent.text), plain(state)),
                    &format!("{name} and {what}"),
                    set,
                );
            }
            for (other, second) in ACCENTS.into_iter().filter(|(other, _)| *other != name) {
                let far = looks_apart(plain(t.accent.text), plain(of(second).accent.text));
                at_least(12.0, far, &format!("{name} and {other} as text"), set);
            }
        }
    }
}

#[test]
fn surfaces_lines_and_ends_are_told_apart() {
    for (scheme, t) in all() {
        let c = t.colors;
        for (a, b) in [(c.bg, c.surface_1), (c.surface_1, c.surface_2), (c.surface_1, c.surface_code)] {
            assert_ne!(plain(a), plain(b), "{scheme:?}: two surfaces");
        }
        // The place a tile snaps to.
        for back in [c.bg, c.bg.blend(t.accent.tint)] {
            at_least(
                3.0,
                contrast(plain(t.accent.text), plain(back)),
                "the edge of a tile's new place",
                scheme,
            );
        }
        let chart = c.chart();
        for by in [NO_RED, NO_GREEN, NO_BLUE] {
            at_least(
                30.0,
                distance(seen(chart[0], by), seen(chart[1], by)),
                "the two ends of a scale",
                scheme,
            );
        }
    }
}
