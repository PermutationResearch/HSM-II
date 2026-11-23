// Reference material (captures, catalog snapshots) lives in web/market-desk/research-reference/, not beside the
// research code (2026-11-08, packaging brief §10). A checkout that still holds a file in research/ (one that has not
// taken the move yet) is read from there, so readers work in both until every checkout has moved.
import { existsSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

export const REFERENCE_DIR = new URL('../research-reference/', import.meta.url);

/** The URL of a reference file: research-reference/ first, the old research/ location otherwise. */
export function referenceFile(name) {
  if (!/^[a-z0-9][a-z0-9._-]{0,120}$/i.test(name)) throw new Error('reference file names are plain file names');
  const moved = new URL(name, REFERENCE_DIR);
  return existsSync(fileURLToPath(moved)) ? moved : new URL(`./${name}`, import.meta.url);
}
