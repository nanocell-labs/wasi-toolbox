mod html2md;
mod html_common;
mod htmlq;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process;

use encoding_rs::Encoding;
use lexopt::prelude::*;
use quick_xml::events::{BytesText, Event};
use quick_xml::{Reader, Writer};
use sxd_document::dom::{self, ChildOfElement, ChildOfRoot, Document, ParentOfChild};
use sxd_document::{Package, QName};
use sxd_xpath::nodeset::Node as XNode;
use sxd_xpath::{Context as XContext, Factory as XFactory, Value as XValue};

/// Hard upper bound on input XML size (64 MiB).
const MAX_XML_INPUT_BYTES: usize = 64 * 1024 * 1024;
/// Hard upper bound on element nesting depth to prevent stack overflow in recursive DOM/XPath walks.
const MAX_XML_DEPTH: usize = 512;
/// Hard upper bound on streaming XML events per document to bound CPU work.
const MAX_XML_EVENTS: usize = 2_000_000;
/// Standard XML namespace URI bound to the `xml` prefix.
const XML_NS_URI: &str = "http://www.w3.org/XML/1998/namespace";

#[derive(Debug)]
struct CliErr {
    code: i32,
    msg: String,
}

impl CliErr {
    fn msg(msg: impl Into<String>) -> Self {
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

type CliResult = Result<i32, CliErr>;

fn lexopt_str(parser: &mut lexopt::Parser) -> Result<String, CliErr> {
    parser
        .value()
        .map_err(|e| CliErr::msg(e.to_string()))?
        .into_string()
        .map_err(|_| CliErr::msg("invalid UTF-8 argument"))
}

fn lexopt_os(val: std::ffi::OsString) -> Result<String, CliErr> {
    val.into_string()
        .map_err(|_| CliErr::msg("invalid UTF-8 argument"))
}

enum ArgAction {
    Pass,
    Replace(String, bool),
    EndOptionsAndPass,
}

fn normalize_cli_args(args: &[String], mut classify: impl FnMut(&str) -> ArgAction) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len() + 1);
    let mut past_opts = false;
    let mut expect_val = false;
    for a in args {
        if past_opts || expect_val {
            expect_val = false;
            out.push(a.clone());
            continue;
        }
        if a == "--" {
            past_opts = true;
            out.push(a.clone());
            continue;
        }
        match classify(a) {
            ArgAction::Pass => out.push(a.clone()),
            ArgAction::Replace(s, takes_val) => {
                expect_val = takes_val;
                out.push(s);
            }
            ArgAction::EndOptionsAndPass => {
                past_opts = true;
                out.push("--".to_string());
                out.push(a.clone());
            }
        }
    }
    out
}

fn resolve_encoding(name: &str) -> Option<&'static Encoding> {
    let cleaned = name
        .trim()
        .trim_end_matches("//IGNORE")
        .trim_end_matches("//TRANSLIT")
        .trim_end_matches("//ignore")
        .trim_end_matches("//translit")
        .to_ascii_lowercase();
    match cleaned.as_str() {
        "utf8-bom" => Some(encoding_rs::UTF_8),
        "utf16" | "utf-16" | "utf16le" => Some(encoding_rs::UTF_16LE),
        "utf16be" => Some(encoding_rs::UTF_16BE),
        "gbk" | "gb2312" | "gb18030" | "cp936" | "zh" | "chinese" => Some(encoding_rs::GB18030),
        "cp950" => Some(encoding_rs::BIG5),
        "cp932" | "jp" => Some(encoding_rs::SHIFT_JIS),
        "eucjp" => Some(encoding_rs::EUC_JP),
        "euckr" | "cp949" | "kr" => Some(encoding_rs::EUC_KR),
        "cp1252" => Some(encoding_rs::WINDOWS_1252),
        "cp1250" => Some(encoding_rs::WINDOWS_1250),
        "cp1251" => Some(encoding_rs::WINDOWS_1251),
        "koi8r" => Some(encoding_rs::KOI8_R),
        "cp866" => Some(encoding_rs::IBM866),
        _ => Encoding::for_label(cleaned.as_bytes()),
    }
}

fn read_input_bounded<R: Read>(
    target: &str,
    stdin: &mut R,
    stdin_used: &mut bool,
) -> Result<(Vec<u8>, bool), CliErr> {
    if target == "-" {
        if *stdin_used {
            return Ok((Vec::new(), true));
        }
        *stdin_used = true;
        let mut buf = Vec::new();
        stdin
            .take((MAX_XML_INPUT_BYTES as u64) + 1)
            .read_to_end(&mut buf)
            .map_err(|e| CliErr::msg(format!("-: {e}")))?;
        if buf.len() > MAX_XML_INPUT_BYTES {
            return Err(CliErr::msg(format!(
                "-: input exceeds maximum allowed ({MAX_XML_INPUT_BYTES} bytes)"
            )));
        }
        return Ok((buf, true));
    }

    let meta = fs::metadata(target).map_err(|e| CliErr::msg(format!("{target}: {e}")))?;
    if meta.len() > MAX_XML_INPUT_BYTES as u64 {
        return Err(CliErr::msg(format!(
            "{target}: input size ({} bytes) exceeds maximum allowed ({MAX_XML_INPUT_BYTES} bytes)",
            meta.len()
        )));
    }
    let data = fs::read(target).map_err(|e| CliErr::msg(format!("{target}: {e}")))?;
    if data.len() > MAX_XML_INPUT_BYTES {
        return Err(CliErr::msg(format!(
            "{target}: input size ({} bytes) exceeds maximum allowed ({MAX_XML_INPUT_BYTES} bytes)",
            data.len()
        )));
    }
    Ok((data, false))
}

fn write_file_bytes(path: &str, data: &[u8]) -> Result<(), CliErr> {
    if let Some(parent) = Path::new(path).parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = fs::create_dir_all(parent);
    }
    fs::write(path, data).map_err(|e| CliErr::msg(format!("{path}: {e}")))
}

/// Convert a byte offset in `text` to 1-based `(line, col)`.
fn byte_offset_to_line_col(text: &str, offset: usize) -> (usize, usize) {
    let mut idx = offset.min(text.len());
    while idx > 0 && !text.is_char_boundary(idx) {
        idx -= 1;
    }
    let prefix = &text[..idx];
    let mut line = 1usize;
    let mut last_nl = 0usize;
    for (i, b) in prefix.bytes().enumerate() {
        if b == b'\n' {
            line += 1;
            last_nl = i + 1;
        }
    }
    let col = prefix[last_nl..].chars().count() + 1;
    (line, col)
}

fn sniff_xml_decl_encoding(bytes: &[u8]) -> Option<&'static Encoding> {
    let head = &bytes[..bytes.len().min(256)];
    let head = head.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(head);
    if !head.starts_with(b"<?xml") {
        return None;
    }
    let end = head.windows(2).position(|w| w == b"?>")?;
    let decl = std::str::from_utf8(&head[..end]).ok()?;
    let lower = decl.to_ascii_lowercase();
    let enc_pos = lower.find("encoding")?;
    let rest = decl[enc_pos + "encoding".len()..].trim_start();
    let rest = rest.strip_prefix('=')?.trim_start();
    let quote = rest.bytes().next()?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let rest = &rest[1..];
    let close = rest.find(quote as char)?;
    resolve_encoding(&rest[..close])
}

fn decode_xml_bytes(raw: &[u8], label: &str) -> Result<String, CliErr> {
    if raw.len() > MAX_XML_INPUT_BYTES {
        return Err(CliErr::msg(format!(
            "{label}: input size ({} bytes) exceeds maximum allowed ({MAX_XML_INPUT_BYTES} bytes)",
            raw.len()
        )));
    }
    if let Some((enc, bom_len)) = Encoding::for_bom(raw) {
        let (decoded, _, had_err) = enc.decode(&raw[bom_len..]);
        if had_err {
            return Err(CliErr::msg(format!(
                "{label}: invalid {} byte sequence",
                enc.name()
            )));
        }
        return Ok(decoded.into_owned());
    }
    if let Some(enc) = sniff_xml_decl_encoding(raw)
        && enc != encoding_rs::UTF_8
    {
        let (decoded, _, had_err) = enc.decode(raw);
        if had_err {
            return Err(CliErr::msg(format!(
                "{label}: invalid {} byte sequence",
                enc.name()
            )));
        }
        return Ok(decoded.into_owned());
    }
    let stripped = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(raw);
    std::str::from_utf8(stripped)
        .map(str::to_owned)
        .map_err(|e| {
            CliErr::msg(format!(
                "{label}: invalid UTF-8 at byte {}: {e}",
                e.valid_up_to()
            ))
        })
}

fn encode_output_bytes(text: &str, enc_name: Option<&str>) -> Result<Vec<u8>, CliErr> {
    let Some(name) = enc_name else {
        return Ok(text.as_bytes().to_vec());
    };
    let enc = resolve_encoding(name)
        .ok_or_else(|| CliErr::msg(format!("unsupported output encoding '{name}'")))?;
    let (bytes, _, _) = enc.encode(text);
    Ok(bytes.into_owned())
}

/// Fast `quick-xml` security & well-formedness pre-scan.
///
/// Guards against XXE / Billion Laughs (`<!ENTITY`), excessive nesting depth, event floods,
/// duplicate/malformed attributes, mismatched/unclosed tags, invalid comments, and missing/multiple
/// root elements before handing the document to formatting or DOM/XPath parsing.
fn prescan_and_validate(xml: &str, label: &str) -> Result<(), CliErr> {
    let mut reader = Reader::from_str(xml);
    {
        let cfg = reader.config_mut();
        cfg.check_end_names = true;
        cfg.check_comments = true;
        cfg.allow_unmatched_ends = false;
        cfg.trim_text(false);
    }

    let mut depth: usize = 0;
    let mut root_count: usize = 0;
    let mut events: usize = 0;

    loop {
        events += 1;
        if events > MAX_XML_EVENTS {
            return Err(CliErr::msg(format!(
                "{label}: XML event count exceeds safety limit ({MAX_XML_EVENTS})"
            )));
        }

        let pos_before = reader.buffer_position() as usize;
        match reader.read_event() {
            Ok(Event::Eof) => break,
            Ok(Event::DocType(e)) => {
                let lower = e.as_ref().to_ascii_lowercase();
                if lower.contains("<!entity") {
                    let (line, col) = byte_offset_to_line_col(xml, pos_before);
                    return Err(CliErr::msg(format!(
                        "{label}:{line}:{col}: DTD entity declarations are disallowed (XXE / entity-expansion protection)"
                    )));
                }
            }
            Ok(Event::Start(e)) => {
                if depth == 0 {
                    root_count += 1;
                    if root_count > 1 {
                        let (line, col) = byte_offset_to_line_col(xml, pos_before);
                        return Err(CliErr::msg(format!(
                            "{label}:{line}:{col}: extra content at the end of the document (multiple root elements)"
                        )));
                    }
                }
                validate_attributes(&e, xml, pos_before, label)?;
                depth += 1;
                if depth > MAX_XML_DEPTH {
                    let (line, col) = byte_offset_to_line_col(xml, pos_before);
                    return Err(CliErr::msg(format!(
                        "{label}:{line}:{col}: element nesting depth exceeds limit ({MAX_XML_DEPTH})"
                    )));
                }
            }
            Ok(Event::Empty(e)) => {
                if depth == 0 {
                    root_count += 1;
                    if root_count > 1 {
                        let (line, col) = byte_offset_to_line_col(xml, pos_before);
                        return Err(CliErr::msg(format!(
                            "{label}:{line}:{col}: extra content at the end of the document (multiple root elements)"
                        )));
                    }
                }
                validate_attributes(&e, xml, pos_before, label)?;
            }
            Ok(Event::End(_)) => {
                if depth == 0 {
                    let (line, col) = byte_offset_to_line_col(xml, pos_before);
                    return Err(CliErr::msg(format!(
                        "{label}:{line}:{col}: unexpected closing tag"
                    )));
                }
                depth -= 1;
            }
            Ok(Event::Text(e)) => {
                if depth == 0 && !e.as_ref().chars().all(|c| c.is_ascii_whitespace()) {
                    let (line, col) = byte_offset_to_line_col(xml, pos_before);
                    return Err(CliErr::msg(format!(
                        "{label}:{line}:{col}: character data is not allowed outside the root element"
                    )));
                }
            }
            Ok(Event::CData(_)) => {
                if depth == 0 {
                    let (line, col) = byte_offset_to_line_col(xml, pos_before);
                    return Err(CliErr::msg(format!(
                        "{label}:{line}:{col}: CDATA section is not allowed outside the root element"
                    )));
                }
            }
            Ok(Event::GeneralRef(e)) => {
                if depth == 0 {
                    let (line, col) = byte_offset_to_line_col(xml, pos_before);
                    return Err(CliErr::msg(format!(
                        "{label}:{line}:{col}: entity reference is not allowed outside the root element"
                    )));
                }
                validate_general_ref(e.as_ref(), xml, pos_before, label)?;
            }
            Ok(Event::Comment(_) | Event::Decl(_) | Event::PI(_)) => {}
            Err(err) => {
                let err_pos = reader.error_position() as usize;
                let (line, col) = byte_offset_to_line_col(xml, err_pos);
                return Err(CliErr::msg(format!("{label}:{line}:{col}: {err}")));
            }
        }
    }

    if depth != 0 {
        let (line, col) = byte_offset_to_line_col(xml, xml.len());
        return Err(CliErr::msg(format!(
            "{label}:{line}:{col}: premature end of data ({depth} unclosed tag(s))"
        )));
    }
    if root_count == 0 {
        return Err(CliErr::msg(format!("{label}:1:1: document is empty")));
    }
    Ok(())
}

