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
const KEY = /^((?: "(?:[^"\\]|\\.)*")?(?: \[[^\]]*\])*)'?(?:(:)(?: (.*))?)?$/;
/** The shortest typed value cut from the names of other elements: a shorter one is part of ordinary words. */
export const NAMED_VALUE = 4;

/**
 * The lines of an accessibility snapshot without the values of its text fields (Playwright prints a password box's too). What a combobox
 * offers stays; a field line whose name and value cannot be told apart is dropped whole. Playwright builds the name of a row, a cell or a label
 * from the fields in it, so a removed value of {@link NAMED_VALUE} characters or more is cut from every quoted name of the snapshot too.
 */
export function withoutTypedValues(lines: readonly string[]): string[] {
  let field: { readonly depth: number; readonly role: string } | undefined;
  const out: string[] = [];
  const values = new Set<string>();
  for (const line of lines) {
    const depth = line.search(/\S|$/);
    if (field && depth <= field.depth) field = undefined;
    const at = field ? null : FIELD.exec(line);
    if (at) {
      const [, indent, role, rest] = at as unknown as [string, string, string, string];
      field = { depth, role };
      const key = KEY.exec(rest);
      const nested = rest.endsWith(':');
      if (key?.[3]) values.add(scalar(key[3]));
      out.push(`${indent}- ${role}${key ? `${key[1]}${key[2] ? (nested ? ':' : `: ${VALUE}`) : ''}` : ` ${VALUE}`}`);
      continue;
    }
    const kept = !field || /^\s*- \/placeholder:/.test(line) || (field.role === 'combobox' && !/^\s*- text:/.test(line));
    const inner = kept ? undefined : /^\s*- .*?: (.+)$/.exec(line)?.[1];
    if (inner) values.add(scalar(inner));
    out.push(kept ? line : `${line.slice(0, depth)}- ${VALUE}`);
  }
  return out.map((line) => withoutValues(line, values));
}

/** The text of a YAML value as Playwright writes it: plain, or in double quotes with escapes. */
function scalar(written: string): string {
  if (!/^".*"$/.test(written)) return written;
  try {
    return JSON.parse(written.replace(/\\x([0-9a-f]{2})/gi, '\\u00$1')) as string;
  } catch {
    return written.slice(1, -1);
  }
}

/** `line` with each of `values` cut from its quoted names, where Playwright writes it with white space joined, escaped, and `'` doubled in a quoted key. */
function withoutValues(line: string, values: ReadonlySet<string>): string {
  const forms = [...values]
    .flatMap((v) => [v, v.replace(/\s+/g, ' ').trim()])
    .filter((v) => v.length >= NAMED_VALUE)
    .map((v) => JSON.stringify(v).slice(1, -1))
    .flatMap((v) => [v, v.replaceAll("'", "''")])
    .sort((a, b) => b.length - a.length);
  if (forms.length === 0) return line;
  return line.replace(/"(?:[^"\\]|\\.)*"/g, (name) => `"${forms.reduce((text, v) => text.replaceAll(v, VALUE), name.slice(1, -1))}"`);
}
