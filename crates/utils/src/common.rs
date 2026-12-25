use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;

use encoding_rs::Encoding;

#[derive(Debug)]
pub struct CliErr {
    pub code: i32,
    pub msg: String,
    pub raw: bool,
}

impl CliErr {
    pub fn msg(msg: impl Into<String>) -> Self {
        Self {
            code: 1,
            msg: msg.into(),
            raw: false,
        }
    }

    pub fn code(code: i32, msg: impl Into<String>) -> Self {
        Self {
            code,
            msg: msg.into(),
            raw: false,
        }
    }

    pub fn raw(code: i32, msg: impl Into<String>) -> Self {
        Self {
            code,
            msg: msg.into(),
            raw: true,
        }
    }

    pub fn with_code(mut self, code: i32) -> Self {
        self.code = code;
        self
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

pub enum ArgAction {
    Pass,
    Replace(String, bool),
}

pub fn normalize_cli_args(
    args: &[String],
    mut classify: impl FnMut(&str) -> ArgAction,
) -> Vec<String> {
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
        }
    }
    out
}

pub fn resolve_encoding(name: &str) -> Option<&'static Encoding> {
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

pub fn read_all_input<R: Read>(
    path: &str,
    stdin: &mut R,
    stdin_used: &mut bool,
) -> Result<Vec<u8>, CliErr> {
    if path == "-" {
        if *stdin_used {
            return Ok(Vec::new());
        }
        *stdin_used = true;
        let mut buf = Vec::new();
        stdin
            .read_to_end(&mut buf)
            .map_err(|e| CliErr::msg(format!("-: {e}")))?;
        return Ok(buf);
    }
    fs::read(path).map_err(|e| CliErr::msg(format!("{path}: {e}")))
}

pub fn write_file_bytes(path: &str, data: &[u8], create_parents: bool) -> Result<(), CliErr> {
    if create_parents
        && let Some(parent) = Path::new(path).parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = fs::create_dir_all(parent);
    }
    fs::write(path, data).map_err(|e| CliErr::msg(format!("{path}: {e}")))
}

/// Write to `out`, returning `Ok(false)` on `BrokenPipe` (for clean early exit under `| head`).
pub fn write_checked<W: Write>(out: &mut W, bytes: &[u8]) -> Result<bool, CliErr> {
    match out.write_all(bytes) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(false),
        Err(e) => Err(CliErr::msg(e.to_string())),
    }
}
