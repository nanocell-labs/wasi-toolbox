#!/usr/bin/env node
/**
 * Build WIT packages (`wkg build`), validate WASI 0.3 components (`wasm-tools validate`),
 * and publish `nanocell-labs/wasi-toolbox` WASI 0.3 WIT packages & component binaries
 * to an OCI registry (GHCR by default) via `wkg oci push`.
 *
 * Namespace layout (matches `wkg-config.toml`):
 *   - WIT interface packages (`nanocell:*`):
 *       ghcr.io/<owner>/nanocell/office:<wit-version>
 *       ghcr.io/<owner>/nanocell/typst:<wit-version>
 *   - Prebuilt standard WASI 0.3 components (`nanocell-wasm:*`, all 28 components):
 *       ghcr.io/<owner>/nanocell-wasm/<name>:<version>  (+ `:latest` unless `--no-latest`)
 *
 * Usage:
 *   node scripts/publish-toolbox-oci.mjs --build-wit-only --strict-validate
 *   node scripts/publish-toolbox-oci.mjs --dry-run --version 0.3.1
 *   node scripts/publish-toolbox-oci.mjs --version 0.3.1 --suite all
 *   node scripts/publish-toolbox-oci.mjs --version 0.3.1 --component diagram,chart,typst
 *
 * Authentication (when pushing):
 *   Set `WKG_OCI_USERNAME` and `WKG_OCI_PASSWORD` (e.g. `GITHUB_TOKEN` with `packages: write`),
 *   or log in beforehand via `docker login ghcr.io`.
 */

import { spawnSync } from 'node:child_process';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import { commandExists, readGitSha, repoRoot, runCommand, sha256File } from './_lib.mjs';

const WIT_PACKAGES = [
  {
    id: 'office',
    namespace: 'nanocell',
    name: 'office',
    witDir: 'crates/office/wit',
    entryWit: 'crates/office/wit/office.wit',
    description:
      'WASI 0.3 async WIT interfaces for pure-Rust Office, PDF, Email, Calendar, Chart, Diagram, Image & Render components',
  },
  {
    id: 'typst',
    namespace: 'nanocell',
    name: 'typst',
    witDir: 'crates/typst/wit',
    entryWit: 'crates/typst/wit/typst.wit',
    description: 'WASI 0.3 async WIT interface for pure-Rust Typst PDF/SVG typesetting component',
  },
];

