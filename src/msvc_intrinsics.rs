// SPDX-License-Identifier: GPL-3.0-only
//! Provides the MSVC `__movsb` intrinsic symbol required by MinHook's C
//! sources when cross-linked with clang-cl/lld-link.

#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(
    ".globl __movsb",
    "__movsb:",
    "push rdi",
    "push rsi",
    "mov rdi, rcx",
    "mov rsi, rdx",
    "mov rcx, r8",
    "rep movsb",
    "pop rsi",
    "pop rdi",
    "ret",
);