fn validate_attributes(
    e: &quick_xml::events::BytesStart<'_>,
    xml: &str,
    pos_before: usize,
    label: &str,
) -> Result<(), CliErr> {
    for attr_res in e.attributes().with_checks(true) {
        attr_res.map_err(|err| {
            let (line, col) = byte_offset_to_line_col(xml, pos_before);
            CliErr::msg(format!("{label}:{line}:{col}: invalid attribute: {err}"))
        })?;
    }
    Ok(())
}

fn validate_general_ref(
    ref_name: &str,
    xml: &str,
    pos_before: usize,
    label: &str,
) -> Result<(), CliErr> {
    if matches!(ref_name, "amp" | "lt" | "gt" | "quot" | "apos") {
        return Ok(());
    }
    if let Some(rest) = ref_name.strip_prefix('#') {
        let code = if let Some(hex) = rest.strip_prefix('x').or_else(|| rest.strip_prefix('X')) {
            u32::from_str_radix(hex, 16).ok()
        } else {
            rest.parse::<u32>().ok()
        };
        if let Some(cp) = code
            && char::from_u32(cp).is_some()
            && cp != 0
        {
            return Ok(());
        }
        let (line, col) = byte_offset_to_line_col(xml, pos_before);
        return Err(CliErr::msg(format!(
            "{label}:{line}:{col}: invalid character reference '&{ref_name};'"
        )));
    }
    let (line, col) = byte_offset_to_line_col(xml, pos_before);
    Err(CliErr::msg(format!(
        "{label}:{line}:{col}: undefined or disallowed entity reference '&{ref_name};'"
    )))
}

// ==================== Streaming Formatter (`xmllint --format`, `xmlstarlet fo`) ====================

#[derive(Clone, Debug)]
struct FormatOptions {
    indent: Option<(char, usize)>,
    strip_blanks: bool,
    omit_decl: bool,
    drop_dtd: bool,
    no_cdata: bool,
    encode: Option<String>,
}

fn format_xml(xml: &str, label: &str, opts: &FormatOptions) -> Result<Vec<u8>, CliErr> {
    prescan_and_validate(xml, label)?;

    let mut reader = Reader::from_str(xml);
    reader.config_mut().check_end_names = true;
    reader.config_mut().check_comments = true;
    reader.config_mut().trim_text(false);

    let mut writer = match opts.indent {
        Some((ch, sz)) if sz > 0 => Writer::new_with_indent(Vec::with_capacity(xml.len()), ch, sz),
        _ => Writer::new(Vec::with_capacity(xml.len())),
    };

    let mut preserve_stack: Vec<bool> = vec![false];

    loop {
        match reader.read_event() {
            Ok(Event::Eof) => break,
            Ok(Event::Decl(e)) => {
                if !opts.omit_decl {
                    writer
                        .write_event(Event::Decl(e))
                        .map_err(|e| CliErr::msg(e.to_string()))?;
                }
            }
            Ok(Event::DocType(e)) => {
                if !opts.drop_dtd {
                    writer
                        .write_event(Event::DocType(e))
                        .map_err(|e| CliErr::msg(e.to_string()))?;
                }
            }
            Ok(Event::Start(e)) => {
                let mut preserve = preserve_stack.last().copied().unwrap_or(false);
                for attr in e.attributes().flatten() {
                    if attr.key.as_ref() == "xml:space" {
                        if attr.value.as_ref() == "preserve" {
                            preserve = true;
                        } else if attr.value.as_ref() == "default" {
                            preserve = false;
                        }
                    }
                }
                preserve_stack.push(preserve);
                writer
                    .write_event(Event::Start(e))
                    .map_err(|e| CliErr::msg(e.to_string()))?;
            }
            Ok(Event::End(e)) => {
                if preserve_stack.len() > 1 {
                    preserve_stack.pop();
                }
                writer
                    .write_event(Event::End(e))
                    .map_err(|e| CliErr::msg(e.to_string()))?;
            }
            Ok(Event::Text(e)) => {
                let preserve = preserve_stack.last().copied().unwrap_or(false);
                let is_ws_only = e.as_ref().chars().all(|c| c.is_ascii_whitespace());
                if is_ws_only && !preserve && (opts.indent.is_some() || opts.strip_blanks) {
                    continue;
                }
                writer
                    .write_event(Event::Text(e))
                    .map_err(|e| CliErr::msg(e.to_string()))?;
            }
            Ok(Event::CData(e)) => {
                if opts.no_cdata {
                    writer
                        .write_event(Event::Text(BytesText::new(e.as_ref())))
                        .map_err(|err| CliErr::msg(err.to_string()))?;
                } else {
                    writer
                        .write_event(Event::CData(e))
                        .map_err(|err| CliErr::msg(err.to_string()))?;
                }
            }
            Ok(ev) => {
                writer
                    .write_event(ev)
                    .map_err(|e| CliErr::msg(e.to_string()))?;
            }
            Err(err) => {
                let err_pos = reader.error_position() as usize;
                let (line, col) = byte_offset_to_line_col(xml, err_pos);
                return Err(CliErr::msg(format!("{label}:{line}:{col}: {err}")));
            }
        }
    }

    let mut out = writer.into_inner();
    if !out.is_empty() && !out.ends_with(b"\n") {
        out.push(b'\n');
    }

    if let Some(enc_name) = opts.encode.as_deref() {
        let utf8 = String::from_utf8(out).map_err(|e| CliErr::msg(e.to_string()))?;
        return encode_output_bytes(&utf8, Some(enc_name));
    }
    Ok(out)
}

// ==================== Streaming Element Structure Lister (`xmlstarlet el`) ====================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ElMode {
    ElementsOnly,
    WithAttrNames,
    WithAttrValues,
}

fn list_elements(
    xml: &str,
    label: &str,
    mode: ElMode,
    unique: bool,
    max_depth: Option<usize>,
) -> Result<String, CliErr> {
    prescan_and_validate(xml, label)?;

    let mut reader = Reader::from_str(xml);
    reader.config_mut().check_end_names = true;

    let mut stack: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = String::new();

    let mut push_line = |line: String, out: &mut String, seen: &mut HashSet<String>| {
        if !unique || seen.insert(line.clone()) {
            out.push_str(&line);
            out.push('\n');
        }
    };

    loop {
        match reader.read_event() {
            Ok(Event::Eof) => break,
            Ok(Event::Start(e)) => {
                let name = e.name().as_ref().to_string();
                stack.push(name);
                if max_depth.is_none_or(|d| stack.len() <= d) {
                    emit_el_entry(&stack, &e, mode, &mut out, &mut seen, &mut push_line)?;
                }
            }
            Ok(Event::Empty(e)) => {
                let name = e.name().as_ref().to_string();
                stack.push(name);
                if max_depth.is_none_or(|d| stack.len() <= d) {
                    emit_el_entry(&stack, &e, mode, &mut out, &mut seen, &mut push_line)?;
                }
                stack.pop();
            }
            Ok(Event::End(_)) => {
                stack.pop();
            }
            Ok(_) => {}
            Err(err) => {
                let err_pos = reader.error_position() as usize;
                let (line, col) = byte_offset_to_line_col(xml, err_pos);
                return Err(CliErr::msg(format!("{label}:{line}:{col}: {err}")));
            }
        }
    }

    Ok(out)
}

fn emit_el_entry(
    stack: &[String],
    e: &quick_xml::events::BytesStart<'_>,
    mode: ElMode,
    out: &mut String,
    seen: &mut HashSet<String>,
    push_line: &mut impl FnMut(String, &mut String, &mut HashSet<String>),
) -> Result<(), CliErr> {
    let base = stack.join("/");
    match mode {
        ElMode::ElementsOnly => push_line(base, out, seen),
        ElMode::WithAttrNames => {
            push_line(base.clone(), out, seen);
            for attr_res in e.attributes() {
                let attr = attr_res.map_err(|err| CliErr::msg(err.to_string()))?;
                let k = attr.key.as_ref();
                push_line(format!("{base}/@{k}"), out, seen);
            }
        }
        ElMode::WithAttrValues => {
            let mut preds = Vec::new();
            for attr_res in e.attributes() {
                let attr = attr_res.map_err(|err| CliErr::msg(err.to_string()))?;
                let k = attr.key.as_ref();
                let v = unescape_xml_entities(attr.value.as_ref());
                preds.push(format!("@{k}='{v}'"));
            }
            if preds.is_empty() {
                push_line(base, out, seen);
            } else {
                push_line(format!("{base}[{}]", preds.join(" and ")), out, seen);
            }
        }
    }
    Ok(())
}

// ==================== DOM & XPath Helpers (`sxd-document` + `sxd-xpath`) ====================

fn mask_doctype_for_sxd(xml: &str) -> Cow<'_, str> {
    if !xml.contains("<!DOCTYPE") {
        return Cow::Borrowed(xml);
    }
    let bytes = xml.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if bytes[i..].starts_with(b"<?") {
            let Some(rel) = xml[i + 2..].find("?>") else {
                return Cow::Borrowed(xml);
            };
            i += 2 + rel + 2;
            continue;
        }
        if bytes[i..].starts_with(b"<!--") {
            let Some(rel) = xml[i + 4..].find("-->") else {
                return Cow::Borrowed(xml);
            };
            i += 4 + rel + 3;
            continue;
        }
        if bytes[i..].starts_with(b"<!DOCTYPE") {
            let start = i;
            i += b"<!DOCTYPE".len();
            let mut bracket_depth = 0usize;
            let mut in_quote: Option<u8> = None;
            while i < bytes.len() {
                let b = bytes[i];
                if let Some(q) = in_quote {
                    if b == q {
                        in_quote = None;
                    }
                } else {
                    match b {
                        b'"' | b'\'' => in_quote = Some(b),
                        b'[' => bracket_depth += 1,
                        b']' => bracket_depth = bracket_depth.saturating_sub(1),
                        b'>' if bracket_depth == 0 => {
                            i += 1;
                            break;
                        }
                        _ => {}
                    }
                }
                i += 1;
            }
            let mut out = String::with_capacity(xml.len());
            out.push_str(&xml[..start]);
            for ch in xml[start..i].chars() {
                out.push(if ch == '\n' { '\n' } else { ' ' });
            }
            out.push_str(&xml[i..]);
            return Cow::Owned(out);
        }
        break;
    }
    Cow::Borrowed(xml)
}

fn normalize_adjacent_text_nodes<'d>(doc: Document<'d>) {
    let mut stack: Vec<dom::Element<'d>> = doc
        .root()
        .children()
        .into_iter()
        .filter_map(|c| c.element())
        .collect();

    while let Some(el) = stack.pop() {
        let children = el.children();
        let mut has_adjacent_text = false;
        let mut prev_was_text = false;
        for c in &children {
            match c {
                ChildOfElement::Text(_) => {
                    if prev_was_text {
                        has_adjacent_text = true;
                    }
                    prev_was_text = true;
                }
                ChildOfElement::Element(child_el) => {
                    prev_was_text = false;
                    stack.push(*child_el);
                }
                _ => prev_was_text = false,
            }
        }
        if !has_adjacent_text {
            continue;
        }
        let mut merged: Vec<ChildOfElement<'d>> = Vec::with_capacity(children.len());
        let mut acc = String::new();
        let mut flushing = false;
        for c in children {
            match c {
                ChildOfElement::Text(t) => {
                    acc.push_str(t.text());
                    flushing = true;
                }
                other => {
                    if flushing {
                        merged.push(doc.create_text(&acc).into());
                        acc.clear();
                        flushing = false;
                    }
                    merged.push(other);
                }
            }
        }
        if flushing {
            merged.push(doc.create_text(&acc).into());
        }
        el.replace_children(merged);
    }
}

fn parse_dom(xml: &str, label: &str) -> Result<Package, CliErr> {
    prescan_and_validate(xml, label)?;
    let masked = mask_doctype_for_sxd(xml);
    let pkg = sxd_document::parser::parse(&masked).map_err(|err| {
        let (line, col) = byte_offset_to_line_col(&masked, err.location());
        CliErr::msg(format!("{label}:{line}:{col}: {err}"))
    })?;
    normalize_adjacent_text_nodes(pkg.as_document());
    Ok(pkg)
}

