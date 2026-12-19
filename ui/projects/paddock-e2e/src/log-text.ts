/*
 * What a page's or a browser's text may look like in a job log (failure-log.ts, failure-context-reporter.ts): one line, bounded, with no
 * query or fragment of an address and nothing a person typed.
 */

/** The most characters of one line of page or browser text. */
export const LINE_TEXT = 300;

/** Escape sequences; C0 and C1 control characters, line and paragraph separators, and the marks that reorder text on screen. */
// eslint-disable-next-line no-control-regex -- control characters are what is removed
const ESCAPES = /(?:\u001b\[|\u009b)[0-9;]*[A-Za-z]/g;
// eslint-disable-next-line no-control-regex -- control characters are what is removed
const CONTROLS = /[\u0000-\u0008\u000a-\u001f\u007f-\u009f\u061c\u200e\u200f\u2028-\u202e\u2066-\u2069]+/g;

/** The text on one line that shows as it reads: it can neither start a line of its own in the log nor hide or reorder a part of it. */
export function oneLine(text: string): string {
  return text.replace(ESCAPES, '').replace(CONTROLS, ' ');
}

/** The text without what may hold a secret: every `?` and `#` is cut up to the next white space or double quote, whatever the address before it looks like, and so is a user name. */
export function withoutQueries(text: string): string {
  return text.replace(/(\/\/)[^\s/?#"]*@/g, '$1').replace(/([?#])[^\s"]+/g, '$1(removed)');
}

/** An address as scheme, host and path. One without a host or a file (`data:`, `blob:`) is its scheme only: the rest is content. */
export function addressOf(url: string): string {
  let u: URL;
  try {
    u = new URL(url);
  } catch {
    return '(an address that cannot be read)';
  }
  return u.host || u.protocol === 'file:' ? `${u.protocol}//${u.host}${u.pathname}` : `${u.protocol}(removed)`;
}

/** At most {@link LINE_TEXT} characters, saying when it was cut. */
export function bounded(text: string): string {
  return text.length > LINE_TEXT ? `${text.slice(0, LINE_TEXT)}… (cut)` : text;
}

const VALUE = '(value removed)';
/** A snapshot line of a field a person types into: the indentation, the role, and the rest of the line. */
const FIELD = /^(\s*)- '?(textbox|searchbox|combobox|spinbutton)\b(.*)$/;
/** The rest of such a line: the name and the states, then the value, when there is one. */
const KEY = /^((?: "(?:[^"\\]|\\.)*")?(?: \[[^\]]*\])*)'?(?:(:)(?: .*)?)?$/;

/**
 * The lines of an accessibility snapshot without the values of its text fields (Playwright prints a password box's too). What a combobox
 * offers stays; a field line whose name and value cannot be told apart is dropped whole.
 */
export function withoutTypedValues(lines: readonly string[]): string[] {
  let field: { readonly depth: number; readonly role: string } | undefined;
  const out: string[] = [];
  for (const line of lines) {
    const depth = line.search(/\S|$/);
    if (field && depth <= field.depth) field = undefined;
    const at = field ? null : FIELD.exec(line);
    if (at) {
      const [, indent, role, rest] = at as unknown as [string, string, string, string];
      field = { depth, role };
      const key = KEY.exec(rest);
      const nested = rest.endsWith(':');
      out.push(`${indent}- ${role}${key ? `${key[1]}${key[2] ? (nested ? ':' : `: ${VALUE}`) : ''}` : ` ${VALUE}`}`);
      continue;
    }
    const kept = !field || /^\s*- \/placeholder:/.test(line) || (field.role === 'combobox' && !/^\s*- text:/.test(line));
    out.push(kept ? line : `${line.slice(0, depth)}- ${VALUE}`);
  }
  return out;
}