// All 28 standard WASI 0.3 components (pure wasi:*@0.3.0 imports)
const OCI_COMPONENTS = [
  // Base CLI suite (16 components)
  {
    name: 'coreutils',
    suite: 'base',
    file: 'packages/toolbox/wasm/coreutils.wasm',
    description: 'uutils coreutils (78 GNU utilities) compiled to WASI 0.3 (wasm32-wasip3)',
  },
  {
    name: 'rg',
    suite: 'base',
    file: 'packages/toolbox/wasm/rg.wasm',
    description: 'ripgrep fast recursive search compiled to WASI 0.3 (wasm32-wasip3)',
  },
  {
    name: 'sed',
    suite: 'base',
    file: 'packages/toolbox/wasm/sed.wasm',
    description: 'uutils sed stream editor compiled to WASI 0.3 (wasm32-wasip3)',
  },
  {
    name: 'diffutils',
    suite: 'base',
    file: 'packages/toolbox/wasm/diffutils.wasm',
    description: 'uutils diff/cmp compiled to WASI 0.3 (wasm32-wasip3)',
  },
  {
    name: 'awk-rs',
    suite: 'base',
    file: 'packages/toolbox/wasm/awk-rs.wasm',
    description: 'Pure-Rust AWK interpreter compiled to WASI 0.3 (wasm32-wasip3)',
  },
  {
    name: 'jaq',
    suite: 'base',
    file: 'packages/toolbox/wasm/jaq.wasm',
    description: 'jq/yq/tomlq/xq JSON/YAML/TOML/XML processor compiled to WASI 0.3 (wasm32-wasip3)',
  },
  {
    name: 'find',
    suite: 'base',
    file: 'packages/toolbox/wasm/find.wasm',
    description: 'POSIX find utility compiled to WASI 0.3 (wasm32-wasip3)',
  },
  {
    name: 'archive',
    suite: 'base',
    file: 'packages/toolbox/wasm/archive.wasm',
    description: 'Multi-format archive CLI (tar/zip/gzip/zstd/xz/bzip2/7z) compiled to WASI 0.3',
  },
  {
    name: 'bc',
    suite: 'base',
    file: 'packages/toolbox/wasm/bc.wasm',
    description: 'Arbitrary-precision bc calculator compiled to WASI 0.3 (wasm32-wasip3)',
  },
  {
    name: 'strings',
    suite: 'base',
    file: 'packages/toolbox/wasm/strings.wasm',
    description: 'Binary strings extractor compiled to WASI 0.3 (wasm32-wasip3)',
  },
  {
    name: 'utils',
    suite: 'base',
    file: 'packages/toolbox/wasm/utils.wasm',
    description:
      'Pure-Rust multicall CLI utilities (iconv/dos2unix/unix2dos/jo/gron/patch/file/xxd/column/rev) compiled to WASI 0.3',
  },
  {
    name: 'xml',
    suite: 'base',
    file: 'packages/toolbox/wasm/xml.wasm',
    description: 'XXE-safe pure-Rust xmllint & xmlstarlet XML CLI compiled to WASI 0.3 (wasm32-wasip3)',
  },
  {
    name: 'git',
    suite: 'base',
    file: 'packages/toolbox/wasm/git.wasm',
    description: 'Pure-Rust git CLI compiled to WASI 0.3 (wasm32-wasip3)',
  },
  {
    name: 'curl',
    suite: 'base',
    file: 'packages/toolbox/wasm/curl.wasm',
    description: 'curl-compatible HTTP client over wasi:http/client@0.3.0',
  },
  {
    name: 'wget',
    suite: 'base',
    file: 'packages/toolbox/wasm/wget.wasm',
    description: 'wget-compatible HTTP downloader over wasi:http/client@0.3.0',
  },
  {
    name: 'xh',
    suite: 'base',
    file: 'packages/toolbox/wasm/xh.wasm',
    description: 'xh/HTTPie-compatible HTTP client over wasi:http/client@0.3.0',
  },

  // Office dual-export suite (11 components: CLI + typed async WIT exports)
  {
    name: 'office',
    suite: 'office',
    file: 'packages/toolbox-office/wasm/office.wasm',
    description: 'Unified Office/PDF/HTML/RTF format detector & Markdown converter (WASI 0.3 CLI + WIT)',
  },
  {
    name: 'excel',
    suite: 'office',
    file: 'packages/toolbox-office/wasm/excel.wasm',
    description: 'Excel/ODS spreadsheet reader, writer & streaming converter (WASI 0.3 CLI + WIT)',
  },
  {
    name: 'docx',
    suite: 'office',
    file: 'packages/toolbox-office/wasm/docx.wasm',
    description: 'Word (.docx/.doc) inspector, Markdown converter & template renderer (WASI 0.3 CLI + WIT)',
  },
  {
    name: 'pptx',
    suite: 'office',
    file: 'packages/toolbox-office/wasm/pptx.wasm',
    description: 'PowerPoint (.pptx/.ppt) inspector, converter & template renderer (WASI 0.3 CLI + WIT)',
  },
  {
    name: 'pdf',
    suite: 'office',
    file: 'packages/toolbox-office/wasm/pdf.wasm',
    description: 'Pure-Rust PDF inspect, extract, merge, watermark & streaming creator (WASI 0.3 CLI + WIT)',
  },
  {
    name: 'email',
    suite: 'office',
    file: 'packages/toolbox-office/wasm/email.wasm',
    description: 'Email (.eml/.msg) parser, attachment extractor & builder (WASI 0.3 CLI + WIT)',
  },
  {
    name: 'ical',
    suite: 'office',
    file: 'packages/toolbox-office/wasm/ical.wasm',
    description: 'iCalendar (.ics) & vCard (.vcf) parser, conflict detector & generator (WASI 0.3 CLI + WIT)',
  },
  {
    name: 'chart',
    suite: 'office',
    file: 'packages/toolbox-office/wasm/chart.wasm',
    description: 'Publication-ready SVG chart renderer (bar/line/pie/donut/gantt) (WASI 0.3 CLI + WIT)',
  },
  {
    name: 'image',
    suite: 'office',
    file: 'packages/toolbox-office/wasm/image.wasm',
    description: 'Image inspect/resize/convert, QR generator & barcode decoder (WASI 0.3 CLI + WIT)',
  },
  {
    name: 'render',
    suite: 'office',
    file: 'packages/toolbox-office/wasm/render.wasm',
    description: 'Pure-Rust PDF (hayro) & SVG (resvg) rasterizer to PNG/JPEG streams (WASI 0.3 CLI + WIT)',
  },
  {
    name: 'diagram',
    suite: 'office',
    file: 'packages/toolbox-office/wasm/diagram.wasm',
    description: 'Pure-Rust Mermaid & Graphviz DOT diagram renderer to SVG/PNG streams (WASI 0.3 CLI + WIT)',
  },

  // Typst dual-export suite (1 component)
  {
    name: 'typst',
    suite: 'typst',
    file: 'packages/toolbox-typst/wasm/typst.wasm',
    description: 'Pure-Rust Typst typesetting engine compiling .typ to PDF/SVG streams (WASI 0.3 CLI + WIT)',
  },
];

