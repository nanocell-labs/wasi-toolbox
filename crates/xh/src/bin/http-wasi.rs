//! Multicall WASI 0.3 HTTP client component (`curl.wasm`): dispatches `curl`, `wget`,
//! and `xh` / `http` / `https` by `argv[0]`, sharing one `nanocell-curl` + `wasi:http/client` stack.
//!
//! Build:
//! `cargo +nightly build -p nanocell-xh --bin http-wasi --target wasm32-wasip3 --release --features wasi`

#[cfg(all(target_os = "wasi", feature = "wasi"))]
fn main() {
    nanocell_init_cwd::init_cwd();
    let invoked = std::env::args()
        .next()
        .and_then(|s| {
            std::path::Path::new(&s)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
        })
        .unwrap_or_default();

    let code = match invoked.as_str() {
        "wget" => nanocell_curl::wget::cli_main(|| nanocell_curl::wasi_transport::WasiTransport),
        "xh" | "http" | "https" => {
            nanocell_xh::cli_main(&nanocell_curl::wasi_transport::WasiTransport)
        }
        _ => nanocell_curl::client::cli_main(nanocell_curl::wasi_transport::WasiTransport),
    };
    std::process::exit(code);
}

#[cfg(not(all(target_os = "wasi", feature = "wasi")))]
fn main() {
    eprintln!("http-wasi must be built for wasm32-wasip3 with --features wasi");
    std::process::exit(2);
}
