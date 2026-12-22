#!/usr/bin/env python3
"""Moves the tables of a notes folder into a roadmap (`roadmap.toml`, `roadmap-done.toml`, `notes/`). Used once: the
change after the move deletes this file, so nothing here needs a reader or a test of its own.

    python3 -I scripts/roadmap-move.py <folder>

It reads the tables from the folder's last commit, writes the new files, commits them, and then reads the commit back for the proof:
every row has its entry, and every value of every field is in that entry, was turned into a state, a link or a place in the order, or is
on the printed list of what was left out. When the proof fails, the commit is taken back. The old files leave in a second commit. It
pushes nothing. The proof is tried too: a changed value of every field and a missing entry of every
table must each make it fail.
"""
import copy, json, re, subprocess, sys, tomllib
from collections import Counter
from pathlib import Path

REGISTER, ADRS, GAPS, LIST = "decision-register.toml", "adr-checklist.toml", "gaps.toml", "foundation-list-2026-12-23.toml"
OLD = [REGISTER, ADRS, GAPS, LIST, "roadmap.py", "roadmap.md"]
# What comes next, said on 23 December: the roadmap tool with its board, the shim, then the test cache and the Rust move. The rest keeps the
# order of the list.
FIRST = ["3.1", "3.2", "3.3", "Shim, first part", "Shim, the rest", "Test cache, move to Rust"]
OPEN, DONE, SETTINGS, HISTORY = "roadmap.toml", "roadmap-done.toml", "settings.toml", "notes/register-history.md"
NOTE_MAX = 500
HEAD = "# Written by the roadmap command. Hand edits are checked and committed by the next command; comments go into `note`.\nformat = 1\n"
ORDER = ["id", "kind", "title", "state", "serves", "needs", "owner", "branch", "adr", "hours", "due", "source", "evidence", "note", "tags", "added", "moved"]
DATES = {"due", "added", "moved"}
STATES = {
    "decision": {"built": "done", "not_build_item": "done", "parked": "parked", "none": "next", "partly": "next", "in_progress": "next"},
    "queue": {"queued": "next", "parked": "parked", "building": "building", "cleared": "review", "landed": "done", "done": "done"},
    "adr": {"built": "done", "overridden": "done", "not_build_item": "done", "none": "inbox", "partly": "inbox", "unknown": "inbox"},
}
SLOTS = ["landing", "main", "flake", "finish"]


def git(folder, *args, ok=True):
    r = subprocess.run(["git", "-C", str(folder), *args], capture_output=True, text=True, timeout=120)
    if ok and r.returncode:
        sys.exit(f"::error::roadmap-move: git {args[0]} failed: {r.stderr.strip()}")
    return r.stdout


def flat(text):
    return " ".join(str(text).split())


def branches(text):
    """The branch names in a free text; `origin/` is no part of a name."""
    names = re.findall(r"(?<![\w./-])[A-Za-z][\w.-]*(?:/[\w.-]*\w)+", text)
    return list(dict.fromkeys(n.removeprefix("origin/") for n in names))


