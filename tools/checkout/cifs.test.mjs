// SMB with Linux's own client: a kernel of the distribution and its cifs module,
// in qemu, mounting `checkout smb` of this machine. Skipped without
// qemu-system-x86_64, a static busybox, cpio and a kernel in /boot:
//   apt install qemu-system-x86 busybox-static cpio cifs-utils linux-image-amd64
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { basename, join } from "node:path";
import { test } from "node:test";

import { BIN, lab } from "./lab.mjs";

const has = (program) => spawnSync("sh", ["-c", `command -v ${program}`]).status === 0;
const release = existsSync("/boot")
  ? readdirSync("/boot")
      .filter((f) => f.startsWith("vmlinuz-"))
      .map((f) => f.slice("vmlinuz-".length))
      .find((v) => existsSync(`/lib/modules/${v}/kernel/fs/smb/client`))
  : undefined;
const can = release && has("qemu-system-x86_64") && has("cpio") && existsSync("/bin/busybox");

/** The first files of a guest that loads cifs, runs `job` on the mount and stops. */
function initramfs(root, job) {
  const dir = join(root, "initramfs");
  for (const d of ["bin", "mod", "proc", "sys", "dev", "mnt"])
    mkdirSync(join(dir, d), { recursive: true });
  copyFileSync("/bin/busybox", join(dir, "bin/busybox"));
  const modules = new Set();
  const names = [
    "e1000",
    "cifs",
    "cmac",
    "hmac",
    "sha256",
    "sha512",
    "ecb",
    "aes",
    "ccm",
    "gcm",
    "ctr",
    "ghash_generic",
    "aes_generic",
  ];
  for (const name of [...names, "md5", "nls_utf8"]) {
    const got = spawnSync("/usr/sbin/modprobe", ["-S", release, "--show-depends", name], {
      encoding: "utf8",
    });
    for (const line of got.stdout.split("\n"))
      if (line.startsWith("insmod ")) modules.add(line.split(" ")[1]);
  }
  const order = [...modules].map((path) => {
    const file = basename(path).replace(/\.(xz|zst)$/, "");
    const out = join(dir, "mod", file);
    if (path.endsWith(".xz"))
      writeFileSync(out, execFileSync("xz", ["-dc", path], { maxBuffer: 1 << 26 }));
    else if (path.endsWith(".zst"))
      writeFileSync(out, execFileSync("zstd", ["-dc", path], { maxBuffer: 1 << 26 }));
    else copyFileSync(path, out);
    return file;
  });
  writeFileSync(join(dir, "mod/order"), `${order.join("\n")}\n`);
  writeFileSync(join(dir, "job"), job);
  writeFileSync(
    join(dir, "init"),
    `#!/bin/busybox sh
/bin/busybox --install -s /bin
mount -t proc proc /proc; mount -t sysfs sys /sys; mount -t devtmpfs dev /dev
while read m; do insmod /mod/$m; done < /mod/order
ip link set lo up; ip link set eth0 up; ip addr add 10.0.2.15/24 dev eth0
sh /job 2>&1
echo GUEST-END
poweroff -f
`,
  );
  chmodSync(join(dir, "init"), 0o755);
  const image = join(root, "initramfs.gz");
  execFileSync("sh", [
    "-c",
    `cd "$1" && find . | cpio -o -H newc --quiet | gzip > "$2"`,
    "sh",
    dir,
    image,
  ]);
  return image;
}