function detectRepoSlug() {
  if (process.env.GITHUB_REPOSITORY) {
    return process.env.GITHUB_REPOSITORY;
  }
  const probe = spawnSync('git', ['remote', 'get-url', 'origin'], {
    cwd: repoRoot,
    encoding: 'utf8',
  });
  if (probe.status === 0) {
    const url = probe.stdout.trim();
    const match = url.match(/github\.com[:/]([^/]+\/[^/.]+?)(?:\.git)?$/i);
    if (match) return match[1];
  }
  return 'nanocell-labs/wasi-toolbox';
}

function readWitPackageVersion(witFilePath) {
  const src = fs.readFileSync(witFilePath, 'utf8');
  const match = src.match(/^\s*package\s+[a-z0-9-]+:[a-z0-9-]+@([0-9]+\.[0-9]+\.[0-9]+(?:-[A-Za-z0-9.-]+)?)\s*;/m);
  if (!match) {
    throw new Error(`Could not parse WIT package version from ${witFilePath}`);
  }
  return match[1];
}

function buildWitPackage(spec, outDir) {
  const entryAbs = path.join(repoRoot, spec.entryWit);
  const witDirAbs = path.join(repoRoot, spec.witDir);
  const version = readWitPackageVersion(entryAbs);
  fs.mkdirSync(outDir, { recursive: true });
  const outFile = path.join(outDir, `${spec.namespace}-${spec.name}@${version}.wasm`);

  // Run `wkg build` inside a temp cwd so it does not write a stray `wkg.lock` in repoRoot.
  const tmpCwd = fs.mkdtempSync(path.join(os.tmpdir(), 'nanocell-wkg-wit-'));
  try {
    runCommand('wkg', ['build', '--wit-dir', witDirAbs, '--output', outFile], { cwd: tmpCwd });
  } finally {
    fs.rmSync(tmpCwd, { recursive: true, force: true });
  }

  return {
    ...spec,
    version,
    outFile,
    size: fs.statSync(outFile).size,
    sha256: sha256File(outFile),
  };
}

function validateComponent(filePath, { requireValidator }) {
  if (!commandExists('wasm-tools')) {
    if (requireValidator) {
      throw new Error('`wasm-tools` is required for --strict-validate but was not found on PATH.');
    }
    return false;
  }
  runCommand('wasm-tools', ['validate', filePath], { stdio: 'pipe' });
  return true;
}

