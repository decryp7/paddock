# Done = these pass

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace
cargo deny --workspace check
node --test scripts/check-wording.test.mjs scripts/check-shipped.test.mjs
```
Plus: dyno-core ≥ 99 % lines; Conventional Commit without attribution trailers.
