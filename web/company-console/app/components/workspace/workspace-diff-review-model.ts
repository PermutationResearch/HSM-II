export const MAX_LOCAL_PATCH_BYTES = 512 * 1024;

export type LocalPatchFile = {
  id: string;
  label: string;
  patch: string;
};

export type LocalPatchStats = {
  added: number;
  removed: number;
  files: number;
};

export function localPatchByteLength(patch: string): number {
  return new TextEncoder().encode(patch).byteLength;
}

export function isBoundedLocalPatch(patch: string): boolean {
  return localPatchByteLength(patch) <= MAX_LOCAL_PATCH_BYTES;
}

export function isCompleteUnifiedPatch(patch: string): boolean {
  const sections = patch.split(/(?=^diff --git )/m).filter((section) => section.startsWith("diff --git "));

  return (
    sections.length > 0 &&
    sections.every(
      (section) =>
        /^--- /m.test(section) &&
        /^\+\+\+ /m.test(section) &&
        /^@@ -\d+(?:,\d+)? \+\d+(?:,\d+)? @@/m.test(section),
    )
  );
}

export function splitUnifiedPatchFiles(patch: string): LocalPatchFile[] {
  if (!isCompleteUnifiedPatch(patch)) return [];

  return patch
    .split(/(?=^diff --git )/m)
    .filter((section) => section.startsWith("diff --git "))
    .map((section, index) => {
      const gitHeader = section.match(/^diff --git a\/(.+?) b\/(.+)$/m);
      const additionHeader = section.match(/^\+\+\+ b\/(.+)$/m);
      const label = additionHeader?.[1] ?? gitHeader?.[2] ?? gitHeader?.[1] ?? `Changed file ${index + 1}`;

      return {
        id: `${index}:${label}`,
        label,
        patch: section,
      };
    });
}

export function getLocalPatchStats(patch: string): LocalPatchStats {
  if (!isCompleteUnifiedPatch(patch)) {
    return { added: 0, removed: 0, files: 0 };
  }

  const lines = patch.split("\n");

  return {
    added: lines.filter((line) => line.startsWith("+") && !line.startsWith("+++ ")).length,
    removed: lines.filter((line) => line.startsWith("-") && !line.startsWith("--- ")).length,
    files: splitUnifiedPatchFiles(patch).length,
  };
}