class Move:
    def __init__(self, register, adrs, gaps, listed, texts):
        self.register, self.adrs, self.gaps, self.listed, self.texts = register, adrs, gaps, listed, texts
        self.entries, self.notes, self.home, self.said = {}, {}, {}, []
        self.number = max(d["id"] for d in register["decision"])
        # The day of a row that has none: when its table was first filled.
        self.day = register["docs"]["audit_date"]
        self.day_of_list = re.search(r"Written (\d{4}-\d\d-\d\d)", texts[LIST])[1]
        self.scan = max(re.findall(r"\d{4}-\d\d-\d\d", "\n".join(l for l in texts[ADRS].splitlines()[:5] if l.startswith("#"))))

    def add(self, key, id, title, state, added, parts, **fields):
        """One entry. `parts` are (label, text): the note, and the file with the long texts when they are too long for a note."""
        if id is None:
            self.number += 1
            id = self.number
        e = {"id": id, "title": flat(title), "state": state, "added": added} | {k: v for k, v in fields.items() if v not in (None, "", [])}
        parts = [(label, text) for label, text in parts if text not in ("", None, [])]
        self.entries[id], self.home[key] = e, id
        e["_parts"] = parts
        return id

    def extend(self, id, key, parts, **fields):
        e = self.entries[id]
        self.home[key] = id
        e["_parts"] += [(label, text) for label, text in parts if text not in ("", None, [])]
        for k, v in fields.items():
            if v not in (None, "", []):
                e[k] = e.get(k, []) + [x for x in v if x not in e.get(k, [])] if isinstance(v, list) else v

    def settle_notes(self):
        for id, e in self.entries.items():
            # What to do comes first, the old state word last.
            last = ("Register", "Queue", "Checklist", "Item", "List", "Its state there", "Estimate", "Design", "Part of", "Sources")
            parts = sorted(e.pop("_parts"), key=lambda p: p[0] in last)
            said = [f"{label}: {text}" if label else str(text) for label, text in parts]
            note = " ".join(t if t[-1] in ".!?;" else t + "." for t in said)
            if len(note) + len(e.get("evidence", "")) > NOTE_MAX:
                whole = ([("Evidence", e["evidence"])] if "evidence" in e else []) + parts
                self.notes[id] = f"# {id}: {e['title']}\n\n" + "\n\n".join(f"{l}: {t}" if l else str(t) for l, t in whole) + "\n"
                for key, text in (("evidence", e.get("evidence", "")), ("note", note)):
                    if len(text) > 200:
                        text = re.split(r"(?<=[.;])\s", text, maxsplit=1)[0]
                        e[key] = text if len(text) <= 300 else text[:297].rsplit(" ", 1)[0] + "..."
                    elif text:
                        e[key] = text
            elif note:
                e["note"] = note

    def build(self):
        reg = self.register
        for d in reg["decision"]:
            told = d.get("evidence", "")
            words = re.search(r"\b(chat|AskUserQuestion)\b", told)
            source = told if words else "decision register; the words and their time are not recorded there"
            owner = None if d.get("owner") == "none" else d.get("owner")
            named = branches(d.get("branch", ""))
            parts = [("Register", d["status"]), ("", d.get("next")), ("Parked by", d.get("parked_by"))]
            if d.get("branch") and [d["branch"].removeprefix("origin/")] != named:
                parts.append(("Branches", d["branch"]))
            parts += [("Head", d.get("head"))]
            known = {"id", "title", "status", "owner", "evidence", "next", "parked_by", "branch", "head", "date"}
            parts += [(k.replace("_", " ").capitalize(), v) for k, v in d.items() if k not in known]
            state = STATES["decision"][d["status"]]
            day = d.get("date", self.day)
            self.add(("decision", d["id"]), d["id"], d["title"], state, day, parts, kind="decision", owner=owner, source=source,
                     evidence=None if words else told, branch=named)
        ids = {d["id"]: d for d in reg["decision"]}
        served = Counter(i for q in reg["queue"] for i in q.get("items", []))
        order = []
        rows = sorted(enumerate(reg["queue"]), key=lambda x: (SLOTS.index(x[1].get("slot", "landing")), x[1].get("rank", 0)))
        for n, q in rows:
            key, items, state = ("queue", n), q.get("items"), STATES["queue"][q["state"]]
            if items is None:
                items = [int(i) for i in re.findall(r"\((\d+)\)$", q["title"])]
                self.said.append(f"queue row without `items`, its title names {items}: {q['title']}")
            named = branches(q.get("branch", ""))
            known = {"rank", "slot", "title", "items", "branch", "state", "landed", "cleared_head"}
            parts = [("", v) for k, v in q.items() if k not in known]
            if q.get("branch") and [q["branch"]] != named:
                parts.append(("Branches", q["branch"]))
            unknown = [i for i in items if i not in ids]
            if unknown:
                parts.append(("Decisions not in the register", ", ".join(map(str, unknown))))
                self.said.append(f"queue row names decisions that are not in the register, {unknown}: {q['title']}")
            proof = "; ".join(f"{w} {q[k]}" for w, k in (("cleared as", "cleared_head"), ("landed as", "landed")) if q.get(k))
            tags = ["flake"] if q.get("slot") == "flake" else []
            alone = len(items) == 1 and not unknown and served[items[0]] == 1
            finished = alone and self.entries[items[0]]["state"] == "done"
            if alone and not (finished and state != "done"):
                id = items[0]
                e = self.entries[id]
                self.extend(id, key, [("Queue", f"{q['title']} [{q['state']}]"), *parts, ("Branch", proof)], branch=named, tags=tags)
                if e["state"] == "next" and state in ("building", "review", "parked"):
                    e["state"] = state
            else:
                id = self.add(key, None, q["title"], state, self.day, [("Queue", q["state"]), *parts], serves=[i for i in items if i in ids],
                              branch=named, evidence=proof, tags=tags)
            if q["state"] == "cleared":
                self.said.append(f"{id} was cleared in the queue; file and time of its review are not recorded, so it stands in review: "
                                 f"./dev roadmap cleared {id} --head <commit> --review <file>")
            order.append(id)
        for n, t in enumerate(reg["todo"]):
            state = "done" if t["done"] else "next"
            order.append(self.add(("todo", n), None, t["title"], state, t["added"], [], owner=t["owner"], due=t["due"], moved=t["done"]))
        order += [d["id"] for d in reg["decision"]]
        for n, g in enumerate(self.gaps["gap"]):
            state = "done" if g.get("done") else "inbox"
            decisions = ", ".join(map(str, g["decisions"]))
            parts = [("", g["evidence"]), ("Kind", g["kind"]), ("Decisions", decisions)]
            parts += [("Suggested", g["suggest"])] if g["suggest"] != "nothing" else []
            parts += [(k.capitalize(), v) for k, v in g.items() if k not in {"title", "kind", "where", "evidence", "value", "hours", "decisions", "suggest"}]
            order.append(self.add(("gap", n), None, g["title"], state, self.scan, parts, source=g["where"], hours=g["hours"], tags=[g["value"]]))
        for n, a in enumerate(self.adrs["adr"]):
            named = branches(a["branch"])
            parts = [("Checklist", a["built"]), ("Missing", a["missing"]), ("Overlaps", ", ".join(a["overlaps"])),
                     ("Decisions", ", ".join(map(str, a["decisions"])))]
            parts += [("Suggested", a["suggest"])] if a["suggest"] != "nothing" else []
            if a["branch"] and [a["branch"].removeprefix("origin/")] != named:
                parts.append(("Branches", a["branch"]))
            order.append(self.add(("adr", n), None, a["title"], STATES["adr"][a["built"]], self.scan, parts, adr=[a["id"]], branch=named,
                                  evidence=a["evidence"]))
        order = self.work_list() + order
        self.settle_notes()
        self.order = list(dict.fromkeys(order))

    def named(self, source):
        """The entry of the row that a source of the list names, by number or by its exact title."""
        rows = {"todo": self.register["todo"], "queue": self.register["queue"], "gap": self.gaps["gap"], "adr": self.adrs["adr"]}
        table, _, what = source.partition(" ")
        table, what = table.rstrip(":"), flat(what)
        if table == "decision":
            return self.home.get((table, int(what)))
        found = [n for n, r in enumerate(rows[table]) if flat(r["id" if table == "adr" else "title"]) == what]
        return self.home[(table, found[0])] if len(found) == 1 else None

    def part_of(self, text):
        """The entries that `part_of` names: decisions by number, a decision record of the family by its id."""
        found = [self.home.get(("decision", int(n))) for n in re.findall(r"\b\d{3}\b", text)] if "decision" in text else []
        found += [self.named(f"adr family/{i}") for i in re.findall(r"ADR (\S+)", text)]
        return [i for i in found if i]

    def work_list(self):
        """The one list of open work: its items carry hours and order. An item becomes the entry of its one source when that is certain;
        else an entry of its own that serves all its sources, which then stand behind it as headings."""
        items, homes, order = self.listed["item"], {}, []
        links = {x["id"]: [self.named(s) for s in x["sources"]] for x in items}
        parts = {x["id"]: self.part_of(x.get("part_of", "")) for x in items}
        times = Counter(i for l in [*links.values(), *parts.values()] for i in l if i)
        served = {s for e in self.entries.values() for s in e.get("serves", [])}
        for n, x in enumerate(items):
            known = [i for i in links[x["id"]] if i]
            for s, i in zip(x["sources"], links[x["id"]]):
                if i is None:
                    self.said.append(f"{x['id']} of the list names a row that is not there as written: {s}")
            state = {"done": "done", "app": "parked"}.get(x["proposal"], "next")
            if x["state"]:
                state = "building"
            tag = {"keep": ["foundation"], "app": ["app"]}.get(x["proposal"], [])
            low, high = x["hours_low"], x["hours_high"]
            hours = (f"{low} to {high} h" if low != high else f"{high} h") if x["estimated"] else "no honest estimate"
            notes = [("", x["reason"]), ("List", f"{x['id']}, {x['group']}, {x['proposal']}"), ("Its state there", x["state"]),
                     ("Estimate", f"{hours}; {x['basis']}" if x["basis"] else hours), ("Design", x["design"]), ("Part of", x.get("part_of")),
                     ("Sources", "; ".join(s for s, i in zip(x["sources"], links[x["id"]]) if i is None))]
            for r in self.listed["reduced"]:
                if r["item"] == x["id"]:
                    more = f"{r['extra_low']} to {r['extra_high']} h more" if r["extra_high"] else "no estimate"
                    notes.append(("Not in the hours", f"{r['full_form']} ({more}; {r['note']})"))
            # The work that runs for this item already, or its only source: that entry is the item.
            runs = [i for i in known if self.entries[i]["state"] in ("building", "review")]
            one = runs[0] if len(runs) == 1 else known[0] if len(x["sources"]) == 1 and len(known) == 1 else None
            if one and times[one] == 1 and one not in served and not (self.entries[one]["state"] == "done" and state != "done"):
                e, id = self.entries[one], one
                title = flat(x["title"])
                if e.get("adr"):
                    # The name of a decision record does not say what is left to do.
                    title, e["title"] = e["title"], title
                e["_parts"] = notes[:1] + [("Item", title)] + e["_parts"] + notes[1:]
                e["_parts"] = [(l, t) for l, t in e["_parts"] if t]
                if "hours" in e and e["hours"] != high:
                    e["_parts"].append(("Hours before the list", str(e["hours"])))
                rest = [i for i in known + parts[x["id"]] if i != one and i not in e.get("serves", [])]
                e["serves"] = e.get("serves", []) + rest
                if not e["serves"]:
                    del e["serves"]
                e["tags"] = [*e.get("tags", []), *tag]
                e["state"] = e["state"] if runs else state
                self.home[("item", n)] = one
            else:
                id = self.add(("item", n), None, x["title"], state, self.day_of_list, notes, serves=list(dict.fromkeys(known + parts[x["id"]])), tags=tag)
            if x["estimated"]:
                self.entries[id]["hours"] = high
            homes[x["id"]] = id
            if x["proposal"] == "keep":
                # Decision records and gaps on the list are wanted now, not only written down.
                for i in known:
                    if self.entries[i]["state"] == "inbox":
                        self.entries[i]["state"] = "next"
        for x in items:
            if x["needs"]:
                self.entries[homes[x["id"]]]["needs"] = [homes[n] for n in x["needs"]]
        self.items = homes
        rank = lambda x: next((r for r, f in enumerate(FIRST) if f in (x["id"], x["group"])), len(FIRST))
        for x in sorted(items, key=rank):
            order += [homes[x["id"]], *(i for i in links[x["id"]] if i)]
        return order

    def files(self):
        entries = [self.entries[i] for i in self.order]
        for e in entries:
            if len(e.get("tags", [])) == 0:
                e.pop("tags", None)
        out = {OPEN: render(e for e in entries if e["state"] != "done"),
               DONE: render(e for e in entries if e["state"] == "done"),
               SETTINGS: f"format = 1\nme = \"user\"\ntags = {json.dumps(sorted({t for e in entries for t in e.get('tags', [])}))}\n",
               HISTORY: self.history()}
        return out | {f"notes/{id}.md": text for id, text in self.notes.items()}

    def history(self):
        """The comments, `[docs]` and `[[landing_log]]` as they stood."""
        out = ["# What the register said beside its rows",
               f"\nThe list of open work of 23 December is explained in {LIST.removesuffix('.toml')}.md; its items are entries now."]
        for name, text in self.texts.items():
            out += [f"\n## Comments of {name}\n", *[l for l in text.splitlines() if l.startswith("#")]]
        for table in ("docs", "landing_log"):
            out.append(f"\n## {table}\n")
            for row in [self.register[table]] if table == "docs" else self.register[table]:
                for k, v in row.items():
                    out += [f"- {k}:", *[f"  - {x}" for x in v]] if isinstance(v, list) else [f"- {k}: {v}"]
        return "\n".join(out) + "\n"

    def pairs(self):
        """Entries that may be one piece of work: the same branch, the same decision record, or a decision's number in a title."""
        found, seen = [], {}
        for i in self.order:
            e = self.entries[i]
            for what in e.get("branch", []) + e.get("adr", []):
                seen.setdefault(what, []).append(i)
            for n in re.findall(r"\((\d{3})\)", e["title"]):
                if int(n) in self.entries and int(n) != i and int(n) not in e.get("serves", []) and e["state"] != "done":
                    found.append(f"{i} names {n} in its title")
        return [f"{', '.join(map(str, l))} share {w}" for w, l in seen.items() if len(l) > 1] + found


