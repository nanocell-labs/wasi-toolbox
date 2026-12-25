# `wasi-toolbox`

Pure-Rust **WASI 0.3 (`wasm32-wasip3`)** POSIX CLI tools and optional Office / Typst ToolPacks for [Nanocell](https://github.com/nanocell-labs/nanocell) and standard WASI 0.3 runtimes.

## Suites & Packages

| Package | Suite | Components |
| --- | --- | --- |
| [`@nanocell/toolbox`](./packages/toolbox) | `base` | 13 standard WASI 0.3 CLI tools: `coreutils`, `rg`, `sed`, `awk-rs`, `diffutils`, `find`, `jaq` (`jq`/`yq`/`tomlq`/`xq`), `archive` (`tar`/`zip`/`unzip`/`gzip`/`7z`/`zstd`/`xz`/`bzip2`/`ouch`/`unar`), `bc`, `utils` (`iconv`/`dos2unix`/`unix2dos`/`jo`/`gron`/`patch`/`file`/`xxd`/`column`/`rev`/`strings`/`tree`/`envsubst`/`uuidgen`/`ulid`/`urlencode`/`urldecode`/`semver`), `xml` (`xmllint`/`xmlstarlet`/`htmlq`/`html2md`), `git`, `curl` (`curl`/`wget`/`xh`/`http`/`https`) |
| [`@nanocell/toolbox-office`](./packages/toolbox-office) | `office` | 10 Office / PDF / media WASI 0.3 + WIT components: `pdf`, `docx`, `pptx`, `excel`, `office`, `email`, `ical`, `chart`, `image`, `render` (PDF/SVG rasterization + Mermaid/Graphviz diagrams) |
| [`@nanocell/toolbox-typst`](./packages/toolbox-typst) | `typst` | `typst.wasm` — Typst CLI & WIT PTC PDF/SVG compiler with bundled fonts |

## Layout

- `crates/` — All WASI 0.3 Rust crates: shared startup helper (`init-cwd`), HTTP CLIs (`curl`, `xh`), and standalone guest crates (`archive`, `bc`, `find`, `git`, `jaq`, `utils`, `xml`, `office`, `typst`).
- `examples/` — Standalone WASI 0.3 composition demos (`wac-compose`).
- `packages/` — npm distribution wrappers (`@nanocell/toolbox`, `@nanocell/toolbox-office`, `@nanocell/toolbox-typst`).
- `scripts/` — WASI 0.3 build, upstream build, `wasm-opt` optimization, verification, packaging, and `toolbox:fetch` scripts.
- `wkg-config.toml` — OCI registry namespace configuration for `wkg`.

## Using with `wkg` & `wac` (Standard WASI 0.3 Components)

All 24 components and the typed WIT packages are published as standard OCI artifacts to GHCR on every release using [`wkg`](https://github.com/bytecodealliance/wasm-pkg-tools):

### OCI / `wkg` Namespaces

| `wkg` Namespace | GHCR Path | Purpose |
| --- | --- | --- |
| `nanocell:*` | `ghcr.io/nanocell-labs/nanocell/<pkg>:<wit-ver>` | Typed WASI 0.3 async **WIT interface packages** (`nanocell:office@0.1.0`, `nanocell:typst@0.1.0`) for `wkg fetch` / `wit-bindgen` |
| `nanocell-wasm:*` | `ghcr.io/nanocell-labs/nanocell-wasm/<name>:<ver>` | Prebuilt **WASI 0.3 `.wasm` component binaries** (all 24 components; `:latest` tracks stable `v*` releases) for `wkg get` / `wkg oci pull` / `wac` |

### Exported WIT Interfaces

Every component uses pure standard `wasi:*@0.3.0` imports (no host-private imports).

- **13 Base CLI components** (`nanocell-wasm:{coreutils,rg,sed,awk-rs,diffutils,find,jaq,archive,bc,utils,xml,git,curl}`): export `wasi:cli/run@0.3.0` (`curl` also imports `wasi:http/client@0.3.0`).
- **11 Dual-export Office & Typst components**: each binary exports **both** `wasi:cli/run@0.3.0` **and** typed WASI 0.3 `async func` WIT interface(s) (with zero-copy `stream<u8>` / `stream<string>` payloads where applicable):

| Component (`wkg` package) | Exported WIT Interface | WIT Source | Key Exported `async func`s |
| --- | --- | --- | --- |
| `office.wasm` (`nanocell-wasm:office`) | `nanocell:office/office@0.1.0` | [`office.wit`](./crates/office/wit/office.wit) | `detect-format`, `to-markdown` |
| `pdf.wasm` (`nanocell-wasm:pdf`) | `nanocell:office/pdf@0.1.0` | [`pdf.wit`](./crates/office/wit/pdf.wit) | `info`, `info-from-stream`, `extract-text`, `stream-pages`, `merge`, `create-bytes`, `create-pdf-stream`, `watermark`, `stamp` |
| `docx.wasm` (`nanocell-wasm:docx`) | `nanocell:office/docx@0.1.0` | [`docx.wit`](./crates/office/wit/docx.wit) | `info`, `to-markdown`, `create-from-markdown`, `render-template` |
| `pptx.wasm` (`nanocell-wasm:pptx`) | `nanocell:office/pptx@0.1.0` | [`pptx.wit`](./crates/office/wit/pptx.wit) | `info`, `to-markdown`, `create-from-markdown`, `render-template` |
| `excel.wasm` (`nanocell-wasm:excel`) | `nanocell:office/excel@0.1.0` | [`excel.wit`](./crates/office/wit/excel.wit) | `info`, `read-rows`, `stream-rows`, `to-markdown`, `create-from-csv`, `merge`, `split` |
| `email.wasm` (`nanocell-wasm:email`) | `nanocell:office/email@0.1.0` | [`email.wit`](./crates/office/wit/email.wit) | `parse`, `to-markdown`, `extract-attachments`, `create` |
| `ical.wasm` (`nanocell-wasm:ical`) | `nanocell:office/ical@0.1.0` | [`ical.wit`](./crates/office/wit/ical.wit) | `list-events`, `detect-conflicts`, `create-event`, `list-contacts` |
| `chart.wasm` (`nanocell-wasm:chart`) | `nanocell:office/chart@0.1.0` | [`chart.wit`](./crates/office/wit/chart.wit) | `render-svg`, `render-from-file` |
| `image.wasm` (`nanocell-wasm:image`) | `nanocell:office/image@0.1.0` | [`image.wit`](./crates/office/wit/image.wit) | `info`, `info-from-stream`, `resize`, `convert`, `images-to-pdf`, `generate-qr`, `generate-qr-stream`, `decode-barcodes` |
| `render.wasm` (`nanocell-wasm:render`) | `nanocell:office/render@0.1.0`, `nanocell:office/diagram@0.1.0` | [`render.wit`](./crates/office/wit/render.wit) | `render-pdf`, `render-pdf-page-stream`, `render-svg`, `render-svg-stream`, `render-svg-from-stream`, `render-mermaid-svg`, `render-mermaid-file`, `render-mermaid-png-stream`, `render-dot-svg`, `render-dot-file`, `render-dot-png-stream` |
| `typst.wasm` (`nanocell-wasm:typst`) | `nanocell:typst/typst@0.1.0` | [`typst.wit`](./crates/typst/wit/typst.wit) | `compile-pdf`, `compile-pdf-stream`, `compile-svg`, `compile-svg-stream`, `compile-file` |

### Quickstart (`wkg` + `wac`)

Add the namespace mapping from [`wkg-config.toml`](./wkg-config.toml) to `~/.config/wasm-pkg/config.toml` (or pass `--config wkg-config.toml`):

```toml
[namespace_registries]
nanocell = { registry = "ghcr.io", metadata = { preferredProtocol = "oci", oci = { namespacePrefix = "nanocell-labs/" } } }
nanocell-wasm = { registry = "ghcr.io", metadata = { preferredProtocol = "oci", oci = { namespacePrefix = "nanocell-labs/" } } }
```

Import any exported interface in your component's `wit/world.wit`:

```wit
package my-app:demo@0.1.0;

world demo {
  import nanocell:office/chart@0.1.0;
  import nanocell:office/diagram@0.1.0;
  import nanocell:typst/typst@0.1.0;
}
```

Fetch WIT dependencies, pull components, and compose statically with `wac`:

```bash
# 1. Fetch WIT packages into wit/deps/
wkg fetch

# 2. Pull prebuilt WASI 0.3 components from GHCR
wkg get nanocell-wasm:chart
wkg get nanocell-wasm:render
wkg oci pull ghcr.io/nanocell-labs/nanocell-wasm/typst:latest

# 3. Compose with `wac plug` or `wac compose` (full runnable demo in examples/wac-compose/)
wac plug my-app.wasm --plug chart.wasm --plug render.wasm -o composed.wasm
wasmtime run -S p3 composed.wasm
```

Verify WIT packaging and end-to-end `wac plug` / `wac compose` locally:

```bash
pnpm verify:wit
pnpm verify:wac
```

## Development

```bash
# Fetch prebuilt WASI 0.3 .wasm components from the latest toolbox-v* release
pnpm toolbox:fetch

# Verify all 24 WASI 0.3 components
pnpm verify:toolbox:all

# Run host Rust tests (nanocell-curl, nanocell-xh, nanocell-init-cwd)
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