fn find_root_element<'d>(doc: Document<'d>) -> Option<dom::Element<'d>> {
    doc.root().children().into_iter().find_map(|c| c.element())
}

fn build_xpath_context<'d>(
    doc: Document<'d>,
    explicit_ns: &[(String, String)],
) -> (XContext<'d>, HashMap<String, String>) {
    let mut ctx = XContext::new();
    let mut ns_map: HashMap<String, String> = HashMap::new();

    ctx.set_namespace("xml", XML_NS_URI);
    ns_map.insert("xml".to_string(), XML_NS_URI.to_string());

    if let Some(root) = find_root_element(doc) {
        if let Some(default_uri) = root.default_namespace_uri() {
            ctx.set_namespace("_", default_uri);
            ns_map.insert("_".to_string(), default_uri.to_string());
        }
        for ns in root.namespaces_in_scope() {
            let prefix = ns.prefix();
            let uri = ns.uri();
            if !prefix.is_empty() {
                ctx.set_namespace(prefix, uri);
                ns_map.insert(prefix.to_string(), uri.to_string());
            }
        }
    }

    for (prefix, uri) in explicit_ns {
        ctx.set_namespace(prefix, uri);
        ns_map.insert(prefix.clone(), uri.clone());
    }

    (ctx, ns_map)
}

fn compile_xpath(expr: &str) -> Result<sxd_xpath::XPath, CliErr> {
    let factory = XFactory::new();
    factory
        .build(expr)
        .map_err(|e| CliErr::msg(format!("invalid XPath '{expr}': {e}")))?
        .ok_or_else(|| CliErr::msg("empty XPath expression"))
}

fn eval_xpath<'d>(
    xpath: &sxd_xpath::XPath,
    xctx: &XContext<'d>,
    node: XNode<'d>,
) -> Result<XValue<'d>, CliErr> {
    xpath
        .evaluate(xctx, node)
        .map_err(|e| CliErr::msg(format!("XPath evaluation error: {e}")))
}

fn escape_xml_text(s: &str, out: &mut String) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
}

fn escape_xml_attr(s: &str, out: &mut String) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
}

fn write_element_qname(
    el: dom::Element<'_>,
    in_scope: &HashMap<String, String>,
    default_ns: Option<&str>,
    out: &mut String,
) {
    let qn = el.name();
    if let Some(uri) = qn.namespace_uri() {
        if default_ns == Some(uri) && el.preferred_prefix().is_none() {
            out.push_str(qn.local_part());
            return;
        }
        if let Some(pref) = el.preferred_prefix()
            && !pref.is_empty()
            && in_scope.get(pref).map(String::as_str) == Some(uri)
        {
            out.push_str(pref);
            out.push(':');
            out.push_str(qn.local_part());
            return;
        }
        if let Some(pref) = el.prefix_for_namespace_uri(uri, el.preferred_prefix())
            && !pref.is_empty()
        {
            out.push_str(pref);
            out.push(':');
            out.push_str(qn.local_part());
            return;
        }
        for (p, u) in in_scope {
            if u == uri && !p.is_empty() {
                out.push_str(p);
                out.push(':');
                out.push_str(qn.local_part());
                return;
            }
        }
    }
    out.push_str(qn.local_part());
}

fn serialize_element(
    el: dom::Element<'_>,
    parent_ns: &HashMap<String, String>,
    parent_default_ns: Option<&str>,
    is_fragment_root: bool,
    depth: usize,
    out: &mut String,
) -> Result<(), CliErr> {
    if depth > MAX_XML_DEPTH {
        return Err(CliErr::msg(format!(
            "element nesting depth exceeds limit ({MAX_XML_DEPTH})"
        )));
    }

    let mut cur_ns = parent_ns.clone();
    let mut decls: Vec<(Option<String>, String)> = Vec::new();
    let mut cur_default = parent_default_ns.map(str::to_owned);

    if is_fragment_root {
        if let Some(duri) = el.recursive_default_namespace_uri() {
            cur_default = Some(duri.to_string());
            decls.push((None, duri.to_string()));
        }
        for ns in el.namespaces_in_scope() {
            let p = ns.prefix();
            let u = ns.uri();
            if p != "xml" && !p.is_empty() && cur_ns.get(p).map(String::as_str) != Some(u) {
                cur_ns.insert(p.to_string(), u.to_string());
                decls.push((Some(p.to_string()), u.to_string()));
            }
        }
    } else {
        if let Some(duri) = el.default_namespace_uri()
            && cur_default.as_deref() != Some(duri)
        {
            cur_default = Some(duri.to_string());
            decls.push((None, duri.to_string()));
        }
        for ns in el.namespaces_in_scope() {
            let p = ns.prefix();
            let u = ns.uri();
            if p != "xml" && !p.is_empty() && cur_ns.get(p).map(String::as_str) != Some(u) {
                cur_ns.insert(p.to_string(), u.to_string());
                decls.push((Some(p.to_string()), u.to_string()));
            }
        }
    }

    if el.name().namespace_uri().is_none() && cur_default.is_some() {
        cur_default = None;
        decls.push((None, String::new()));
    }

    if let Some(uri) = el.name().namespace_uri()
        && cur_default.as_deref() != Some(uri)
        && !cur_ns.values().any(|u| u == uri)
    {
        if let Some(pref) = el.preferred_prefix().filter(|p| !p.is_empty()) {
            cur_ns.insert(pref.to_string(), uri.to_string());
            decls.push((Some(pref.to_string()), uri.to_string()));
        } else {
            cur_default = Some(uri.to_string());
            decls.push((None, uri.to_string()));
        }
    }

    out.push('<');
    write_element_qname(el, &cur_ns, cur_default.as_deref(), out);

    decls.sort_by(|a, b| a.0.cmp(&b.0));
    decls.dedup_by(|a, b| a.0 == b.0);
    for (pref, uri) in &decls {
        match pref {
            None => {
                out.push_str(" xmlns=\"");
                escape_xml_attr(uri, out);
                out.push('"');
            }
            Some(p) => {
                out.push_str(" xmlns:");
                out.push_str(p);
                out.push_str("=\"");
                escape_xml_attr(uri, out);
                out.push('"');
            }
        }
    }

    for attr in el.attributes() {
        out.push(' ');
        let qn = attr.name();
        if let Some(uri) = qn.namespace_uri() {
            if uri == XML_NS_URI {
                out.push_str("xml:");
            } else if let Some(pref) = attr.preferred_prefix().filter(|p| !p.is_empty()) {
                out.push_str(pref);
                out.push(':');
            } else if let Some(pref) = el.prefix_for_namespace_uri(uri, None) {
                out.push_str(pref);
                out.push(':');
            }
        }
        out.push_str(qn.local_part());
        out.push_str("=\"");
        escape_xml_attr(attr.value(), out);
        out.push('"');
    }

    let children = el.children();
    if children.is_empty() {
        out.push_str("/>");
        return Ok(());
    }
    out.push('>');

    for child in children {
        match child {
            ChildOfElement::Element(c) => {
                serialize_element(c, &cur_ns, cur_default.as_deref(), false, depth + 1, out)?;
            }
            ChildOfElement::Text(t) => escape_xml_text(t.text(), out),
            ChildOfElement::Comment(c) => {
                out.push_str("<!--");
                out.push_str(c.text());
                out.push_str("-->");
            }
            ChildOfElement::ProcessingInstruction(pi) => {
                out.push_str("<?");
                out.push_str(pi.target());
                if let Some(v) = pi.value() {
                    out.push(' ');
                    out.push_str(v);
                }
                out.push_str("?>");
            }
        }
    }

    out.push_str("</");
    write_element_qname(el, &cur_ns, cur_default.as_deref(), out);
    out.push('>');
    Ok(())
}

fn serialize_node(node: XNode<'_>, attr_as_kv: bool, out: &mut String) -> Result<(), CliErr> {
    match node {
        XNode::Root(root) => {
            let empty_ns = HashMap::new();
            for child in root.children() {
                match child {
                    ChildOfRoot::Element(el) => {
                        serialize_element(el, &empty_ns, None, true, 0, out)?;
                    }
                    ChildOfRoot::Comment(c) => {
                        out.push_str("<!--");
                        out.push_str(c.text());
                        out.push_str("-->");
                    }
                    ChildOfRoot::ProcessingInstruction(pi) => {
                        out.push_str("<?");
                        out.push_str(pi.target());
                        if let Some(v) = pi.value() {
                            out.push(' ');
                            out.push_str(v);
                        }
                        out.push_str("?>");
                    }
                }
            }
        }
        XNode::Element(el) => {
            let empty_ns = HashMap::new();
            serialize_element(el, &empty_ns, None, true, 0, out)?;
        }
        XNode::Attribute(attr) => {
            if attr_as_kv {
                let qn = attr.name();
                if let Some(pref) = attr.preferred_prefix().filter(|p| !p.is_empty()) {
                    out.push_str(pref);
                    out.push(':');
                }
                out.push_str(qn.local_part());
                out.push_str("=\"");
                escape_xml_attr(attr.value(), out);
                out.push('"');
            } else {
                out.push_str(attr.value());
            }
        }
        XNode::Text(t) => out.push_str(t.text()),
        XNode::Comment(c) => {
            out.push_str("<!--");
            out.push_str(c.text());
            out.push_str("-->");
        }
        XNode::ProcessingInstruction(pi) => {
            out.push_str("<?");
            out.push_str(pi.target());
            if let Some(v) = pi.value() {
                out.push(' ');
                out.push_str(v);
            }
            out.push_str("?>");
        }
        XNode::Namespace(ns) => {
            if ns.prefix().is_empty() {
                out.push_str("xmlns=\"");
            } else {
                out.push_str("xmlns:");
                out.push_str(ns.prefix());
                out.push_str("=\"");
            }
            escape_xml_attr(ns.uri(), out);
            out.push('"');
        }
    }
    Ok(())
}

fn serialize_document(doc: Document<'_>, omit_decl: bool) -> Result<String, CliErr> {
    let mut buf = Vec::new();
    let writer = sxd_document::writer::Writer::new()
        .set_single_quotes(false)
        .set_write_encoding(true);
    writer
        .format_document(&doc, &mut buf)
        .map_err(|e| CliErr::msg(format!("failed to serialize XML: {e}")))?;
    let mut text = String::from_utf8(buf).map_err(|e| CliErr::msg(e.to_string()))?;
    if omit_decl
        && text.starts_with("<?xml")
        && let Some(end) = text.find("?>")
    {
        let rest = &text[end + 2..];
        let rest = rest.strip_prefix('\n').unwrap_or(rest);
        text = rest.to_string();
    }
    if !text.ends_with('\n') {
        text.push('\n');
    }
    Ok(text)
}

fn parse_ns_binding(spec: &str) -> Result<(String, String), CliErr> {
    let Some((prefix, uri)) = spec.split_once('=') else {
        return Err(CliErr::msg(format!(
            "invalid namespace binding '{spec}' (expected PREFIX=URI)"
        )));
    };
    if prefix.is_empty() || uri.is_empty() {
        return Err(CliErr::msg(format!(
            "invalid namespace binding '{spec}' (prefix and URI must be non-empty)"
        )));
    }
    Ok((prefix.to_string(), uri.to_string()))
}

