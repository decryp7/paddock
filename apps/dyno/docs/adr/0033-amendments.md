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
