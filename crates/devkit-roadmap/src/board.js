// The board is whole without this script. It puts a line above the lists: find words, show one topic. A jump opens what it leads to.
// Texts go in as text only, never as markup.
(() => {
  'use strict';
  const all = (of, what) => [...of.querySelectorAll(what)];
  const make = (tag, look, text = '') => {
    const e = document.createElement(tag);
    e.className = look;
    e.textContent = text;
    return e;
  };
  const cards = all(document, 'main ol > li').map((e) => ({
    e,
    list: e.closest('section'),
    text: e.textContent.toLowerCase(),
    topics: all(e, '.topic').map((t) => t.textContent),
  }));
  const lists = all(document, 'main > section').map((e) => ({ e, fold: e.querySelector('details'), opened: false }));

  const none = {};
  const counts = new Map();
  for (const topic of cards.flatMap((c) => c.topics)) counts.set(topic, (counts.get(topic) || 0) + 1);
  const topics = [...counts].sort(([a], [b]) => a.localeCompare(b));
  const without = cards.filter((c) => c.e.id && !c.topics.length).length;
  if (topics.length && without) topics.push([none, without]);
  let topic = null;
  const field = make('input', '');
  field.type = 'search';
  field.placeholder = 'Find words or a number';
  field.setAttribute('aria-label', field.placeholder);
  const said = make('span', 'said');
  said.setAttribute('role', 'status');
  const choose = make('div', 'topics');

  const show = () => {
    const words = field.value.toLowerCase().split(/\s+/).filter(Boolean);
    const some = words.length > 0 || topic !== null;
    const fits = (c) => topic === null || (topic === none ? c.e.id && !c.topics.length : c.topics.includes(topic));
    const hits = new Set(cards.filter((c) => fits(c) && words.every((w) => c.text.includes(w))));
    for (const c of cards) c.e.hidden = !hits.has(c);
    const found = new Set([...hits].map((c) => c.list));
    for (const l of lists) {
      l.e.hidden = some && !found.has(l.e);
      if (some && found.has(l.e) && !l.fold.open) l.fold.open = l.opened = true;
      else if (!some && l.opened) l.fold.open = l.opened = false;
    }
    const whole = cards.length.toLocaleString('en');
    said.textContent = some ? `${hits.size.toLocaleString('en')} of ${whole} ` : '';
    const number = words.length === 1 && /^\d+$/.test(words[0]) && document.getElementById(`e${words[0]}`);
    if (number) {
      const to = make('a', '', `go to entry ${words[0]}`);
      to.href = `#${number.id}`;
      said.append(to);
    }
    for (const b of choose.children) b.setAttribute('aria-pressed', b.topic === topic);
  };

  for (const [name, count] of topics) {
    const b = make('button', '', `${name === none ? 'no topic' : name} ${count}`);
    b.type = 'button';
    b.topic = name;
    b.addEventListener('click', () => {
      topic = topic === name ? null : name;
      show();
    });
    choose.append(b);
  }

  // A jump leads into lists that are folded, and to cards that the search has hidden.
  const reach = (hash) => {
    const to = hash.length > 1 && document.getElementById(hash.slice(1));
    if (!to) return;
    if (to.hidden || (to.closest('section') || to).hidden) {
      field.value = '';
      topic = null;
      show();
    }
    for (let e = to; e; e = e.parentElement) {
      if (e.tagName === 'DETAILS') e.open = true;
    }
    const own = to.querySelector('details');
    if (own) own.open = true;
  };
  document.addEventListener('click', (event) => {
    const a = event.target.closest('a[href^="#"]');
    if (a) reach(a.getAttribute('href'));
  });
  field.addEventListener('input', show);
  const tools = make('div', 'tools');
  tools.append(field, said, choose);
  document.querySelector('.jump').after(tools);
  show();
  reach(location.hash);
})();