fn format_xpath_number(n: f64) -> String {
    if n.is_nan() {
        "NaN".to_string()
    } else if n.is_infinite() {
        if n.is_sign_positive() {
            "Infinity".to_string()
        } else {
            "-Infinity".to_string()
        }
    } else if n == 0.0 {
        "0".to_string()
    } else if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

// ==================== `xmllint` ====================

fn parse_xmllint_indent() -> (char, usize) {
    let Ok(val) = std::env::var("XMLLINT_INDENT") else {
        return (' ', 2);
    };
    if val.is_empty() {
        return (' ', 0);
    }
    let first = val.chars().next().unwrap_or(' ');
    let count = val.chars().take_while(|&c| c == first).count();
    (first, count)
}

fn eval_xmllint_xpath(
    xml_str: &str,
    label: &str,
    xpath_expr: &str,
    explicit_ns: &[(String, String)],
) -> Result<Option<String>, CliErr> {
    let xpath = compile_xpath(xpath_expr)?;
    let pkg = parse_dom(xml_str, label)?;
    let doc = pkg.as_document();
    let (xctx, _) = build_xpath_context(doc, explicit_ns);
    let val = eval_xpath(&xpath, &xctx, doc.root().into())?;

    let mut out_str = String::new();
    match val {
        XValue::Nodeset(ns) => {
            let nodes = ns.document_order();
            if nodes.is_empty() {
                return Ok(None);
            }
            for (idx, n) in nodes.into_iter().enumerate() {
                if idx > 0 {
                    out_str.push('\n');
                }
                serialize_node(n, true, &mut out_str)?;
            }
            out_str.push('\n');
        }
        XValue::Boolean(b) => out_str.push_str(if b { "true\n" } else { "false\n" }),
        XValue::Number(n) => {
            out_str.push_str(&format_xpath_number(n));
            out_str.push('\n');
        }
        XValue::String(s) => {
            out_str.push_str(&s);
            out_str.push('\n');
        }
    }
    Ok(Some(out_str))
}

fn run_xmllint<R: Read, W1: Write, W2: Write>(
    args: &[String],
    stdin: &mut R,
    stdout: &mut W1,
    stderr: &mut W2,
) -> CliResult {
    let norm = normalize_cli_args(args, |tok| match tok {
        "-noout" => ArgAction::Replace("--noout".to_string(), false),
        "-format" => ArgAction::Replace("--format".to_string(), false),
        "-noblanks" => ArgAction::Replace("--noblanks".to_string(), false),
        "-xpath" => ArgAction::Replace("--xpath".to_string(), true),
        "-output" => ArgAction::Replace("--output".to_string(), true),
        "-encode" => ArgAction::Replace("--encode".to_string(), true),
        "-nonet" => ArgAction::Replace("--nonet".to_string(), false),
        "-nowarning" => ArgAction::Replace("--nowarning".to_string(), false),
        "-quiet" => ArgAction::Replace("--quiet".to_string(), false),
        "-version" => ArgAction::Replace("--version".to_string(), false),
        "-help" => ArgAction::Replace("--help".to_string(), false),
        "-ns" => ArgAction::Replace("--ns".to_string(), true),
        "-" => ArgAction::EndOptionsAndPass,
        _ => ArgAction::Pass,
    });

    let mut noout = false;
    let mut format = false;
    let mut noblanks = false;
    let mut xpath_expr: Option<String> = None;
    let mut output_file: Option<String> = None;
    let mut encode: Option<String> = None;
    let mut explicit_ns: Vec<(String, String)> = Vec::new();
    let mut files: Vec<String> = Vec::new();

    let mut parser = lexopt::Parser::from_args(norm.iter());
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                let help = "Usage: xmllint [OPTIONS] [XMLFILE...]\n\n\
                    Pure-Rust WASI 0.3 XML validator, formatter, and XPath 1.0 evaluator (XXE-safe).\n\n\
                    Options:\n\
                    \x20 --noout             Validate only; do not print result\n\
                    \x20 --format            Reformat and reindent output (respects XMLLINT_INDENT)\n\
                    \x20 --noblanks          Drop ignorable blank text nodes\n\
                    \x20 --xpath EXPR        Evaluate XPath 1.0 expression (auto-binds root xmlns:* and _)\n\
                    \x20 -N, --ns PFX=URI    Bind namespace prefix for --xpath (repeatable)\n\
                    \x20 -o, --output FILE   Write output to FILE instead of stdout\n\
                    \x20 --encode ENC        Output encoding (default: UTF-8)\n\
                    \x20 --nonet             Accepted (always offline)\n\
                    \x20 --nowarning         Accepted (no-op)\n\
                    \x20 --quiet             Accepted (no-op)\n\
                    \x20 -V, --version       Print version information\n\
                    \x20 -h, --help          Show this help\n";
                let _ = stdout.write_all(help.as_bytes());
                return Ok(0);
            }
            Short('V') | Long("version") => {
                let _ = stdout.write_all(b"xmllint (nanocell-xml quick-xml + sxd-xpath)\n");
                return Ok(0);
            }
            Long("noout") => noout = true,
            Long("format") => format = true,
            Long("noblanks") => noblanks = true,
            Long("xpath") => xpath_expr = Some(lexopt_str(&mut parser)?),
            Short('N') | Long("ns") => {
                let spec = lexopt_str(&mut parser)?;
                explicit_ns.push(parse_ns_binding(&spec)?);
            }
            Short('o') | Long("output") => output_file = Some(lexopt_str(&mut parser)?),
            Long("encode") => encode = Some(lexopt_str(&mut parser)?),
            Long("nonet") | Long("nowarning") | Long("quiet") | Long("nocdata") => {}
            Value(val) => files.push(lexopt_os(val)?),
            other => return Err(other.unexpected().into()),
        }
    }

    if let Some(expr) = xpath_expr.as_deref() {
        let _ = compile_xpath(expr)?;
    }

    let targets: Vec<String> = if files.is_empty() {
        vec!["-".to_string()]
    } else {
        files
    };

    let indent = if format {
        let (ch, sz) = parse_xmllint_indent();
        if sz > 0 { Some((ch, sz)) } else { None }
    } else {
        None
    };

    let fmt_opts = FormatOptions {
        indent,
        strip_blanks: noblanks,
        omit_decl: false,
        drop_dtd: false,
        no_cdata: false,
        encode: encode.clone(),
    };

    let mut stdin_used = false;
    let mut exit_code = 0i32;
    let mut collected_out: Vec<u8> = Vec::new();

    for target in &targets {
        let (raw, is_pipe) = match read_input_bounded(target, stdin, &mut stdin_used) {
            Ok(v) => v,
            Err(e) => {
                let _ = writeln!(stderr, "xmllint: {}", e.msg);
                exit_code = 1;
                continue;
            }
        };
        let label = if is_pipe && target == "-" {
            "-"
        } else {
            target.as_str()
        };

        let xml_str = match decode_xml_bytes(&raw, label) {
            Ok(s) => s,
            Err(e) => {
                let _ = writeln!(stderr, "xmllint: {}", e.msg);
                exit_code = 1;
                continue;
            }
        };

        if let Some(expr) = xpath_expr.as_deref() {
            let out_opt = match eval_xmllint_xpath(&xml_str, label, expr, &explicit_ns) {
                Ok(v) => v,
                Err(e) => {
                    let _ = writeln!(stderr, "xmllint: {}", e.msg);
                    exit_code = 1;
                    continue;
                }
            };
            let Some(out_str) = out_opt else {
                let _ = stderr.write_all(b"XPath set is empty\n");
                if exit_code == 0 {
                    exit_code = 10;
                }
                continue;
            };

            if !noout {
                let bytes = encode_output_bytes(&out_str, encode.as_deref())?;
                if output_file.is_some() {
                    collected_out.extend_from_slice(&bytes);
                } else {
                    let _ = stdout.write_all(&bytes);
                }
            }
        } else if noout {
            if let Err(e) = prescan_and_validate(&xml_str, label) {
                let _ = writeln!(stderr, "xmllint: {}", e.msg);
                exit_code = 1;
            }
        } else {
            let formatted = match format_xml(&xml_str, label, &fmt_opts) {
                Ok(b) => b,
                Err(e) => {
                    let _ = writeln!(stderr, "xmllint: {}", e.msg);
                    exit_code = 1;
                    continue;
                }
            };
            if output_file.is_some() {
                collected_out.extend_from_slice(&formatted);
            } else {
                let _ = stdout.write_all(&formatted);
            }
        }
    }

    if let Some(out_path) = output_file
        && exit_code == 0
    {
        write_file_bytes(&out_path, &collected_out)?;
    }

    Ok(exit_code)
}

// ==================== `xmlstarlet` ====================

const XMLSTARLET_HELP: &str = "Usage: xmlstarlet <COMMAND> [OPTIONS] [FILE...]\n\n\
Pure-Rust WASI 0.3 XML toolkit (XXE-safe; auto-binds root xmlns:* and _ for default namespace).\n\n\
Commands:\n\
  val      Validate XML well-formedness (-w, -e, -q, -b, -g)\n\
  fo       Format/indent XML (-s N, -t, -n, -o, -e ENC, -N, -D)\n\
  el       Display element structure / XPath skeleton (-a, -v, -u, -d N)\n\
  sel      Select data or query via XPath 1.0 templates (-N, -t, -m, -s, -v, -c, -o, -n, --if/--elif/--else/-b)\n\
  ed       Edit/update XML documents (-L, -O, -N, -u, -d, -s, -i, -a, -r)\n\
  esc      Escape special XML characters\n\
  unesc    Unescape special XML characters\n\
  --version  Display version\n\
  --help     Display this help\n";

fn run_xmlstarlet<R: Read, W1: Write, W2: Write>(
    args: &[String],
    stdin: &mut R,
    stdout: &mut W1,
    stderr: &mut W2,
) -> CliResult {
    let Some(first) = args.first().map(String::as_str) else {
        let _ = stdout.write_all(XMLSTARLET_HELP.as_bytes());
        return Ok(0);
    };

    let rest = &args[1..];
    match first {
        "-h" | "--help" | "help" => {
            let _ = stdout.write_all(XMLSTARLET_HELP.as_bytes());
            Ok(0)
        }
        "-V" | "--version" | "version" => {
            let _ = stdout.write_all(b"xmlstarlet (nanocell-xml quick-xml + sxd-document + sxd-xpath)\n");
            Ok(0)
        }
        "val" => run_xmlstarlet_val(rest, stdin, stdout, stderr),
        "fo" | "format" => run_xmlstarlet_fo(rest, stdin, stdout, stderr),
        "el" | "elements" => run_xmlstarlet_el(rest, stdin, stdout, stderr),
        "sel" | "select" => run_xmlstarlet_sel(rest, stdin, stdout, stderr),
        "ed" | "edit" => run_xmlstarlet_ed(rest, stdin, stdout, stderr),
        "esc" => run_xmlstarlet_esc(rest, stdin, stdout, false),
        "unesc" => run_xmlstarlet_esc(rest, stdin, stdout, true),
        other => Err(CliErr::msg(format!(
            "unknown command '{other}' (expected val, fo, el, sel, ed, esc, unesc)"
        ))),
    }
}

fn run_xmlstarlet_val<R: Read, W1: Write, W2: Write>(
    args: &[String],
    stdin: &mut R,
    stdout: &mut W1,
    stderr: &mut W2,
) -> CliResult {
    let norm = normalize_cli_args(args, |tok| match tok {
        "-" => ArgAction::EndOptionsAndPass,
        _ => ArgAction::Pass,
    });

    let mut quiet = false;
    let mut show_err = false;
    let mut list_bad = false;
    let mut list_good = false;
    let mut files: Vec<String> = Vec::new();

    let mut parser = lexopt::Parser::from_args(norm.iter());
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                let help = "Usage: xmlstarlet val [OPTIONS] [FILE...]\n\
                    \x20 -w, --well-formed   Validate well-formedness (default)\n\
                    \x20 -e, --err           Print error details to stderr\n\
                    \x20 -q, --quiet         Do not list filenames\n\
                    \x20 -b, --list-bad      List only invalid files\n\
                    \x20 -g, --list-good     List only valid files\n";
                let _ = stdout.write_all(help.as_bytes());
                return Ok(0);
            }
            Short('w') | Long("well-formed") => {}
            Short('q') | Long("quiet") => quiet = true,
            Short('e') | Long("err") => show_err = true,
            Short('b') | Long("list-bad") => list_bad = true,
            Short('g') | Long("list-good") => list_good = true,
            Value(val) => files.push(lexopt_os(val)?),
            other => return Err(other.unexpected().into()),
        }
    }

    let targets: Vec<String> = if files.is_empty() {
        vec!["-".to_string()]
    } else {
        files
    };

    let mut stdin_used = false;
    let mut all_valid = true;

    for target in &targets {
        let res = read_input_bounded(target, stdin, &mut stdin_used)
            .and_then(|(raw, _)| decode_xml_bytes(&raw, target))
            .and_then(|xml| prescan_and_validate(&xml, target));

        match res {
            Ok(()) => {
                if !quiet && !list_bad {
                    let line = if list_good {
                        format!("{target}\n")
                    } else {
                        format!("{target} - valid\n")
                    };
                    let _ = stdout.write_all(line.as_bytes());
                }
            }
            Err(e) => {
                all_valid = false;
                if show_err {
                    let _ = writeln!(stderr, "{}", e.msg);
                }
                if !quiet && !list_good {
                    let line = if list_bad {
                        format!("{target}\n")
                    } else {
                        format!("{target} - invalid\n")
                    };
                    let _ = stdout.write_all(line.as_bytes());
                }
            }
        }
    }

    Ok(if all_valid { 0 } else { 1 })
}

