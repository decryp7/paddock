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
| `started`, `moved` | when work began; when the state last changed |

Times carry their offset. The states are `inbox`, `next`, `building`, `review`, `landing`, `done`, `parked` and `dropped`.

An entry with a branch takes a place in `building` or `review`. A start is refused while the place is taken; a return from review is not.

## The settings

```toml
format = 1
me = "maintainer"                      # entries with this owner stand under "for you"; default: git's user.name
tags = ["docs", "speed"]               # the words `tags` may use
limits = { building = 1, review = 1 }  # the defaults
names = { building = "doing" }         # another word shown for a state
```

## Hand edits

Edit the files with any editor. The next command checks the whole of them, commits the edit by itself and says which entries changed. If
something is wrong it names file, line and next step and writes nothing; the views show the last committed version until it is corrected.
A number never disappears: an entry nobody wants gets the state `dropped`.