function pushOciArtifact({ ref, filePath, description, version, repoUrl, gitSha, dryRun }) {
  const args = [
    'oci',
    'push',
    ref,
    filePath,
    '--annotation',
    `org.opencontainers.image.source=${repoUrl}`,
    '--annotation',
    'org.opencontainers.image.licenses=MIT',
    '--annotation',
    `org.opencontainers.image.version=${version}`,
    '--annotation',
    `org.opencontainers.image.description=${description}`,
  ];
  if (gitSha) {
    args.push('--annotation', `org.opencontainers.image.revision=${gitSha}`);
  }

  if (dryRun) {
    console.log(`  [dry-run] wkg ${args.map((a) => (a.includes(' ') ? JSON.stringify(a) : a)).join(' ')}`);
    return;
  }
  console.log(`  [push] ${ref} <- ${path.relative(repoRoot, filePath)}`);
  runCommand('wkg', args);
}

const argv = process.argv.slice(2);
let buildWitOnly = false;
let dryRun = false;
let noLatest = false;
let strictValidate = false;
let suite = 'all';
let registry = 'ghcr.io';
let ownerOverride = null;
let versionOverride = null;
let outDir = path.join(repoRoot, 'dist/wit');
const requestedComponents = [];

for (let i = 0; i < argv.length; i++) {
  const arg = argv[i];
  if (arg === '--build-wit-only') {
    buildWitOnly = true;
  } else if (arg === '--dry-run') {
    dryRun = true;
  } else if (arg === '--no-latest') {
    noLatest = true;
  } else if (arg === '--strict-validate') {
    strictValidate = true;
  } else if (arg === '--suite' && i + 1 < argv.length) {
    suite = argv[++i];
  } else if (arg === '--registry' && i + 1 < argv.length) {
    registry = argv[++i];
  } else if (arg === '--owner' && i + 1 < argv.length) {
    ownerOverride = argv[++i].toLowerCase();
  } else if (arg === '--version' && i + 1 < argv.length) {
    versionOverride = argv[++i].replace(/^toolbox-/, '').replace(/^v/, '');
  } else if (arg === '--out-dir' && i + 1 < argv.length) {
    outDir = path.resolve(repoRoot, argv[++i]);
  } else if (arg === '--component' && i + 1 < argv.length) {
    for (const part of argv[++i].split(',')) {
      const trimmed = part.trim();
      if (trimmed) requestedComponents.push(trimmed);
    }
  } else if (arg === '--help' || arg === '-h') {
    console.log(
      'Usage: node scripts/publish-toolbox-oci.mjs [--build-wit-only] [--dry-run] [--strict-validate] [--no-latest] [--suite all|wit|base|office|typst] [--component <names>] [--version <semver>] [--owner <github-owner>] [--registry <ghcr.io>] [--out-dir <dir>]'
    );
    process.exit(0);
  } else {
    throw new Error(`Unknown argument: ${arg}`);
  }
}

if (!commandExists('wkg')) {
  throw new Error(
    '`wkg` (wasm-pkg-tools) not found on PATH. Install from https://github.com/bytecodealliance/wasm-pkg-tools/releases'
  );
}

const rootPkg = JSON.parse(fs.readFileSync(path.join(repoRoot, 'package.json'), 'utf8'));
const version = versionOverride ?? String(rootPkg.version);
const repoSlug = detectRepoSlug();
const owner = (ownerOverride ?? repoSlug.split('/')[0]).toLowerCase();
const repoUrl = `https://github.com/${repoSlug}`;
const gitSha = readGitSha();

const validSuites = new Set(['all', 'wit', 'base', 'office', 'typst']);
if (!validSuites.has(suite)) {
  throw new Error(`Invalid --suite '${suite}'. Expected one of: ${[...validSuites].join(', ')}`);
}

const includeWit = requestedComponents.length === 0 && (suite === 'all' || suite === 'wit');
const selectedComponents = buildWitOnly
  ? []
  : requestedComponents.length > 0
    ? requestedComponents.map((name) => {
        const found = OCI_COMPONENTS.find((c) => c.name === name);
        if (!found) {
          throw new Error(
            `Unknown OCI component '${name}'. Available: ${OCI_COMPONENTS.map((c) => c.name).join(', ')}`
          );
        }
        return found;
      })
    : suite === 'wit'
      ? []
      : suite === 'all'
        ? OCI_COMPONENTS
        : OCI_COMPONENTS.filter((c) => c.suite === suite);

