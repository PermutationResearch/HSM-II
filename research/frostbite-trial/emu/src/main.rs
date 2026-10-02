//! Minimal RV64IMC interpreter with a Frostbite-shaped memory map, used to run the
//! digits guest over every test vector and count retired instructions.
//!
//! Memory: segment 0 (addr >> 28 == 0) = 256 KiB scratch RAM holding the control
//! block, input, output, stack and the guest image at 0x4000. Segment 1 = weights
//! (read-only). Syscalls: 93 exit, 130 MATMUL_I8_I32 (semantics as in the guest's
//! software fallback; Frostbite's exact semantics are not published).

use std::env;
use std::fs;
use std::process::ExitCode;

const RAM_BYTES: usize = 256 * 1024;
const INPUT_PTR: u64 = 0x1000;
const OUTPUT_PTR: u64 = 0x2000;
const INPUT_DIM: usize = 64;
const MAX_STEPS: u64 = 50_000_000;

struct Vm {
    x: [u64; 32],
    pc: u64,
    ram: Vec<u8>,
    weights: Vec<u8>,
    retired: u64,
    syscall_macs: u64,
    syscalls: u64,
    exit: Option<u64>,
}

type R<T> = Result<T, String>;

fn sext(v: u64, bits: u32) -> u64 {
    let s = 64 - bits;
    (((v << s) as i64) >> s) as u64
}

impl Vm {
    fn slot(&self, addr: u64, len: usize) -> R<(bool, usize)> {
        let seg = addr >> 28;
        let off = (addr & 0x0FFF_FFFF) as usize;
        let size = match seg {
            0 => self.ram.len(),
            1 => self.weights.len(),
            _ => return Err(format!("unmapped segment {seg} at {addr:#x} pc={:#x}", self.pc)),
        };
        if off.checked_add(len).map_or(true, |end| end > size) {
            return Err(format!("out of bounds {addr:#x}+{len} pc={:#x}", self.pc));
        }
        Ok((seg == 0, off))
    }

    fn load(&self, addr: u64, len: usize) -> R<u64> {
        let (is_ram, off) = self.slot(addr, len)?;
        let mem = if is_ram { &self.ram } else { &self.weights };
        let mut buf = [0u8; 8];
        buf[..len].copy_from_slice(&mem[off..off + len]);
        Ok(u64::from_le_bytes(buf))
    }

    fn store(&mut self, addr: u64, len: usize, v: u64) -> R<()> {
        let (is_ram, off) = self.slot(addr, len)?;
        if !is_ram {
            return Err(format!("write to read-only weights {addr:#x} pc={:#x}", self.pc));
        }
        self.ram[off..off + len].copy_from_slice(&v.to_le_bytes()[..len]);
        Ok(())
    }

    fn set(&mut self, rd: usize, v: u64) {
        if rd != 0 {
            self.x[rd] = v;
        }
    }

    fn ecall(&mut self) -> R<()> {
        match self.x[17] {
            93 => self.exit = Some(self.x[10]),
            130 => {
                let [out, xp, wp, n, d] = [self.x[10], self.x[11], self.x[12], self.x[14], self.x[15]];
                let scale = self.x[13] as i32 as i64;
                for j in 0..d {
                    let mut acc: i32 = 0;
                    for i in 0..n {
                        let xv = self.load(xp + i * 4, 4)? as u32 as i32;
                        let wv = self.load(wp + j * n + i, 1)? as u8 as i8 as i32;
                        acc = acc.wrapping_add(xv.wrapping_mul(wv));
                    }
                    let v = ((acc as i64 * scale) >> 16) as i32;
                    self.store(out + j * 4, 4, v as u32 as u64)?;
                }
                self.syscalls += 1;
                self.syscall_macs += n * d;
            }
            id => return Err(format!("unknown syscall {id} pc={:#x}", self.pc)),
        }
        Ok(())
    }

    fn step(&mut self) -> R<()> {
        let lo = self.load(self.pc, 2)? as u32;
        if lo & 3 != 3 {
            self.exec16(lo)?;
        } else {
            let hi = self.load(self.pc + 2, 2)? as u32;
            self.exec32(lo | (hi << 16))?;
        }
        self.retired += 1;
        Ok(())
    }

