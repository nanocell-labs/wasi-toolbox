crate::define_wit_component!(
    EMBEDDED_RENDER_WIT_SOURCE,
    RenderWitComponent,
    "render-exports",
    "wit/render.wit"
);

#[cfg(target_os = "wasi")]
use bindings::exports::nanocell::office::diagram as wit_diagram;
#[cfg(target_os = "wasi")]
use bindings::exports::nanocell::office::render as wit;
#[cfg(target_os = "wasi")]
use crate::util::{wit_read, wit_write_len};

crate::impl_wit_from!(crate::render::RenderedPageInfo => wit::RenderedPage | p {
    page, path, width, height, bytes,
});

#[cfg(target_os = "wasi")]
impl wit::Guest for RenderWitComponent {
    async fn render_pdf(
        path: String,
        output_prefix: String,
        pages: Option<String>,
        dpi: Option<f32>,
        format: Option<String>,
        single_file: bool,
        transparent: bool,
        font_paths: Option<Vec<String>>,
    ) -> Result<Vec<wit::RenderedPage>, String> {
        let pdf_bytes = wit_read(&path)?;
        let d = dpi.unwrap_or(150.0);
        let fmt = match format.as_deref().map(|s| s.to_ascii_lowercase()).as_deref() {
            Some("jpg" | "jpeg") => crate::render::PdfOutputFormat::Jpeg,
            _ => crate::render::PdfOutputFormat::Png,
        };
        let opts = crate::render::PdfRenderOptions {
            dpi_x: d,
            dpi_y: d,
            format: fmt,
            transparent,
            font_paths: font_paths.unwrap_or_default(),
            ..Default::default()
        };
        let infos = crate::render::render_pdf_to_files(
            pdf_bytes,
            &output_prefix,
            pages.as_deref(),
            single_file,
            &opts,
        )?;
        Ok(infos.into_iter().map(Into::into).collect())
    }

    async fn render_pdf_page_stream(
        path: String,
        page: u32,
        dpi: Option<f32>,
        transparent: bool,
        font_paths: Option<Vec<String>>,
    ) -> Result<wit_bindgen::StreamReader<u8>, String> {
        let pdf_bytes = wit_read(&path)?;
        let d = dpi.unwrap_or(150.0);
        let opts = crate::render::PdfRenderOptions {
            dpi_x: d,
            dpi_y: d,
            format: crate::render::PdfOutputFormat::Png,
            transparent,
            font_paths: font_paths.unwrap_or_default(),
            ..Default::default()
        };
        let spec = page.to_string();
        let mut rendered = crate::render::render_pdf_pages_bytes(pdf_bytes, Some(&spec), &opts)?;
        let (_, _, _, bytes) = rendered
            .pop()
            .ok_or_else(|| format!("page {page} not found"))?;
        Ok(crate::spawn_wit_byte_stream!(bindings, bytes))
    }

    async fn render_svg(
        path: String,
        output: String,
        width: Option<u32>,
        height: Option<u32>,
        zoom: Option<f32>,
        background: Option<String>,
        font_paths: Option<Vec<String>>,
    ) -> Result<u64, String> {
        let svg_bytes = wit_read(&path)?;
        let opts = crate::svg_raster::SvgRasterOptions {
            width,
            height,
            zoom,
            background,
            font_paths: font_paths.unwrap_or_default(),
            ..Default::default()
        };
        let png = crate::svg_raster::rasterize_svg_to_png(&svg_bytes, &opts)?;
        wit_write_len(&output, &png)
    }

    async fn render_svg_stream(
        svg: String,
        width: Option<u32>,
        height: Option<u32>,
        zoom: Option<f32>,
        background: Option<String>,
        font_paths: Option<Vec<String>>,
    ) -> Result<wit_bindgen::StreamReader<u8>, String> {
        nanocell_init_cwd::init_cwd();
        let opts = crate::svg_raster::SvgRasterOptions {
            width,
            height,
            zoom,
            background,
            font_paths: font_paths.unwrap_or_default(),
            ..Default::default()
        };
        let png = crate::svg_raster::rasterize_svg_to_png(svg.as_bytes(), &opts)?;
        Ok(crate::spawn_wit_byte_stream!(bindings, png))
    }

