# The files of a roadmap, format 1

A folder inside a git repository (its own, or a folder of the project):

| File | Content |
|---|---|
| `roadmap.toml` | the open entries; their order is the order of work |
| `roadmap-done.toml` | the finished ones (`done`, `dropped`), the newest last |
| `settings.toml` | optional: what this project wants another way |
| `notes/<number>.md` | optional: a long text of an entry |

Every file begins with `format = 1`. A tool refuses a newer format instead of guessing. The tool writes the files in one fixed form and
would lose a comment, so it accepts none but its own first line; remarks go into `note`.

## An entry

```toml
[[entry]]
id = 12
title = "Read tide tables with leap seconds"
state = "building"
owner = "maintainer"
branch = ["feat/leap-seconds"]
hours = 3
added = 2026-03-02
started = 2026-03-02T09:00:00+08:00
moved = 2026-03-02T09:00:00+08:00
```

| Field | Meaning |
|---|---|
| `id`, `title`, `state`, `added` | required: the number, one line of text, where it stands, the day it was written down |
| `kind` | `work` (when it is left out), `decision` or `question` |
| `serves`, `needs` | numbers: the entries it is for; the entries that must be finished before it can start |
| `owner` | who acts next |
| `branch` | its branches; `name:branch` is a branch of another repository; one that landed goes into `evidence` |
| `adr` | the decision records it is about |
| `ready` | handed back while review was taken; it waits for the place |
| `cleared` | `{ head, review, at }`: the one commit a review cleared; only in `landing` and `done` |
| `urgent` | why it may pass the limit; one unfinished entry in all |
| `hours`, `due` | the estimate; a date from outside |
| `source` | whose words or which report it comes from; required for a decision |
| `done_when`, `evidence` | how one sees that it is finished; the commit, run or file that proves it |
| `note`, `tags` | the next step, at most 500 characters; words of the settings to filter by |
| `started`, `moved` | when work began; when the state last changed, or was confirmed by giving it again |

Times carry their offset. The states are `inbox`, `next`, `building`, `review`, `landing`, `done`, `parked` and `dropped`.

An entry with a branch takes a place in `building` or `review`. A start is refused while the place is taken; a return from review is not.

A `question` is written by the command `ask`, which first searches what is written down already, and is closed by `answered` with the
number of the decision that answers it. An entry that cannot go on without the answer names the question in its `needs`.

## The settings

```toml
format = 1
me = "maintainer"                      # entries with this owner stand under "for you"; default: git's user.name
tags = ["docs", "speed"]               # the words `tags` may use
limits = { building = 1, review = 1 }  # the defaults
names = { building = "doing" }         # another word shown for a state
from = 2026-03-02                      # the day the warnings begin: ages count from it, and pushed branches from before it are one line
notes = ["../meetings"]                # folders with more texts to search, from this folder; only their own `*.md` files
texts = ["RULES.md"]                   # files or folders of the project to search too, `*.md`, on the main branch

[adr]                                  # where the decision records are; default: adr = "docs/adr". None at all: adr = {}
site = "docs/adr"                      # `site/0012` is docs/adr/0012-*.md, and what amends it in the folders below

[days]                                 # the defaults
branch = 2                             # a branch without an entry, since its last commit
date = 14                              # so long before an end date
building = 2                           # no commit and no change
review = 1
inbox = 7
next = 30

[dates]                                # end dates in the project's files
words = ["review date", "review by", "end date", "ends on", "expires", "expires on", "delete by"]  # the defaults
not_in = ["tests/**", "docs/adr"]      # paths, or patterns of whole paths, whose dates mean nothing
```

`git config --add devkit.notes <folder>` names a folder to search on one machine only.

An end date is a date right after one of the words (`Review date: 2026-03-20`), or a trial with its length and its first day in the same
line (`2026-03-02, a five-day trial`). It is looked for in the project's files on the main branch and in the texts of open entries. An
open entry that names the file (or the entry) and has that day as `due` silences it until then.

## Hand edits

Edit the files with any editor. The next command checks the whole of them, commits the edit by itself and says which entries changed. If
something is wrong it names file, line and next step and writes nothing; the views show the last committed version until it is corrected.
A number never disappears: an entry nobody wants gets the state `dropped`.

## What the board reads

- **The commits.** A command commits its change as `chore(roadmap): <what>`. The board reads them to say how long the steps of
  landed work took: `start <number or branch>`, `hand back <number>`, `cleared <number>`, `back <number>` and `put back <number>`. When one
  is missing, the steps of that entry are "not known". `edit <number> to <state>` says that work was set aside: then its steps are "not known"
  too. `edit <number>, state kept` says that it was not. `hand edit: <number> (<fields>)` with `state` among them makes them "not known" as well. Older commits say only `edit <number>`: such a commit in front of a start or of `done`
  leaves the steps "not known". `the end of a landing` and `close what landed` close an entry that somebody works on. Whoever changes these
  words changes `landing_times.rs` with them.
- **The proof.** `<branch> landed as <commit>[, run <run>]` in `evidence` makes an entry one that landed. Other proofs may stand before and
  behind it, with `; ` between them. Two landings make the steps "not known".
- **Finished entries.** For 60 days after its end an entry is a card, then it is one line with a link to its file. When the page would be over
  its limit the days become fewer, by halves, and the page says so. An open entry always stands there whole.

## The merges of the landings

`roadmap-landings.toml` stands beside the entries; it may be missing. A landing adds one `[[merge]]` with `branch`, `commit` (7 to 64 hex
digits) and `conflicts`, the list of the files in which both sides had changed the same lines, or `not_known`, why nobody knows them. The
oldest stands first, the newest 500 stay. A fault in this file stops no command: the board and the landing say it, with its line.