    fn alu(&self, f3: u32, alt: bool, a: u64, b: u64, word: bool) -> u64 {
        let sh = if word { b & 31 } else { b & 63 } as u32;
        let r = match f3 {
            0 => if alt { a.wrapping_sub(b) } else { a.wrapping_add(b) },
            1 => a << sh,
            2 => ((a as i64) < (b as i64)) as u64,
            3 => (a < b) as u64,
            4 => a ^ b,
            5 => {
                if word {
                    if alt { ((a as i32) >> sh) as u64 } else { ((a as u32) >> sh) as u64 }
                } else if alt {
                    ((a as i64) >> sh) as u64
                } else {
                    a >> sh
                }
            }
            6 => a | b,
            _ => a & b,
        };
        if word { sext(r, 32) } else { r }
    }

    fn muldiv(f3: u32, a: u64, b: u64, word: bool) -> u64 {
        if word {
            let (sa, sb, ua, ub) = (a as i32, b as i32, a as u32, b as u32);
            let r: u32 = match f3 {
                0 => sa.wrapping_mul(sb) as u32,
                4 => if sb == 0 { u32::MAX } else { sa.wrapping_div(sb) as u32 },
                5 => if ub == 0 { u32::MAX } else { ua / ub },
                6 => if sb == 0 { sa as u32 } else { sa.wrapping_rem(sb) as u32 },
                _ => if ub == 0 { ua } else { ua % ub },
            };
            return sext(r as u64, 32);
        }
        let (sa, sb) = (a as i64, b as i64);
        match f3 {
            0 => a.wrapping_mul(b),
            1 => ((sa as i128 * sb as i128) >> 64) as u64,
            2 => ((sa as i128 * b as i128) >> 64) as u64,
            3 => ((a as u128 * b as u128) >> 64) as u64,
            4 => if sb == 0 { u64::MAX } else { sa.wrapping_div(sb) as u64 },
            5 => if b == 0 { u64::MAX } else { a / b },
            6 => if sb == 0 { a } else { sa.wrapping_rem(sb) as u64 },
            _ => if b == 0 { a } else { a % b },
        }
    }

    fn exec32(&mut self, i: u32) -> R<()> {
        let rd = ((i >> 7) & 31) as usize;
        let rs1 = ((i >> 15) & 31) as usize;
        let rs2 = ((i >> 20) & 31) as usize;
        let f3 = (i >> 12) & 7;
        let f7 = i >> 25;
        let a = self.x[rs1];
        let b = self.x[rs2];
        let imm_i = sext((i >> 20) as u64, 12);
        let imm_s = sext((((i >> 25) << 5) | ((i >> 7) & 31)) as u64, 12);
        let mut next = self.pc.wrapping_add(4);
        match i & 0x7F {
            0x37 => self.set(rd, sext((i & 0xFFFF_F000) as u64, 32)),
            0x17 => self.set(rd, self.pc.wrapping_add(sext((i & 0xFFFF_F000) as u64, 32))),
            0x6F => {
                let imm = ((i >> 31) << 20) | (((i >> 12) & 0xFF) << 12) | (((i >> 20) & 1) << 11) | (((i >> 21) & 0x3FF) << 1);
                self.set(rd, next);
                next = self.pc.wrapping_add(sext(imm as u64, 21));
            }
            0x67 => {
                let t = a.wrapping_add(imm_i) & !1;
                self.set(rd, next);
                next = t;
            }
            0x63 => {
                let imm = ((i >> 31) << 12) | (((i >> 7) & 1) << 11) | (((i >> 25) & 0x3F) << 5) | (((i >> 8) & 0xF) << 1);
                let take = match f3 {
                    0 => a == b,
                    1 => a != b,
                    4 => (a as i64) < (b as i64),
                    5 => (a as i64) >= (b as i64),
                    6 => a < b,
                    7 => a >= b,
                    _ => return Err(format!("bad branch {i:#010x} pc={:#x}", self.pc)),
                };
                if take {
                    next = self.pc.wrapping_add(sext(imm as u64, 13));
                }
            }
            0x03 => {
                let addr = a.wrapping_add(imm_i);
                let v = match f3 {
                    0 => sext(self.load(addr, 1)?, 8),
                    1 => sext(self.load(addr, 2)?, 16),
                    2 => sext(self.load(addr, 4)?, 32),
                    3 => self.load(addr, 8)?,
                    4 => self.load(addr, 1)?,
                    5 => self.load(addr, 2)?,
                    6 => self.load(addr, 4)?,
                    _ => return Err(format!("bad load {i:#010x} pc={:#x}", self.pc)),
                };
                self.set(rd, v);
            }
            0x23 => {
                let len = match f3 { 0 => 1, 1 => 2, 2 => 4, 3 => 8, _ => return Err(format!("bad store pc={:#x}", self.pc)) };
                self.store(a.wrapping_add(imm_s), len, b)?;
            }
            0x13 => {
                let alt = f3 == 5 && (i >> 30) & 1 == 1;
                let b = if f3 == 1 || f3 == 5 { ((i >> 20) & 63) as u64 } else { imm_i };
                self.set(rd, self.alu(f3, alt, a, b, false));
            }
            0x1B => {
                let alt = f3 == 5 && (i >> 30) & 1 == 1;
                let b = if f3 == 1 || f3 == 5 { ((i >> 20) & 31) as u64 } else { imm_i };
                self.set(rd, self.alu(f3, alt, a, b, true));
            }
            0x33 | 0x3B => {
                let word = i & 0x7F == 0x3B;
                let v = match f7 {
                    0x00 => self.alu(f3, false, a, b, word),
                    0x20 => self.alu(f3, true, a, b, word),
                    0x01 => Self::muldiv(f3, a, b, word),
                    _ => return Err(format!("bad op {i:#010x} pc={:#x}", self.pc)),
                };
                self.set(rd, v);
            }
            0x0F => {}
            0x73 if i == 0x0000_0073 => self.ecall()?,
            0x73 if i == 0x0010_0073 => return Err(format!("ebreak (guest panic) pc={:#x}", self.pc)),
            _ => return Err(format!("unsupported instruction {i:#010x} pc={:#x}", self.pc)),
        }
        self.pc = next;
        Ok(())
    }

