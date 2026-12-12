//! C138 (scrollers our code positions make no scroll moves of their own), ported from the JavaScript host (decision 371): the Rust check
//! against the JavaScript check's answers on fixture trees (the cases of the retired `c138-owned-scroll.test.mjs`) and on this working
//! tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, tree_of};
use paddock_dev::check::c138::{owned_scroll_problems, scroll_writes};

fn component(template: &str, body: &str) -> String {
    format!("@Component({{ selector: 'x-a', template: `{template}` }})\nexport class A {{\n{body}\n}}\n")
}

fn none(_: &str) -> Result<Option<String>, String> {
    Ok(None)
}

fn problems(text: &str) -> usize {
    owned_scroll_problems(text, &none).unwrap().len()
}

fn one(body: &str) -> usize {
    one_in(body, "<div></div>")
}

fn one_in(body: &str, template: &str) -> usize {
    problems(&component(template, body))
}

#[test]
fn c138_good_markers_a_template_url_a_reasoned_waiver_reads_and_specs_are_ignored() {
    let files = [
        ("apps/one/app/src/app/log.ts", component("<div #log pdOwnedScroll></div>", "  end(el: HTMLElement) { el.scrollTop = el.scrollHeight; }")),
        ("apps/one/app/src/app/cls.ts", component("<div class=\"list pd-owned-scroll\"></div>", "  f(el: HTMLElement) { el.scrollBy(0, 4); }")),
        (
            "apps/one/app/src/app/cdk.ts",
            component("<cdk-virtual-scroll-viewport itemSize=\"20\"></cdk-virtual-scroll-viewport>", "  f() { this.v.scrollToOffset(0); }"),
        ),
        (
            "apps/one/app/src/app/page.ts",
            "@Component({ selector: 'x-p', templateUrl: './page.html' })\nexport class P { f(el: HTMLElement) { el.scrollLeft = 0; } }\n".to_string(),
        ),
        ("apps/one/app/src/app/page.html", "<div class=\"strip\" pdOwnedScroll></div>\n".to_string()),
        (
            "apps/one/app/src/app/styled.ts",
            "@Component({ selector: 'x-s', template: '<div></div>', styleUrl: '../styles/s.scss' })\nexport class S { f(el: HTMLElement) { el.scrollTop += 2; } }\n"
                .to_string(),
        ),
        ("apps/one/app/src/styles/s.scss", ".box { @include base.owned-scroll; }\n".to_string()),
        (
            "apps/one/app/src/app/helper.ts",
            "export function nudge(el: HTMLElement) {\n  // conformance: owned-scroll — the caller owns the scroller and reads it back at once\n  el.scrollTop = el.scrollTop + 1;\n}\n"
                .to_string(),
        ),
        ("apps/one/app/src/app/read.ts", component("<div></div>", "  f(el: HTMLElement) { return el.scrollTop === 0 || el.scrollLeft !== 3; }")),
        ("apps/one/app/src/app/page-scroll.ts", component("<div></div>", "  f() { window.scrollTo(0, 0); document.scrollingElement; }")),
        ("apps/one/app/src/app/log.spec.ts", component("<div></div>", "  f(el: HTMLElement) { el.scrollTop = 9; }")),
        ("apps/one/app/e2e/x.ts", "export const f = (el: HTMLElement) => { el.scrollTop = 9; };\n".to_string()),
        ("ui/projects/paddock-e2e/src/grid.ts", "export const f = (el: HTMLElement) => { el.scrollTop = 9; };\n".to_string()),
        ("apps/one/app/src/app/commented.ts", component("<div></div>", "  // el.scrollTop = 3 was the old way\n  f() {}")),
    ];
    let refs: Vec<(&str, &str)> = files.iter().map(|(p, t)| (*p, t.as_str())).collect();
    hold("c138-good", "C138", tree_of(&refs).path());
}

#[test]
fn c138_lists_every_reasoned_waiver_in_one_warning_and_a_site_without_a_reason_is_not_in_it() {
    let waive = |n: u32| {
        format!(
            "export function f{n}(el: HTMLElement) {{\n  // conformance: owned-scroll — the caller owns this scroller\n  el.scrollTop = {n};\n}}\n"
        )
    };
    let (one, two) = (format!("{}{}", waive(1), waive(2)), waive(3));
    let d = tree_of(&[
        ("ui/projects/lib/a/src/one.ts", &one),
        ("ui/projects/lib/a/src/two.ts", &two),
        (
            "ui/projects/lib/a/src/bare.ts",
            "export function g(el: HTMLElement) {\n  el.scrollTop = 1; // conformance: owned-scroll\n}\n",
        ),
    ]);
    hold("c138-waivers", "C138", d.path());
}

#[test]
fn c138_bad_each_write_shape_in_a_component_without_the_style_is_an_error_on_its_line() {
    let body = [
        "  a(el: HTMLElement) { el.scrollTop = 1; }",
        "  b(el: HTMLElement) { el.scrollLeft -= 1; }",
        "  c(el: HTMLElement) { el.scrollTo({ top: 0 }); }",
        "  d(el: HTMLElement) { this.box().nativeElement.scrollBy(0, 1); }",
        "  e() { this.viewport.scrollToIndex(4); }",
        "  f(el: HTMLElement) { Object.assign(el, { scrollTop: 5 }); }",
    ]
    .join("\n");
    let t = component("<div class=\"viewport\"></div>", &body);
    hold("c138-shapes", "C138", tree_of(&[("apps/one/app/src/app/grid.ts", &t)]).path());
}

