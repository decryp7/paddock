/**
 * The tag of a picture capture (a test that writes review or documentation images into a folder the caller names). The test projects
 * of playwright.config.ts leave it out (`grepInvert`), so a plain run never meets it and it is never a skipped test (C100, ER-33); the
 * `capture` project runs only it (`npm run shots`), and a capture without its folder variable fails with the variable's name.
 */
export const SHOT = '@shot';
