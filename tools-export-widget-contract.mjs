// Regenerates the Rust-side compatibility snapshot from the existing JS source of truth.
import { writeFile } from 'node:fs/promises';
import { CATALOG, INTEG, KEYTYPES, SKIPPED } from './shared/catalog.js';

const contract = {
  generatedFrom: 'shared/catalog.js',
  widgetCount: CATALOG.length,
  catalog: CATALOG,
  integrations: INTEG,
  keytypes: KEYTYPES,
  skipped: SKIPPED,
};

if (CATALOG.length !== 166) {
  throw new Error(`Expected 166 widgets, found ${CATALOG.length}; refusing to write contract.`);
}
await writeFile('./docs/rust/widget-contract.json', `${JSON.stringify(contract, null, 2)}\n`, 'utf8');
console.log(`Wrote ${CATALOG.length} widget contracts and ${Object.keys(INTEG).length} integration contracts.`);