fn run_xmlstarlet_fo<R: Read, W1: Write, W2: Write>(
    args: &[String],
    stdin: &mut R,
    stdout: &mut W1,
    stderr: &mut W2,
) -> CliResult {
    let norm = normalize_cli_args(args, |tok| match tok {
        "-" => ArgAction::EndOptionsAndPass,
        _ => ArgAction::Pass,
    });

    let mut indent_char = ' ';
    let mut indent_size: usize = 2;
    let mut no_indent = false;
    let mut omit_decl = false;
    let mut drop_dtd = false;
    let mut no_cdata = false;
    let mut encode: Option<String> = None;
    let mut files: Vec<String> = Vec::new();

    let mut parser = lexopt::Parser::from_args(norm.iter());
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                let help = "Usage: xmlstarlet fo [OPTIONS] [FILE...]\n\
                    \x20 -s, --indent-spaces N   Indent with N spaces (default: 2)\n\
                    \x20 -t, --indent-tab        Indent with tabs\n\
                    \x20 -n, --noindent          Do not indent (compact)\n\
                    \x20 -o, --omit-decl         Omit XML declaration\n\
                    \x20 -N, --nocdata           Replace CDATA sections with text\n\
                    \x20 -D, --dropdtd           Remove DOCTYPE declaration\n\
                    \x20 -e, --encode ENC        Output encoding (default: UTF-8)\n";
                let _ = stdout.write_all(help.as_bytes());
                return Ok(0);
            }
            Short('s') | Long("indent-spaces") => {
                let raw = lexopt_str(&mut parser)?;
                let n: usize = raw
                    .parse()
                    .map_err(|_| CliErr::msg(format!("invalid indent spaces '{raw}'")))?;
                if n > 32 {
                    return Err(CliErr::msg("indent spaces must be <= 32"));
                }
                indent_char = ' ';
                indent_size = n;
                no_indent = n == 0;
            }
            Short('t') | Long("indent-tab") => {
                indent_char = '\t';
                indent_size = 1;
                no_indent = false;
            }
            Short('n') | Long("noindent") => no_indent = true,
            Short('o') | Long("omit-decl") => omit_decl = true,
            Short('N') | Long("nocdata") => no_cdata = true,
            Short('D') | Long("dropdtd") => drop_dtd = true,
            Short('R') | Long("recover") => {}
            Short('e') | Long("encode") => encode = Some(lexopt_str(&mut parser)?),
            Value(val) => files.push(lexopt_os(val)?),
            other => return Err(other.unexpected().into()),
        }
    }

    let opts = FormatOptions {
        indent: if no_indent {
            None
        } else {
            Some((indent_char, indent_size))
        },
        strip_blanks: true,
        omit_decl,
        drop_dtd,
        no_cdata,
        encode,
    };

    let targets: Vec<String> = if files.is_empty() {
        vec!["-".to_string()]
    } else {
        files
    };

    let mut stdin_used = false;
    let mut exit_code = 0;
    for target in &targets {
        let (raw, _) = match read_input_bounded(target, stdin, &mut stdin_used) {
            Ok(v) => v,
            Err(e) => {
                let _ = writeln!(stderr, "xmlstarlet fo: {}", e.msg);
                exit_code = 1;
                continue;
            }
        };
        let xml = match decode_xml_bytes(&raw, target) {
            Ok(s) => s,
            Err(e) => {
                let _ = writeln!(stderr, "xmlstarlet fo: {}", e.msg);
                exit_code = 1;
                continue;
            }
        };
        match format_xml(&xml, target, &opts) {
            Ok(bytes) => {
                let _ = stdout.write_all(&bytes);
            }
            Err(e) => {
                let _ = writeln!(stderr, "xmlstarlet fo: {}", e.msg);
                exit_code = 1;
            }
        }
    }
    Ok(exit_code)
}

fn run_xmlstarlet_el<R: Read, W1: Write, W2: Write>(
    args: &[String],
    stdin: &mut R,
    stdout: &mut W1,
    stderr: &mut W2,
) -> CliResult {
    let norm = normalize_cli_args(args, |tok| match tok {
        "-" => ArgAction::EndOptionsAndPass,
        _ => ArgAction::Pass,
    });

    let mut mode = ElMode::ElementsOnly;
    let mut unique = false;
    let mut max_depth: Option<usize> = None;
    let mut files: Vec<String> = Vec::new();

    let mut parser = lexopt::Parser::from_args(norm.iter());
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                let help = "Usage: xmlstarlet el [OPTIONS] [FILE...]\n\
                    \x20 -a          Show attribute names\n\
                    \x20 -v          Show attribute names and values\n\
                    \x20 -u          Print unique paths only\n\
                    \x20 -d N        Limit output to depth N\n";
                let _ = stdout.write_all(help.as_bytes());
                return Ok(0);
            }
            Short('a') => mode = ElMode::WithAttrNames,
            Short('v') => mode = ElMode::WithAttrValues,
            Short('u') => unique = true,
            Short('d') => {
                let raw = lexopt_str(&mut parser)?;
                let n: usize = raw
                    .parse()
                    .map_err(|_| CliErr::msg(format!("invalid depth '{raw}'")))?;
                max_depth = Some(n);
            }
            Value(val) => files.push(lexopt_os(val)?),
            other => return Err(other.unexpected().into()),
        }
    }

    let targets: Vec<String> = if files.is_empty() {
        vec!["-".to_string()]
    } else {
        files
    };

    let mut stdin_used = false;
    let mut exit_code = 0;
    for target in &targets {
        let (raw, _) = match read_input_bounded(target, stdin, &mut stdin_used) {
            Ok(v) => v,
            Err(e) => {
                let _ = writeln!(stderr, "xmlstarlet el: {}", e.msg);
                exit_code = 1;
                continue;
            }
        };
        let xml = match decode_xml_bytes(&raw, target) {
            Ok(s) => s,
            Err(e) => {
                let _ = writeln!(stderr, "xmlstarlet el: {}", e.msg);
                exit_code = 1;
                continue;
            }
        };
        match list_elements(&xml, target, mode, unique, max_depth) {
            Ok(text) => {
                let _ = stdout.write_all(text.as_bytes());
            }
            Err(e) => {
                let _ = writeln!(stderr, "xmlstarlet el: {}", e.msg);
                exit_code = 1;
            }
        }
    }
    Ok(exit_code)
}

// ---------- `xmlstarlet sel` ----------

#[derive(Clone, Copy, Debug)]
enum SortOrder {
    Asc,
    Desc,
}

#[derive(Clone, Copy, Debug)]
enum SortType {
    Text,
    Number,
}

struct SortSpec {
    order: SortOrder,
    kind: SortType,
    key: sxd_xpath::XPath,
}

enum SelToken {
    Template,
    Match(sxd_xpath::XPath),
    Sort(SortSpec),
    ValueOf(sxd_xpath::XPath),
    CopyOf(sxd_xpath::XPath),
    Output(String),
    Newline,
    If(sxd_xpath::XPath),
    Elif(sxd_xpath::XPath),
    Else,
    Break,
}

enum SelStep {
    ValueOf(sxd_xpath::XPath),
    CopyOf(sxd_xpath::XPath),
    Output(String),
    Newline,
    Match {
        xpath: sxd_xpath::XPath,
        sort: Option<SortSpec>,
        body: Vec<SelStep>,
    },
    If {
        branches: Vec<(sxd_xpath::XPath, Vec<SelStep>)>,
        else_body: Vec<SelStep>,
    },
}

fn parse_sort_spec(spec: &str, xpath_str: &str) -> Result<SortSpec, CliErr> {
    let parts: Vec<&str> = spec.split(':').collect();
    if parts.len() != 3 {
        return Err(CliErr::msg(format!(
            "invalid sort spec '{spec}' (expected A|D:T|N:U|L)"
        )));
    }
    let order = match parts[0] {
        "A" | "a" => SortOrder::Asc,
        "D" | "d" => SortOrder::Desc,
        _ => {
            return Err(CliErr::msg(format!(
                "invalid sort order '{}' (expected A or D)",
                parts[0]
            )));
        }
    };
    let kind = match parts[1] {
        "T" | "t" => SortType::Text,
        "N" | "n" => SortType::Number,
        _ => {
            return Err(CliErr::msg(format!(
                "invalid sort data-type '{}' (expected T or N)",
                parts[1]
            )));
        }
    };
    let key = compile_xpath(xpath_str)?;
    Ok(SortSpec { order, kind, key })
}

fn build_if_step(
    first_cond: sxd_xpath::XPath,
    tokens: &mut std::iter::Peekable<std::vec::IntoIter<SelToken>>,
) -> SelStep {
    let mut branches = Vec::new();
    let mut cur_cond = Some(first_cond);
    let mut cur_body = Vec::new();
    let mut else_body = Vec::new();
    let mut in_else = false;

    while let Some(peeked) = tokens.peek() {
        if matches!(peeked, SelToken::Template) {
            break;
        }
        let Some(t) = tokens.next() else {
            break;
        };
        match t {
            SelToken::Break => break,
            SelToken::Elif(next_cond) => {
                if let Some(c) = cur_cond.take() {
                    branches.push((c, std::mem::take(&mut cur_body)));
                }
                cur_cond = Some(next_cond);
            }
            SelToken::Else => {
                if let Some(c) = cur_cond.take() {
                    branches.push((c, std::mem::take(&mut cur_body)));
                }
                in_else = true;
                break;
            }
            SelToken::ValueOf(xp) => cur_body.push(SelStep::ValueOf(xp)),
            SelToken::CopyOf(xp) => cur_body.push(SelStep::CopyOf(xp)),
            SelToken::Output(s) => cur_body.push(SelStep::Output(s)),
            SelToken::Newline => cur_body.push(SelStep::Newline),
            SelToken::Match(xpath) => {
                let sort = match tokens.peek() {
                    Some(SelToken::Sort(_)) => match tokens.next() {
                        Some(SelToken::Sort(s)) => Some(s),
                        _ => None,
                    },
                    _ => None,
                };
                let body = build_sel_steps(tokens, true);
                cur_body.push(SelStep::Match { xpath, sort, body });
            }
            SelToken::If(nested_cond) => {
                cur_body.push(build_if_step(nested_cond, tokens));
            }
            SelToken::Template | SelToken::Sort(_) => {}
        }
    }
    if in_else {
        else_body = build_sel_steps(tokens, true);
    } else if let Some(c) = cur_cond.take() {
        branches.push((c, cur_body));
    }
    SelStep::If {
        branches,
        else_body,
    }
}

fn build_sel_steps(
    tokens: &mut std::iter::Peekable<std::vec::IntoIter<SelToken>>,
    nested: bool,
) -> Vec<SelStep> {
    let mut steps = Vec::new();
    while let Some(peeked) = tokens.peek() {
        if nested && matches!(peeked, SelToken::Template) {
            break;
        }
        let Some(tok) = tokens.next() else {
            break;
        };
        match tok {
            SelToken::Template => continue,
            SelToken::Break => break,
            SelToken::ValueOf(xp) => steps.push(SelStep::ValueOf(xp)),
            SelToken::CopyOf(xp) => steps.push(SelStep::CopyOf(xp)),
            SelToken::Output(s) => steps.push(SelStep::Output(s)),
            SelToken::Newline => steps.push(SelStep::Newline),
            SelToken::Match(xpath) => {
                let sort = match tokens.peek() {
                    Some(SelToken::Sort(_)) => match tokens.next() {
                        Some(SelToken::Sort(s)) => Some(s),
                        _ => None,
                    },
                    _ => None,
                };
                let body = build_sel_steps(tokens, true);
                steps.push(SelStep::Match { xpath, sort, body });
            }
            SelToken::If(cond) => {
                steps.push(build_if_step(cond, tokens));
            }
            SelToken::Elif(_) | SelToken::Else | SelToken::Sort(_) => {}
        }
    }
    steps
}