def render(entries):
    out = HEAD
    for e in entries:
        out += "\n[[entry]]\n"
        for k in ORDER:
            if k in e:
                out += f"{k} = {e[k] if k in DATES else json.dumps(e[k], ensure_ascii=False)}\n"
    return out


# Fields that are one field of the entry: compared with it, because a number or a short word is easily found somewhere in a text.
EXACT = {
    "decision.id": "id", "decision.title": "title", "decision.owner": "owner", "decision.date": "added",
    "todo.title": "title", "todo.owner": "owner", "todo.added": "added", "todo.due": "due", "todo.done": "moved",
    "gap.title": "title", "item.hours_high": "hours", "gap.where": "source", "gap.value": "tags", "adr.id": "adr",
}


def holds(field, x, e, where):
    """Whether the entry `e` (its whole text is `where`) has the value `x` of an old field."""
    if field == "gap.hours":
        return x == flat(e.get("hours")) or f"Hours before the list: {x}." in where
    if field in EXACT:
        got = e.get(EXACT[field])
        return x in map(flat, got if isinstance(got, list) else [got])
    if x.isdigit():
        return re.search(rf"(?<!\d){x}(?!\d)", where) is not None
    return x in where


def link(old, home, entries, id, field, x, where):
    """The fault when the entry `id` does not lead to the row that `x` names. Looks the row up on its own, not as the move did."""
    if field == "item.needs":
        to = next((home[("item", n)] for n, r in enumerate(old["item"]) if r["id"] == x), None)
        return [] if to in entries[id].get("needs", []) else [f"{id} does not need {x} of the list"]
    table, _, what = x.partition(" ")
    table = table.rstrip(":")
    key = "id" if table in ("decision", "adr") else "title"
    rows = [r["id"] if table == "decision" else n for n, r in enumerate(old.get(table, [])) if flat(r[key]) == flat(what)]
    to = [home.get((table, r)) for r in rows]
    if len(to) == 1 and (to[0] == id or to[0] in entries[id].get("serves", [])):
        return []
    return [] if not to and flat(x) in where else [f"{id} does not lead to its source {x[:80]}"]


