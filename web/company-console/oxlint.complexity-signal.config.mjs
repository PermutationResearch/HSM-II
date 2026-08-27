import { defineConfig } from "oxlint";
import consoleConfig from "./oxlint.config.mjs";

export default defineConfig({
  ignorePatterns: consoleConfig.ignorePatterns,
  rules: {
    // This rule is intentionally isolated from the package-wide lint gate.
    // Its score prompts semantic review; it does not mandate refactoring.
    complexity: ["warn", { max: 20, variant: "classic" }],
  },
});
