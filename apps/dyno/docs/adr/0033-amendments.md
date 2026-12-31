# ADR 0033 amendments

## 2026-12-31: the publisher of a startup entry and "Hide signed apps" leave the new Dyno (Proposed, roadmap 937)

D8 put off reading the signer of a startup entry: 1.1.1 was to say that it isn't read, and a shared reader was to come later. No system
fills in the field today, so in 1.1.0 every entry says "Unknown publisher", and "Hide signed apps" hides nothing.

**Proposed for the version with GPUI:**

- `StartupEntry.publisher`, the switch and its filter are gone. `signerRead` isn't built, because nothing asks for it any more.
- "Hide system entries" stays. It goes by the path and the name of the task.
- When a reader of signers exists, the field comes back as a `Reading`: signed by whom, not signed, or not known and why.

What it costs: nobody loses anything that worked. What is left out is the wish behind the switch, a short list without the well-known
programs. The enforcing check is the type: the answer has no field that a page could show.

## 2026-12-31: Dyno no longer looks for project folders in the home folder (Proposed, roadmap 937)

Section 4.2 has a row `dev_folders`: folders with a `Cargo.toml`, a `package.json` or a solution, found by going through the user's home folder.
Nothing ever read the list: no page, no score, no command, and it never crossed the wire. The search went through up to 20,000 folders each
time the facts were read. After three seconds it stopped without a word, so a busy computer got a shorter list or an empty one. The Windows test
runs showed that: run 14895 found none where there was one.

**Proposed:** the search, its list and the reading of the home folder are gone. An advice about the search index or the antivirus that needs
such folders brings its own search, and says when it could not finish. The enforcing check is the type: `SystemFacts` has no field for it.
