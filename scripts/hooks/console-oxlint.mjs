import { existsSync } from 'node:fs';
import { matchesGlob, resolve } from 'node:path';
import { spawnSync } from 'node:child_process';
import config from '../../web/company-console/oxlint.config.mjs';

const paths = process.argv.slice(2);
// Missing explicit inputs remain errors, even when their names match ignores.
for (const path of paths) {
  if (!existsSync(path)) {
    console.error(`console-oxlint: requested file is missing: ${path}`);
    process.exit(1);
  }
}
const selected = paths.filter(path => !config.ignorePatterns.some(pattern => matchesGlob(path, pattern)));
if (selected.length === 0) {
  console.log('console-oxlint: skipped; all requested files are excluded by the console config.');
} else {
  const result = spawnSync(resolve('node_modules/.bin/oxlint'), ['--config', 'oxlint.config.mjs', ...selected], { stdio: 'inherit' });
  if (result.error) console.error(result.error.message);
  process.exit(result.status ?? 1);
}
