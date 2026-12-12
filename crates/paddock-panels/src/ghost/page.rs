//! The drag ghost's static page: three files the app serves from its public folder (next to `index.html`) under the
//! names [`HTML_NAME`], [`CSS_NAME`] and [`JS_NAME`], beside a fourth the app builds itself, [`FONTS_NAME`]: the family's
//! `fonts.css` of @decryp7/paddock-ui built as a style bundle that is not injected (Angular `"bundleName": "paddock-fonts",
//! "inject": false`), which defines `--pd-font-sans` and its faces. Without it the page draws in a generic sans-serif. Copy the
//! three in the app's build (or write them at start-up); the page has no commands and no capabilities, takes its content through `window.paddockGhost({ title, icon, snapshot, dark })`
//! and only ever sets text, an SVG path's `d` and a PNG data URL, never markup.

/// The page.
pub const HTML: &str = include_str!("../../assets/drag-ghost.html");
/// Its style.
pub const CSS: &str = include_str!("../../assets/drag-ghost.css");
/// Its script.
pub const JS: &str = include_str!("../../assets/drag-ghost.js");
/// The file names the page expects.
pub const HTML_NAME: &str = "drag-ghost.html";
pub const CSS_NAME: &str = "drag-ghost.css";
pub const JS_NAME: &str = "drag-ghost.js";
/// The family's fonts sheet the page links, built by the app (see the module doc).
pub const FONTS_NAME: &str = "paddock-fonts.css";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_links_its_files_and_runs_no_inline_code() {
        assert!(
            HTML.contains(&format!("href=\"{CSS_NAME}\""))
                && HTML.contains(&format!("src=\"{JS_NAME}\""))
                && HTML.contains(&format!("href=\"{FONTS_NAME}\""))
        );
        assert!(!HTML.contains("<script>") && !HTML.contains("style=\"") && !HTML.contains("http"));
        assert_eq!(super::super::GHOST_PAGE, HTML_NAME);
    }

    #[test]
    fn the_script_offers_the_function_the_shell_calls_and_never_parses_markup() {
        assert!(JS.contains("window.paddockGhost = function"));
        assert!(!JS.contains("innerHTML") && !JS.contains("eval(") && !JS.contains("debrief"));
        assert!(!HTML.contains("debrief") && !HTML.to_lowercase().contains("debrief"));
        assert!(!CSS.contains("http"));
        // The family font with a generic fallback, for an app that serves the page without its fonts sheet (round 13 P3-2).
        assert!(CSS.contains("var(--pd-font-sans, sans-serif)"));
    }
}