    async fn render_svg_from_stream(
        data: wit_bindgen::StreamReader<u8>,
        width: Option<u32>,
        height: Option<u32>,
        zoom: Option<f32>,
        background: Option<String>,
        font_paths: Option<Vec<String>>,
    ) -> Result<wit_bindgen::StreamReader<u8>, String> {
        nanocell_init_cwd::init_cwd();
        let raw =
            crate::util::collect_stream_bounded(data, crate::util::MAX_WIT_STREAM_INPUT_BYTES)
                .await?;
        let svg_bytes = crate::util::maybe_decompress(raw)?;
        let opts = crate::svg_raster::SvgRasterOptions {
            width,
            height,
            zoom,
            background,
            font_paths: font_paths.unwrap_or_default(),
            ..Default::default()
        };
        let png = crate::svg_raster::rasterize_svg_to_png(&svg_bytes, &opts)?;
        Ok(crate::spawn_wit_byte_stream!(bindings, png))
    }
}

#[cfg(target_os = "wasi")]
impl wit_diagram::Guest for RenderWitComponent {
    async fn render_mermaid_svg(
        source: String,
        theme: Option<String>,
        background: Option<String>,
    ) -> Result<String, String> {
        nanocell_init_cwd::init_cwd();
        crate::diagram::render_mermaid_to_svg(&source, theme.as_deref(), background.as_deref())
    }

    async fn render_mermaid_file(
        input_path: String,
        output_path: String,
        theme: Option<String>,
        background: Option<String>,
        width: Option<u32>,
        height: Option<u32>,
        scale: Option<f32>,
        font_paths: Option<Vec<String>>,
    ) -> Result<u64, String> {
        let raw = wit_read(&input_path)?;
        let source = String::from_utf8(raw).map_err(|e| format!("invalid UTF-8: {e}"))?;
        let want_png = output_path.to_ascii_lowercase().ends_with(".png");
        let bytes = crate::diagram::render_mermaid_to_bytes(
            &source,
            want_png,
            theme.as_deref(),
            background.as_deref(),
            width,
            height,
            scale,
            &font_paths.unwrap_or_default(),
        )?;
        wit_write_len(&output_path, &bytes)
    }

    async fn render_mermaid_png_stream(
        source: String,
        theme: Option<String>,
        background: Option<String>,
        width: Option<u32>,
        height: Option<u32>,
        scale: Option<f32>,
        font_paths: Option<Vec<String>>,
    ) -> Result<wit_bindgen::StreamReader<u8>, String> {
        nanocell_init_cwd::init_cwd();
        let bytes = crate::diagram::render_mermaid_to_bytes(
            &source,
            true,
            theme.as_deref(),
            background.as_deref(),
            width,
            height,
            scale,
            &font_paths.unwrap_or_default(),
        )?;
        Ok(crate::spawn_wit_byte_stream!(bindings, bytes))
    }

    async fn render_dot_svg(
        source: String,
        engine: Option<String>,
        format: Option<String>,
    ) -> Result<String, String> {
        nanocell_init_cwd::init_cwd();
        let eng = engine.as_deref().unwrap_or("dot");
        let fmt = format.as_deref().unwrap_or("svg");
        crate::diagram::render_dot_to_text(
            &source,
            eng,
            fmt,
            &graphviz_pure::GlobalAttrs::default(),
        )
    }

    async fn render_dot_file(
        input_path: String,
        output_path: String,
        engine: Option<String>,
        format: Option<String>,
        dpi: Option<f32>,
        font_paths: Option<Vec<String>>,
    ) -> Result<u64, String> {
        let raw = wit_read(&input_path)?;
        let source = String::from_utf8(raw).map_err(|e| format!("invalid UTF-8: {e}"))?;
        let eng = engine.as_deref().unwrap_or("dot");
        let fmt = format.unwrap_or_else(|| {
            if output_path.to_ascii_lowercase().ends_with(".png") {
                "png".to_string()
            } else if output_path.to_ascii_lowercase().ends_with(".json") {
                "json".to_string()
            } else {
                "svg".to_string()
            }
        });
        let bytes = crate::diagram::render_dot_to_bytes(
            &source,
            eng,
            &fmt,
            &graphviz_pure::GlobalAttrs::default(),
            dpi,
            &font_paths.unwrap_or_default(),
        )?;
        wit_write_len(&output_path, &bytes)
    }

    async fn render_dot_png_stream(
        source: String,
        engine: Option<String>,
        dpi: Option<f32>,
        font_paths: Option<Vec<String>>,
    ) -> Result<wit_bindgen::StreamReader<u8>, String> {
        nanocell_init_cwd::init_cwd();
        let eng = engine.as_deref().unwrap_or("dot");
        let bytes = crate::diagram::render_dot_to_bytes(
            &source,
            eng,
            "png",
            &graphviz_pure::GlobalAttrs::default(),
            dpi,
            &font_paths.unwrap_or_default(),
        )?;
        Ok(crate::spawn_wit_byte_stream!(bindings, bytes))
    }
}
