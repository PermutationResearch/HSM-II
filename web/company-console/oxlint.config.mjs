import { defineConfig } from "oxlint";

export default defineConfig({
  ignorePatterns: [
    ".agent/**",
    ".agents/**",
    ".claude/**",
    ".codex/**",
    ".continue/**",
    ".cursor/**",
    ".gemini/**",
    ".next/**",
    ".opencode/**",
    ".pi/**",
    ".roo/**",
    ".windsurf/**",
    "tools/oxlint/anti-slop/**",
    // Vendored verbatim from the architecture-map skill, plus the file its
    // scanner generates. Held to the upstream's style so `git pull` on the
    // skill stays a clean copy; the authored graph.ts is still linted.
    "architecture/components/**",
    "architecture/core/**",
    "architecture/stores/**",
    "architecture/measured.generated.ts",
    // pdfcn registry copies (`npx shadcn add @pdfcn/forme/...`), held to
    // upstream style so re-adding an item stays a clean overwrite. Authored
    // blocks under components/pdf/blocks/company-* are still linted.
    "components/pdf/*.tsx",
    "components/pdf/badge/**",
    "components/pdf/divider/**",
    "components/pdf/key-value/**",
    "components/pdf/list/**",
    "components/pdf/page-footer/**",
    "components/pdf/page-header/**",
    "components/pdf/section/**",
    "components/pdf/signature/**",
    "components/pdf/table/**",
    "components/pdf/text/**",
    "components/pdf/watermark/**",
    "lib/maybe-fixed.tsx",
    "lib/pdf-primitives.tsx",
    "lib/pdf-svg.tsx",
    "lib/resolve-color.ts",
    "lib/pdf-themes/primitives.ts",
    "lib/pdf-themes/professional.ts",
    "types/pdf-components.ts",
    "types/pdf-themes.ts",
    // Generated OpenUI runtime bundle; source and generated-asset checks cover
    // it, while application lint rules do not apply to minified vendor output.
    "public/vendor/openui/**",
  ],
  jsPlugins: [
    { name: "anti-slop", specifier: "./tools/oxlint/anti-slop/index.ts" },
  ],
  rules: {
    "anti-slop/no-chained-type-assertions": "error",
    "anti-slop/no-conditional-empty-object-spread": "error",
    "anti-slop/no-known-value-widening": "error",
    "anti-slop/no-module-mocking": "error",
    "anti-slop/no-object-parameters": "error",
    "anti-slop/no-reflect-apply": "error",
    "anti-slop/no-reflect-get": "error",
    "anti-slop/no-runtime-typeof": ["error", { allowInTypeGuards: true }],
    "anti-slop/no-shape-in-symbol-names": "error",
    "anti-slop/no-unknown-parameters": "error",
    "anti-slop/no-unknown-returns": "error",
    "anti-slop/no-unknown-type-aliases": "error",
    "anti-slop/no-unsafe-dictionary-type": "error",
    "anti-slop/no-widen-then-assert": "error",
    "anti-slop/require-safety-comment-for-type-assertion": "error",
  },
});
