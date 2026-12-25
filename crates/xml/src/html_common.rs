use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;

use dom_smoothie::dom_query::{Document, Matcher};
use fluent_uri::{Iri, IriRef};

#[derive(Debug)]
pub struct CliErr {
    pub code: i32,
    pub msg: String,
}

impl CliErr {
    pub fn msg(msg: impl Into<String>) -> Self {
        Self {
            code: 1,
            msg: msg.into(),
        }
    }
}

impl From<String> for CliErr {
    fn from(msg: String) -> Self {
        Self::msg(msg)
    }
}

impl From<&str> for CliErr {
    fn from(msg: &str) -> Self {
        Self::msg(msg)
    }
}

impl From<lexopt::Error> for CliErr {
    fn from(e: lexopt::Error) -> Self {
        Self::msg(e.to_string())
    }
}

pub type CliResult = Result<i32, CliErr>;

pub fn lexopt_str(parser: &mut lexopt::Parser) -> Result<String, CliErr> {
    parser
        .value()
        .map_err(|e| CliErr::msg(e.to_string()))?
        .into_string()
        .map_err(|_| CliErr::msg("invalid UTF-8 argument"))
}

pub fn lexopt_os(val: std::ffi::OsString) -> Result<String, CliErr> {
    val.into_string()
        .map_err(|_| CliErr::msg("invalid UTF-8 argument"))
}

pub fn read_html_input<R: Read>(file: Option<&str>, stdin: &mut R) -> Result<String, CliErr> {
    let bytes = match file {
        None | Some("-") => {
            let mut buf = Vec::new();
            stdin
                .read_to_end(&mut buf)
                .map_err(|e| CliErr::msg(format!("-: {e}")))?;
            buf
        }
        Some(path) => fs::read(path).map_err(|e| CliErr::msg(format!("{path}: {e}")))?,
    };
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

pub fn write_output<W: Write>(out_path: Option<&str>, stdout: &mut W, bytes: &[u8]) -> Result<bool, CliErr> {
    if let Some(path) = out_path {
        if let Some(parent) = Path::new(path).parent()
            && !parent.as_os_str().is_empty()
        {
            let _ = fs::create_dir_all(parent);
        }
        fs::write(path, bytes).map_err(|e| CliErr::msg(format!("{path}: {e}")))?;
        return Ok(true);
    }
    match stdout.write_all(bytes) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(false),
        Err(e) => Err(CliErr::msg(e.to_string())),
    }
}

pub fn compile_selector(sel: &str) -> Result<Matcher, CliErr> {
    Matcher::new(sel).map_err(|e| CliErr::msg(format!("invalid CSS selector '{sel}': {e:?}")))
}

pub fn remove_matching_nodes(doc: &Document, selectors: &[String]) -> Result<(), CliErr> {
    for sel in selectors {
        let matcher = compile_selector(sel)?;
        doc.select_matcher(&matcher).remove();
    }
    Ok(())
}

/// Parse an absolute base URL/IRI (must contain a scheme like `https://...`).
pub fn parse_base_url(raw: &str) -> Result<Iri<String>, CliErr> {
    Iri::parse(raw.to_string()).map_err(|(e, _)| CliErr::msg(format!("invalid base URL '{raw}': {e}")))
}

/// Rewrite relative URL attributes (`href`, `src`, `action`, `poster`) against `base_url`.
pub fn rewrite_base_urls(doc: &Document, base_url: &Iri<String>) {
    const URL_ATTRS: &[(&str, &str)] = &[
        ("[href]", "href"),
        ("[src]", "src"),
        ("[action]", "action"),
        ("[poster]", "poster"),
    ];
    for &(selector, attr_name) in URL_ATTRS {
        let sel = doc.select(selector);
        for node in sel.nodes() {
            let Some(raw) = node.attr(attr_name) else {
                continue;
            };
            let trimmed = raw.trim();
            if trimmed.is_empty()
                || trimmed.starts_with('#')
                || trimmed.starts_with("javascript:")
                || trimmed.starts_with("mailto:")
                || trimmed.starts_with("tel:")
                || trimmed.starts_with("data:")
            {
                continue;
            }
            if let Ok(iri_ref) = IriRef::parse(trimmed)
                && let Ok(resolved) = iri_ref.resolve_against(base_url)
            {
                node.set_attr(attr_name, resolved.as_str());
            }
        }
    }
}
