// Does a firmware start a disk of microvm's? Nothing is downloaded: the disk is
// laid out as that of a -uefi image (`microvm uefi-disk`), but its boot program
// is our own kernel and it holds no system. The kernel finds no root, stops, and
// leaves its last words in the firmware's settings (efi-pstore), where they are
// looked for.
//
//   node kernel/try-firmware.mjs KERNEL MICROVM          Apple's firmware
//   node kernel/try-firmware.mjs KERNEL MICROVM --qemu   AAVMF in QEMU, on Linux
import { execFileSync, spawn } from "node:child_process";
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";

const [kernel, microvm, qemu] = process.argv.slice(2);
if (!kernel || !microvm) throw new Error("try-firmware.mjs KERNEL MICROVM [--qemu]");

/** A FAT32 file system of 64 MiB that holds `boot` as EFI/BOOT/BOOTAA64.EFI. */
function partition(boot) {
  const [sectors, reserved, perFat] = [131_072, 32, 1024];
  const data = reserved + 2 * perFat;
  const out = Buffer.alloc(sectors * 512);
  // One sector to a cluster; the first cluster is number 2.
  const at = (cluster) => (data + cluster - 2) * 512;
  const b = out.subarray(0, 512);
  b.set([0xeb, 0x58, 0x90]);
  b.write("microvm ", 3);
  b.writeUInt16LE(512, 11);
  b[13] = 1;
  b.writeUInt16LE(reserved, 14);
  b[16] = 2;
  b[21] = 0xf8;
  b.writeUInt32LE(sectors, 32);
  b.writeUInt32LE(perFat, 36);
  b.writeUInt32LE(2, 44);
  b.writeUInt16LE(1, 48);
  b.writeUInt16LE(6, 50);
  b[66] = 0x29;
  b.write("MICROVM    FAT32   ", 71);
  b.writeUInt16LE(0xaa55, 510);
  out.copy(out, 6 * 512, 0, 512);
  const info = out.subarray(512, 1024);
  info.writeUInt32LE(0x41615252, 0);
  info.writeUInt32LE(0x61417272, 484);
  info.writeUInt32LE(0xffffffff, 488);
  info.writeUInt32LE(0xffffffff, 492);
  info.writeUInt32LE(0xaa550000, 508);

  const table = out.subarray(reserved * 512, (reserved + perFat) * 512);
  const END = 0x0fffffff;
  [0x0ffffff8, END, END, END, END].forEach((v, i) => table.writeUInt32LE(v, i * 4));
  const clusters = Math.ceil(boot.length / 512);
  for (let i = 0; i < clusters; i++) {
    table.writeUInt32LE(i + 1 < clusters ? 6 + i : END, (5 + i) * 4);
  }
  table.copy(out, (reserved + perFat) * 512);

  const entry = (cluster, slot, name, kind, first, size = 0) => {
    const e = out.subarray(at(cluster) + slot * 32, at(cluster) + slot * 32 + 32);
    e.write(name.padEnd(11), 0, "latin1");
    e[11] = kind;
    e.writeUInt16LE(first >>> 16, 20);
    e.writeUInt16LE(first & 0xffff, 26);
    e.writeUInt32LE(size, 28);
  };
  // The root is cluster 2, EFI is 3, BOOT is 4 and the program starts at 5.
  entry(2, 0, "EFI", 0x10, 3);
  entry(3, 0, ".", 0x10, 3);
  entry(3, 1, "..", 0x10, 0);
  entry(3, 2, "BOOT", 0x10, 4);
  entry(4, 0, ".", 0x10, 4);
  entry(4, 1, "..", 0x10, 3);
  entry(4, 2, "BOOTAA64EFI", 0x20, 5, boot.length);
  boot.copy(out, at(5));
  return out;
}

// Short, as the path of a socket may have 104 characters.
const top = mkdtempSync("/tmp/mvfw-");
const env = { ...process.env, MICROVM_HOME: `${top}/home` };
writeFileSync(`${top}/esp`, partition(readFileSync(kernel)));
writeFileSync(`${top}/root`, Buffer.alloc(1 << 20));
execFileSync(microvm, ["uefi-disk", `${top}/root`, `${top}/esp`, `${top}/disk`], { env });

const name = `firmware-${process.pid}`;
let settings;
let command;
if (qemu) {
  settings = `${top}/settings`;
  copyFileSync("/usr/share/AAVMF/AAVMF_VARS.fd", settings);
  command = [
    "qemu-system-aarch64",
    ...["-M", "virt", "-cpu", "cortex-a72", "-m", "1024", "-display", "none", "-monitor", "none"],
    ...["-drive", "if=pflash,format=raw,readonly=on,file=/usr/share/AAVMF/AAVMF_CODE.fd"],
    ...["-drive", `if=pflash,format=raw,file=${settings}`],
    ...["-drive", `if=virtio,format=raw,file=${top}/disk`],
  ];
} else {
  settings = `${top}/home/machines/${name}/efivars`;
  // A folder of its own, not the one this is run from.
  mkdirSync(`${top}/work`);
  command = [microvm, "start", name, "--dir", `${top}/work`, "--disk", `${top}/disk`, "--own-disk"];
  command.push("--boot-mode", "uefi");
}
const child = spawn(command[0], command.slice(1), { env, stdio: ["ignore", "pipe", "pipe"] });
let said = "";
for (const stream of [child.stdout, child.stderr]) stream.on("data", (d) => (said += d));

// The names that efi-pstore gives what it saves, as the firmware writes names.
const saved = Buffer.from("dump-type", "utf16le");
let found = false;
for (let i = 0; i < 240 && !found && child.exitCode === null; i++) {
  await new Promise((r) => setTimeout(r, 1000));
  found = existsSync(settings) && readFileSync(settings).includes(saved);
}
const written = existsSync(settings);
child.kill("SIGKILL");
if (!qemu) {
  // The keeper of the machine goes on waiting for a system that never comes.
  try {
    execFileSync("/usr/bin/pkill", ["-f", `hold ${name}$`]);
  } catch {
    // It had ended by itself.
  }
}
rmSync(top, { recursive: true, force: true });
if (found) {
  console.log("ok: the firmware started the disk, and the kernel on it ran");
} else {
  console.log(said.trim());
  console.log(
    `FAIL: the kernel left nothing in the firmware's settings (${written ? "which were made" : "which were never made"})`,
  );
  process.exit(1);
}
