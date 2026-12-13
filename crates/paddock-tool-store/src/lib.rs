//! `paddock-tool-store`: where the developer tools keep their binaries by input hash (ADR 0022 section 3.3, plan WP-D2).
//!
//! The generic part of what `tools/paddock-dev` did alone: the per-user tool cache with its holds ([`held`]) and the runner-local
//! store of a tool's binary ([`store`]). `paddock-dev`, `throttle` and `devkit` use the same code (ER-22); nothing here knows which
//! tool it keeps. Moved with its tests and no change of behaviour (a removal that was `safe_remove` is the [`store::Remove`] port).

pub mod held;
pub mod store;
