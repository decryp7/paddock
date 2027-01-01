//! Linux on 64-bit Intel and AMD. The method's number comes in R14 at an enter (a register that our own code gives back), and in RDI at an end.

use super::{on_enter, on_leave, on_tail, Hooks};
use std::arch::naked_asm;

macro_rules! hook {
    ($(#[$about:meta])* $name:ident, $number:literal, $to:ident $(, $damage:literal)*) => {
        $(#[$about])*
        #[unsafe(naked)]
        pub unsafe extern "C" fn $name() {
            naked_asm!(
                ".cfi_startproc",
                // With the address of the caller this is a multiple of 16, as every call wants it.
                "sub rsp, 200",
                ".cfi_adjust_cfa_offset 200",
                "movaps [rsp], xmm0",
                "movaps [rsp + 16], xmm1",
                "movaps [rsp + 32], xmm2",
                "movaps [rsp + 48], xmm3",
                "movaps [rsp + 64], xmm4",
                "movaps [rsp + 80], xmm5",
                "movaps [rsp + 96], xmm6",
                "movaps [rsp + 112], xmm7",
                "mov [rsp + 128], rax",
                "mov [rsp + 136], rdi",
                "mov [rsp + 144], rsi",
                "mov [rsp + 152], rdx",
                "mov [rsp + 160], rcx",
                "mov [rsp + 168], r8",
                "mov [rsp + 176], r9",
                "mov [rsp + 184], r10",
                "mov [rsp + 192], r11",
                concat!("mov rdi, ", $number),
                "call {to}",
                "mov r11, [rsp + 192]",
                "mov r10, [rsp + 184]",
                "mov r9, [rsp + 176]",
                "mov r8, [rsp + 168]",
                "mov rcx, [rsp + 160]",
                "mov rdx, [rsp + 152]",
                "mov rsi, [rsp + 144]",
                "mov rdi, [rsp + 136]",
                "mov rax, [rsp + 128]",
                "movaps xmm7, [rsp + 112]",
                "movaps xmm6, [rsp + 96]",
                "movaps xmm5, [rsp + 80]",
                "movaps xmm4, [rsp + 64]",
                "movaps xmm3, [rsp + 48]",
                "movaps xmm2, [rsp + 32]",
                "movaps xmm1, [rsp + 16]",
                "movaps xmm0, [rsp]",
                "add rsp, 200",
                ".cfi_adjust_cfa_offset -200",
                $($damage,)*
                "ret",
                ".cfi_endproc",
                to = sym $to,
            )
        }
    };
}

hook!(enter, "r14", on_enter);
hook!(leave, "rdi", on_leave);
hook!(tail, "rdi", on_tail);
#[cfg(feature = "red-proof")]
hook!(
    /// Destroys the result: for the checker.
    leave_damaging,
    "rdi",
    on_leave,
    "mov eax, 1",
    "pcmpeqd xmm0, xmm0"
);

pub const HOOKS: Option<Hooks> = Some(Hooks { enter, leave, tail });
