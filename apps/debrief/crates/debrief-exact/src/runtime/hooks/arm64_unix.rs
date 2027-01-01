//! macOS and Linux on ARM. The method's number comes in X10.

use super::{on_enter, on_leave, on_tail, Hooks};
use std::arch::naked_asm;

macro_rules! hook {
    ($(#[$about:meta])* $name:ident, $to:ident $(, $damage:literal)*) => {
        $(#[$about])*
        #[unsafe(naked)]
        pub unsafe extern "C" fn $name() {
            naked_asm!(
                ".cfi_startproc",
                "stp x29, x30, [sp, #-224]!",
                ".cfi_def_cfa_offset 224",
                ".cfi_offset w30, -216",
                ".cfi_offset w29, -224",
                "mov x29, sp",
                "stp x0, x1, [sp, #16]",
                "stp x2, x3, [sp, #32]",
                "stp x4, x5, [sp, #48]",
                "stp x6, x7, [sp, #64]",
                "str x8, [sp, #80]",
                "stp q0, q1, [sp, #96]",
                "stp q2, q3, [sp, #128]",
                "stp q4, q5, [sp, #160]",
                "stp q6, q7, [sp, #192]",
                "mov x0, x10",
                "bl {to}",
                "ldp q6, q7, [sp, #192]",
                "ldp q4, q5, [sp, #160]",
                "ldp q2, q3, [sp, #128]",
                "ldp q0, q1, [sp, #96]",
                "ldr x8, [sp, #80]",
                "ldp x6, x7, [sp, #64]",
                "ldp x4, x5, [sp, #48]",
                "ldp x2, x3, [sp, #32]",
                "ldp x0, x1, [sp, #16]",
                "ldp x29, x30, [sp], #224",
                ".cfi_def_cfa_offset 0",
                ".cfi_restore w30",
                ".cfi_restore w29",
                $($damage,)*
                "ret",
                ".cfi_endproc",
                to = sym $to,
            )
        }
    };
}

hook!(enter, on_enter);
hook!(leave, on_leave);
hook!(tail, on_tail);
#[cfg(feature = "red-proof")]
hook!(
    /// Destroys the result: for the checker.
    leave_damaging,
    on_leave,
    "mov x0, #1",
    "fmov d0, #1.0"
);

pub const HOOKS: Option<Hooks> = Some(Hooks { enter, leave, tail });