    fn exec16(&mut self, i: u32) -> R<()> {
        let i = i as u64;
        let f3 = (i >> 13) & 7;
        let rd = ((i >> 7) & 31) as usize;
        let rs2 = ((i >> 2) & 31) as usize;
        let rdp = 8 + ((i >> 2) & 7) as usize; // rd'/rs2'
        let rs1p = 8 + ((i >> 7) & 7) as usize;
        let imm6 = sext(((i >> 7) & 0x20) | ((i >> 2) & 0x1F), 6);
        let sh6 = ((i >> 7) & 0x20) | ((i >> 2) & 0x1F);
        let mut next = self.pc.wrapping_add(2);
        let bad = |pc: u64| Err(format!("unsupported compressed {i:#06x} pc={pc:#x}"));
        match (i & 3, f3) {
            (0, 0) => {
                let imm = ((i >> 7) & 0x30) | ((i >> 1) & 0x3C0) | ((i >> 4) & 0x4) | ((i >> 2) & 0x8);
                if imm == 0 {
                    return bad(self.pc);
                }
                self.set(rdp, self.x[2].wrapping_add(imm));
            }
            (0, 2) => {
                let imm = ((i >> 7) & 0x38) | ((i << 1) & 0x40) | ((i >> 4) & 0x4);
                let v = sext(self.load(self.x[rs1p].wrapping_add(imm), 4)?, 32);
                self.set(rdp, v);
            }
            (0, 3) => {
                let imm = ((i >> 7) & 0x38) | ((i << 1) & 0xC0);
                let v = self.load(self.x[rs1p].wrapping_add(imm), 8)?;
                self.set(rdp, v);
            }
            (0, 6) => {
                let imm = ((i >> 7) & 0x38) | ((i << 1) & 0x40) | ((i >> 4) & 0x4);
                self.store(self.x[rs1p].wrapping_add(imm), 4, self.x[rdp])?;
            }
            (0, 7) => {
                let imm = ((i >> 7) & 0x38) | ((i << 1) & 0xC0);
                self.store(self.x[rs1p].wrapping_add(imm), 8, self.x[rdp])?;
            }
            (1, 0) => self.set(rd, self.x[rd].wrapping_add(imm6)),
            (1, 1) => {
                if rd == 0 {
                    return bad(self.pc);
                }
                self.set(rd, sext(self.x[rd].wrapping_add(imm6), 32));
            }
            (1, 2) => self.set(rd, imm6),
            (1, 3) if rd == 2 => {
                let imm = ((i >> 3) & 0x200) | ((i >> 2) & 0x10) | ((i << 1) & 0x40) | ((i << 4) & 0x180) | ((i << 3) & 0x20);
                self.set(2, self.x[2].wrapping_add(sext(imm, 10)));
            }
            (1, 3) => self.set(rd, sext(((i << 5) & 0x20000) | ((i << 10) & 0x1F000), 18)),
            (1, 4) => {
                let v = self.x[rs1p];
                let r = match (i >> 10) & 3 {
                    0 => v >> sh6,
                    1 => ((v as i64) >> sh6) as u64,
                    2 => v & imm6,
                    _ => {
                        let b = self.x[rdp];
                        match ((i >> 12) & 1, (i >> 5) & 3) {
                            (0, 0) => v.wrapping_sub(b),
                            (0, 1) => v ^ b,
                            (0, 2) => v | b,
                            (0, 3) => v & b,
                            (1, 0) => sext(v.wrapping_sub(b), 32),
                            (1, 1) => sext(v.wrapping_add(b), 32),
                            _ => return bad(self.pc),
                        }
                    }
                };
                self.set(rs1p, r);
            }
            (1, 5) => {
                let off = ((i >> 1) & 0x800) | ((i >> 7) & 0x10) | ((i >> 1) & 0x300) | ((i << 2) & 0x400)
                    | ((i >> 1) & 0x40) | ((i << 1) & 0x80) | ((i >> 2) & 0xE) | ((i << 3) & 0x20);
                next = self.pc.wrapping_add(sext(off, 12));
            }
            (1, 6) | (1, 7) => {
                let off = ((i >> 4) & 0x100) | ((i >> 7) & 0x18) | ((i << 1) & 0xC0) | ((i >> 2) & 0x6) | ((i << 3) & 0x20);
                let zero = self.x[rs1p] == 0;
                if zero == (f3 == 6) {
                    next = self.pc.wrapping_add(sext(off, 9));
                }
            }
            (2, 0) => self.set(rd, self.x[rd] << sh6),
            (2, 2) => {
                let imm = ((i >> 7) & 0x20) | ((i >> 2) & 0x1C) | ((i << 4) & 0xC0);
                let v = sext(self.load(self.x[2].wrapping_add(imm), 4)?, 32);
                self.set(rd, v);
            }
            (2, 3) => {
                let imm = ((i >> 7) & 0x20) | ((i >> 2) & 0x18) | ((i << 4) & 0x1C0);
                let v = self.load(self.x[2].wrapping_add(imm), 8)?;
                self.set(rd, v);
            }
            (2, 4) => match ((i >> 12) & 1, rd, rs2) {
                (0, 0, 0) => return bad(self.pc),
                (0, _, 0) => next = self.x[rd] & !1,
                (0, _, _) => self.set(rd, self.x[rs2]),
                (1, 0, 0) => return Err(format!("c.ebreak (guest panic) pc={:#x}", self.pc)),
                (1, _, 0) => {
                    let t = self.x[rd] & !1;
                    self.set(1, next);
                    next = t;
                }
                _ => self.set(rd, self.x[rd].wrapping_add(self.x[rs2])),
            },
            (2, 6) => {
                let imm = ((i >> 7) & 0x3C) | ((i >> 1) & 0xC0);
                self.store(self.x[2].wrapping_add(imm), 4, self.x[rs2])?;
            }
            (2, 7) => {
                let imm = ((i >> 7) & 0x38) | ((i >> 1) & 0x1C0);
                self.store(self.x[2].wrapping_add(imm), 8, self.x[rs2])?;
            }
            _ => return bad(self.pc),
        }
        self.pc = next;
        Ok(())
    }
}

