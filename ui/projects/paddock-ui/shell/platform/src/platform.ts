/**
 * The operating system of this window: the one place in the app that decides "is this a Mac" (and Windows). Pure; no Angular, no
 * `$localize`, no other shell entry, so an app that needs only the answer (Debrief's key hints, a demo's traffic lights) does not
 * pull the menu or the startup code and their messages into its bundle (docs/lessons.md 2026-11-30, ER-21, ER-22).
 */

/** `mac`: `Mod` is Cmd; `other`: `Mod` is Ctrl (Windows, Linux). */
export type KeyPlatform = 'mac' | 'other';

/** The operating system of this browser, for key hints and menu wording: macOS and iOS, Windows, or any other. */
export type MenuOs = 'mac' | 'windows' | 'other';

/** The browser fields `currentOs` reads. */
type Nav = { readonly platform?: string; readonly userAgent?: string } | undefined;
/** The document field `currentOs` reads. */
type Doc = { readonly documentElement?: { readonly dataset?: DOMStringMap } } | undefined;

/**
 * The operating system of this window (the one place that reads the user agent): the shell's `data-platform` on `<html>` when it
 * is set (by Rust before the page boots, or by an app's browser mock for another OS), else the user agent.
 */
export function currentOs(nav: Nav = globalThis.navigator, doc: Doc = globalThis.document): MenuOs {
  const set = doc?.documentElement?.dataset?.['platform'];
  if (set === 'macos') return 'mac';
  if (set === 'windows') return 'windows';
  if (set === 'linux') return 'other';
  const p = `${nav?.platform ?? ''} ${nav?.userAgent ?? ''}`;
  if (/Mac|iPhone|iPad/.test(p)) return 'mac';
  return /Win/i.test(p) ? 'windows' : 'other';
}

/** The key platform of this window (Cmd on macOS and iOS), from `currentOs`. */
export function currentPlatform(nav: Nav = globalThis.navigator, doc: Doc = globalThis.document): KeyPlatform {
  return currentOs(nav, doc) === 'mac' ? 'mac' : 'other';
}
