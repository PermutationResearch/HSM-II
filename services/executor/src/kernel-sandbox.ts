// Kernel-level sandboxing for executor worker processes (bead
// hsm-executor-kernel-sandbox-cp1).
//
// The executor already runs worker code behind Node's --permission model and a
// capability/evidence layer. Those are APPLICATION-level controls: they decide
// what code is ALLOWED to do. This module adds the KERNEL layer below them —
// what code CANNOT do even if an application check has a bug. On macOS that is
// a Seatbelt (sandbox_init) whole-process profile applied by sandbox-exec; on
// Linux uses the service-owned Landlock+seccomp launcher.
//
// The two layers compose: a deliberately weakened Node permission set still
// cannot escape the kernel profile. That is the property the escape tests prove.
//
// Fail-closed by default: unsupported platforms are refused, and Linux spawn
// fails if the packaged launcher is absent or cannot install both policies.
// The generic resolver retains HSM_EXECUTOR_UNSANDBOXED=1 for local development;
// every model-authored lane explicitly disables that opt-out.

import { realpathSync, statSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, isAbsolute } from 'node:path';

interface FileIdentity {
  canonical: string;
  device: bigint;
  inode: bigint;
}

function fileIdentity(path: string, kind: 'workspace' | 'entry'): FileIdentity {
  const canonical = realpathSync(path);
  const metadata = statSync(canonical, { bigint: true });
  if (kind === 'workspace' ? !metadata.isDirectory() : !metadata.isFile()) {
    throw new Error(`${kind} path has the wrong file type: ${canonical}`);
  }
  return {
    canonical,
    device: metadata.dev,
    inode: metadata.ino,
  };
}

export type SandboxProfileName = 'workspace' | 'read-only' | 'strict' | 'code-mode' | 'python';

export interface KernelSandboxRequest {
  /** Absolute path to the node binary the worker runs under. */
  nodeBin: string;
  /** The worker's Node arguments (flags + entry file). */
  workerArgs: string[];
  /** Canonical workspace root the worker may touch (rw for `workspace`). */
  workspaceRoot: string;
  /** The worker's transpiled entry file (always readable). */
  entryFile: string;
  profile: SandboxProfileName;
  platform?: NodeJS.Platform;
  unsandboxedOptOut?: boolean;
  /** Explicit Linux launcher path for packaging/tests. */
  linuxLauncher?: string;
  /** Host-owned pipe the Linux launcher confirms policy installation through. */
  attestationFd?: number;
  /** Exact read-only runtime directories required by a non-Node interpreter. */
  runtimeReadRoots?: string[];
}

/**
 * Attestation recorded in execution evidence: which mechanism/profile governed
 * a worker, so a later audit of the durable evidence can see it was sandboxed
 * and how. `enforced` is false only on an explicit unsandboxed opt-out.
 */
export interface SandboxAttestation {
  mechanism: 'seatbelt' | 'landlock-seccomp' | 'none';
  profile: SandboxProfileName;
  enforced: boolean;
}

export interface KernelSandboxDecision {
  /** The command to actually spawn (may be sandbox-exec, or nodeBin directly). */
  command: string;
  /** Its arguments (profile + nodeBin + workerArgs, or just workerArgs). */
  args: string[];
  attestation: SandboxAttestation;
}

const SANDBOX_EXEC = '/usr/bin/sandbox-exec';
const LINUX_LAUNCHER_NAME = 'hsm-executor-linux-sandbox';

function validateLinuxLauncher(candidate: string, source: string): string {
  if (!isAbsolute(candidate)) {
    throw new Error(`${source} must be an absolute path`);
  }
  let canonical: string;
  try {
    canonical = realpathSync(candidate);
  } catch (error) {
    throw new Error(`${source} is unavailable: ${candidate}`, { cause: error });
  }
  const metadata = statSync(canonical);
  if (!metadata.isFile()) {
    throw new Error(`${source} is not a regular file: ${canonical}`);
  }
  if ((metadata.mode & 0o111) === 0) {
    throw new Error(`${source} is not executable: ${canonical}`);
  }
  if ((metadata.mode & 0o022) !== 0) {
    throw new Error(`${source} must not be group/world writable: ${canonical}`);
  }
  const currentUid = process.getuid?.();
  if (currentUid !== undefined && metadata.uid !== 0 && metadata.uid !== currentUid) {
    throw new Error(`${source} must be owned by root or the executor uid: ${canonical}`);
  }
  return canonical;
}

