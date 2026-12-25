use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};

use lexopt::prelude::*;

use crate::common::{CliResult, lexopt_os, lexopt_str, read_all_input, write_checked};

pub fn run_column<R: Read, W1: Write, W2: Write>(
    args: &[String],
    stdin: &mut R,
    stdout: &mut W1,
    stderr: &mut W2,
) -> CliResult {
    let mut table_mode = false;
    let mut sep_chars: Option<String> = None;
    let mut out_sep = "  ".to_string();
    let mut files = Vec::new();

    let mut parser = lexopt::Parser::from_args(args.iter());
    while let Some(arg) = parser.next()? {
        match arg {
            Short('t') | Long("table") => table_mode = true,
            Short('s') | Long("separator") => sep_chars = Some(lexopt_str(&mut parser)?),
            Short('o') | Long("output-separator") => out_sep = lexopt_str(&mut parser)?,
            Value(val) => files.push(lexopt_os(val)?),
            other => return Err(other.unexpected().into()),
        }
    }

    if !table_mode {
        let targets: Vec<String> = if files.is_empty() {
            vec!["-".to_string()]
        } else {
            files
        };
        let mut stdin_used = false;
        let mut had_err = false;
        let mut buf = vec![0u8; 64 * 1024];
        for path in &targets {
            if path == "-" {
                if stdin_used {
                    continue;
                }
                stdin_used = true;
                loop {
                    let n = stdin.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    if !write_checked(stdout, &buf[..n])? {
                        return Ok(141);
                    }
                }
                continue;
            }
            let mut file = match File::open(path) {
                Ok(f) => f,
                Err(e) => {
                    let _ = writeln!(stderr, "column: {path}: {e}");
                    had_err = true;
                    continue;
                }
            };
            loop {
                match file.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if !write_checked(stdout, &buf[..n])? {
                            return Ok(141);
                        }
                    }
                    Err(e) => {
                        let _ = writeln!(stderr, "column: {path}: {e}");
                        had_err = true;
                        break;
                    }
                }
            }
        }
        return Ok(if had_err { 1 } else { 0 });
    }

    let targets: Vec<String> = if files.is_empty() {
        vec!["-".to_string()]
    } else {
        files
    };
    let mut stdin_used = false;
    let mut had_err = false;
    let mut combined = String::new();
    for path in &targets {
        match read_all_input(path, stdin, &mut stdin_used) {
            Ok(bytes) => combined.push_str(&String::from_utf8_lossy(&bytes)),
            Err(e) => {
                let _ = writeln!(stderr, "column: {}", e.msg);
                had_err = true;
            }
        }
    }
    if combined.is_empty() {
        return Ok(if had_err { 1 } else { 0 });
    }

    struct SepMatcher {
        ascii: [bool; 128],
        non_ascii: Vec<char>,
    }
    impl SepMatcher {
        fn new(seps: &str) -> Self {
            let mut ascii = [false; 128];
            let mut non_ascii = Vec::new();
            for c in seps.chars() {
                if (c as u32) < 128 {
                    ascii[c as usize] = true;
                } else if !non_ascii.contains(&c) {
                    non_ascii.push(c);
                }
            }
            Self { ascii, non_ascii }
        }
        #[inline]
        fn contains(&self, c: char) -> bool {
            let cp = c as u32;
            if cp < 128 {
                self.ascii[cp as usize]
            } else {
                self.non_ascii.contains(&c)
            }
        }
    }
    let sep_matcher = sep_chars.as_deref().map(SepMatcher::new);

    let mut rows: Vec<Vec<(&str, usize)>> = Vec::new();
    let mut widths: Vec<usize> = Vec::new();
    for line in combined.lines() {
        let mut cols: Vec<(&str, usize)> = Vec::new();
        match &sep_matcher {
            Some(matcher) => {
                for cell in line.split(|c| matcher.contains(c)).filter(|s| !s.is_empty()) {
                    let w = cell.chars().count();
                    let idx = cols.len();
                    if idx == widths.len() {
                        widths.push(w);
                    } else if w > widths[idx] {
                        widths[idx] = w;
                    }
                    cols.push((cell, w));
                }
            }
            None => {
                for cell in line.split_whitespace() {
                    let w = cell.chars().count();
                    let idx = cols.len();
                    if idx == widths.len() {
                        widths.push(w);
                    } else if w > widths[idx] {
                        widths[idx] = w;
                    }
                    cols.push((cell, w));
                }
            }
        }
        if !cols.is_empty() {
            rows.push(cols);
        }
    }

    let mut out = String::with_capacity(32 * 1024);
    for row in &rows {
        for (idx, &(cell, cell_w)) in row.iter().enumerate() {
            out.push_str(cell);
            if idx + 1 < row.len() {
                let pad = widths[idx].saturating_sub(cell_w);
                for _ in 0..pad {
                    out.push(' ');
                }
                out.push_str(&out_sep);
            }
        }
        out.push('\n');
        if out.len() >= 32 * 1024 {
            if !write_checked(stdout, out.as_bytes())? {
                return Ok(if had_err { 1 } else { 0 });
            }
            out.clear();
        }
    }
    if !out.is_empty() {
        let _ = write_checked(stdout, out.as_bytes())?;
    }
    Ok(if had_err { 1 } else { 0 })
}

