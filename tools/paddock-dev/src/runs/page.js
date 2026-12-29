// The page is whole without this script. It shows the times by the reader's clock, and puts a line of tools above the timeline: find, which
// jobs to show, and zoom. Texts go in as text only, never as markup.
(() => {
  'use strict';
  const all = (of, what) => [...of.querySelectorAll(what)];
  const make = (tag, look, text = '') => {
    const e = document.createElement(tag);
    e.className = look;
    e.textContent = text;
    return e;
  };

  // One distance from UTC for the whole page, the one at its first time, so that no hour stands on it twice.
  const times = all(document, 'time').map((e) => [e, Date.parse(e.dateTime)]).filter(([, at]) => !Number.isNaN(at));
  const ahead = times.length ? -new Date(times[0][1]).getTimezoneOffset() : 0;
  const clock = (at) => new Date(at + ahead * 60000).toISOString();
  for (const [e, at] of times) {
    const day = e.textContent.includes('-');
    e.textContent = day ? clock(at).slice(0, 10) : clock(at).slice(11, 11 + e.textContent.length);
  }
  const far = Math.abs(ahead);
  const rest = far % 60 ? `:${String(far % 60).padStart(2, '0')}` : '';
  const zone = far ? `UTC${ahead < 0 ? '-' : '+'}${Math.floor(far / 60)}${rest}` : 'UTC';
  for (const e of all(document, '.zone')) e.textContent = zone;

  const chart = document.querySelector('.chart');
  if (!chart) return;
  const tools = make('div', 'tools');
  const button = (into, text, name, press) => {
    const b = make('button', '', text);
    b.type = 'button';
    if (name) {
      b.title = name;
      b.setAttribute('aria-label', name);
    }
    b.addEventListener('click', press);
    into.append(b);
    return b;
  };

  // What to show. A row is a job, or a step of the landing.
  const text = (e) => e.querySelector('.x').textContent.toLowerCase();
  const wrong = (e) => {
    const sign = e.querySelector('.ico');
    return !!sign && !['c-passed', 'c-skipped', 'c-running'].some((c) => sign.classList.contains(c));
  };
  const lanes = all(document, '.chart .lanes');
  const rows = lanes.flatMap((lane) => all(lane, '.row, .step').filter((e) => !e.parentElement.closest('.row'))).map((e) => {
    const steps = all(e, '.step').map((s) => ({ e: s, name: text(s) }));
    return { e, steps, name: text(e), wrong: wrong(e) || steps.some((s) => wrong(s.e)), decided: !!e.querySelector('.no') };
  });
  const folds = lanes.flatMap((lane) => all(lane, ':scope > details:not(.row)'));
  const opened = new Set();
  const open = (fold, wanted) => {
    if (wanted && !fold.open) {
      fold.open = true;
      opened.add(fold);
    } else if (!wanted && opened.delete(fold)) fold.open = false;
  };
  const kinds = [
    ['All', () => true],
    ['Problems', (r) => r.wrong],
    ['Decided the end', (r) => r.decided],
  ];
  let kind = kinds[0];
  const field = make('input', '');
  field.type = 'search';
  field.placeholder = 'Find a job or a step';
  field.setAttribute('aria-label', field.placeholder);
  const said = make('span', 'mut');
  said.setAttribute('role', 'status');
  const choose = make('div', 'seg');
  const show = () => {
    const wanted = field.value.trim().toLowerCase();
    const some = wanted !== '' || kind !== kinds[0];
    for (const r of rows) {
      const inside = wanted && !r.name.includes(wanted) ? r.steps.filter((s) => s.name.includes(wanted)) : null;
      r.e.hidden = !kind[1](r) || (inside !== null && !inside.length);
      for (const s of r.steps) s.e.hidden = inside !== null && !inside.includes(s);
      if (r.steps.length) open(r.e, inside !== null && inside.length > 0);
    }
    for (const f of folds) {
      const found = all(f, '.step').some((s) => !s.hidden);
      f.hidden = !found;
      open(f, some && found);
    }
    for (const lane of lanes) lane.hidden = some && !rows.some((r) => !r.e.hidden && lane.contains(r.e));
    const left = rows.filter((r) => !r.e.hidden).length;
    const where = kind === kinds[0] ? 'job or step' : `row under "${kind[0]}"`;
    said.textContent = !some ? '' : left ? `${left} of ${rows.length} rows` : `No ${where} has this in its name.`;
    for (const [n, b] of [...choose.children].entries()) b.setAttribute('aria-pressed', kinds[n] === kind);
  };
  for (const k of kinds) {
    const fits = rows.filter(k[1]).length;
    button(choose, k === kinds[0] ? k[0] : `${k[0]} ${fits}`, '', () => {
      kind = k;
      show();
    }).disabled = !fits;
  }
  field.addEventListener('input', show);
  tools.append(field, choose, said);

  // Zoom: the part of the time that is shown, from `at` on and `wide` long, both as parts of the whole.
  const axis = chart.querySelector('.axis');
  const [from, to] = axis.dataset.of.split(' ').map(Number);
  const long = to - from;
  const marks = axis.querySelector('.lay');
  const whole = [...marks.childNodes];
  const bars = all(chart, '.trk .bar').map((e) => ({ e, left: parseFloat(e.style.left), width: parseFloat(e.style.width) }));
  const least = Math.min(1, 10000 / long);
  const every = [2, 5, 10, 30, 60, 120, 300, 600, 1800, 3600, 7200, 21600, 86400].map((s) => s * 1000);
  let at = 0;
  let wide = 1;
  const percent = (part) => `${part * 100}%`;
  const move = (newAt, newWide) => {
    wide = Math.min(1, Math.max(least, newWide));
    at = Math.min(1 - wide, Math.max(0, newAt));
    chart.classList.toggle('zoomed', wide < 1);
    for (const b of bars) {
      b.e.style.left = `${(b.left - at * 100) / wide}%`;
      b.e.style.width = `${b.width / wide}%`;
    }
    const apart = every.find((e) => (long * wide) / e < 6) || long;
    const first = Math.floor((from + long * at) / apart) + 1;
    const last = Math.ceil((from + long * (at + wide)) / apart) - 1;
    const made = Array.from({ length: Math.max(0, last - first + 1) }, (_, n) => {
      const time = (first + n) * apart;
      const mark = make('i', '', clock(time).slice(11, apart < 60000 ? 19 : 16));
      mark.style.left = percent(((time - from) / long - at) / wide);
      return mark;
    });
    marks.replaceChildren(...(wide < 1 ? made : whole));
    out.disabled = back.disabled = wide === 1;
    into.disabled = wide === least;
    earlier.disabled = at === 0;
    later.disabled = at >= 1 - wide;
  };
  const scale = (by) => move(at + (wide - wide * by) / 2, wide * by);
  const zoom = make('div', 'seg');
  const earlier = button(zoom, '\u2190', 'Earlier', () => move(at - wide / 2, wide));
  const out = button(zoom, '\u2212', 'Zoom out', () => scale(2));
  const into = button(zoom, '+', 'Zoom in', () => scale(0.5));
  const later = button(zoom, '\u2192', 'Later', () => move(at + wide / 2, wide));
  const back = button(zoom, 'Whole run', '', () => move(0, 1));
  tools.append(zoom);
  show();
  move(0, 1);
  chart.before(tools);
})();
