#!/usr/bin/env python3
"""Moves the tables of a notes folder into a roadmap (`roadmap.toml`, `roadmap-done.toml`, `notes/`). Used once; it leaves the
repository after the move.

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

REGISTER, ADRS, GAPS = "decision-register.toml", "adr-checklist.toml", "gaps.toml"
OLD = [REGISTER, ADRS, GAPS, "roadmap.py", "roadmap.md"]
OPEN, DONE, SETTINGS, HISTORY = "roadmap.toml", "roadmap-done.toml", "settings.toml", "notes/register-history.md"
NOTE_MAX = 500
HEAD = "# Written by the roadmap command. Hand edits are checked and committed by the next command; comments go into `note`.\nformat = 1\n"
ORDER = ["id", "kind", "title", "state", "serves", "owner", "branch", "adr", "hours", "due", "source", "evidence", "note", "tags", "added", "moved"]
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
    def __init__(self, register, adrs, gaps, texts):
        self.register, self.adrs, self.gaps, self.texts = register, adrs, gaps, texts
        self.entries, self.notes, self.home, self.said = {}, {}, {}, []
        self.number = max(d["id"] for d in register["decision"])
        # The day of a row that has none: when its table was first filled.
        self.day = register["docs"]["audit_date"]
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
            parts = sorted(e.pop("_parts"), key=lambda p: p[0] in ("Register", "Queue", "Checklist"))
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
        self.settle_notes()
        self.order = list(dict.fromkeys(order))

    def files(self):
        entries = [self.entries[i] for i in self.order]
        for e in entries:
            if len(e.get("tags", [])) == 0:
                e.pop("tags", None)
        out = {OPEN: render(e for e in entries if e["state"] != "done"),
               DONE: render(e for e in entries if e["state"] == "done"),
               SETTINGS: f"format = 1\ntags = {json.dumps(sorted({t for e in entries for t in e.get('tags', [])}))}\n",
               HISTORY: self.history()}
        return out | {f"notes/{id}.md": text for id, text in self.notes.items()}

    def history(self):
        """The comments, `[docs]` and `[[landing_log]]` as they stood."""
        out = ["# What the register said beside its rows"]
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
    "gap.title": "title", "gap.hours": "hours", "gap.where": "source", "gap.value": "tags", "adr.id": "adr", "adr.title": "title",
}


def holds(field, x, e, where):
    """Whether the entry `e` (its whole text is `where`) has the value `x` of an old field."""
    if field in EXACT:
        got = e.get(EXACT[field])
        return x in map(flat, got if isinstance(got, list) else [got])
    if x.isdigit():
        return re.search(rf"(?<!\d){x}(?!\d)", where) is not None
    return x in where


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
    claimed = {home.get((t, r["id"] if t == "decision" else n)) for t, n, r in rows if t not in ("docs", "landing_log", "comment")}
    faults += [f"entry {i} comes from no row" for i in entries if i not in claimed]
    for table, n, row in rows:
        aside = table in ("docs", "landing_log", "comment")
        id = None if aside else home.get((table, row["id"] if table == "decision" else n))
        if not aside and id not in entries:
            faults.append(f"{table} row {n} has no entry: {row['title']}")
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
            if field in {"queue.rank", "adr.doc_status", "adr.on_main", "adr.queued"}:
                dropped[field] += 1
                continue
            if field == "queue.slot":
                turned[f"{field} {value}: place in the order" + (" and tag" if value == "flake" else "")] += 1
                if value == "flake" and "flake" not in entries[id].get("tags", []):
                    faults.append(f"{table} row {n}: {id} has no tag flake")
                continue
            word = {"decision.status": "decision", "queue.state": "queue", "adr.built": "adr"}.get(field)
            if word:
                turned[f"{field} {value}: {entries[id]['state']}"] += 1
            for x in value if isinstance(value, list) else [value]:
                x = flat(x)
                x = x.removeprefix("origin/") if key == "branch" else x
                if not holds(field, x, entries.get(id, {}), where):
                    faults.append(f"{table} row {n}: `{key}` is not in {id or HISTORY}: {x[:90]}")
    return faults, turned, dropped


def controls(old, home, files):
    """Changes one value of each field, and takes one entry of each table out: the names of those the proof did not see."""
    blind, seen = [], 0
    for table, rows in old.items():
        for key in dict.fromkeys(k for r in rows for k in r):
            field = f"{table}.{key}"
            if field in {"queue.rank", "queue.slot", "adr.doc_status", "adr.on_main", "adr.queued", "decision.id"}:
                continue
            n = next((n for n, r in enumerate(rows) if r.get(key) not in ("", [], None, "none", "nothing")), None)
            if n is None:
                continue
            lost, value = copy.copy(old), rows[n][key]
            changed = [7654321] if isinstance(value, list) else 7654321 if isinstance(value, int) else value + " \u2020"
            lost[table] = [*rows[:n], rows[n] | {key: changed}, *rows[n + 1:]]
            if field in {"decision.status", "queue.state", "adr.built"}:
                changed = lost[table][n][key] = "\u2020"
            seen += 1
            if not prove(lost, home, files)[0]:
                blind.append(f"a value of {field}")
        if table not in ("docs", "landing_log", "comment"):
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
    texts = {n: git(folder, "show", f"{before}:{n}") for n in (REGISTER, ADRS, GAPS)}
    register, adrs, gaps = (tomllib.loads(texts[n]) for n in (REGISTER, ADRS, GAPS))
    unread = (set(register) - {"docs", "decision", "landing_log", "queue", "todo"}) | (set(adrs) - {"adr"}) | (set(gaps) - {"gap"})
    if unread:
        sys.exit(f"::error::roadmap-move: tables this script does not know: {', '.join(sorted(unread))}")
    move = Move(register, adrs, gaps, texts)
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
