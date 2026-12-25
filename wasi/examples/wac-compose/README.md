# WASI 0.3 Composition Demo (`wkg` + `wac`)

Minimal end-to-end demo showing how to consume `nanocell-labs/wasi-toolbox` typed WASI 0.3 components (`chart.wasm` and `diagram.wasm`) from an external Rust component using [`wkg`](https://github.com/bytecodealliance/wasm-pkg-tools) and [`wac`](https://github.com/bytecodealliance/wac).

What it exercises across component boundaries:
1. `nanocell:office/chart@0.1.0.render-svg` — async WIT call with typed `data-series` records -> SVG string
2. `nanocell:office/diagram@0.1.0.render-mermaid-svg` — async Mermaid rendering -> SVG string
3. `nanocell:office/diagram@0.1.0.render-mermaid-png-stream` — native WASI 0.3 async `stream<u8>` PNG bytes piped directly from `diagram.wasm` to `nanocell-wac-demo`

## Quickstart (One Command from Repo Root)

```bash
pnpm verify:wac
```

## Manual Steps

```bash
cd wasi/examples/wac-compose

# 1. Fetch WIT dependencies (uses local `wkg.toml` override; remove `[overrides]`
#    and pass `--config ../../wkg-config.toml` to fetch from GHCR instead)
wkg fetch

# 2. Build the WASI 0.3 socket component
cargo +nightly build --target wasm32-wasip3 --release

# 3a. Compose with `wac plug`
wac plug target/wasm32-wasip3/release/nanocell-wac-demo.wasm \
  --plug ../../../packages/toolbox-office/wasm/chart.wasm \
  --plug ../../../packages/toolbox-office/wasm/diagram.wasm \
  -o composed-plug.wasm

# 3b. Or compose declaratively with `wac compose`
wac compose compose.wac \
  --dep nanocell:wac-demo=target/wasm32-wasip3/release/nanocell-wac-demo.wasm \
  --dep nanocell-wasm:chart=../../../packages/toolbox-office/wasm/chart.wasm \
  --dep nanocell-wasm:diagram=../../../packages/toolbox-office/wasm/diagram.wasm \
  -o composed-wac.wasm

# 4. Validate and run on Wasmtime (v46+ / WASI 0.3) or Nanocell
wasm-tools validate composed-plug.wasm
wasmtime run -S p3 composed-plug.wasm
```
