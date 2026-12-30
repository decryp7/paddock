//! The command table for the Paddock apps: one macro for the kind, window classes, request size limit and and the guard hook.
//!
//! ADR 0012 §3; plan S1. Taken from Debrief's `command_table!` and `commands.rs` (Debrief ADR 0016), without Debrief's
//! commands, window labels or error type.
//!
//! - [`command_table!`] declares every command once: its [`Kind`] (how it is logged), the [`Windows`] that may call it
//!   and its largest request. It builds a validated [`Table`] in a `static` (a defect is a compile error).
//! - [`check`] is the guard as a pure function: window class from the shell's label scheme ([`labels`]), the
//!   per-dialog contract through the [`DialogGrant`] hook (implemented by `paddock-dialogs`, ADR 0009), the size limit.
//! - [`CommandError`] is the one error a command rejects with (plan X28): a short general [`ErrorCode`] list, `retryable`,
//!   a hint, and the app's own distinctions in `kind`.
//! - [`ItemResult`] is the one per-item result of a bulk command ([`BulkReply`], [`AtomicReply`], [`check_batch`]).
//! - [`testing`] has the check an app runs in its tests that a generated file is current.
//!
//! ```text
//! paddock_commands::command_table! {
//!     /// Every command of the app.
//!     pub static COMMANDS;
//!     Query [WINDOW] => workspace::summary,
//!     Mutation [MAIN | DIALOG] limit 4 * paddock_commands::MIB => workspace::open_paths,
//!     Quiet [MAIN] => session::save_session,
//! }
//! assert_eq!(COMMANDS.spec("open_paths").map(|s| s.limit()), Some(4 * 1024 * 1024));
//! assert_eq!(COMMANDS.kind_of("summary"), paddock_commands::Kind::Query);
//! ```
//!
//! A command listed twice does not compile:
//!
//! ```text
//! paddock_commands::command_table! {
//!     pub static COMMANDS;
//!     Query [WINDOW] => a::summary,
//!     Query [MAIN] => b::summary,
//! }
//! ```
//!
//! Nor does a command no window may call (`NONE`), or a limit outside 1 KiB to 64 MiB:
//!
//! ```text
//! paddock_commands::command_table! {
//!     pub static COMMANDS;
//!     Query [NONE] => a::summary,
//! }
//! ```
//!
//! ```text
//! paddock_commands::command_table! {
//!     pub static COMMANDS;
//!     Query [MAIN] limit 10 => a::summary,
//! }
//! ```
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod error;
pub mod guard;
pub mod item;
pub mod labels;
pub mod table;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;

pub use error::{CommandError, ErrorCode};
pub use guard::{DialogGrant, Refusal, RefusalCode, check};
pub use item::{AtomicReply, BulkReply, ItemResult, check_batch, per_item};
pub use labels::{Label, WindowClass, class_of};
pub use table::{
    CommandInfo, DEFAULT_LIMIT, DialogCallable, DialogCallableKind, KIB, Kind, MAX_LIMIT, MIB,
    MIN_LIMIT, Spec, Table, TableError, Windows, limit, plugin, prefix,
};

