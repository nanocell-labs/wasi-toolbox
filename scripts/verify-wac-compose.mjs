#!/usr/bin/env node
/**
 * End-to-end verification of `wkg` + `wac` (`wac plug` and `wac compose`) using
 * `wasi/examples/wac-compose` and prebuilt WASI 0.3 components (`chart.wasm` & `diagram.wasm`).
 *
 * Steps:
 *   1. `wkg fetch` inside `wasi/examples/wac-compose` (resolves `nanocell:office@0.1.0` via `wkg.toml`)
 *   2. `cargo +<toolchain> build --target wasm32-wasip3 --release`
 *   3. `wac plug` + `wasm-tools validate`
 *   4. `wac compose compose.wac` + `wasm-tools validate`
 *   5. Execute both composed components in `@nanocell/core` (Wasmtime 51) and assert
 *      cross-component async SVG + WASI 0.3 `stream<u8>` PNG output (unless `--no-run`).
 *
 * Usage:
 *   node scripts/verify-wac-compose.mjs
 *   node scripts/verify-wac-compose.mjs --toolchain nightly --no-run
 */

import * as fs from 'node:fs';
import * as path from 'node:path';
import { commandExists, repoRoot, runCommand } from './_lib.mjs';

const argv = process.argv.slice(2);
let toolchain = 'nightly';
let skipRun = false;
let outDir = path.join(repoRoot, 'dist/wac-demo');

for (let i = 0; i < argv.length; i++) {
  const arg = argv[i];
  if (arg === '--toolchain' && i + 1 < argv.length) {
    toolchain = argv[++i];
  } else if (arg === '--no-run') {
    skipRun = true;
  } else if (arg === '--out-dir' && i + 1 < argv.length) {
    outDir = path.resolve(repoRoot, argv[++i]);
  } else if (arg === '--help' || arg === '-h') {
    console.log(
      'Usage: node scripts/verify-wac-compose.mjs [--toolchain <nightly>] [--no-run] [--out-dir <dir>]'
    );
    process.exit(0);
  } else {
    throw new Error(`Unknown argument: ${arg}`);
  }
}

for (const tool of ['wkg', 'wac', 'wasm-tools', 'cargo']) {
  if (!commandExists(tool)) {
    throw new Error(`Required tool '${tool}' not found on PATH.`);
  }
}

const exampleDir = path.join(repoRoot, 'wasi/examples/wac-compose');
const chartWasm = path.join(repoRoot, 'packages/toolbox-office/wasm/chart.wasm');
const diagramWasm = path.join(repoRoot, 'packages/toolbox-office/wasm/diagram.wasm');

for (const wasmPath of [chartWasm, diagramWasm]) {
  if (!fs.existsSync(wasmPath)) {
    throw new Error(
      `Missing ${path.relative(repoRoot, wasmPath)}. Run \`pnpm toolbox:fetch\` first.`
    );
  }
}

console.log('[verify-wac-compose] 1/5 Fetching WIT dependencies with `wkg fetch`...');
runCommand('wkg', ['fetch'], { cwd: exampleDir });

console.log(
  `[verify-wac-compose] 2/5 Building socket component (wasm32-wasip3, +${toolchain})...`
);
runCommand(
  'cargo',
  [`+${toolchain}`, 'build', '--target', 'wasm32-wasip3', '--release'],
  { cwd: exampleDir }
);

const socketWasm = path.join(
  exampleDir,
  'target/wasm32-wasip3/release/nanocell-wac-demo.wasm'
);
if (!fs.existsSync(socketWasm)) {
  throw new Error(`Built socket component not found at ${socketWasm}`);
}

fs.mkdirSync(outDir, { recursive: true });
const plugOut = path.join(outDir, 'composed-plug.wasm');
const composeOut = path.join(outDir, 'composed-wac.wasm');

console.log('[verify-wac-compose] 3/5 Composing with `wac plug` and validating...');
runCommand('wac', [
  'plug',
  socketWasm,
  '--plug',
  chartWasm,
  '--plug',
  diagramWasm,
  '-o',
  plugOut,
]);
runCommand('wasm-tools', ['validate', plugOut]);

console.log('[verify-wac-compose] 4/5 Composing with `wac compose` and validating...');
runCommand(
  'wac',
  [
    'compose',
    'compose.wac',
    '--dep',
    `nanocell:wac-demo=${socketWasm}`,
    '--dep',
    `nanocell-wasm:chart=${chartWasm}`,
    '--dep',
    `nanocell-wasm:diagram=${diagramWasm}`,
    '-o',
    composeOut,
  ],
  { cwd: exampleDir }
);
runCommand('wasm-tools', ['validate', composeOut]);

if (skipRun) {
  console.log('[verify-wac-compose] 5/5 Skipped runtime execution (--no-run).');
  process.exit(0);
}

console.log('[verify-wac-compose] 5/5 Executing composed components on @nanocell/core...');
const { createNanocell } = await import('@nanocell/core');
const cell = createNanocell({ os: false });
try {
  cell.registerWasip3File('wac-demo-plug', plugOut);
  cell.registerWasip3File('wac-demo-wac', composeOut);

  for (const cmd of ['wac-demo-plug', 'wac-demo-wac']) {
    const res = await cell.exec(cmd);
    if (res.exitCode !== 0) {
      throw new Error(`${cmd} exited with ${res.exitCode}: ${res.stderr.trim()}`);
    }
    const parsed = JSON.parse(res.stdout.trim());
    if (
      !parsed.ok ||
      !(parsed.chartSvgBytes > 0) ||
      !(parsed.diagramSvgBytes > 0) ||
      !(parsed.diagramPngBytes > 0)
    ) {
      throw new Error(`Unexpected ${cmd} output: ${res.stdout.trim()}`);
    }
    console.log(`  - ${cmd}: OK ${res.stdout.trim()}`);
  }
} finally {
  await cell.close();
}

console.log('[verify-wac-compose] DONE: wkg + wac plug + wac compose verified end-to-end.');