#[test]
fn c138_bad_a_helper_outside_a_component_needs_a_waiver_and_a_waiver_needs_a_reason() {
    let d = tree_of(&[
        (
            "ui/projects/lib/widgets/src/gesture.ts",
            "export function nudge(el: HTMLElement) {\n  el.scrollTop = 1;\n}\n",
        ),
        (
            "ui/projects/lib/widgets/src/bare.ts",
            "export function nudge(el: HTMLElement) {\n  el.scrollTop = 1; // conformance: owned-scroll\n}\n",
        ),
    ]);
    hold("c138-helper", "C138", d.path());
}

#[test]
fn c138_the_marker_is_looked_up_in_the_template_url_the_component_names() {
    let d = tree_of(&[
        (
            "apps/one/app/src/app/page.ts",
            "@Component({ selector: 'x-p', templateUrl: './page.html' })\nexport class P { f(el: HTMLElement) { el.scrollLeft = 0; } }\n",
        ),
        ("apps/one/app/src/app/page.html", "<div class=\"strip\"></div>\n"),
        ("apps/one/app/src/app/other.html", "<div pdOwnedScroll></div>\n"),
    ]);
    hold("c138-template-url", "C138", d.path());
}

#[test]
fn c138_a_read_is_not_a_write() {
    assert_eq!(scroll_writes("el.scrollTop = 1;\nconst x = el.scrollTop;\n").len(), 1);
    assert_eq!(one("  f(el: HTMLElement) { el.scrollTop = 1; }"), 1);
}

#[test]
fn c138_precision_receivers_bracket_and_logical_assignments_multi_line_assigns_comments_and_strings() {
    assert_eq!(one("  f(el?: HTMLElement) { el?.scrollTo(0, 0); }"), 1, "optional call");
    assert_eq!(one("  f(el: Element) { (el as HTMLElement).scrollTo(0, 0); }"), 1, "cast receiver");
    assert_eq!(one("  f(els: HTMLElement[]) { els[0].scrollTo(0, 0); }"), 1, "indexed receiver");
    assert_eq!(one("  f(el: HTMLElement) { el['scrollTop'] = 3; }"), 1, "bracket write");
    assert_eq!(one("  f(el: HTMLElement) { el.scrollTop ||= 3; }"), 1, "logical assignment");
    assert_eq!(one("  f(el: HTMLElement) { el.scrollLeft ??= 3; }"), 1, "nullish assignment");
    assert_eq!(
        one("  f(el: HTMLElement) { Object.assign(el, {\n    scrollTop: 5,\n  }); }"),
        1,
        "multi-line Object.assign"
    );
    // A marker in a comment is no marker; a `//` inside a string is no comment.
    assert_eq!(
        one("  // TODO: add pdOwnedScroll\n  f(el: HTMLElement) { el.scrollTop = 3; }"),
        1,
        "marker in a TS comment"
    );
    assert_eq!(
        one_in("  f(el: HTMLElement) { el.scrollTop = 3; }", "<!-- pdOwnedScroll --><div></div>"),
        1,
        "marker in an HTML comment"
    );
    assert_eq!(
        one("  f(el: HTMLElement) { const u = 'a//b'; el.scrollTop = 3; }"),
        1,
        "write after a string with //"
    );
    // Not writes: reads and the page.
    assert_eq!(
        one("  f(el: HTMLElement) { return el.scrollTop >= 3 && el.scrollLeft == 0; }"),
        0,
        "comparisons"
    );
    assert_eq!(
        one("  f() { window.scrollTo(0, 0); globalThis.scrollBy(0, 1); document.scrollingElement; }"),
        0,
        "the page"
    );
    assert_eq!(
        one("  f() { const g = (el) => el.scrollTop => 1; }"),
        0,
        "an arrow is no assignment"
    );
    // Accepted gaps, documented in the header and the README: scrollIntoView, Renderer2.setProperty, per file not per element.
    assert_eq!(
        one("  f(el: HTMLElement) { el.scrollIntoView({ block: 'nearest' }); }"),
        0,
        "scrollIntoView (gap)"
    );
    assert_eq!(
        one("  f(el: HTMLElement) { this.r.setProperty(el, 'scrollTop', 3); }"),
        0,
        "setProperty (gap)"
    );
    assert_eq!(
        one_in(
            "  f(el: HTMLElement) { el.scrollTop = 3; }",
            "<div pdOwnedScroll></div><div #b></div>"
        ),
        0,
        "per file (gap)"
    );
    // Outside a component, every write needs a waiver.
    assert_eq!(
        problems("@Directive({ selector: '[x]' })\nexport class D { f() { this.el.nativeElement.scrollTop = 3; } }\n"),
        1,
        "directive host"
    );
    assert_eq!(
        problems("@Injectable()\nexport class S { pin(el: HTMLElement) { el.scrollTop = el.scrollHeight; } }\n"),
        1,
        "service"
    );
}

#[test]
fn live_c138_tree_run_is_sound() {
    live_tree_sound("C138");
}

/// ER-33: a template the component names that exists but cannot be read. The JavaScript check read it as empty (no marker, an error);
/// the port reports "not measured".
#[cfg(unix)]
#[test]
fn c138_an_unreadable_template_is_not_measured_where_the_javascript_read_it_as_empty() {
    crate::ported::blind(
        "c138-blind-template",
        "C138",
        &[
            (
                "apps/one/app/src/app/page.ts",
                "@Component({ selector: 'x-p', templateUrl: './page.html' })\nexport class P { f(el: HTMLElement) { el.scrollLeft = 0; } }\n",
            ),
            ("apps/one/app/src/app/page.html", "<div pdOwnedScroll></div>\n"),
        ],
        "apps/one/app/src/app/page.html",
        "JS: ctx.read is null, read as '', no marker: an error",
    );
}
