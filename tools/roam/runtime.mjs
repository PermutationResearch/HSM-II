import { execFile, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { createReadStream } from "node:fs";
import { access, mkdir, mkdtemp, rename, rm, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import { promisify } from "node:util";

const entry = "node_modules/@earendil-works/pi-roam/dist/pi-roam.js";

async function runtime(progress) {
  if (typeof BLOOD_ROAM_BUNDLED === "undefined") return join(import.meta.dirname, entry);
  const archive = join(import.meta.dirname, "server.tar.gz");
  const hash = createHash("sha256");
  for await (const chunk of createReadStream(archive)) hash.update(chunk);
  const folder = join(homedir(), "Library/Caches/Blood Terminal");
  const dest = join(folder, "pi-" + hash.digest("hex").slice(0, 16));
  const program = join(dest, entry);
  if (
    await access(program).then(
      () => true,
      () => false,
    )
  )
    return program;
  progress("Preparing the bundled Pi runtime for first use…");
  await mkdir(folder, { recursive: true, mode: 0o700 });
  const temp = await mkdtemp(join(folder, "unpack-"));
  try {
    await promisify(execFile)("/usr/bin/tar", ["-xzf", archive, "-C", temp], {
      env: { PATH: "/usr/bin:/bin" },
    });
    await access(join(temp, entry));
    try {
      await rename(temp, dest);
    } catch (e) {
      if (e.code !== "ENOTEMPTY" && e.code !== "EEXIST") throw e;
    }
  } finally {
    await rm(temp, { recursive: true, force: true });
  }
  return program;
}

// Use a separate environment and home. Pi and its workers have no provider
// credentials. Only the user's managed Agent can reach an external provider.
const policy = `(version 1)(allow default)(deny network*)
(allow network* (local unix-socket) (remote unix-socket)
 (local ip "localhost:*") (remote ip "localhost:*"))
(deny mach-lookup (global-name "com.apple.mDNSResponder"))`;

// Agent inherits the managed macOS sandbox. A different nested Seatbelt
// policy fails on macOS. Check the kernel marker, never an environment flag.
async function serverCommand(marker) {
  if (!marker) return ["/usr/bin/sandbox-exec", "-p", policy, process.execPath];
  const verify = `import ctypes, os, sys
check = ctypes.CDLL("/usr/lib/libsandbox.1.dylib").sandbox_check
check.argtypes = [ctypes.c_int, ctypes.c_char_p, ctypes.c_int]
if check(os.getpid(), b"file-read-data", 1, ctypes.c_char_p(os.fsencode(sys.argv[1]))) != 1:
    sys.exit(1)`;
  await promisify(execFile)("/usr/bin/python3", ["-I", "-S", "-c", verify, marker], {
    env: { PATH: "/usr/bin:/bin" },
  });
  return [process.execPath];
}

export async function server(root, models, signal, progress, marker) {
  const program = await runtime(progress);
  const dir = join(root, "pi");
  await mkdir(dir, { recursive: true, mode: 0o700 });
  await writeFile(join(dir, "models.json"), JSON.stringify(models), { mode: 0o600 });
  signal.throwIfAborted();
  progress("Starting a private Pi conversation…");
  const [executable, ...prefix] = await serverCommand(marker);
  signal.throwIfAborted();
  const child = spawn(executable, [...prefix, program, "--dir", dir, "server"], {
    env: {
      HOME: root,
      PATH: "/usr/bin:/bin:/usr/sbin:/sbin",
      SHELL: "/bin/sh",
      LANG: "en_US.UTF-8",
      ...(typeof BLOOD_ROAM_BUNDLED === "undefined"
        ? {}
        : { ESBUILD_BINARY_PATH: join(dirname(process.execPath), "roam-esbuild") }),
      TMPDIR: "/tmp",
      OTEL_SDK_DISABLED: "true",
      PI_AUTO_QA: "0",
      PI_AUTO_QA_PUSH: "0",
      PI_PERF_SAMPLING: "0",
    },
    cwd: root,
    stdio: ["ignore", "pipe", "pipe"],
  });
  const ready = Promise.withResolvers();
  const exited = new Promise((resolve) => child.once("close", resolve));
  const fail = () => ready.reject(Error("Pi server failed"));
  child.once("error", fail);
  child.once("close", fail);
  const stop = () => child.kill("SIGTERM");
  signal.addEventListener("abort", stop, { once: true });
  const timeout = setTimeout(fail, 45000);
  // The foreground server prints a one-time owner link. Never echo or log it.
  for (const stream of [child.stdout, child.stderr]) {
    createInterface({ input: stream }).on("line", (line) => {
      const link = line.match(
        /http:\/\/127\.0\.0\.1:\d+\/_pi-roam\/sign-in\/owner\/#[-_A-Za-z0-9]+/,
      )?.[0];
      if (link) ready.resolve(new URL(link));
    });
  }
  try {
    const link = await ready.promise;
    return {
      link,
      exited,
      close: async () => {
        stop();
        const force = setTimeout(() => child.kill("SIGKILL"), 4000);
        await exited;
        clearTimeout(force);
      },
    };
  } catch (e) {
    stop();
    throw e;
  } finally {
    clearTimeout(timeout);
  }
}
