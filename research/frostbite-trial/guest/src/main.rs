//! Digits classifier guest: 64 -> 32 (ReLU) -> 10, int8 weights, Q16 scales.
//!
//! Control block ABI follows Cauldron's templates (FBM1 at scratch offset 0).
//! Weights live in segment 1 (a separate account in Frostbite), not in the ELF.
//! Output: 10 i32 logits (Q8) followed by the argmax class as an i32.
//!
//! Build without features: matmul runs as plain RISC-V instructions.
//! Build with `--features syscall`: matmul goes through ecall 130 (the Frostbite
//! MATMUL_I8_I32 accelerator), as Cauldron's mlp template does.
#![no_std]
#![no_main]

use core::panic::PanicInfo;

mod config;
use config::*;

const STACK_PTR: usize = 0x3C000;
const HIDDEN_OFFSET: u64 = 0x3000;
const WEIGHTS_BASE: u64 = 1 << 28;

const FBM1_MAGIC: u32 = 0x314D_4246;
const CTRL_MAGIC: u64 = 0;
const CTRL_ABI_VERSION: u64 = 4;
const CTRL_STATUS: u64 = 12;
const CTRL_INPUT_PTR: u64 = 16;
const CTRL_INPUT_LEN: u64 = 20;
const CTRL_OUTPUT_PTR: u64 = 24;
const CTRL_OUTPUT_LEN: u64 = 28;

const ERR_OK: u32 = 0;
const ERR_CTRL: u32 = 1;
const ERR_INPUT_BOUNDS: u32 = 4;

const SYSCALL_EXIT: u64 = 93;
#[cfg(feature = "syscall")]
const SYSCALL_MATMUL_I8_I32: u64 = 130;

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    unsafe { core::arch::asm!("ebreak") };
    loop {}
}

#[unsafe(naked)]
#[no_mangle]
pub unsafe extern "C" fn _start() -> ! {
    core::arch::naked_asm!(
        "li sp, {stack_ptr}",
        "j {rust_main}",
        stack_ptr = const STACK_PTR,
        rust_main = sym rust_main,
    );
}

unsafe fn sys_exit(code: u32) -> ! {
    core::arch::asm!("ecall", in("a0") code as u64, in("a7") SYSCALL_EXIT, options(noreturn));
}

#[inline(always)]
unsafe fn rd_u32(addr: u64) -> u32 {
    (addr as *const u32).read_volatile()
}

#[inline(always)]
unsafe fn wr_u32(addr: u64, v: u32) {
    (addr as *mut u32).write_volatile(v)
}

/// out[j] = ((sum_i x[i] * w[j*n + i]) * scale_q16) >> 16, for j in 0..d.
#[cfg(not(feature = "syscall"))]
unsafe fn matmul_i8_i32(out: u64, x: u64, w: u64, scale_q16: i32, n: usize, d: usize) {
    let x = core::slice::from_raw_parts(x as *const i32, n);
    let w = core::slice::from_raw_parts(w as *const i8, n * d);
    let out = core::slice::from_raw_parts_mut(out as *mut i32, d);
    for j in 0..d {
        let row = &w[j * n..(j + 1) * n];
        let mut acc: i32 = 0;
        for i in 0..n {
            acc = acc.wrapping_add(x[i].wrapping_mul(row[i] as i32));
        }
        out[j] = ((acc as i64 * scale_q16 as i64) >> 16) as i32;
    }
}

#[cfg(feature = "syscall")]
unsafe fn matmul_i8_i32(out: u64, x: u64, w: u64, scale_q16: i32, n: usize, d: usize) {
    core::arch::asm!(
        "ecall",
        inout("a0") out => _,
        in("a1") x,
        in("a2") w,
        in("a3") scale_q16 as i64 as u64,
        in("a4") n as u64,
        in("a5") d as u64,
        in("a7") SYSCALL_MATMUL_I8_I32,
        options(nostack)
    );
}

#[no_mangle]
pub extern "C" fn rust_main() -> ! {
    unsafe {
        if rd_u32(CTRL_MAGIC) != FBM1_MAGIC || rd_u32(CTRL_ABI_VERSION) != 1 {
            wr_u32(CTRL_STATUS, ERR_CTRL);
            sys_exit(ERR_CTRL);
        }
        let input_ptr = rd_u32(CTRL_INPUT_PTR) as u64;
        let input_len = rd_u32(CTRL_INPUT_LEN) as usize;
        let output_ptr = rd_u32(CTRL_OUTPUT_PTR) as u64;
        if input_len < INPUT_DIM * 4 {
            wr_u32(CTRL_STATUS, ERR_INPUT_BOUNDS);
            sys_exit(ERR_INPUT_BOUNDS);
        }

        let w1 = WEIGHTS_BASE;
        let b1 = w1 + (INPUT_DIM * HIDDEN_DIM) as u64;
        let w2 = b1 + (HIDDEN_DIM * 4) as u64;
        let b2 = w2 + (HIDDEN_DIM * OUTPUT_DIM) as u64;

        matmul_i8_i32(HIDDEN_OFFSET, input_ptr, w1, W1_SCALE_Q16, INPUT_DIM, HIDDEN_DIM);
        for h in 0..HIDDEN_DIM as u64 {
            let a = HIDDEN_OFFSET + h * 4;
            let v = (rd_u32(a) as i32).wrapping_add(rd_u32(b1 + h * 4) as i32);
            wr_u32(a, if v > 0 { v as u32 } else { 0 });
        }

        matmul_i8_i32(output_ptr, HIDDEN_OFFSET, w2, W2_SCALE_Q16, HIDDEN_DIM, OUTPUT_DIM);
        let mut best = 0u32;
        let mut best_v = i32::MIN;
        for o in 0..OUTPUT_DIM as u64 {
            let a = output_ptr + o * 4;
            let v = (rd_u32(a) as i32).wrapping_add(rd_u32(b2 + o * 4) as i32);
            wr_u32(a, v as u32);
            if v > best_v {
                best_v = v;
                best = o as u32;
            }
        }
        wr_u32(output_ptr + (OUTPUT_DIM * 4) as u64, best);

        wr_u32(CTRL_OUTPUT_LEN, ((OUTPUT_DIM + 1) * 4) as u32);
        wr_u32(CTRL_STATUS, ERR_OK);
        sys_exit(ERR_OK);
    }
}
