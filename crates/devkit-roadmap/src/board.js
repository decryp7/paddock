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
  // What is written, without the names of the fields. The times of what landed are no entries of their own.
  const cards = all(document, 'main section:not(#times) ol > li').map((e) => ({
    e,
    list: e.closest('section'),
    text: all(e, '.title, .mark, .foot, dd, a').map((t) => t.textContent).join(' ').toLowerCase(),
    topics: all(e, '.topic').map((t) => t.textContent),
  }));
  const lists = all(document, 'main > section').map((e) => ({ e, fold: e.querySelector('details'), opened: false }));
  let topic = '';
  const field = make('input', '');
  field.type = 'search';
  field.placeholder = 'Find words or a number';
  field.setAttribute('aria-label', field.placeholder);
  const said = make('div', 'said');
  said.setAttribute('role', 'status');
  const choose = make('div', 'topics');

  const show = () => {
    const words = field.value.toLowerCase().split(/\s+/).filter(Boolean);
    const some = words.length > 0 || topic !== '';
    const hits = new Set(cards.filter((c) => (!topic || c.topics.includes(topic)) && words.every((w) => c.text.includes(w))));
    for (const c of cards) c.e.hidden = !hits.has(c);
    const found = new Set([...hits].map((c) => c.list));
    for (const l of lists) {
      l.e.hidden = some && !found.has(l.e);
      if (some && found.has(l.e) && !l.fold.open) l.fold.open = l.opened = true;
      else if (!some && l.opened) l.fold.open = l.opened = false;
    }
    said.textContent = some ? `${hits.size.toLocaleString('en')} of ${cards.length.toLocaleString('en')} entries and texts shown ` : '';
    const entry = words.length === 1 && /^\d+$/.test(words[0]) && document.getElementById(`e${words[0]}`);
    if (entry) {
      const to = make('a', '', `go to entry ${words[0]}`);
      to.href = `#${entry.id}`;
      said.append(to);
    }
    for (const b of choose.children) b.setAttribute('aria-pressed', b.value === topic);
  };
  for (const name of [...new Set(cards.flatMap((c) => c.topics))].sort()) {
    const b = make('button', '', `${name} ${cards.filter((c) => c.topics.includes(name)).length}`);
    b.type = 'button';
    b.value = name;
    b.addEventListener('click', () => {
      topic = topic === name ? '' : name;
      show();
    });
    choose.append(b);
  }

  // A jump leads into lists that are folded, and to cards that the search has hidden.
  const reach = (hash) => {
    const to = hash.length > 1 && document.getElementById(hash.slice(1));
    if (!to) return;
    if (to.closest('[hidden]')) {
      field.value = topic = '';
      show();
    }
    for (let e = to.querySelector('details') || to; e; e = e.parentElement) if (e.tagName === 'DETAILS') e.open = true;
  };
  document.addEventListener('click', (event) => {
    const a = event.target.closest('a[href^="#"]');
    if (a) reach(a.getAttribute('href'));
  });
  field.addEventListener('input', show);
  const tools = make('div', 'tools');
  tools.append(field, said, choose);
  document.querySelector('.jump').after(tools);
  // A page around this one may have made the frame as tall as the whole board: then there is nothing in it to scroll.
  if (self !== top) tools.before(make('div', 'facts', 'Jumps inside this page work only when it is opened at its own address.'));
  show();
  reach(location.hash);
})();
