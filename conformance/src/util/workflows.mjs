// A small, dependency-free reader for the parts of Gitea/GitHub workflow files the checks need: jobs (with `needs`) and
// steps (with `env`, `run`, `uses`). It is line based on purpose; it reads the indentation, not the full YAML grammar.

const indentOf = (l) => l.length - l.trimStart().length;
const isBlank = (l) => l.trim() === '' || l.trim().startsWith('#');

/** Lines of the block that starts after line index `i` and is indented deeper than `base` (blank and comment lines kept). */
function blockAfter(lines, i, base) {
  const out = [];
  for (let j = i + 1; j < lines.length; j++) {
    if (!isBlank(lines[j]) && indentOf(lines[j]) <= base) break;
    out.push(j);
  }
  return out;
}

/** Jobs of a workflow: [{ id, line, needs: string[], text, startLine }] */
export function parseJobs(text) {
  const lines = text.split('\n');
  const at = lines.findIndex((l) => /^jobs:\s*$/.test(l));
  if (at < 0) return [];
  const body = blockAfter(lines, at, 0);
  const first = body.find((j) => !isBlank(lines[j]));
  if (first === undefined) return [];
  const base = indentOf(lines[first]);
  const heads = body.filter((j) => !isBlank(lines[j]) && indentOf(lines[j]) === base && /^\s*[\w.-]+:\s*$/.test(lines[j]));
  return heads.map((h, n) => {
    const end = n + 1 < heads.length ? heads[n + 1] : body[body.length - 1] + 1;
    const jobLines = lines.slice(h, end);
    const id = lines[h].trim().replace(/:$/, '');
    return { id, line: h + 1, needs: parseNeeds(jobLines, base), text: jobLines.join('\n') };
  });
}