test("Linux's own cifs client mounts the SMB server and works in it", { skip: !can }, async (t) => {
  const big = Buffer.alloc(3 << 20);
  for (let i = 0; i < big.length; i++) big[i] = (i * 7 + (i >> 11)) & 255;
  const l = lab(t, { a: "one\n", "d/b": "two\n", old: "go\n", watched: "before\n", held: "" });
  writeFileSync(join(l.src, "big"), big);
  l.git("add", "big");
  l.git("commit", "-qm", "big");
  l.ok("new", ".", "--name", "c", "--copy");

  const server = spawn(BIN, ["smb", "c"], {
    // Clients may keep what they write, so that another has to ask for it.
    env: { ...l.env, CHECKOUTS_SMB_WRITE_CACHE: "1" },
    stdio: ["ignore", "pipe", "pipe"],
  });
  t.after(() => server.kill());
  let said = "";
  await new Promise((done, failed) => {
    server.stdout.on("data", (d) => (said += d).includes("password") && done());
    server.on("exit", (code) => failed(new Error(`smb ended with ${code}`)));
  });
  const is = Object.fromEntries(
    said
      .trim()
      .split("\n")
      .map((x) => x.split(" ")),
  );

  const image = initramfs(
    l.root,
    `mount -t cifs //10.0.2.2/${is.share} /mnt -o vers=3.1.1,port=${is.port},username=${is.user},password=${is.password},ip=10.0.2.2 && echo MOUNTED
cd /mnt
echo "LS $(ls | tr '\\n' ' ')"
echo "A $(cat a) $(cat d/b)"
echo "BIG $(md5sum big | cut -d' ' -f1)"
cp big copy && echo COPIED
echo made > new && mkdir d2 && mv new d2/moved && echo MOVED
echo more >> a && echo APPENDED
rm old && echo REMOVED
printf 12345 > cut && truncate -s 2 cut && echo "CUT $(cat cut)"
exec 3<watched; echo "FIRST $(cat watched)"; echo CHANGE-NOW; sleep 4
echo "THEN $(cat watched)"; exec 3<&-
# A second client, which shares nothing with the first.
mkdir /b && mount -t cifs //10.0.2.2/${is.share} /b -o nosharesock,vers=3.1.1,port=${is.port},username=${is.user},password=${is.password},ip=10.0.2.2
# Written and left open: closing any copy of the handle would send it.
(echo written; sleep 6) | cat >held &
sleep 2; echo LOOK-NOW; sleep 1
echo "OTHER $(cat /b/held)"; wait
cat /b/watched >/dev/null; echo newer > watched; echo "SEEN $(cat /b/watched)"
umount /b
sync; cd /; umount /mnt && echo UNMOUNTED
dmesg | grep -i 'cifs' | tail -20
`,
  );
  const guest = spawn(
    "qemu-system-x86_64",
    [
      ...[
        "-m",
        "512",
        "-cpu",
        "max",
        "-nographic",
        "-no-reboot",
        "-kernel",
        `/boot/vmlinuz-${release}`,
      ],
      ...["-initrd", image, "-append", "console=ttyS0 panic=-1 quiet"],
      ...["-netdev", "user,id=n", "-device", "e1000,netdev=n"],
    ],
    { stdio: ["ignore", "pipe", "inherit"], timeout: 240_000 },
  );
  let printed = "";
  let changed = false;
  let onDisk;
  await new Promise((done) => {
    guest.stdout.on("data", (d) => {
      printed += d;
      // The guest holds the file open, so it may go on showing what it read
      // until its lease is broken.
      if (!changed && /^CHANGE-NOW\r?$/m.test(printed)) {
        changed = true;
        writeFileSync(join(l.work, "watched"), "after, and longer\n");
      }
      if (onDisk === undefined && /^LOOK-NOW\r?$/m.test(printed))
        onDisk = readFileSync(join(l.work, "held"), "utf8");
    });
    guest.on("close", done);
  });
  const out = printed.replace(/\r/g, "");
  assert.match(out, /^MOUNTED$/m, out.slice(-4000));
  assert.match(out, /^LS a big d held old watched $/m, out.slice(-4000));
  assert.match(out, /^A one two$/m);
  assert.match(out, new RegExp(`^BIG ${createHash("md5").update(big).digest("hex")}$`, "m"));
  for (const step of ["COPIED", "MOVED", "APPENDED", "REMOVED", "CUT 12", "UNMOUNTED"])
    assert.match(out, new RegExp(`^${step}$`, "m"), out.slice(-4000));

  assert.match(out, /^FIRST before$/m);
  assert.match(out, /^THEN after, and longer$/m, out.slice(-4000));
  // The first client still had what it wrote, and gave it up for the second.
  assert.equal(onDisk, "", "nothing was cached, so nothing was asked back");
  assert.match(out, /^OTHER written$/m, out.slice(-4000));
  assert.match(out, /^SEEN newer$/m, out.slice(-4000));

  const work = (p) => join(l.work, p);
  assert.ok(readFileSync(work("copy")).equals(big));
  assert.equal(readFileSync(work("d2/moved"), "utf8"), "made\n");
  assert.equal(readFileSync(work("a"), "utf8"), "one\nmore\n");
  assert.ok(!existsSync(work("old")) && !existsSync(work("new")));
  assert.equal(readFileSync(work("cut"), "utf8"), "12");
  assert.equal(readFileSync(work("held"), "utf8"), "written\n");
});