/// Declares a command table: `Kind [CLASS | CLASS] (limit <bytes>)? => path::to::handler,` per command.
///
/// - `Kind` is a [`Kind`] variant: `Query`, `Mutation` or `Quiet`.
/// - The classes are [`Windows`] constants: `MAIN`, `POPOUT`, `DIALOG`, `WINDOW` (those three) and `TRAY` (tray
///   popovers, never part of `WINDOW`).
/// - `limit` is the largest request in bytes ([`DEFAULT_LIMIT`] when omitted); [`KIB`] and [`MIB`] help.
/// - The wire name is the handler's last path segment; doc comments on entries are allowed.
///
/// The head names the `static` [`Table`]:
///
/// ```ignore
/// paddock_commands::command_table! {
///     pub(crate) static COMMANDS;
///     Query [WINDOW] => workspace::summary,
/// }
/// ```
///
/// The table is validated at compile time ([`Table::new`]): a duplicate name, a command callable from no window class,
/// a name that is not `lower_snake_case` or a limit outside [`MIN_LIMIT`]..=[`MAX_LIMIT`] does not compile.
///
/// A table can also be **composed** of other tables (`static NAME = [A, B, ...];`): an app folds the tables of its parts
/// into one, validated the same way, so a command two parts both declare does not compile.
///
/// ```text
/// mod health {
///     paddock_commands::command_table! {
///         pub static HEALTH;
///         Query [WINDOW] => health::health_snapshot,
///     }
/// }
/// mod jobs {
///     paddock_commands::command_table! {
///         pub static JOBS;
///         Mutation [WINDOW] => jobs::job_cancel,
///     }
/// }
/// paddock_commands::command_table! {
///     /// Every command of the shell.
///     pub static SHELL = [health::HEALTH, jobs::JOBS];
/// }
/// assert_eq!(SHELL.specs().len(), 2);
/// assert_eq!(SHELL.kind_of("job_cancel"), paddock_commands::Kind::Mutation);
/// ```
///
/// Two parts naming the same command do not compile:
///
/// ```text
/// mod a { paddock_commands::command_table! { pub static A; Query [WINDOW] => a::status, } }
/// mod b { paddock_commands::command_table! { pub static B; Query [MAIN] => b::status, } }
/// paddock_commands::command_table! { pub static BOTH = [a::A, b::B]; }
/// ```
///
/// **Dialog markers** (ADR 0026 §3). A leaf table also emits a module `dialog_callable` beside it (so one leaf table per
/// module) with a [`DialogCallable`] constant for every command open to dialogs (`DIALOG` or `WINDOW`) and `ALL`, their
/// names. A dialog contract (`paddock_dialogs::dialogs!`) names the marker, so naming a command that is not in the table
/// or not open to dialogs does not compile:
///
/// ```text
/// paddock_commands::command_table! {
///     pub static COMMANDS;
///     Query [MAIN | DIALOG] => app::app_status,
///     Mutation [MAIN] => app::app_quit,
/// }
/// assert_eq!(dialog_callable::app_status, paddock_commands::DialogCallable::__command("app_status"));
/// assert_eq!(dialog_callable::ALL, ["app_status"]);
/// const SETTINGS: paddock_commands::DialogCallable = paddock_commands::prefix(dialog_callable::ALL, "app_");
/// assert_eq!(SETTINGS.wire(), "app_*");
/// ```
///
/// ```text
/// paddock_commands::command_table! {
///     pub static COMMANDS;
///     Mutation [MAIN] => app::app_quit,
/// }
/// let closed_to_dialogs = dialog_callable::app_quit;
/// ```
///
/// ```text
/// paddock_commands::command_table! {
///     pub static COMMANDS;
///     Query [WINDOW] => app::app_status,
/// }
/// const NONE: paddock_commands::DialogCallable = paddock_commands::prefix(dialog_callable::ALL, "settings_");
/// ```
#[macro_export]
macro_rules! command_table {
    (
        $(#[$table_meta:meta])* $vis:vis static $table:ident = [ $($part:path),* $(,)? ] $(;)?
    ) => {
        $(#[$table_meta])*
        $vis static $table: $crate::Table = {
            const PARTS: &[&$crate::Table] = &[ $( &$part ),* ];
            const N: usize = $crate::table::total(PARTS);
            static SPECS: [$crate::Spec; N] = $crate::table::concat::<N>(PARTS);
            $crate::Table::new(&SPECS)
        };
    };
    (
        $(#[$table_meta:meta])* $vis:vis static $table:ident;
        $( $(#[$doc:meta])* $kind:ident [$($win:ident)|+] $(limit $limit:expr)? => $($seg:ident)::+ ),* $(,)?
    ) => {
        $(#[$table_meta])*
        $vis static $table: $crate::Table = $crate::Table::new(dialog_callable::SPECS);

        /// The markers of the commands of this table open to dialogs (ADR 0026 §3): a dialog contract names
        /// `dialog_callable::<command>`, so a command that is misspelt, removed or closed to dialogs does not compile.
        #[allow(non_upper_case_globals, unused_imports, dead_code)]
        $vis mod dialog_callable {
            use super::*;
            #[doc(hidden)]
            pub const SPECS: &[$crate::Spec] = &[
                $( $crate::Spec::new(
                    stringify!($($seg)::+),
                    $crate::Kind::$kind,
                    $crate::Windows::NONE $(.with($crate::Windows::$win))+,
                    $crate::limit(&[$($limit)?]),
                ), )*
            ];
            const COUNT: usize = $crate::table::dialog_count(SPECS);
            /// Every command of the table open to dialogs, in table order (what a `prefix*` entry is checked against).
            pub const ALL: &[&str] = &$crate::table::dialog_names::<COUNT>(SPECS);
            $( $crate::__dialog_marker! { [$($win)+] $($seg)::+ } )*
        }
    };
}

/// One `dialog_callable` marker for a command whose window classes open it to dialogs (`DIALOG` or `WINDOW`), none
/// otherwise. Used by [`command_table!`].
#[doc(hidden)]
#[macro_export]
macro_rules! __dialog_marker {
    ([$($win:ident)*] $first:ident :: $($rest:ident)::+) => { $crate::__dialog_marker! { [$($win)*] $($rest)::+ } };
    ([] $name:ident) => {};
    ([DIALOG $($win:ident)*] $name:ident) => {
        #[doc = concat!("The command `", stringify!($name), "`, open to dialogs.")]
        pub const $name: $crate::DialogCallable = $crate::DialogCallable::__command(stringify!($name));
    };
    ([WINDOW $($win:ident)*] $name:ident) => { $crate::__dialog_marker! { [DIALOG] $name } };
    ([$other:ident $($win:ident)*] $name:ident) => { $crate::__dialog_marker! { [$($win)*] $name } };
}

#[cfg(test)]
mod tests;
