//! Windows, 32-bit: .NET Framework and modern .NET. The method's number lies on the stack, and the hook takes it away (`ret 4`).
//!
//! .NET's compiler counts on every register here, also on those that an ordinary call may change. A `float` or `double` result lies on the x87 stack.
//! Our own code must find that stack empty, and the method must find its value again: it is put aside with all its 80 bits. Whether there is one says
//! the field TOP of the status word: 0 when the stack is empty, 7 with one value.

use super::{on_enter, on_leave, on_tail, Hooks};
use std::arch::naked_asm;

macro_rules! hook {
    ($(#[$about:meta])* $name:ident, $to:ident $(, $damage:literal)*) => {
        $(#[$about])*
        #[unsafe(naked)]
        pub unsafe extern "C" fn $name() {
            naked_asm!(
                // The frame by EBP is how 32-bit Windows walks over this function.
                "push ebp",
                "mov ebp, esp",
                "pushfd",
                "cld",
                "push eax",
                "push ecx",
                "push edx",
                // Below EDX at -16: the mark at -20, ten bytes of the x87 value at -32, eight XMM registers from -160.
                "sub esp, 144",
                "movups [ebp - 160], xmm0",
                "movups [ebp - 144], xmm1",
                "movups [ebp - 128], xmm2",
                "movups [ebp - 112], xmm3",
                "movups [ebp - 96], xmm4",
                "movups [ebp - 80], xmm5",
                "movups [ebp - 64], xmm6",
                "movups [ebp - 48], xmm7",
                "fnstsw ax",
                "and eax, 0x3800",
                "mov [ebp - 20], eax",
                "jz 2f",
                "fstp tbyte ptr [ebp - 32]",
                "2:",
                "push dword ptr [ebp + 8]",
                "call {to}",
                "add esp, 4",
                "cmp dword ptr [ebp - 20], 0",
                "je 3f",
                "fld tbyte ptr [ebp - 32]",
                "3:",
                "movups xmm7, [ebp - 48]",
                "movups xmm6, [ebp - 64]",
                "movups xmm5, [ebp - 80]",
                "movups xmm4, [ebp - 96]",
                "movups xmm3, [ebp - 112]",
                "movups xmm2, [ebp - 128]",
                "movups xmm1, [ebp - 144]",
                "movups xmm0, [ebp - 160]",
                "lea esp, [ebp - 16]",
                "pop edx",
                "pop ecx",
                "pop eax",
                "popfd",
                "pop ebp",
                $($damage,)*
                "ret 4",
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
    /// Destroys a result in EAX: for the checker. The x87 stack has to keep its height, or .NET itself would fail.
    leave_damaging,
    on_leave,
    "mov eax, 1"
);

pub const HOOKS: Option<Hooks> = Some(Hooks { enter, leave, tail });
