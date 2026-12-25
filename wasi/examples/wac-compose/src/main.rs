#[cfg(target_os = "wasi")]
mod bindings {
    wit_bindgen::generate!({
        world: "wac-demo",
        path: "wit",
        generate_all,
    });
}

#[cfg(target_os = "wasi")]
async fn run_demo() -> Result<(), String> {
    use bindings::nanocell::office::{chart, diagram};

    // 1. Cross-component async call to `chart.wasm` with typed WIT records
    let chart_svg = chart::render_svg(
        "bar".to_string(),
        vec!["Q1".to_string(), "Q2".to_string(), "Q3".to_string()],
        vec![chart::DataSeries {
            name: "Latency (ms)".to_string(),
            values: vec![1.2, 0.8, 0.5],
        }],
        Some("WASI 0.3 Composition".to_string()),
        Some(640),
        Some(360),
    )
    .await?;

    if !chart_svg.contains("<svg") {
        return Err("chart::render_svg did not return an <svg> document".to_string());
    }

    // 2. Cross-component async call to `diagram.wasm` (Mermaid -> SVG)
    let mermaid_src = "flowchart LR\n  A[wac-demo] -->|WIT async| B[chart.wasm]\n  A -->|stream<u8>| C[diagram.wasm]\n";
    let diagram_svg = diagram::render_mermaid_svg(mermaid_src.to_string(), None, None).await?;
    if !diagram_svg.contains("<svg") {
        return Err("diagram::render_mermaid_svg did not return an <svg> document".to_string());
    }

    // 3. Cross-component WASI 0.3 native async `stream<u8>` (Mermaid -> PNG bytes)
    let png_stream = diagram::render_mermaid_png_stream(
        mermaid_src.to_string(),
        None,
        Some("#ffffff".to_string()),
        Some(640),
        None,
        Some(1.0),
        None,
    )
    .await?;

    let png_bytes = png_stream.collect().await;

    const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if png_bytes.len() < PNG_MAGIC.len() || &png_bytes[..8] != PNG_MAGIC {
        return Err(format!(
            "diagram::render_mermaid_png_stream returned invalid PNG ({} bytes)",
            png_bytes.len()
        ));
    }

    println!(
        "{{\"ok\":true,\"chartSvgBytes\":{},\"diagramSvgBytes\":{},\"diagramPngBytes\":{}}}",
        chart_svg.len(),
        diagram_svg.len(),
        png_bytes.len()
    );
    Ok(())
}

fn main() {
    #[cfg(target_os = "wasi")]
    {
        if let Err(err) = wit_bindgen::block_on(run_demo()) {
            eprintln!("wac-demo failed: {err}");
            std::process::exit(1);
        }
    }
    #[cfg(not(target_os = "wasi"))]
    {
        eprintln!("Build with: cargo +nightly build --target wasm32-wasip3 --release");
        std::process::exit(1);
    }
}
