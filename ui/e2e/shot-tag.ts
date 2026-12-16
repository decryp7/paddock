/**
 * The tag of a picture capture (a test that writes review images into a folder the caller names). The `gallery` project of
 * playwright.config.ts leaves it out (`grepInvert`), so a plain run never meets it and it is never a skipped test (C100, ER-33); the
 * `capture` project runs only it (`SCREENSHOTS=1 npx playwright test --project=capture`), and a capture without its folder variable
 * fails with the variable's name.
 */
export const SHOT = '@shot';