fn rev_stream<R: BufRead, W: Write>(reader: &mut R, stdout: &mut W) -> Result<bool, std::io::Error> {
    let mut line_buf = Vec::new();
    let mut out = String::with_capacity(32 * 1024);
    loop {
        line_buf.clear();
        let n = reader.read_until(b'\n', &mut line_buf)?;
        if n == 0 {
            break;
        }
        let had_nl = line_buf.ends_with(b"\n");
        let slice = if had_nl {
            &line_buf[..line_buf.len() - 1]
        } else {
            &line_buf[..]
        };
        let text = String::from_utf8_lossy(slice);
        if had_nl {
            let (core, has_cr) = match text.strip_suffix('\r') {
                Some(c) => (c, true),
                None => (text.as_ref(), false),
            };
            out.extend(core.chars().rev());
            if has_cr {
                out.push('\r');
            }
            out.push('\n');
        } else {
            out.extend(text.chars().rev());
        }
        if out.len() >= 32 * 1024 {
            if let Err(e) = stdout.write_all(out.as_bytes()) {
                if e.kind() == std::io::ErrorKind::BrokenPipe {
                    return Ok(false);
                }
                return Err(e);
            }
            out.clear();
        }
    }
    if !out.is_empty()
        && let Err(e) = stdout.write_all(out.as_bytes())
    {
        if e.kind() == std::io::ErrorKind::BrokenPipe {
            return Ok(false);
        }
        return Err(e);
    }
    Ok(true)
}

pub fn run_rev<R: Read, W1: Write, W2: Write>(
    args: &[String],
    stdin: &mut R,
    stdout: &mut W1,
    stderr: &mut W2,
) -> CliResult {
    let mut files = Vec::new();
    let mut parser = lexopt::Parser::from_args(args.iter());
    while let Some(arg) = parser.next()? {
        match arg {
            Value(val) => files.push(lexopt_os(val)?),
            other => return Err(other.unexpected().into()),
        }
    }

    if files.is_empty() {
        let mut br = BufReader::new(stdin);
        return match rev_stream(&mut br, stdout) {
            Ok(true) => Ok(0),
            Ok(false) => Ok(141),
            Err(e) => Err(e.to_string().into()),
        };
    }

    let mut had_err = false;
    let mut stdin_used = false;
    for f in &files {
        if f == "-" {
            if !stdin_used {
                stdin_used = true;
                let mut br = BufReader::new(&mut *stdin);
                match rev_stream(&mut br, stdout) {
                    Ok(true) => {}
                    Ok(false) => return Ok(141),
                    Err(e) => {
                        let _ = writeln!(stderr, "rev: -: {e}");
                        had_err = true;
                    }
                }
            }
            continue;
        }
        let file = match File::open(f) {
            Ok(file) => file,
            Err(e) => {
                let _ = writeln!(stderr, "rev: {f}: {e}");
                had_err = true;
                continue;
            }
        };
        let mut br = BufReader::new(file);
        match rev_stream(&mut br, stdout) {
            Ok(true) => {}
            Ok(false) => return Ok(141),
            Err(e) => {
                let _ = writeln!(stderr, "rev: {f}: {e}");
                had_err = true;
            }
        }
    }
    Ok(if had_err { 1 } else { 0 })
}
