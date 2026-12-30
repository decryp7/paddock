# The signed package of the updater's tests

`update.bin` is no installer, only bytes. `key.pub` is the public half of a **throw-away key**: it was made on 30 December 2026 in one run of a small program over
`crates/paddock-setup/examples/sign_update/signing.rs` (`SigningKey::generate`), which signed the files below and ended. The private half was never written to a file, signs nothing else and
belongs to no app. `other-key.sig` comes from a second key of the same run, whose public half isn't here.

| File | Signed for |
|---|---|
| `update.bin.sig` | `Demo_9.9.9_amd64.deb`, version 9.9.9: the good one |
| `other-product.sig` | `Other_9.9.9_amd64.deb`, version 9.9.9: another app |
| `other-version.sig` | `Demo_9.9.8_amd64.deb`, version 9.9.8 |
| `no-version.sig` | names no version |
| `other-key.sig` | `Demo_9.9.9_amd64.deb`, version 9.9.9, with the second key |

`latest.json` is the update feed that the last version of `latest-json.mjs` wrote on 30 December 2026. Its `signature` is the text of `update.bin.sig`: when that file is
made again, put the new text there too, or the test of the feed is red.

To make them again: `SigningKey::generate()`, `public_text()` for `key.pub`, `sign(update.bin, comment(<file>, <version>))` for each signature, all in one run. The text of the good
signature stands in `tests/it/pure.rs`.