fn eval_sel_steps<'d>(
    steps: &[SelStep],
    xctx: &XContext<'d>,
    node: XNode<'d>,
    out: &mut String,
    matched_any: &mut bool,
    depth: usize,
) -> Result<(), CliErr> {
    if depth > 64 {
        return Err(CliErr::msg("template nesting too deep"));
    }
    for step in steps {
        match step {
            SelStep::Output(s) => out.push_str(s),
            SelStep::Newline => out.push('\n'),
            SelStep::ValueOf(xp) => {
                let val = eval_xpath(xp, xctx, node)?;
                match val {
                    XValue::Nodeset(ns) => {
                        let nodes = ns.document_order();
                        if !nodes.is_empty() {
                            *matched_any = true;
                            for (idx, n) in nodes.into_iter().enumerate() {
                                if idx > 0 {
                                    out.push('\n');
                                }
                                out.push_str(&n.string_value());
                            }
                        }
                    }
                    XValue::String(s) => {
                        if !s.is_empty() {
                            *matched_any = true;
                        }
                        out.push_str(&s);
                    }
                    XValue::Number(n) => {
                        *matched_any = true;
                        out.push_str(&format_xpath_number(n));
                    }
                    XValue::Boolean(b) => {
                        *matched_any = true;
                        out.push_str(if b { "true" } else { "false" });
                    }
                }
            }
            SelStep::CopyOf(xp) => {
                let val = eval_xpath(xp, xctx, node)?;
                match val {
                    XValue::Nodeset(ns) => {
                        let nodes = ns.document_order();
                        if !nodes.is_empty() {
                            *matched_any = true;
                            for n in nodes {
                                serialize_node(n, false, out)?;
                            }
                        }
                    }
                    other => {
                        let s = other.into_string();
                        if !s.is_empty() {
                            *matched_any = true;
                        }
                        out.push_str(&s);
                    }
                }
            }
            SelStep::Match { xpath, sort, body } => {
                let val = eval_xpath(xpath, xctx, node)?;
                if let XValue::Nodeset(ns) = val {
                    let mut nodes = ns.document_order();
                    if let Some(sort_spec) = sort {
                        let mut keyed: Vec<(XNode<'d>, String, f64)> =
                            Vec::with_capacity(nodes.len());
                        for n in nodes {
                            let kv = eval_xpath(&sort_spec.key, xctx, n)?;
                            let s = kv.string();
                            let num = kv.number();
                            keyed.push((n, s, num));
                        }
                        keyed.sort_by(|a, b| {
                            let ord = match sort_spec.kind {
                                SortType::Text => a.1.cmp(&b.1),
                                SortType::Number => a.2.total_cmp(&b.2),
                            };
                            match sort_spec.order {
                                SortOrder::Asc => ord,
                                SortOrder::Desc => ord.reverse(),
                            }
                        });
                        nodes = keyed.into_iter().map(|(n, _, _)| n).collect();
                    }
                    if !nodes.is_empty() {
                        *matched_any = true;
                    }
                    for n in nodes {
                        eval_sel_steps(body, xctx, n, out, matched_any, depth + 1)?;
                    }
                }
            }
            SelStep::If {
                branches,
                else_body,
            } => {
                let mut took_branch = false;
                for (cond, body) in branches {
                    let val = eval_xpath(cond, xctx, node)?;
                    if val.into_boolean() {
                        took_branch = true;
                        eval_sel_steps(body, xctx, node, out, matched_any, depth + 1)?;
                        break;
                    }
                }
                if !took_branch && !else_body.is_empty() {
                    eval_sel_steps(else_body, xctx, node, out, matched_any, depth + 1)?;
                }
            }
        }
    }
    Ok(())
}

fn run_xmlstarlet_sel<R: Read, W1: Write, W2: Write>(
    args: &[String],
    stdin: &mut R,
    stdout: &mut W1,
    stderr: &mut W2,
) -> CliResult {
    let norm = normalize_cli_args(args, |tok| match tok {
        "-" => ArgAction::EndOptionsAndPass,
        _ => ArgAction::Pass,
    });

    let mut explicit_ns: Vec<(String, String)> = Vec::new();
    let mut quiet = false;
    let mut tokens: Vec<SelToken> = Vec::new();
    let mut files: Vec<String> = Vec::new();

    let mut parser = lexopt::Parser::from_args(norm.iter());
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                let help = "Usage: xmlstarlet sel [GLOBAL_OPTS] -t [TEMPLATE_OPTS] [FILE...]\n\
                    Global options:\n\
                    \x20 -N PFX=URI           Bind namespace prefix (repeatable; root xmlns:* and _ auto-bound)\n\
                    \x20 -Q, --quiet          Suppress output (exit 0 if matched, 1 otherwise)\n\
                    \x20 -B, --noblanks       Accepted (whitespace handling)\n\
                    Template options:\n\
                    \x20 -t, --template       Start a template\n\
                    \x20 -m, --match XPATH    Iterate over nodes matching XPATH\n\
                    \x20 -s ORDER:TYPE:CASE XPATH  Sort preceding -m nodes (e.g. A:T:U, D:N:U)\n\
                    \x20 -v, --value-of XPATH Print string value of XPATH\n\
                    \x20 -c, --copy-of XPATH  Print XML serialization of XPATH\n\
                    \x20 -o, --output STR     Print literal string\n\
                    \x20 -n, --nl             Print newline\n\
                    \x20 --if XPATH           Conditional branch\n\
                    \x20 --elif XPATH         Else-if branch\n\
                    \x20 --else               Else branch\n\
                    \x20 -b, --break          End current -m or --if block\n";
                let _ = stdout.write_all(help.as_bytes());
                return Ok(0);
            }
            Short('N') => {
                let spec = lexopt_str(&mut parser)?;
                explicit_ns.push(parse_ns_binding(&spec)?);
            }
            Short('Q') | Long("quiet") => quiet = true,
            Short('B') | Long("noblanks") => {}
            Short('t') | Long("template") => tokens.push(SelToken::Template),
            Short('m') | Long("match") => {
                let expr = lexopt_str(&mut parser)?;
                tokens.push(SelToken::Match(compile_xpath(&expr)?));
            }
            Short('s') | Long("sort") => {
                let spec = lexopt_str(&mut parser)?;
                let expr = lexopt_str(&mut parser)?;
                tokens.push(SelToken::Sort(parse_sort_spec(&spec, &expr)?));
            }
            Short('v') | Long("value-of") => {
                let expr = lexopt_str(&mut parser)?;
                tokens.push(SelToken::ValueOf(compile_xpath(&expr)?));
            }
            Short('c') | Long("copy-of") => {
                let expr = lexopt_str(&mut parser)?;
                tokens.push(SelToken::CopyOf(compile_xpath(&expr)?));
            }
            Short('o') | Long("output") => tokens.push(SelToken::Output(lexopt_str(&mut parser)?)),
            Short('n') | Long("nl") => tokens.push(SelToken::Newline),
            Long("if") => {
                let expr = lexopt_str(&mut parser)?;
                tokens.push(SelToken::If(compile_xpath(&expr)?));
            }
            Long("elif") => {
                let expr = lexopt_str(&mut parser)?;
                tokens.push(SelToken::Elif(compile_xpath(&expr)?));
            }
            Long("else") => tokens.push(SelToken::Else),
            Short('b') | Long("break") => tokens.push(SelToken::Break),
            Value(val) => files.push(lexopt_os(val)?),
            other => return Err(other.unexpected().into()),
        }
    }

    if tokens.is_empty() {
        return Err(CliErr::msg(
            "sel requires at least one template action (e.g. -t -v '//item')",
        ));
    }

    let mut tok_iter = tokens.into_iter().peekable();
    let steps = build_sel_steps(&mut tok_iter, false);

    let targets: Vec<String> = if files.is_empty() {
        vec!["-".to_string()]
    } else {
        files
    };

    let mut stdin_used = false;
    let mut exit_code = 0;
    let mut any_match = false;

    for target in &targets {
        let (raw, _) = match read_input_bounded(target, stdin, &mut stdin_used) {
            Ok(v) => v,
            Err(e) => {
                let _ = writeln!(stderr, "xmlstarlet sel: {}", e.msg);
                exit_code = 1;
                continue;
            }
        };
        let xml = match decode_xml_bytes(&raw, target) {
            Ok(s) => s,
            Err(e) => {
                let _ = writeln!(stderr, "xmlstarlet sel: {}", e.msg);
                exit_code = 1;
                continue;
            }
        };
        let pkg = match parse_dom(&xml, target) {
            Ok(p) => p,
            Err(e) => {
                let _ = writeln!(stderr, "xmlstarlet sel: {}", e.msg);
                exit_code = 1;
                continue;
            }
        };
        let doc = pkg.as_document();
        let (xctx, _) = build_xpath_context(doc, &explicit_ns);
        let mut out = String::new();
        let mut doc_matched = false;
        eval_sel_steps(&steps, &xctx, doc.root().into(), &mut out, &mut doc_matched, 0)?;
        if doc_matched {
            any_match = true;
        }
        if !quiet && !out.is_empty() {
            let _ = stdout.write_all(out.as_bytes());
        }
    }

    if quiet && exit_code == 0 && !any_match {
        return Ok(1);
    }
    Ok(exit_code)
}

// ---------- `xmlstarlet ed` ----------

#[derive(Clone, Copy, Debug)]
enum InsertPos {
    Subnode,
    InsertBefore,
    AppendAfter,
}

#[derive(Clone, Copy, Debug)]
enum NewNodeKind {
    Elem,
    Attr,
    Text,
    Comment,
    Pi,
}

enum UpdateValue {
    Literal(String),
    Expr(sxd_xpath::XPath),
}

enum EditAction {
    Update {
        xpath: sxd_xpath::XPath,
        value: UpdateValue,
    },
    Delete {
        xpath: sxd_xpath::XPath,
    },
    Insert {
        pos: InsertPos,
        xpath: sxd_xpath::XPath,
        kind: NewNodeKind,
        name: Option<String>,
        value: Option<String>,
    },
    Rename {
        xpath: sxd_xpath::XPath,
        new_name: String,
    },
}

#[derive(Clone, Copy)]
enum PendingEditKind {
    Update,
    Delete,
    Subnode,
    InsertBefore,
    AppendAfter,
    Rename,
}

struct PendingEdit {
    kind: PendingEditKind,
    xpath_str: String,
    node_type: Option<NewNodeKind>,
    name: Option<String>,
    value: Option<String>,
    expr: Option<String>,
}

impl PendingEdit {
    fn into_action(self) -> Result<EditAction, CliErr> {
        let xpath = compile_xpath(&self.xpath_str)?;
        match self.kind {
            PendingEditKind::Update => {
                let value = if let Some(expr) = self.expr {
                    UpdateValue::Expr(compile_xpath(&expr)?)
                } else if let Some(v) = self.value {
                    UpdateValue::Literal(v)
                } else {
                    return Err(CliErr::msg("ed -u requires -v VALUE or -x XPATH"));
                };
                Ok(EditAction::Update { xpath, value })
            }
            PendingEditKind::Delete => Ok(EditAction::Delete { xpath }),
            PendingEditKind::Subnode
            | PendingEditKind::InsertBefore
            | PendingEditKind::AppendAfter => {
                let pos = match self.kind {
                    PendingEditKind::Subnode => InsertPos::Subnode,
                    PendingEditKind::InsertBefore => InsertPos::InsertBefore,
                    PendingEditKind::AppendAfter => InsertPos::AppendAfter,
                    _ => unreachable!(),
                };
                let kind = self.node_type.unwrap_or(NewNodeKind::Elem);
                if matches!(kind, NewNodeKind::Elem | NewNodeKind::Attr | NewNodeKind::Pi)
                    && self.name.is_none()
                {
                    return Err(CliErr::msg(
                        "ed -s/-i/-a with elem/attr/pi requires -n NAME",
                    ));
                }
                Ok(EditAction::Insert {
                    pos,
                    xpath,
                    kind,
                    name: self.name,
                    value: self.value,
                })
            }
            PendingEditKind::Rename => {
                let new_name = self
                    .value
                    .ok_or_else(|| CliErr::msg("ed -r requires -v NEW_NAME"))?;
                Ok(EditAction::Rename { xpath, new_name })
            }
        }
    }
}

fn resolve_prefixed_name<'a>(
    raw: &'a str,
    scope_el: Option<dom::Element<'_>>,
    ns_map: &HashMap<String, String>,
) -> Result<(Option<&'a str>, Option<String>, &'a str), CliErr> {
    if let Some((prefix, local)) = raw.split_once(':') {
        if prefix.is_empty() || local.is_empty() {
            return Err(CliErr::msg(format!("invalid XML name '{raw}'")));
        }
        if prefix == "xml" {
            return Ok((Some("xml"), Some(XML_NS_URI.to_string()), local));
        }
        if let Some(uri) = ns_map.get(prefix) {
            return Ok((Some(prefix), Some(uri.clone()), local));
        }
        if let Some(el) = scope_el
            && let Some(uri) = el.namespace_uri_for_prefix(prefix)
        {
            return Ok((Some(prefix), Some(uri.to_string()), local));
        }
        return Err(CliErr::msg(format!(
            "unbound namespace prefix '{prefix}' in name '{raw}' (use -N {prefix}=URI)"
        )));
    }
    if raw.is_empty() {
        return Err(CliErr::msg("empty XML name"));
    }
    Ok((None, None, raw))
}

fn ensure_prefix_declared(el: dom::Element<'_>, prefix: Option<&str>, uri: Option<&str>) {
    if let (Some(p), Some(u)) = (prefix, uri)
        && p != "xml"
        && el.namespace_uri_for_prefix(p) != Some(u)
    {
        el.register_prefix(p, u);
    }
}

fn child_eq<'d>(a: &ChildOfElement<'d>, b: &ChildOfElement<'d>) -> bool {
    match (a, b) {
        (ChildOfElement::Element(x), ChildOfElement::Element(y)) => x == y,
        (ChildOfElement::Text(x), ChildOfElement::Text(y)) => x == y,
        (ChildOfElement::Comment(x), ChildOfElement::Comment(y)) => x == y,
        (
            ChildOfElement::ProcessingInstruction(x),
            ChildOfElement::ProcessingInstruction(y),
        ) => x == y,
        _ => false,
    }
}