def prove(old, home, files):
    """The faults, what became something else and what was left out, with counts. Reads only the old tables and the new files."""
    faults, turned, dropped = [], Counter(), Counter()
    entries = {}
    for name in (OPEN, DONE):
        for e in tomllib.loads(files[name])["entry"]:
            if e["id"] in entries:
                faults.append(f"the number {e['id']} is there twice")
            if (e["state"] == "done") != (name == DONE):
                faults.append(f"{e['id']} is {e['state']} and stands in {name}")
            entries[e["id"]] = e
    text = {}
    for id, e in entries.items():
        values = [x for v in e.values() for x in (v if isinstance(v, list) else [v])]
        text[id] = flat("\n".join(map(str, values)) + "\n" + files.get(f"notes/{id}.md", ""))
        if len(e.get("note", "")) > NOTE_MAX:
            faults.append(f"the note of {id} is too long")
        faults += [f"{id} serves {s}, which does not exist" for s in e.get("serves", []) if s not in entries]
    history = flat(files[HISTORY])
    rows = [(t, n, r) for t, l in old.items() for n, r in enumerate(l)]
    rows = [(t, next((n for n, x in enumerate(old["item"]) if x["id"] == r["item"]), None) if t == "reduced" else n, r) for t, n, r in rows]
    claimed = {home.get((t, r["id"] if t == "decision" else n)) for t, n, r in rows if t not in ("docs", "landing_log", "comment")}
    faults += [f"entry {i} comes from no row" for i in entries if i not in claimed]
    for table, n, row in rows:
        aside = table in ("docs", "landing_log", "comment")
        id = None if aside else home.get(("item" if table == "reduced" else table, row["id"] if table == "decision" else n))
        if not aside and id not in entries:
            faults.append(f"{table} row {n} has no entry: {row.get('title')}")
            continue
        where = history if aside else text[id]
        for key, value in row.items():
            field = f"{table}.{key}"
            if value in ("", []):
                dropped[f"{field}, empty"] += 1
                continue
            if (field, value) in [("decision.owner", "none"), ("gap.suggest", "nothing"), ("adr.suggest", "nothing")]:
                dropped[f'{field} = "{value}"'] += 1
                continue
            if field in {"item.hours_low", "item.hours_high"} and not row["estimated"]:
                dropped["item.hours_*, 0 because there is no estimate"] += 1
                continue
            if field in {"reduced.extra_low", "reduced.extra_high"} and value == 0:
                dropped["reduced.extra_*, 0 because there is no estimate"] += 1
                continue
            if field == "item.estimated":
                turned[f"{field} {value}: " + ("hours" if value else "no hours, said in the note")] += 1
                if value != ("hours" in entries[id]):
                    faults.append(f"{table} row {n}: {id} has the wrong hours")
                continue
            if field in {"item.sources", "item.needs"}:
                for x in value:
                    turned[f"{field}: a link"] += 1
                    faults += link(old, home, entries, id, field, x, text[id])
                continue
            if field in {"queue.rank", "adr.doc_status", "adr.on_main", "adr.queued"}:
                dropped[field] += 1
                continue
            if field == "queue.slot":
                turned[f"{field} {value}: place in the order" + (" and tag" if value == "flake" else "")] += 1
                if value == "flake" and "flake" not in entries[id].get("tags", []):
                    faults.append(f"{table} row {n}: {id} has no tag flake")
                continue
            if field in {"decision.status", "queue.state", "adr.built", "item.proposal"}:
                turned[f"{field} {value}: {entries[id]['state']}"] += 1
            for x in value if isinstance(value, list) else [value]:
                x = flat(x)
                x = x.removeprefix("origin/") if key == "branch" else x
                if not holds(field, x, entries.get(id, {}), where):
                    faults.append(f"{table} row {n}: `{key}` is not in {id or HISTORY}: {x[:90]}")
    want = sum(r["hours_high"] for r in old["item"])
    got = sum(entries[i].get("hours", 0) for i in {home[("item", n)] for n in range(len(old["item"]))} if i in entries)
    if want != got:
        faults.append(f"the list has {want} hours and its entries have {got}")
    needs = {i: e.get("needs", []) for i, e in entries.items()}
    while free := [i for i, l in needs.items() if not set(l) & needs.keys()]:
        needs = {i: l for i, l in needs.items() if i not in free}
    if needs:
        faults.append(f"`needs` goes in a circle among {sorted(needs)}")
    return faults, turned, dropped