const builtWitPackages = [];
if (includeWit || buildWitOnly) {
  console.log('[publish-toolbox-oci] Building WIT packages with `wkg build`...');
  for (const witSpec of WIT_PACKAGES) {
    const built = buildWitPackage(witSpec, outDir);
    const validated = validateComponent(built.outFile, { requireValidator: strictValidate });
    builtWitPackages.push(built);
    console.log(
      `  - ${built.namespace}:${built.name}@${built.version} -> ${path.relative(repoRoot, built.outFile)} (${(built.size / 1024).toFixed(1)} KiB${validated ? ', validated' : ''})`
    );
  }
}

const validatedComponents = [];
if (selectedComponents.length > 0) {
  console.log(
    `[publish-toolbox-oci] Verifying ${selectedComponents.length} WASI 0.3 components...`
  );
  for (const comp of selectedComponents) {
    const absPath = path.join(repoRoot, comp.file);
    if (!fs.existsSync(absPath)) {
      throw new Error(
        `Missing component binary: ${comp.file}. Run \`pnpm toolbox:fetch\` or build it first.`
      );
    }
    validateComponent(absPath, { requireValidator: strictValidate });
    validatedComponents.push({
      ...comp,
      absPath,
      size: fs.statSync(absPath).size,
      sha256: sha256File(absPath),
    });
  }
  console.log(
    `[publish-toolbox-oci] OK: verified ${validatedComponents.length} WASI 0.3 components.`
  );
}

const ociManifest = {
  schemaVersion: 1,
  registry,
  owner,
  repository: repoUrl,
  version,
  gitSha,
  witPackages: builtWitPackages.map((w) => ({
    package: `${w.namespace}:${w.name}@${w.version}`,
    ociRef: `${registry}/${owner}/${w.namespace}/${w.name}:${w.version}`,
    size: w.size,
    sha256: w.sha256,
  })),
  components: validatedComponents.map((c) => ({
    package: `nanocell-wasm:${c.name}@${version}`,
    suite: c.suite,
    ociRef: `${registry}/${owner}/nanocell-wasm/${c.name}:${version}`,
    latestRef: noLatest ? null : `${registry}/${owner}/nanocell-wasm/${c.name}:latest`,
    size: c.size,
    sha256: c.sha256,
  })),
};

fs.mkdirSync(outDir, { recursive: true });
const manifestPath = path.join(outDir, 'oci-manifest.json');
fs.writeFileSync(manifestPath, JSON.stringify(ociManifest, null, 2) + '\n', 'utf8');

if (buildWitOnly) {
  console.log(
    `[publish-toolbox-oci] DONE (--build-wit-only): built ${builtWitPackages.length} WIT packages, manifest -> ${path.relative(repoRoot, manifestPath)}`
  );
  process.exit(0);
}

console.log(
  `[publish-toolbox-oci] ${dryRun ? 'Dry-run publishing' : 'Publishing'} to ${registry}/${owner}/...`
);

for (const w of builtWitPackages) {
  const ref = `${registry}/${owner}/${w.namespace}/${w.name}:${w.version}`;
  pushOciArtifact({
    ref,
    filePath: w.outFile,
    description: w.description,
    version: w.version,
    repoUrl,
    gitSha,
    dryRun,
  });
}

for (const c of validatedComponents) {
  const versionedRef = `${registry}/${owner}/nanocell-wasm/${c.name}:${version}`;
  pushOciArtifact({
    ref: versionedRef,
    filePath: c.absPath,
    description: c.description,
    version,
    repoUrl,
    gitSha,
    dryRun,
  });
  if (!noLatest) {
    const latestRef = `${registry}/${owner}/nanocell-wasm/${c.name}:latest`;
    pushOciArtifact({
      ref: latestRef,
      filePath: c.absPath,
      description: c.description,
      version,
      repoUrl,
      gitSha,
      dryRun,
    });
  }
}

console.log(
  `[publish-toolbox-oci] DONE: ${builtWitPackages.length} WIT packages + ${validatedComponents.length} WASI 0.3 components (${dryRun ? 'dry-run' : 'published'}).`
);
