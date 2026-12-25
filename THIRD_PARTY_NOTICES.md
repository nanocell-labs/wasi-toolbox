# Third-Party Notices

`wasi-toolbox` is licensed under the [MIT License](./LICENSE).

This repository builds and packages WebAssembly (WASI 0.3) components distributed via `@nanocell/toolbox`, `@nanocell/toolbox-office`, and `@nanocell/toolbox-typst`, built upon several open-source Rust projects. Their respective licenses and copyright notices are listed below.

---

## 1. Base WASI 0.3 CLI Components (`@nanocell/toolbox`)

| Artifact (`packages/toolbox/wasm/`) | Upstream Project | License | Notes |
| --- | --- | --- | --- |
| `coreutils.wasm` | [uutils/coreutils](https://github.com/uutils/coreutils) | MIT | 78-in-1 Rust GNU coreutils multicall binary. Copyright (c) uutils developers. |
| `rg.wasm` | [BurntSushi/ripgrep](https://github.com/BurntSushi/ripgrep) | Unlicense OR MIT | Fast regex search tool. Copyright (c) Andrew Gallant. |
| `sed.wasm` | [uutils/sed](https://github.com/uutils/sed) | MIT | Rust stream editor. Copyright (c) uutils developers. |
| `diffutils.wasm` | [uutils/diffutils](https://github.com/uutils/diffutils) | MIT OR Apache-2.0 | Rust `diff` and `cmp` utilities. Copyright (c) uutils developers. |
| `awk-rs.wasm` | Rust AWK (`awk-rs` / `uutils/awk`) | MIT OR Apache-2.0 | Rust AWK implementation compiled to WASI 0.3. |
| `jaq.wasm` | [01mf02/jaq](https://github.com/01mf02/jaq) (`jaq-all`) | MIT | JSON / YAML / TOML / XML query processor (`jq` / `jaq` / `yq` / `tomlq` / `xq`). Copyright (c) Michael Färber. |
| `find.wasm` | `nanocell-find` (uses [BurntSushi/ripgrep `globset`](https://github.com/BurntSushi/ripgrep) & [BurntSushi/walkdir](https://github.com/BurntSushi/walkdir)) | MIT (deps: Unlicense OR MIT) | Pure-Rust WASI 0.3 `find` utility. |
| `archive.wasm` | `nanocell-archive` (uses [alexcrichton/tar-rs](https://github.com/alexcrichton/tar-rs), [zip-rs/zip2](https://github.com/zip-rs/zip2), [rust-lang/flate2-rs](https://github.com/rust-lang/flate2-rs), `bzip2`, `ruzstd`, `lzma-rust2`, `sevenz-rust2`) | MIT (deps: MIT / Apache-2.0 / BSD-3-Clause) | Pure-Rust WASI 0.3 universal multicall archive CLI (`tar`, `zip`, `unzip`, `gzip`, `7z`, `zstd`, `xz`, `bzip2`, `ouch`, `unar`). |
| `bc.wasm` | `nanocell-bc` (uses [`dashu-int` / `dashu-float`](https://github.com/cmpute/dashu)) | MIT (deps: MIT OR Apache-2.0) | Pure-Rust WASI 0.3 arbitrary-precision `bc` calculator with `-l` mathlib. |
| `utils.wasm` | `nanocell-utils` (uses `diffy`, `encoding_rs`, `serde_json`, `lexopt`, `glob-match`, `shellexpand`, `uuid`, `ulid`, `percent-encoding`, `form_urlencoded`, `semver`) | MIT (deps: MIT OR Apache-2.0) | Pure-Rust WASI 0.3 multicall text, encoding, inspection, binary strings, tree, template, ID, URL, semver, and patching CLI (`iconv`, `dos2unix`, `unix2dos`, `jo`, `gron`, `patch`, `file`, `xxd`, `column`, `rev`, `strings`, `tree`, `envsubst`, `uuidgen`, `ulid`, `urlencode`, `urldecode`, `semver`). |
| `xml.wasm` | `nanocell-xml` (uses [tafia/quick-xml](https://github.com/tafia/quick-xml), `sxd-document`, `sxd-xpath`, [niklak/dom_smoothie](https://github.com/niklak/dom_smoothie), [niklak/dom_query](https://github.com/niklak/dom_query), `html5ever`, `fluent-uri`, `encoding_rs`, `serde_json`, `lexopt`) | MIT (deps: MIT / Apache-2.0) | Pure-Rust WASI 0.3 XXE-safe multicall XML & HTML5 CLI (`xmllint`, `xmlstarlet`, `htmlq`, `html2md`). |
| `curl.wasm` | `nanocell-curl` + `nanocell-xh` (`http-wasi`, uses [rust-lang/flate2-rs](https://github.com/rust-lang/flate2-rs), [dropbox/rust-brotli](https://github.com/dropbox/rust-brotli), [KillingSpark/zstd-rs](https://github.com/KillingSpark/zstd-rs)) | MIT (deps: MIT / Apache-2.0 / BSD-3-Clause) | Pure-Rust WASI 0.3 multicall HTTP client (`curl`, `wget`, `xh`, `http`, `https`) over `wasi:http`. |
| `git.wasm` | `nanocell-git` (uses [GitoxideLabs/gitoxide](https://github.com/GitoxideLabs/gitoxide) `gix`) | MIT (deps: MIT OR Apache-2.0) | Pure-Rust WASI 0.3 read-only Git client (`status`, `log`, `diff`, `show`, `blame`, `grep`, etc.). |

---

## 2. Optional WASI 0.3 ToolPacks (`@nanocell/toolbox-office`, `@nanocell/toolbox-typst`)

| Suite / Artifact | Major Upstream Rust Dependencies | License | Notes |
| --- | --- | --- | --- |
| `packages/toolbox-office/wasm/*.wasm` (`excel`, `docx`, `pptx`, `pdf`, `office`, `email`, `ical`, `chart`, `image`, `render`) | `calamine`, `rust_xlsxwriter`, `lopdf`, `quick-xml`, `zip`, `cfb`, `mail-parser`, `mail-builder`, `calcard`, `htmd`, `rtf-parser`, `image`, `qrcode`, `rxing`, `hayro`, `resvg`, `dejavu`, `mermaid-rs-renderer`, `graphviz-pure` | MIT / Apache-2.0 / MPL-2.0 (see crate licenses; `resvg` is MPL-2.0, `dejavu` fonts are Bitstream Vera / Arev) | Pure-Rust WASI 0.3 + WIT Office, PDF, email, calendar, chart, barcode/QR, SVG/PDF rasterization, and diagram components. |
| `packages/toolbox-typst/wasm/typst.wasm` | [typst/typst](https://github.com/typst/typst) (`typst`, `typst-layout`, `typst-pdf`, `typst-svg`, `typst-assets`) | Apache-2.0 | Pure-Rust WASI 0.3 + WIT Typst typesetting compiler with bundled fonts. |

---

## 3. Shared WASI & Toolchain Dependencies

| Project | License | Usage |
| --- | --- | --- |
| [bytecodealliance/wit-bindgen](https://github.com/bytecodealliance/wit-bindgen) | Apache-2.0 WITH LLVM-exception | WASI 0.3 Component Model guest WIT bindings across `crates/curl`, `crates/office`, and `crates/typst`. |
| [WebAssembly/binaryen](https://github.com/WebAssembly/binaryen) (`wasm-opt`) | Apache-2.0 | Build-time WebAssembly size optimization pass (not bundled in artifacts). |

---

## 4. License Texts & References

- **MIT License**: See [LICENSE](./LICENSE) in the root of this repository.
- **Apache License, Version 2.0 (with LLVM-exception where applicable)**: <https://www.apache.org/licenses/LICENSE-2.0> and <https://spdx.org/licenses/LLVM-exception.html>
- **The Unlicense**: <https://unlicense.org/>
- **BSD 3-Clause License**: <https://spdx.org/licenses/BSD-3-Clause.html>
- **Mozilla Public License 2.0 (`MPL-2.0`)**: <https://www.mozilla.org/en-US/MPL/2.0/>