def controls(old, home, files):
    """Changes one value of each field, and takes one entry of each table out: the names of those the proof did not see."""
    blind, seen = [], 0
    for table, rows in old.items():
        for key in dict.fromkeys(k for r in rows for k in r):
            field = f"{table}.{key}"
            if field in {"queue.rank", "queue.slot", "adr.doc_status", "adr.on_main", "adr.queued", "decision.id"}:
                continue
            if field in {"item.id", "reduced.item"}:  # Changed, they name another row; the links to them are controls of their own.
                continue
            n = next((n for n, r in enumerate(rows) if r.get(key) not in ("", [], None, "none", "nothing")), None)
            if n is None:
                continue
            lost, value = copy.copy(old), rows[n][key]
            changed = ["todo: \u2020"] if field in {"item.sources", "item.needs"} else [7654321] if isinstance(value, list) else not value if isinstance(value, bool) else 7654321 if isinstance(value, int) else value + " \u2020"
            lost[table] = [*rows[:n], rows[n] | {key: changed}, *rows[n + 1:]]
            if field in {"decision.status", "queue.state", "adr.built", "item.proposal"}:
                changed = lost[table][n][key] = "\u2020"
            seen += 1
            if not prove(lost, home, files)[0]:
                blind.append(f"a value of {field}")
        if table not in ("docs", "landing_log", "comment", "reduced"):
            id = home[(table, rows[0]["id"] if table == "decision" else 0)]
            less = {n: re.sub(rf"\n\[\[entry\]\]\nid = {id}\n(?:.+\n)*", "", t) if n in (OPEN, DONE) else t for n, t in files.items()}
            seen += 1
            if not prove(old, home, less)[0]:
                blind.append(f"an entry of {table}")
    return seen, blind


