//! The three pieces of machine code that .NET calls at each enter, each end and each tail call of a counted method.
//!
//! .NET calls them in the middle of the method, outside every ordinary calling convention: what the method has in its registers must still be there
//! afterwards. The rules are those of .NET's compiler (`src/coreclr/jit/target*.h` of release 10.0, `RBM_PROFILER_*`), and the same ones hold for
//! .NET Framework 4.8:
//!
//! | System | The method's number | What has to come back |
//! |---|---|---|
//! | Windows, 64-bit | RCX | everything that a call may change |
//! | Windows, 32-bit | on the stack; the hook takes it away | every register, and a result on the x87 stack |
//! | Linux, 64-bit Intel | R14 at an enter, RDI at an end | the argument registers; RAX, RDX, XMM0 and XMM1 |
//! | macOS and Linux, ARM | X10 | X0 to X8, Q0 to Q7 |
//!
//! Each hook tells the system how to walk over it (`.cfi_*`, `.seh_*`, a frame by EBP), so that a debugger and a crash report see who called.

use super::calls::{on_enter, on_leave, on_tail};

/// The addresses that .NET gets.
#[derive(Debug, Clone, Copy)]
pub struct Hooks {
    pub enter: unsafe extern "C" fn(),
    pub leave: unsafe extern "C" fn(),
    pub tail: unsafe extern "C" fn(),
}

#[cfg(all(unix, target_arch = "aarch64"))]
mod arm64_unix;
#[cfg(all(unix, target_arch = "aarch64"))]
use arm64_unix as here;

#[cfg(all(unix, target_arch = "x86_64"))]
mod x64_unix;
#[cfg(all(unix, target_arch = "x86_64"))]
use x64_unix as here;

#[cfg(all(windows, target_arch = "x86_64"))]
mod x64_windows;
#[cfg(all(windows, target_arch = "x86_64"))]
use x64_windows as here;

#[cfg(all(windows, target_arch = "x86"))]
mod x86_windows;
#[cfg(all(windows, target_arch = "x86"))]
use x86_windows as here;

#[cfg(not(any(
    all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
    all(windows, any(target_arch = "x86_64", target_arch = "x86"))
)))]
mod here {
    //! No hooks for this processor: the library then refuses to start instead of counting nothing.
    pub const HOOKS: Option<super::Hooks> = None;
}

/// The hooks of this system; `None` when there are none.
pub const HOOKS: Option<Hooks> = here::HOOKS;

/// The same with an end that destroys the method's result.
#[cfg(feature = "red-proof")]
pub const DAMAGING: Option<Hooks> = match HOOKS {
    Some(hooks) => Some(Hooks {
        leave: here::leave_damaging,
        ..hooks
    }),
    None => None,
};