fn u16_at(b: &[u8], o: usize) -> usize {
    u16::from_le_bytes([b[o], b[o + 1]]) as usize
}
fn u64_at(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

/// Load PT_LOAD segments of an ELF64 little-endian RISC-V image into scratch RAM.
fn load_elf(elf: &[u8], ram: &mut [u8]) -> R<u64> {
    if &elf[..4] != b"\x7fELF" || elf[4] != 2 || u16_at(elf, 18) != 243 {
        return Err("not an ELF64 RISC-V image".into());
    }
    let (phoff, phentsize, phnum) = (u64_at(elf, 0x20) as usize, u16_at(elf, 0x36), u16_at(elf, 0x38));
    for k in 0..phnum {
        let p = phoff + k * phentsize;
        if u32::from_le_bytes(elf[p..p + 4].try_into().unwrap()) != 1 {
            continue;
        }
        let (off, vaddr, filesz, memsz) =
            (u64_at(elf, p + 8) as usize, u64_at(elf, p + 16) as usize, u64_at(elf, p + 32) as usize, u64_at(elf, p + 40) as usize);
        if vaddr + memsz > ram.len() {
            return Err(format!("segment {vaddr:#x}+{memsz} does not fit scratch RAM"));
        }
        ram[vaddr..vaddr + filesz].copy_from_slice(&elf[off..off + filesz]);
        ram[vaddr + filesz..vaddr + memsz].fill(0);
    }
    Ok(u64_at(elf, 0x18))
}

fn i32s(b: &[u8]) -> Vec<i32> {
    b.chunks_exact(4).map(|c| i32::from_le_bytes(c.try_into().unwrap())).collect()
}

fn run() -> R<()> {
    let args: Vec<String> = env::args().collect();
    // Optional 3rd arg: bytes of header in front of the weights (12 for Cauldron's RVCD v1).
    if args.len() != 3 && args.len() != 4 {
        return Err("usage: fbemu <guest.elf> <build-dir> [weights-data-offset]".into());
    }
    let data_offset: usize = match args.get(3) {
        Some(v) => v.parse().map_err(|_| format!("bad weights-data-offset {v}"))?,
        None => 0,
    };
    let rd = |p: &str| fs::read(p).map_err(|e| format!("{p}: {e}"));
    let elf = rd(&args[1])?;
    let dir = &args[2];
    let mut weights = vec![0u8; data_offset];
    weights.extend(rd(&format!("{dir}/weights.bin"))?);
    let inputs = i32s(&rd(&format!("{dir}/inputs.bin"))?);
    let expected = i32s(&rd(&format!("{dir}/expected.bin"))?);
    let labels = i32s(&rd(&format!("{dir}/labels.bin"))?);
    let n = labels.len();
    let out_dim = expected.len() / n;

    let mut image = vec![0u8; RAM_BYTES];
    let entry = load_elf(&elf, &mut image)?;

    let (mut mismatches, mut correct) = (0usize, 0usize);
    let (mut min_i, mut max_i, mut sum_i) = (u64::MAX, 0u64, 0u64);
    let (mut macs, mut calls) = (0u64, 0u64);
    for s in 0..n {
        let mut vm = Vm { x: [0; 32], pc: entry, ram: image.clone(), weights: weights.clone(), retired: 0, syscall_macs: 0, syscalls: 0, exit: None };
        for (o, v) in [(0, 0x314D_4246u32), (4, 1), (16, INPUT_PTR as u32), (20, (INPUT_DIM * 4) as u32), (24, OUTPUT_PTR as u32), (28, 0)] {
            vm.store(o, 4, v as u64)?;
        }
        for (k, v) in inputs[s * INPUT_DIM..(s + 1) * INPUT_DIM].iter().enumerate() {
            vm.store(INPUT_PTR + 4 * k as u64, 4, *v as u32 as u64)?;
        }
        while vm.exit.is_none() {
            if vm.retired >= MAX_STEPS {
                return Err(format!("sample {s}: exceeded {MAX_STEPS} instructions"));
            }
            vm.step().map_err(|e| format!("sample {s}: {e}"))?;
        }
        let status = vm.load(12, 4)?;
        if vm.exit != Some(0) || status != 0 {
            return Err(format!("sample {s}: exit={:?} status={status}", vm.exit));
        }
        let got: Vec<i32> = (0..out_dim).map(|o| vm.load(OUTPUT_PTR + 4 * o as u64, 4).unwrap() as u32 as i32).collect();
        // Host-side argmax, first maximum wins (same rule as numpy argmax).
        let class = (0..out_dim).fold(0, |b, o| if got[o] > got[b] { o } else { b }) as i32;
        if got[..] != expected[s * out_dim..(s + 1) * out_dim] {
            mismatches += 1;
            if mismatches <= 3 {
                eprintln!("sample {s}: got {got:?} want {:?}", &expected[s * out_dim..(s + 1) * out_dim]);
            }
        }
        correct += (class == labels[s]) as usize;
        min_i = min_i.min(vm.retired);
        max_i = max_i.max(vm.retired);
        sum_i += vm.retired;
        macs = vm.syscall_macs;
        calls = vm.syscalls;
    }

    // Cost model fitted to Frostbite's published devnet CSV (2026-02-10): the
    // syscall-free templates give ~102 CU per guest instruction + ~2.8k base;
    // syscall templates imply ~12-28 CU per accelerated MAC. Estimate only.
    let mean = sum_i as f64 / n as f64;
    let cu_lo = 2_811.0 + 102.0 * mean + 12.0 * macs as f64;
    let cu_hi = 2_811.0 + 102.0 * mean + 28.0 * macs as f64;
    println!("guest            {}", args[1]);
    println!("samples          {n}");
    println!("logit mismatches {mismatches} (vs Python integer reference)");
    println!("accuracy         {:.2}% ({correct}/{n})", 100.0 * correct as f64 / n as f64);
    println!("instructions     min {min_i} / mean {mean:.0} / max {max_i}");
    println!("accel syscalls   {calls} ({macs} MACs per inference)");
    println!("est. CU          {:.0}..{:.0} per inference (1.4M CU = one tx limit)", cu_lo, cu_hi);
    if mismatches != 0 {
        return Err(format!("{mismatches} samples disagree with the reference"));
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
