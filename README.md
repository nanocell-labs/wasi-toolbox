# `wasi-toolbox`

Pure-Rust **WASI 0.3 (`wasm32-wasip3`)** POSIX CLI tools and optional Office / Typst ToolPacks for [Nanocell](https://github.com/nanocell-labs/nanocell) and standard WASI 0.3 runtimes.

## Suites & Packages

| Package | Suite | Components |
| --- | --- | --- |
| [`@nanocell/toolbox`](./packages/toolbox) | `base` | 16 standard WASI 0.3 CLI tools: `coreutils`, `rg`, `sed`, `awk-rs`, `diffutils`, `find`, `jaq` (`jq`/`yq`/`tomlq`/`xq`), `archive` (`tar`/`zip`/`unzip`/`gzip`/`7z`/`zstd`/`xz`/`bzip2`/`ouch`/`unar`), `bc`, `strings`, `utils` (`iconv`/`dos2unix`/`unix2dos`/`jo`/`gron`/`patch`/`file`/`xxd`/`column`/`rev`), `xml` (`xmllint`/`xmlstarlet`), `git`, `curl`, `wget`, `xh` |
| [`@nanocell/toolbox-office`](./packages/toolbox-office) | `office` | 11 Office / PDF / media WASI 0.3 + WIT components: `pdf`, `docx`, `pptx`, `excel`, `office`, `email`, `ical`, `chart`, `image`, `diagram`, `render` |
| [`@nanocell/toolbox-typst`](./packages/toolbox-typst) | `typst` | `typst.wasm` — Typst CLI & WIT PTC PDF/SVG compiler with bundled fonts |

## Layout

- `crates/` — Shared WASI startup helper (`nanocell-wasi-init-cwd`) and HTTP CLI crates (`nanocell-curl`, `nanocell-xh`).
- `wasi/` — Standalone WASI 0.3 guest Rust crates (`archive`, `bc`, `find`, `git`, `jaq`, `strings`, `utils`, `xml`, `office`, `typst`).
- `packages/` — npm distribution wrappers (`@nanocell/toolbox`, `@nanocell/toolbox-office`, `@nanocell/toolbox-typst`).
- `scripts/` — WASI 0.3 build, upstream build, `wasm-opt` optimization, verification, packaging, and `toolbox:fetch` scripts.

## Development

```bash
# Fetch prebuilt WASI 0.3 .wasm components from the latest toolbox-v* release
pnpm toolbox:fetch

# Verify all 28 WASI 0.3 components
pnpm verify:toolbox:all

# Run host Rust tests (nanocell-curl, nanocell-xh, nanocell-wasi-init-cwd)
cargo test --workspace

# Build, typecheck, and run Vitest integration tests against @nanocell/core
pnpm install
pnpm build
pnpm typecheck
pnpm test
```

Rebuilding `.wasm` components locally requires Rust nightly with `wasm32-wasip3` and Binaryen `wasm-opt`:

```bash
node scripts/build-toolbox-wasm.mjs --component find
pnpm --filter @nanocell/toolbox-office build:wasm
pnpm --filter @nanocell/toolbox-typst build:wasm
```

## License

[MIT](./LICENSE) — see [THIRD_PARTY_NOTICES.md](./THIRD_PARTY_NOTICES.md) for upstream Rust CLI licenses.
