// Build the contract and refresh artifacts/ (only needed after a contract change).
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('..', import.meta.url));
const out = fileURLToPath(new URL('../artifacts', import.meta.url));
const built = mkdtempSync(join(tmpdir(), 'trueup-'));
execFileSync('stellar', ['contract', 'build', '--locked', '--optimize', '--out-dir', built], { cwd: root, stdio: 'inherit' });
const bytes = readFileSync(join(built, 'record_trueup.wasm'));
writeFileSync(`${out}/trueup.wasm`, bytes);
const sum = `${createHash('sha256').update(bytes).digest('hex')}  trueup.wasm`;
writeFileSync(`${out}/SHA256SUMS`, `${sum}\n`);
console.log(sum);