fn splice_child_relative<'d>(
    parent: ParentOfChild<'d>,
    anchor: ChildOfElement<'d>,
    new_child: ChildOfElement<'d>,
    after: bool,
) -> Result<(), CliErr> {
    match parent {
        ParentOfChild::Element(pel) => {
            let children = pel.children();
            let mut next = Vec::with_capacity(children.len() + 1);
            let mut inserted = false;
            for c in children {
                let matches = child_eq(&c, &anchor);
                if matches && !after && !inserted {
                    next.push(new_child);
                    inserted = true;
                }
                next.push(c);
                if matches && after && !inserted {
                    next.push(new_child);
                    inserted = true;
                }
            }
            if !inserted {
                next.push(new_child);
            }
            pel.replace_children(next);
            Ok(())
        }
        ParentOfChild::Root(root) => {
            let new_root_child: ChildOfRoot<'d> = match new_child {
                ChildOfElement::Element(e) => e.into(),
                ChildOfElement::Comment(c) => c.into(),
                ChildOfElement::ProcessingInstruction(pi) => pi.into(),
                ChildOfElement::Text(_) => {
                    return Err(CliErr::msg("cannot insert text node at document root"));
                }
            };
            let children = root.children();
            let mut next = Vec::with_capacity(children.len() + 1);
            let mut inserted = false;
            for c in children {
                let matches = match (&c, &anchor) {
                    (ChildOfRoot::Element(a), ChildOfElement::Element(b)) => a == b,
                    (ChildOfRoot::Comment(a), ChildOfElement::Comment(b)) => a == b,
                    (
                        ChildOfRoot::ProcessingInstruction(a),
                        ChildOfElement::ProcessingInstruction(b),
                    ) => a == b,
                    _ => false,
                };
                if matches && !after && !inserted {
                    next.push(new_root_child);
                    inserted = true;
                }
                next.push(c);
                if matches && after && !inserted {
                    next.push(new_root_child);
                    inserted = true;
                }
            }
            if !inserted {
                next.push(new_root_child);
            }
            root.replace_children(next);
            Ok(())
        }
    }
}

fn node_as_child_of_element<'d>(n: XNode<'d>) -> Option<ChildOfElement<'d>> {
    match n {
        XNode::Element(e) => Some(e.into()),
        XNode::Text(t) => Some(t.into()),
        XNode::Comment(c) => Some(c.into()),
        XNode::ProcessingInstruction(pi) => Some(pi.into()),
        _ => None,
    }
}