function defaultLinuxLauncher(): string {
  const configured = process.env['HSM_EXECUTOR_LINUX_SANDBOX_LAUNCHER']?.trim();
  if (configured) {
    return validateLinuxLauncher(configured, 'HSM_EXECUTOR_LINUX_SANDBOX_LAUNCHER');
  }
  const candidates = [
    fileURLToPath(new URL(`./${LINUX_LAUNCHER_NAME}`, import.meta.url)),
    fileURLToPath(new URL(`../dist/${LINUX_LAUNCHER_NAME}`, import.meta.url)),
  ];
  for (const candidate of candidates) {
    try {
      return validateLinuxLauncher(candidate, 'packaged Linux sandbox launcher');
    } catch {
      // Try the other exact package location. There is deliberately no PATH
      // fallback: a bare command would make request-controlled PATH executable
      // before Landlock/seccomp are installed.
    }
  }
  throw new Error(
    `packaged Linux sandbox launcher is unavailable at ${candidates.join(' or ')}`,
  );
}

function linuxRuntimeFiles(): string[] {
  const report = process.report?.getReport();
  const sharedObjects = report && 'sharedObjects' in report
    ? report.sharedObjects
    : [];
  const candidates = [
    ...(Array.isArray(sharedObjects) ? sharedObjects : []),
    '/etc/ld.so.cache',
    '/etc/localtime',
    '/etc/ssl/openssl.cnf',
    '/dev/null',
    '/dev/urandom',
  ];
  const files = new Set<string>();
  for (const candidate of candidates) {
    if (typeof candidate !== 'string' || !isAbsolute(candidate)) continue;
    try {
      files.add(realpathSync(candidate));
    } catch {
      // Optional runtime data varies by distribution. The launcher still
      // derives and grants the exact PT_INTERP loader from the pinned ELF.
    }
  }
  return [...files];
}

/**
 * Escapes a filesystem path for embedding inside a Seatbelt profile string
 * literal. Backslashes and double quotes are the only metacharacters inside a
 * `(literal "...")` / `(subpath "...")` token.
 */
