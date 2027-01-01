//! Windows, 64-bit: modern .NET and .NET Framework. The method's number comes in RCX, where our own function wants it.

use super::{on_enter, on_leave, on_tail, Hooks};
use std::arch::naked_asm;

macro_rules! hook {
    ($(#[$about:meta])* $name:ident, $to:ident $(, $damage:literal)*) => {
        $(#[$about])*
        #[unsafe(naked)]
        pub unsafe extern "C" fn $name() {
            naked_asm!(
                ".seh_proc {me}",
                // 32 bytes that the called function may use, six XMM registers, seven others. With the address of the caller a multiple of 16.
                "sub rsp, 184",
                ".seh_stackalloc 184",
                ".seh_endprologue",
                "movaps [rsp + 32], xmm0",
                "movaps [rsp + 48], xmm1",
                "movaps [rsp + 64], xmm2",
                "movaps [rsp + 80], xmm3",
                "movaps [rsp + 96], xmm4",
                "movaps [rsp + 112], xmm5",
                "mov [rsp + 128], rax",
                "mov [rsp + 136], rcx",
                "mov [rsp + 144], rdx",
                "mov [rsp + 152], r8",
                "mov [rsp + 160], r9",
                "mov [rsp + 168], r10",
                "mov [rsp + 176], r11",
                "call {to}",
                "mov r11, [rsp + 176]",
                "mov r10, [rsp + 168]",
                "mov r9, [rsp + 160]",
                "mov r8, [rsp + 152]",
                "mov rdx, [rsp + 144]",
                "mov rcx, [rsp + 136]",
                "mov rax, [rsp + 128]",
                "movaps xmm5, [rsp + 112]",
                "movaps xmm4, [rsp + 96]",
                "movaps xmm3, [rsp + 80]",
                "movaps xmm2, [rsp + 64]",
                "movaps xmm1, [rsp + 48]",
                "movaps xmm0, [rsp + 32]",
                $($damage,)*
                "add rsp, 184",
                "ret",
                ".seh_endproc",
                me = sym $name,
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
    "mov eax, 1",
    "pcmpeqd xmm0, xmm0"
);

pub const HOOKS: Option<Hooks> = Some(Hooks { enter, leave, tail });