fn apply_edit_actions<'d>(
    doc: Document<'d>,
    actions: &[EditAction],
    explicit_ns: &[(String, String)],
) -> Result<(), CliErr> {
    for action in actions {
        let (xctx, ns_map) = build_xpath_context(doc, explicit_ns);
        match action {
            EditAction::Update { xpath, value } => {
                let val = eval_xpath(xpath, &xctx, doc.root().into())?;
                if let XValue::Nodeset(ns) = val {
                    for node in ns.document_order() {
                        let new_str = match value {
                            UpdateValue::Literal(s) => s.clone(),
                            UpdateValue::Expr(expr_xp) => {
                                eval_xpath(expr_xp, &xctx, node)?.into_string()
                            }
                        };
                        match node {
                            XNode::Element(el) => {
                                el.clear_children();
                                if !new_str.is_empty() {
                                    el.append_child(doc.create_text(&new_str));
                                }
                            }
                            XNode::Attribute(attr) => {
                                if let Some(parent) = attr.parent() {
                                    let qn = attr.name();
                                    let pref = attr.preferred_prefix();
                                    let updated = parent.set_attribute_value(qn, &new_str);
                                    if let Some(p) = pref {
                                        updated.set_preferred_prefix(Some(p));
                                    }
                                }
                            }
                            XNode::Text(t) => t.set_text(&new_str),
                            XNode::Comment(c) => c.set_text(&new_str),
                            XNode::ProcessingInstruction(pi) => {
                                pi.set_value(if new_str.is_empty() {
                                    None
                                } else {
                                    Some(&new_str)
                                });
                            }
                            XNode::Root(_) | XNode::Namespace(_) => {}
                        }
                    }
                }
            }
            EditAction::Delete { xpath } => {
                let val = eval_xpath(xpath, &xctx, doc.root().into())?;
                if let XValue::Nodeset(ns) = val {
                    for node in ns.document_order() {
                        match node {
                            XNode::Element(el) => el.remove_from_parent(),
                            XNode::Attribute(attr) => attr.remove_from_parent(),
                            XNode::Text(t) => t.remove_from_parent(),
                            XNode::Comment(c) => c.remove_from_parent(),
                            XNode::ProcessingInstruction(pi) => pi.remove_from_parent(),
                            XNode::Root(_) | XNode::Namespace(_) => {}
                        }
                    }
                }
            }
            EditAction::Insert {
                pos,
                xpath,
                kind,
                name,
                value,
            } => {
                let val = eval_xpath(xpath, &xctx, doc.root().into())?;
                if let XValue::Nodeset(ns) = val {
                    for node in ns.document_order() {
                        match kind {
                            NewNodeKind::Attr => {
                                let target_el = match node {
                                    XNode::Element(el) => el,
                                    _ => {
                                        return Err(CliErr::msg(
                                            "cannot add attribute to non-element node",
                                        ));
                                    }
                                };
                                let raw_name = name
                                    .as_deref()
                                    .ok_or_else(|| CliErr::msg("missing attribute name"))?;
                                let (pref, uri, local) =
                                    resolve_prefixed_name(raw_name, Some(target_el), &ns_map)?;
                                ensure_prefix_declared(target_el, pref, uri.as_deref());
                                let qn = match uri.as_deref() {
                                    Some(u) => QName::with_namespace_uri(Some(u), local),
                                    None => QName::new(local),
                                };
                                let attr = target_el
                                    .set_attribute_value(qn, value.as_deref().unwrap_or(""));
                                if let Some(p) = pref {
                                    attr.set_preferred_prefix(Some(p));
                                }
                            }
                            _ => {
                                let scope_el = match node {
                                    XNode::Element(el) => Some(el),
                                    XNode::Text(t) => t.parent(),
                                    XNode::Comment(c) => c.parent().and_then(|p| p.element()),
                                    XNode::ProcessingInstruction(pi) => {
                                        pi.parent().and_then(|p| p.element())
                                    }
                                    _ => find_root_element(doc),
                                };
                                let new_child: ChildOfElement<'d> = match kind {
                                    NewNodeKind::Elem => {
                                        let raw_name = name
                                            .as_deref()
                                            .ok_or_else(|| CliErr::msg("missing element name"))?;
                                        let (pref, uri, local) =
                                            resolve_prefixed_name(raw_name, scope_el, &ns_map)?;
                                        let qn = match uri.as_deref() {
                                            Some(u) => QName::with_namespace_uri(Some(u), local),
                                            None => QName::new(local),
                                        };
                                        let el = doc.create_element(qn);
                                        if let Some(p) = pref {
                                            el.set_preferred_prefix(Some(p));
                                        }
                                        if let Some(v) = value.as_deref()
                                            && !v.is_empty()
                                        {
                                            el.append_child(doc.create_text(v));
                                        }
                                        if let (Some(p), Some(u)) = (pref, uri.as_deref()) {
                                            let already = scope_el
                                                .and_then(|s| s.namespace_uri_for_prefix(p))
                                                == Some(u);
                                            if !already && p != "xml" {
                                                el.register_prefix(p, u);
                                            }
                                        }
                                        el.into()
                                    }
                                    NewNodeKind::Text => {
                                        doc.create_text(value.as_deref().unwrap_or("")).into()
                                    }
                                    NewNodeKind::Comment => {
                                        doc.create_comment(value.as_deref().unwrap_or("")).into()
                                    }
                                    NewNodeKind::Pi => {
                                        let target = name
                                            .as_deref()
                                            .ok_or_else(|| CliErr::msg("missing PI target name"))?;
                                        doc.create_processing_instruction(target, value.as_deref())
                                            .into()
                                    }
                                    NewNodeKind::Attr => unreachable!(),
                                };

                                match pos {
                                    InsertPos::Subnode => match node {
                                        XNode::Element(el) => el.append_child(new_child),
                                        XNode::Root(r) => match new_child {
                                            ChildOfElement::Element(e) => r.append_child(e),
                                            ChildOfElement::Comment(c) => r.append_child(c),
                                            ChildOfElement::ProcessingInstruction(pi) => {
                                                r.append_child(pi)
                                            }
                                            ChildOfElement::Text(_) => {
                                                return Err(CliErr::msg(
                                                    "cannot append text to document root",
                                                ));
                                            }
                                        },
                                        _ => {
                                            return Err(CliErr::msg(
                                                "ed -s target must be an element or root",
                                            ));
                                        }
                                    },
                                    InsertPos::InsertBefore | InsertPos::AppendAfter => {
                                        let anchor =
                                            node_as_child_of_element(node).ok_or_else(|| {
                                                CliErr::msg(
                                                    "ed -i/-a target must be an element/text/comment/PI",
                                                )
                                            })?;
                                        let parent = match node {
                                            XNode::Element(e) => e.parent(),
                                            XNode::Text(t) => t.parent().map(ParentOfChild::Element),
                                            XNode::Comment(c) => c.parent(),
                                            XNode::ProcessingInstruction(pi) => pi.parent(),
                                            _ => None,
                                        }
                                        .ok_or_else(|| {
                                            CliErr::msg("ed -i/-a target has no parent")
                                        })?;
                                        splice_child_relative(
                                            parent,
                                            anchor,
                                            new_child,
                                            matches!(pos, InsertPos::AppendAfter),
                                        )?;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            EditAction::Rename { xpath, new_name } => {
                let val = eval_xpath(xpath, &xctx, doc.root().into())?;
                if let XValue::Nodeset(ns) = val {
                    for node in ns.document_order() {
                        match node {
                            XNode::Element(el) => {
                                let (pref, uri, local) =
                                    resolve_prefixed_name(new_name, Some(el), &ns_map)?;
                                ensure_prefix_declared(el, pref, uri.as_deref());
                                let qn = match uri.as_deref() {
                                    Some(u) => QName::with_namespace_uri(Some(u), local),
                                    None => QName::new(local),
                                };
                                el.set_name(qn);
                                el.set_preferred_prefix(pref);
                            }
                            XNode::Attribute(attr) => {
                                if let Some(parent) = attr.parent() {
                                    let old_val = attr.value().to_string();
                                    let (pref, uri, local) =
                                        resolve_prefixed_name(new_name, Some(parent), &ns_map)?;
                                    ensure_prefix_declared(parent, pref, uri.as_deref());
                                    attr.remove_from_parent();
                                    let qn = match uri.as_deref() {
                                        Some(u) => QName::with_namespace_uri(Some(u), local),
                                        None => QName::new(local),
                                    };
                                    let new_attr = parent.set_attribute_value(qn, &old_val);
                                    new_attr.set_preferred_prefix(pref);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

fn run_xmlstarlet_ed<R: Read, W1: Write, W2: Write>(
    args: &[String],
    stdin: &mut R,
    stdout: &mut W1,
    stderr: &mut W2,
) -> CliResult {
    let norm = normalize_cli_args(args, |tok| match tok {
        "-" => ArgAction::EndOptionsAndPass,
        _ => ArgAction::Pass,
    });

    let mut inplace = false;
    let mut omit_decl = false;
    let mut explicit_ns: Vec<(String, String)> = Vec::new();
    let mut actions: Vec<EditAction> = Vec::new();
    let mut pending: Option<PendingEdit> = None;
    let mut files: Vec<String> = Vec::new();

    let flush_pending =
        |pending: &mut Option<PendingEdit>, actions: &mut Vec<EditAction>| -> Result<(), CliErr> {
            if let Some(p) = pending.take() {
                actions.push(p.into_action()?);
            }
            Ok(())
        };

    let mut parser = lexopt::Parser::from_args(norm.iter());
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                let help = "Usage: xmlstarlet ed [GLOBAL_OPTS] [ACTIONS...] [FILE...]\n\
                    Global options:\n\
                    \x20 -L, --inplace         Edit file(s) in-place\n\
                    \x20 -O, --omit-decl       Omit XML declaration in output\n\
                    \x20 -P, --pf              Preserve whitespace formatting\n\
                    \x20 -N PFX=URI            Bind namespace prefix (repeatable)\n\
                    Actions:\n\
                    \x20 -u, --update XPATH -v VAL | -x XPATH  Update node value\n\
                    \x20 -d, --delete XPATH                    Delete matching nodes\n\
                    \x20 -s, --subnode XPATH -t TYPE -n NAME [-v VAL]  Append child node\n\
                    \x20 -i, --insert XPATH  -t TYPE -n NAME [-v VAL]  Insert sibling before\n\
                    \x20 -a, --append XPATH  -t TYPE -n NAME [-v VAL]  Insert sibling after\n\
                    \x20 -r, --rename XPATH  -v NEW_NAME       Rename element or attribute\n\
                    \x20   TYPE: elem (default), attr, text, comment, pi\n";
                let _ = stdout.write_all(help.as_bytes());
                return Ok(0);
            }
            Short('L') | Long("inplace") => inplace = true,
            Short('O') | Long("omit-decl") => omit_decl = true,
            Short('P') | Long("pf") => {}
            Short('N') => {
                let spec = lexopt_str(&mut parser)?;
                explicit_ns.push(parse_ns_binding(&spec)?);
            }
            Short('u') | Long("update") => {
                flush_pending(&mut pending, &mut actions)?;
                pending = Some(PendingEdit {
                    kind: PendingEditKind::Update,
                    xpath_str: lexopt_str(&mut parser)?,
                    node_type: None,
                    name: None,
                    value: None,
                    expr: None,
                });
            }
            Short('d') | Long("delete") => {
                flush_pending(&mut pending, &mut actions)?;
                pending = Some(PendingEdit {
                    kind: PendingEditKind::Delete,
                    xpath_str: lexopt_str(&mut parser)?,
                    node_type: None,
                    name: None,
                    value: None,
                    expr: None,
                });
            }
            Short('s') | Long("subnode") => {
                flush_pending(&mut pending, &mut actions)?;
                pending = Some(PendingEdit {
                    kind: PendingEditKind::Subnode,
                    xpath_str: lexopt_str(&mut parser)?,
                    node_type: None,
                    name: None,
                    value: None,
                    expr: None,
                });
            }
            Short('i') | Long("insert") => {
                flush_pending(&mut pending, &mut actions)?;
                pending = Some(PendingEdit {
                    kind: PendingEditKind::InsertBefore,
                    xpath_str: lexopt_str(&mut parser)?,
                    node_type: None,
                    name: None,
                    value: None,
                    expr: None,
                });
            }
            Short('a') | Long("append") => {
                flush_pending(&mut pending, &mut actions)?;
                pending = Some(PendingEdit {
                    kind: PendingEditKind::AppendAfter,
                    xpath_str: lexopt_str(&mut parser)?,
                    node_type: None,
                    name: None,
                    value: None,
                    expr: None,
                });
            }
            Short('r') | Long("rename") => {
                flush_pending(&mut pending, &mut actions)?;
                pending = Some(PendingEdit {
                    kind: PendingEditKind::Rename,
                    xpath_str: lexopt_str(&mut parser)?,
                    node_type: None,
                    name: None,
                    value: None,
                    expr: None,
                });
            }
            Short('t') | Long("type") => {
                let p = pending
                    .as_mut()
                    .ok_or_else(|| CliErr::msg("ed -t must follow -s, -i, or -a"))?;
                let raw = lexopt_str(&mut parser)?;
                p.node_type = Some(match raw.as_str() {
                    "elem" | "element" => NewNodeKind::Elem,
                    "attr" | "attribute" => NewNodeKind::Attr,
                    "text" => NewNodeKind::Text,
                    "comment" => NewNodeKind::Comment,
                    "pi" => NewNodeKind::Pi,
                    _ => {
                        return Err(CliErr::msg(format!(
                            "unknown node type '{raw}' (expected elem, attr, text, comment, pi)"
                        )));
                    }
                });
            }
            Short('n') | Long("name") => {
                let p = pending
                    .as_mut()
                    .ok_or_else(|| CliErr::msg("ed -n must follow -s, -i, or -a"))?;
                p.name = Some(lexopt_str(&mut parser)?);
            }
            Short('v') | Long("value") => {
                let p = pending
                    .as_mut()
                    .ok_or_else(|| CliErr::msg("ed -v must follow an edit action"))?;
                p.value = Some(lexopt_str(&mut parser)?);
            }
            Short('x') | Long("expr") => {
                let p = pending
                    .as_mut()
                    .ok_or_else(|| CliErr::msg("ed -x must follow -u"))?;
                p.expr = Some(lexopt_str(&mut parser)?);
            }
            Value(val) => files.push(lexopt_os(val)?),
            other => return Err(other.unexpected().into()),
        }
    }
    flush_pending(&mut pending, &mut actions)?;

    let targets: Vec<String> = if files.is_empty() {
        vec!["-".to_string()]
    } else {
        files
    };

    if inplace && targets.iter().any(|t| t == "-") {
        return Err(CliErr::msg("ed -L/--inplace cannot be used with stdin"));
    }

    let mut stdin_used = false;
    let mut exit_code = 0;

    for target in &targets {
        let (raw, _) = match read_input_bounded(target, stdin, &mut stdin_used) {
            Ok(v) => v,
            Err(e) => {
                let _ = writeln!(stderr, "xmlstarlet ed: {}", e.msg);
                exit_code = 1;
                continue;
            }
        };
        let xml = match decode_xml_bytes(&raw, target) {
            Ok(s) => s,
            Err(e) => {
                let _ = writeln!(stderr, "xmlstarlet ed: {}", e.msg);
                exit_code = 1;
                continue;
            }
        };
        let pkg = match parse_dom(&xml, target) {
            Ok(p) => p,
            Err(e) => {
                let _ = writeln!(stderr, "xmlstarlet ed: {}", e.msg);
                exit_code = 1;
                continue;
            }
        };
        let doc = pkg.as_document();
        if let Err(e) = apply_edit_actions(doc, &actions, &explicit_ns) {
            let _ = writeln!(stderr, "xmlstarlet ed: {}", e.msg);
            exit_code = 1;
            continue;
        }
        let serialized = serialize_document(doc, omit_decl)?;

        if inplace {
            write_file_bytes(target, serialized.as_bytes())?;
        } else {
            let _ = stdout.write_all(serialized.as_bytes());
        }
    }

    Ok(exit_code)
}

// ---------- `xmlstarlet esc` / `unesc` ----------

fn unescape_xml_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after_amp = &rest[amp + 1..];
        if let Some(semi) = after_amp.find(';') {
            let entity = &after_amp[..semi];
            let replacement = match entity {
                "amp" => Some("&".to_string()),
                "lt" => Some("<".to_string()),
                "gt" => Some(">".to_string()),
                "quot" => Some("\"".to_string()),
                "apos" => Some("'".to_string()),
                _ if entity.starts_with('#') => {
                    let digits = &entity[1..];
                    let cp = if let Some(hex) =
                        digits.strip_prefix('x').or_else(|| digits.strip_prefix('X'))
                    {
                        u32::from_str_radix(hex, 16).ok()
                    } else {
                        digits.parse::<u32>().ok()
                    };
                    cp.and_then(char::from_u32).map(|c| c.to_string())
                }
                _ => None,
            };
            if let Some(rep) = replacement {
                out.push_str(&rep);
                rest = &after_amp[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after_amp;
    }
    out.push_str(rest);
    out
}

fn run_xmlstarlet_esc<R: Read, W1: Write>(
    args: &[String],
    stdin: &mut R,
    stdout: &mut W1,
    unescape: bool,
) -> CliResult {
    let mut values: Vec<String> = Vec::new();
    let mut parser = lexopt::Parser::from_args(args.iter());
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                let name = if unescape { "unesc" } else { "esc" };
                let help = format!("Usage: xmlstarlet {name} [STRING]\n");
                let _ = stdout.write_all(help.as_bytes());
                return Ok(0);
            }
            Value(val) => values.push(lexopt_os(val)?),
            other => return Err(other.unexpected().into()),
        }
    }

    let input = if values.is_empty() {
        let mut raw = Vec::new();
        stdin
            .read_to_end(&mut raw)
            .map_err(|e| CliErr::msg(e.to_string()))?;
        String::from_utf8(raw).map_err(|e| CliErr::msg(e.to_string()))?
    } else {
        values.join(" ")
    };

    let mut out = String::with_capacity(input.len());
    if unescape {
        out = unescape_xml_entities(&input);
    } else {
        escape_xml_attr(&input, &mut out);
    }
    if !values.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    let _ = stdout.write_all(out.as_bytes());
    Ok(0)
}

fn argv0_name(raw: &str) -> &str {
    Path::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(raw)
}

fn main() {
    nanocell_init_cwd::init_cwd();
    let all_args: Vec<String> = std::env::args().collect();
    let prog = all_args.first().map(|s| argv0_name(s)).unwrap_or("xmllint");
    let args = if all_args.len() > 1 {
        &all_args[1..]
    } else {
        &[]
    };

    let stdin = io::stdin();
    let stdout = io::stdout();
    let stderr = io::stderr();
    let mut sin = stdin.lock();
    let mut sout = io::BufWriter::new(stdout.lock());
    let mut serr = stderr.lock();

    let res = match prog {
        "xmllint" => run_xmllint(args, &mut sin, &mut sout, &mut serr),
        "xmlstarlet" | "xml" => run_xmlstarlet(args, &mut sin, &mut sout, &mut serr),
        "htmlq" => htmlq::run_htmlq(args, &mut sin, &mut sout)
            .map_err(|e| CliErr { code: e.code, msg: e.msg }),
        "html2md" => html2md::run_html2md(args, &mut sin, &mut sout)
            .map_err(|e| CliErr { code: e.code, msg: e.msg }),
        _ => run_xmllint(args, &mut sin, &mut sout, &mut serr),
    };
    let _ = sout.flush();

    match res {
        Ok(0) => {}
        Ok(code) => process::exit(code),
        Err(e) => {
            let _ = writeln!(serr, "{prog}: {}", e.msg);
            process::exit(e.code);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn run(cmd: &str, args: &[&str], stdin_bytes: &[u8]) -> (i32, String, String) {
        let mut sin = Cursor::new(stdin_bytes);
        let mut sout = Vec::new();
        let mut serr = Vec::new();
        let owned: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
        let res = match cmd {
            "xmllint" => run_xmllint(&owned, &mut sin, &mut sout, &mut serr),
            "xmlstarlet" => run_xmlstarlet(&owned, &mut sin, &mut sout, &mut serr),
            _ => unreachable!(),
        };
        let code = match res {
            Ok(c) => c,
            Err(e) => {
                let _ = writeln!(serr, "{cmd}: {}", e.msg);
                e.code
            }
        };
        (
            code,
            String::from_utf8(sout).unwrap(),
            String::from_utf8(serr).unwrap(),
        )
    }

    const SAMPLE_DOCX_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t xml:space="preserve">Hello </w:t></w:r><w:r><w:t>World &amp; Agents</w:t></w:r></w:p><w:p><w:r><w:t>Second line</w:t></w:r></w:p></w:body></w:document>"#;

    #[test]
    fn xmllint_format_validate_and_xpath() {
        let (c, out, err) = run("xmllint", &["--format", "-"], SAMPLE_DOCX_XML.as_bytes());
        assert_eq!(c, 0, "stderr: {err}");
        assert!(out.contains("  <w:body>\n"));
        assert!(out.contains("<w:t xml:space=\"preserve\">Hello </w:t>"));

        let (c, out, err) = run(
            "xmllint",
            &["--xpath", "//w:t/text()", "-"],
            SAMPLE_DOCX_XML.as_bytes(),
        );
        assert_eq!(c, 0, "stderr: {err}");
        assert_eq!(out, "Hello \nWorld & Agents\nSecond line\n");

        let (c, _, err) = run("xmllint", &["--xpath", "//w:missing", "-"], SAMPLE_DOCX_XML.as_bytes());
        assert_eq!(c, 10);
        assert!(err.contains("XPath set is empty"));
    }

    #[test]
    fn xmlstarlet_sel_ed_el_fo_and_xxe_guard() {
        let (c, out, err) = run("xmlstarlet", &["el", "-u", "-"], SAMPLE_DOCX_XML.as_bytes());
        assert_eq!(c, 0, "stderr: {err}");
        assert!(out.ends_with("w:document/w:body/w:p/w:r/w:t\n"));

        let (c, out, err) = run(
            "xmlstarlet",
            &[
                "ed",
                "-O",
                "-u",
                "//w:p[2]/w:r/w:t",
                "-v",
                "Edited",
                "-s",
                "//w:body",
                "-t",
                "elem",
                "-n",
                "w:p",
                "-v",
                "Added",
            ],
            SAMPLE_DOCX_XML.as_bytes(),
        );
        assert_eq!(c, 0, "stderr: {err}");
        assert!(out.contains("Edited") && out.contains("<w:p>Added</w:p>"));

        // XXE blocked
        let xxe = b"<!DOCTYPE x [<!ENTITY a SYSTEM \"file:///etc/passwd\">]><r>&a;</r>";
        let (c, _, err) = run("xmllint", &["--noout", "-"], xxe);
        assert_eq!(c, 1);
        assert!(err.contains("XXE"));

        // Harmless PUBLIC DTD allowed
        let plist = br#"<?xml version="1.0"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd"><plist><string>ok</string></plist>"#;
        let (c, out, err) = run("xmllint", &["--xpath", "string(//string)", "-"], plist);
        assert_eq!(c, 0, "stderr: {err}");
        assert_eq!(out, "ok\n");
    }
}