function escapeSeatbeltPath(path: string): string {
  return path.replace(/\\/g, '\\\\').replace(/"/g, '\\"');
}

/**
 * Every ancestor directory of `path` up to `/`. Path resolution stats each
 * ancestor, so an allowed leaf under `deny default` needs its ancestors
 * readable or the process cannot even reach it (this is what the VCS broker
 * profile calls its traversal rules).
 */
function ancestors(path: string): string[] {
  const out: string[] = [];
  let current = dirname(path);
  while (true) {
    out.push(current);
    const parent = dirname(current);
    if (parent === current) break;
    current = parent;
  }
  return out;
}

/**
 * Builds the Seatbelt profile for a worker. `deny default`, then the minimum
 * reads the Node runtime needs (system libraries + the entry file), workspace
 * access per profile, exec of the pinned node binary, and no network.
 */
export function buildSeatbeltProfile(request: KernelSandboxRequest): string {
  const workspace = escapeSeatbeltPath(realpathSync(request.workspaceRoot));
  const entry = escapeSeatbeltPath(realpathSync(request.entryFile));
  const nodeBin = escapeSeatbeltPath(realpathSync(request.nodeBin));

  // System read subpaths the Node runtime + dyld need, mirroring the proven
  // VCS-broker jj profile (which runs a heavier binary under the same posture).
  const systemReads = [
    '/System',
    '/usr',
    '/bin',
    '/sbin',
    '/Library',
    '/opt/homebrew',
    '/private/etc',
    '/private/var/db',
    '/dev',
  ]
    .map((path) => `(subpath "${escapeSeatbeltPath(path)}")`)
    .join(' ');

  const workspaceRule =
    request.profile === 'workspace'
      ? `(allow file-read* file-write* (subpath "${workspace}"))`
      : // read-only + strict: workspace is readable but not writable.
        `(allow file-read* (subpath "${workspace}"))`;

  // `strict` gets no workspace read beyond the entry file; `workspace` and
  // `read-only` may read the tree.
  const effectiveWorkspaceRule =
    request.profile === 'strict' || request.profile === 'code-mode' ? '' : workspaceRule;

  // The ordinary executor worker calls its governed tool API over localhost.
  // Code mode does not: nested calls travel over stdio to Rust, so it gets no
  // network authority at all.
  const networkRules = request.profile === 'code-mode' || request.profile === 'python'
    ? ''
    : [
        '(allow network-outbound (remote ip "localhost:*"))',
        '(allow mach-lookup (global-name "com.apple.mDNSResponder"))',
      ].join(' ');

  // Ancestor directories of every allowed leaf must be readable so path
  // resolution can reach them under `deny default`.
  const traversalTargets = new Set<string>([
    ...ancestors(workspace),
    ...ancestors(entry),
    ...ancestors(nodeBin),
  ]);
  const traversalReads = [...traversalTargets]
    .map((path) => `(allow file-read* (literal "${escapeSeatbeltPath(path)}"))`)
    .join(' ');
  const runtimeReads = (request.runtimeReadRoots ?? [])
    .map((path) => `(allow file-read* (subpath "${escapeSeatbeltPath(realpathSync(path))}"))`)
    .join(' ');

  return [
    '(version 1)',
    '(deny default)',
    '(allow process-info* (target self))',
    '(allow sysctl-read)',
    `(allow file-read* ${systemReads})`,
    traversalReads,
    `(allow file-read* (literal "${entry}"))`,
    runtimeReads,
    effectiveWorkspaceRule,
    `(allow process-exec (literal "${nodeBin}"))`,
    // The worker reaches the executor's tool API over localhost HTTP, so
    // localhost outbound is allowed. `deny default` (Seatbelt is
    // last-match-wins) denies all other egress — the exfil channel that
    // matters — without a broad explicit deny, which would re-deny localhost.
    networkRules,
    // Name resolution (getaddrinfo) reaches mDNSResponder over mach even for a
    // numeric loopback host, so HTTP to the executor API needs this. It grants
    // resolution only — not egress, which stays gated by the network rule
    // above + deny-default.
  ]
    .filter((clause) => clause.length > 0)
    .join(' ');
}

/**
 * Decides how to spawn a worker so it runs under a kernel profile. Throws when
 * no kernel sandbox is available and the dev opt-out is not set (fail-closed).
 */
export function resolveKernelSandbox(
  request: KernelSandboxRequest,
): KernelSandboxDecision {
  const platform = request.platform ?? process.platform;
  const optOut =
    request.unsandboxedOptOut ?? process.env.HSM_EXECUTOR_UNSANDBOXED === '1';

  if (platform === 'darwin') {
    const profile = buildSeatbeltProfile(request);
    return {
      command: SANDBOX_EXEC,
      args: ['-p', profile, request.nodeBin, ...request.workerArgs],
      attestation: {
        mechanism: 'seatbelt',
        profile: request.profile,
        enforced: true,
      },
    };
  }

  if (platform === 'linux' && !optOut) {
    const launcher = request.linuxLauncher
      ? validateLinuxLauncher(request.linuxLauncher, 'linuxLauncher')
      : defaultLinuxLauncher();
    const attestationArgs = request.attestationFd === undefined
      ? []
      : ['--attestation-fd', String(request.attestationFd)];
    const runtimeArgs = linuxRuntimeFiles().flatMap((path) => ['--runtime-file', path]);
    const runtimeRootArgs = (request.runtimeReadRoots ?? []).flatMap((path) => [
      '--runtime-read-root',
      realpathSync(path),
    ]);
    // Bind the host's admitted pathnames to exact objects. The native
    // launcher verifies these identities both before confinement setup and
    // on the descriptors used to grant Landlock rights, closing the
    // host-to-launcher pathname-swap window.
    const workspace = fileIdentity(request.workspaceRoot, 'workspace');
    const entry = fileIdentity(request.entryFile, 'entry');
    return {
      command: launcher,
      args: [
        '--workspace-root',
        workspace.canonical,
        '--entry-file',
        entry.canonical,
        '--workspace-device',
        workspace.device.toString(),
        '--workspace-inode',
        workspace.inode.toString(),
        '--entry-device',
        entry.device.toString(),
        '--entry-inode',
        entry.inode.toString(),
        '--profile',
        request.profile,
        ...attestationArgs,
        ...runtimeArgs,
        ...runtimeRootArgs,
        '--',
        realpathSync(request.nodeBin),
        ...request.workerArgs,
      ],
      attestation: {
        mechanism: 'landlock-seccomp',
        profile: request.profile,
        enforced: true,
      },
    };
  }

  // Unsupported platforms do not silently run unsandboxed. Linux can use the
  // explicit development opt-out only through callers that do not force it
  // false; every model-authored lane forces false.
  if (!optOut) {
    throw new Error(
      `refusing to run an executor worker without a kernel sandbox on platform ` +
        `${platform}; no supported launcher is available. Set ` +
        `HSM_EXECUTOR_UNSANDBOXED=1 to opt out for local development only.`,
    );
  }
  return {
    command: request.nodeBin,
    args: request.workerArgs,
    attestation: {
      mechanism: 'none',
      profile: request.profile,
      enforced: false,
    },
  };
}