def main():
    if len(sys.argv) != 2:
        sys.exit("usage: roadmap-move.py <folder>")
    folder = Path(sys.argv[1]).resolve()
    if Path(git(folder, "rev-parse", "--show-toplevel").strip()).resolve() != folder:
        sys.exit("::error::roadmap-move: the folder is not the root of its repository")
    if git(folder, "status", "--porcelain", "--untracked-files=no"):
        sys.exit("::error::roadmap-move: the folder has changes that are not committed; stop the writers, commit, and run it again")
    present = [n for n in (OPEN, DONE, SETTINGS, "notes") if (folder / n).exists()]
    if present:
        sys.exit(f"::error::roadmap-move: {', '.join(present)} is there already; nothing was changed")
    before = git(folder, "rev-parse", "HEAD").strip()
    texts = {n: git(folder, "show", f"{before}:{n}") for n in (REGISTER, ADRS, GAPS, LIST)}
    register, adrs, gaps, listed = (tomllib.loads(texts[n]) for n in (REGISTER, ADRS, GAPS, LIST))
    unread = (set(register) - {"docs", "decision", "landing_log", "queue", "todo"}) | (set(adrs) - {"adr"}) | (set(gaps) - {"gap"}) | (set(listed) - {"item", "reduced"})
    if unread:
        sys.exit(f"::error::roadmap-move: tables this script does not know: {', '.join(sorted(unread))}")
    move = Move(register, adrs, gaps, listed, texts)
    move.build()
    files = move.files()

    ignore = folder / ".gitignore"
    was = ignore.read_text() if ignore.exists() else ""
    if "!/notes/" not in was.splitlines():
        ignore.write_text(was + ("" if was.endswith("\n") or not was else "\n") + "!/notes/\n")
    (folder / "notes").mkdir()
    for name, text in files.items():
        (folder / name).write_text(text)
    git(folder, "add", "--", ".gitignore", *files)
    git(folder, "commit", "-q", "-m", "chore(roadmap): move the register, the checklist and the gaps into the roadmap")
    made = git(folder, "rev-parse", "HEAD").strip()

    committed = {n: git(folder, "show", f"{made}:{n}", ok=False) for n in files}
    old = {"decision": register["decision"], "queue": register["queue"], "todo": register["todo"], "gap": gaps["gap"], "adr": adrs["adr"],
           "item": listed["item"], "reduced": listed["reduced"],
           "docs": [register["docs"]], "landing_log": register["landing_log"],
           "comment": [{"text": l} for t in texts.values() for l in t.splitlines() if l.startswith("#")]}
    try:
        faults, turned, dropped = prove(old, move.home, committed)
        looked, blind = controls(old, move.home, committed)
    except Exception as e:  # The proof must never leave an unproven commit behind.
        faults, turned, dropped, looked, blind = [f"the proof could not be made: {e!r}"], {}, {}, 0, []
    faults += [f"the proof does not see the loss of {f}" for f in blind]
    if git(folder, "rev-parse", f"{made}^").strip() != before:
        faults.append("someone else committed meanwhile")
    if faults:
        for f in faults[:40]:
            print(f"::error::roadmap-move: {f}")
        if git(folder, "rev-parse", "HEAD").strip() != made:
            sys.exit(f"{len(faults)} faults, and someone committed on top: take {made[:10]} back by hand")
        git(folder, "reset", "-q", "--mixed", before)
        for name in files:
            (folder / name).unlink()
        (folder / "notes").rmdir()
        ignore.write_text(was)
        sys.exit(f"{len(faults)} faults: the commit was taken back, the folder is as it was")
    gone = [n for n in OLD if git(folder, "ls-files", "--", n)]
    git(folder, "rm", "-q", "--", *gone)
    git(folder, "commit", "-q", "-m", "chore(roadmap): the old tables and their script leave")

    states = Counter(e["state"] for e in move.entries.values())
    print(f"Read {before[:10]}, moved in {made[:10]}, old files out in {git(folder, 'rev-parse', '--short=10', 'HEAD').strip()}: {', '.join(gone)}")
    print("Rows: " + ", ".join(f"{t} {len(r)}" for t, r in old.items()))
    print(f"Entries: {len(move.entries)} (" + ", ".join(f"{s} {n}" for s, n in sorted(states.items())) + f"); numbers up to {move.number}")
    print(f"Queue rows merged into their decision: {sum(k[0] == 'queue' and v in {d['id'] for d in register['decision']} for k, v in move.home.items())}")
    own = {i for k, i in move.home.items() if k[0] != "item"}
    lone = [f"{x} is {i}" for x, i in move.items.items() if i in own]
    print(f"Items of the list that are the entry of their own work: {len(lone)} of {len(move.items)}: {', '.join(lone)}")
    print(f"Hours on the list and in its entries: {sum(x['hours_high'] for x in listed['item'])}")
    print(f"Long texts in a file of notes/: {len(move.notes)}")
    print(f"Proof on the committed files: every value found; {looked} controls (a changed value of each field, a missing entry of each table) were all seen")
    for title, lines in (("Became a state or a place", turned), ("Left out", dropped)):
        print(f"\n{title}")
        for what, n in sorted(lines.items()):
            print(f"  {n:4} {what}")
    pairs = move.pairs()
    print("\nTo look at by hand")
    for line in move.said:
        print(f"  {line}")
    print(f"\nLikely pairs: {len(pairs)}")
    for line in pairs:
        print(f"  {line}")
    others = [n for n in git(folder, "ls-files", "*.toml").split() if n not in (OPEN, DONE, SETTINGS)]
    print(f"\nTables beside the roadmap that were not moved: {', '.join(others) or 'none'}")
    print("Nothing was pushed.")


if __name__ == "__main__":
    main()