function parseNeeds(jobLines, base) {
  for (let i = 0; i < jobLines.length; i++) {
    const m = /^(\s*)needs:\s*(.*)$/.exec(jobLines[i]);
    if (!m || m[1].length !== base + 2) continue;
    const rest = m[2].replace(/#.*$/, '').trim();
    if (rest.startsWith('[')) return rest.replace(/^\[|\]$/g, '').split(',').map((s) => s.trim()).filter(Boolean);
    if (rest) return [rest];
    const out = [];
    for (let j = i + 1; j < jobLines.length && /^\s*-\s/.test(jobLines[j]); j++) out.push(jobLines[j].replace(/^\s*-\s*/, '').replace(/#.*$/, '').trim());
    return out;
  }
  return [];
}

/** Steps of a workflow: [{ job, name, line, text, run, uses, env: Record<string, string> }] (env of the step only). */
export function parseSteps(text) {
  const lines = text.split('\n');
  const out = [];
  for (let i = 0; i < lines.length; i++) {
    if (!/^\s*steps:\s*$/.test(lines[i])) continue;
    const body = blockAfter(lines, i, indentOf(lines[i]));
    const first = body.find((j) => !isBlank(lines[j]));
    if (first === undefined) continue;
    const base = indentOf(lines[first]);
    const heads = body.filter((j) => indentOf(lines[j]) === base && /^\s*-\s/.test(lines[j]));
    heads.forEach((h, n) => {
      const end = n + 1 < heads.length ? heads[n + 1] : body[body.length - 1] + 1;
      const stepLines = lines.slice(h, end);
      out.push(describeStep(stepLines, h + 1));
    });
  }
  return out;
}

function describeStep(stepLines, line) {
  // Treat the "- " marker as indentation so every key of the step sits at the same column.
  const norm = stepLines.map((l, i) => (i === 0 ? l.replace(/^(\s*)-\s/, '$1  ') : l));
  const base = indentOf(norm[0]);
  const text = norm.join('\n');
  const key = (k) => {
    const re = new RegExp(`^\\s{${base}}${k}:\\s*(.*)$`);
    for (let i = 0; i < norm.length; i++) {
      const m = re.exec(norm[i]);
      if (!m) continue;
      const v = m[1].trim();
      if (/^[|>][+-]?$/.test(v)) {
        const block = [];
        for (let j = i + 1; j < norm.length && (isBlank(norm[j]) || indentOf(norm[j]) > base); j++) block.push(norm[j].trim());
        return block.join('\n');
      }
      return v;
    }
    return null;
  };
  const env = {};
  const e = norm.findIndex((l) => new RegExp(`^\\s{${base}}env:\\s*$`).test(l));
  if (e >= 0) {
    for (let j = e + 1; j < norm.length && (isBlank(norm[j]) || indentOf(norm[j]) > base); j++) {
      const m = /^\s*([A-Za-z_][\w]*):\s*(.*)$/.exec(norm[j]);
      if (m) env[m[1]] = m[2];
    }
  }
  return { name: key('name'), line, text, run: key('run'), uses: key('uses'), env };
}

// ---- a workflow as data ----
// A small YAML subset (block maps and lists, flow lists and maps, quoted and plain scalars, `|` and `>` block scalars, comments), because the
// scripts that run before any `npm ci` have no YAML package. Anchors, aliases, merge keys and anything else it does not know throw, so a file is
// never read wrongly. conformance/test/ci-actions.test.mjs holds it equal to the `yaml` package on every workflow.

const noText = (t) => t === '' || t.startsWith('#');
const KEY = /^(?:"[^"]*"|'[^']*'|[^\s"'#[{\-][^:]*?|-[^\s:][^:]*?):(?:\s|$)/;

/** Cuts a trailing ` # comment` that is outside quotes. */
function uncomment(s) {
  let q = null;
  for (let i = 0; i < s.length; i++) {
    const c = s[i];
    if (q) { if (c === q) q = null; } else if (c === '"' || c === "'") q = c;
    else if (c === '#' && (i === 0 || /\s/.test(s[i - 1]))) return s.slice(0, i).trimEnd();
  }
  return s;
}

/** Splits at top-level commas of a flow collection body. */
function splitFlow(body) {
  const out = []; let depth = 0, q = null, cur = '';
  for (const c of body) {
    if (q) { cur += c; if (c === q) q = null; continue; }
    if (c === '"' || c === "'") { q = c; cur += c; continue; }
    if ('[{'.includes(c)) depth++;
    if (']}'.includes(c)) depth--;
    if (c === ',' && depth === 0) { out.push(cur); cur = ''; } else cur += c;
  }
  if (cur.trim()) out.push(cur);
  return out;
}

function scalar(raw) {
  const s = uncomment(raw.trim());
  if (/^[&*]\w/.test(s) || s.startsWith('<<')) throw new Error(`YAML anchors, aliases and merge keys are not read: ${s}`);
  if (s.startsWith('"')) return JSON.parse(s);
  if (s.startsWith("'")) return s.slice(1, -1).replace(/''/g, "'");
  if (s.startsWith('[')) return splitFlow(s.slice(1, -1)).map(scalar);
  if (s.startsWith('{')) {
    return Object.fromEntries(splitFlow(s.slice(1, -1)).map((kv) => {
      const at = kv.indexOf(':');
      return [scalar(kv.slice(0, at)), scalar(kv.slice(at + 1))];
    }));
  }
  if (s === 'true') return true;
  if (s === 'false') return false;
  if (s === 'null' || s === '~' || s === '') return null;
  if (/^-?\d+(\.\d+)?$/.test(s)) return Number(s);
  return s;
}

/** The YAML subset above as plain objects, arrays and scalars. */
export function parseYaml(text) {
  const lines = text.replace(/\r\n/g, '\n').split('\n').map((s) => ({ s, indent: s.length - s.trimStart().length, t: s.trim() }));
  let p = 0;
  const skip = () => { while (p < lines.length && noText(lines[p].t)) p++; };
  const isItem = (l) => l && (l.t === '-' || l.t.startsWith('- '));

  function node(min) {
    skip();
    const L = lines[p];
    if (!L || L.indent < min) return null;
    if (isItem(L)) return seq(L.indent);
    if (KEY.test(L.t)) return map(L.indent);
    p++;
    return scalar(L.t);
  }
  function seq(ind) {
    const out = [];
    for (;;) {
      skip();
      const L = lines[p];
      if (!isItem(L) || L.indent !== ind) break;
      const rest = L.t.slice(1).trimStart();
      if (!rest) { p++; out.push(node(ind + 1)); continue; }
      // The item's own text is a node at the column after "- ".
      const col = ind + (L.t.length - rest.length);
      lines[p] = { s: ' '.repeat(col) + rest, indent: col, t: rest };
      out.push(node(col));
    }
    return out;
  }
  function map(ind) {
    const out = {};
    for (;;) {
      skip();
      const L = lines[p];
      if (!L || L.indent !== ind || isItem(L) || !KEY.test(L.t)) break;
      const m = /^("[^"]*"|'[^']*'|.*?):(?:\s+(.*))?$/.exec(L.t);
      const key = scalar(m[1]);
      const rest = (m[2] ?? '').trim();
      p++;
      if (/^[|>][+-]?\d*(\s+#.*)?$/.test(rest)) { out[key] = blockScalar(ind, rest[0] === '>'); continue; }
      if (rest && !rest.startsWith('#')) { out[key] = scalar(rest); continue; }
      skip();
      const next = lines[p];
      out[key] = next && (next.indent > ind || (next.indent === ind && isItem(next))) ? node(next.indent) : null;
    }
    return out;
  }
  function blockScalar(ind, fold) {
    const body = [];
    while (p < lines.length && (lines[p].t === '' || lines[p].indent > ind)) body.push(lines[p++]);
    while (body.length && body[body.length - 1].t === '') body.pop();
    const base = Math.min(...body.filter((l) => l.t).map((l) => l.indent), Infinity);
    const rows = body.map((l) => l.s.slice(Math.min(base, l.indent)));
    return (fold ? rows.join(' ') : rows.join('\n')) + '\n';
  }
  const root = node(0);
  skip();
  if (p < lines.length) throw new Error(`YAML not read from line ${p + 1}: ${lines[p].t}`);
  return root;
}
