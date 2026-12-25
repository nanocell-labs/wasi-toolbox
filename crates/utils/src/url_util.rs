use std::io::{Read, Write};

use form_urlencoded::byte_serialize;
use lexopt::prelude::*;
use percent_encoding::{AsciiSet, CONTROLS, NON_ALPHANUMERIC, percent_decode, percent_encode};

use crate::common::{CliErr, CliResult, lexopt_os, read_all_input, write_checked};

/// RFC 3986 unreserved characters: ALPHA / DIGIT / "-" / "." / "_" / "~"
const RFC3986_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

/// RFC 3986 unreserved + `/` for encoding URL paths while keeping path separators intact.
const RFC3986_PATH_SET: &AsciiSet = &RFC3986_SET.remove(b'/');

/// Encode every single byte (0x00..=0xFF).
const ALL_BYTES_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'!')
    .add(b'"')
    .add(b'#')
    .add(b'$')
    .add(b'%')
    .add(b'&')
    .add(b'\'')
    .add(b'(')
    .add(b')')
    .add(b'*')
    .add(b'+')
    .add(b',')
    .add(b'-')
    .add(b'.')
    .add(b'/')
    .add(b'0')
    .add(b'1')
    .add(b'2')
    .add(b'3')
    .add(b'4')
    .add(b'5')
    .add(b'6')
    .add(b'7')
    .add(b'8')
    .add(b'9')
    .add(b':')
    .add(b';')
    .add(b'<')
    .add(b'=')
    .add(b'>')
    .add(b'?')
    .add(b'@')
    .add(b'A')
    .add(b'B')
    .add(b'C')
    .add(b'D')
    .add(b'E')
    .add(b'F')
    .add(b'G')
    .add(b'H')
    .add(b'I')
    .add(b'J')
    .add(b'K')
    .add(b'L')
    .add(b'M')
    .add(b'N')
    .add(b'O')
    .add(b'P')
    .add(b'Q')
    .add(b'R')
    .add(b'S')
    .add(b'T')
    .add(b'U')
    .add(b'V')
    .add(b'W')
    .add(b'X')
    .add(b'Y')
    .add(b'Z')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'_')
    .add(b'`')
    .add(b'a')
    .add(b'b')
    .add(b'c')
    .add(b'd')
    .add(b'e')
    .add(b'f')
    .add(b'g')
    .add(b'h')
    .add(b'i')
    .add(b'j')
    .add(b'k')
    .add(b'l')
    .add(b'm')
    .add(b'n')
    .add(b'o')
    .add(b'p')
    .add(b'q')
    .add(b'r')
    .add(b's')
    .add(b't')
    .add(b'u')
    .add(b'v')
    .add(b'w')
    .add(b'x')
    .add(b'y')
    .add(b'z')
    .add(b'{')
    .add(b'|')
    .add(b'}')
    .add(b'~');

#[derive(Clone, Copy, PartialEq, Eq)]
enum EncodeMode {
    Rfc3986,
    Form,
    Path,
    All,
}

fn encode_chunk(bytes: &[u8], mode: EncodeMode) -> String {
    match mode {
        EncodeMode::Rfc3986 => percent_encode(bytes, RFC3986_SET).to_string(),
        EncodeMode::Path => percent_encode(bytes, RFC3986_PATH_SET).to_string(),
        EncodeMode::All => percent_encode(bytes, ALL_BYTES_SET).to_string(),
        EncodeMode::Form => byte_serialize(bytes).collect(),
    }
}

pub fn run_urlencode<R: Read, W: Write>(
    args: &[String],
    stdin: &mut R,
    stdout: &mut W,
) -> CliResult {
    let mut mode = EncodeMode::Rfc3986;
    let mut lines_mode = false;
    let mut no_newline = false;
    let mut raw_stdin = false;
    let mut positionals: Vec<String> = Vec::new();

    let mut parser = lexopt::Parser::from_args(args.iter());
    while let Some(arg) = parser.next()? {
        match arg {
            Short('p') | Long("plus") | Long("form") => mode = EncodeMode::Form,
            Long("path") => mode = EncodeMode::Path,
            Short('a') | Long("all") => mode = EncodeMode::All,
            Short('l') | Long("lines") => lines_mode = true,
            Short('n') | Long("no-newline") => no_newline = true,
            Long("raw") => raw_stdin = true,
            Short('h') | Long("help") => {
                let help = "Usage: urlencode [OPTIONS] [STRING...]\n\n\
Percent-encode strings or stdin according to RFC 3986.\n\n\
Options:\n\
  -p, --plus, --form  Encode spaces as '+' (application/x-www-form-urlencoded)\n\
      --path          Keep '/' characters unencoded\n\
  -a, --all           Percent-encode every byte\n\
  -l, --lines         Encode input line by line, preserving newlines\n\
  -n, --no-newline    Do not print trailing newline\n\
      --raw           Do not strip a single trailing newline from stdin\n\
  -V, --version       Print version\n\
  -h, --help          Show this help\n";
                let _ = write_checked(stdout, help.as_bytes())?;
                return Ok(0);
            }
            Short('V') | Long("version") => {
                let _ = write_checked(stdout, b"urlencode (nanocell-utils) 0.3.0\n")?;
                return Ok(0);
            }
            Value(val) => positionals.push(lexopt_os(val)?),
            other => return Err(other.unexpected().into()),
        }
    }

    if !positionals.is_empty() {
        let joined = positionals.join(" ");
        let encoded = encode_chunk(joined.as_bytes(), mode);
        if !write_checked(stdout, encoded.as_bytes())? {
            return Ok(141);
        }
        if !no_newline && !write_checked(stdout, b"\n")? {
            return Ok(141);
        }
        return Ok(0);
    }

    let mut stdin_used = false;
    let data = read_all_input("-", stdin, &mut stdin_used)?;

    if lines_mode {
        for piece in data.split_inclusive(|&b| b == b'\n') {
            let (body, had_nl) = match piece.strip_suffix(b"\n") {
                Some(b) => (b, true),
                None => (piece, false),
            };
            let encoded = encode_chunk(body, mode);
            if !write_checked(stdout, encoded.as_bytes())? {
                return Ok(141);
            }
            if had_nl && !write_checked(stdout, b"\n")? {
                return Ok(141);
            }
        }
        return Ok(0);
    }

    let (slice, had_trailing_nl) = if !raw_stdin {
        match data.strip_suffix(b"\n") {
            Some(stripped) => (stripped, true),
            None => (data.as_slice(), false),
        }
    } else {
        (data.as_slice(), false)
    };

    let encoded = encode_chunk(slice, mode);
    if !write_checked(stdout, encoded.as_bytes())? {
        return Ok(141);
    }
    if had_trailing_nl && !no_newline && !write_checked(stdout, b"\n")? {
        return Ok(141);
    }
    Ok(0)
}

fn validate_percent_escapes(bytes: &[u8]) -> Result<(), CliErr> {
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len()
                || !bytes[i + 1].is_ascii_hexdigit()
                || !bytes[i + 2].is_ascii_hexdigit()
            {
                return Err(CliErr::msg(format!(
                    "invalid percent-encoding sequence at byte offset {i}"
                )));
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    Ok(())
}

fn decode_chunk(bytes: &[u8], plus_as_space: bool, strict: bool) -> Result<Vec<u8>, CliErr> {
    if strict {
        validate_percent_escapes(bytes)?;
    }
    if plus_as_space {
        let replaced: Vec<u8> = bytes
            .iter()
            .map(|&b| if b == b'+' { b' ' } else { b })
            .collect();
        Ok(percent_decode(&replaced).collect())
    } else {
        Ok(percent_decode(bytes).collect())
    }
}

pub fn run_urldecode<R: Read, W: Write>(
    args: &[String],
    stdin: &mut R,
    stdout: &mut W,
) -> CliResult {
    let mut plus_as_space = false;
    let mut strict = false;
    let mut lines_mode = false;
    let mut no_newline = false;
    let mut positionals: Vec<String> = Vec::new();

    let mut parser = lexopt::Parser::from_args(args.iter());
    while let Some(arg) = parser.next()? {
        match arg {
            Short('p') | Long("plus") | Long("form") => plus_as_space = true,
            Long("strict") => strict = true,
            Short('l') | Long("lines") => lines_mode = true,
            Short('n') | Long("no-newline") => no_newline = true,
            Short('h') | Long("help") => {
                let help = "Usage: urldecode [OPTIONS] [STRING...]\n\n\
Decode percent-encoded strings or stdin.\n\n\
Options:\n\
  -p, --plus, --form  Also decode '+' as space (application/x-www-form-urlencoded)\n\
      --strict        Fail on malformed %XX escape sequences\n\
  -l, --lines         Decode input line by line\n\
  -n, --no-newline    Do not print trailing newline (for positional arguments)\n\
  -V, --version       Print version\n\
  -h, --help          Show this help\n";
                let _ = write_checked(stdout, help.as_bytes())?;
                return Ok(0);
            }
            Short('V') | Long("version") => {
                let _ = write_checked(stdout, b"urldecode (nanocell-utils) 0.3.0\n")?;
                return Ok(0);
            }
            Value(val) => positionals.push(lexopt_os(val)?),
            other => return Err(other.unexpected().into()),
        }
    }

    if !positionals.is_empty() {
        let joined = positionals.join(" ");
        let decoded = decode_chunk(joined.as_bytes(), plus_as_space, strict)?;
        if !write_checked(stdout, &decoded)? {
            return Ok(141);
        }
        if !no_newline && !write_checked(stdout, b"\n")? {
            return Ok(141);
        }
        return Ok(0);
    }

    let mut stdin_used = false;
    let data = read_all_input("-", stdin, &mut stdin_used)?;

    if lines_mode {
        for piece in data.split_inclusive(|&b| b == b'\n') {
            let (body, had_nl) = match piece.strip_suffix(b"\n") {
                Some(b) => (b, true),
                None => (piece, false),
            };
            let decoded = decode_chunk(body, plus_as_space, strict)?;
            if !write_checked(stdout, &decoded)? {
                return Ok(141);
            }
            if had_nl && !write_checked(stdout, b"\n")? {
                return Ok(141);
            }
        }
        return Ok(0);
    }

    let decoded = decode_chunk(&data, plus_as_space, strict)?;
    if !write_checked(stdout, &decoded)? {
        return Ok(141);
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn run_enc(args: &[&str], input: &str) -> String {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let mut sin = Cursor::new(input.as_bytes());
        let mut sout = Vec::new();
        assert_eq!(run_urlencode(&args, &mut sin, &mut sout).unwrap(), 0);
        String::from_utf8(sout).unwrap()
    }

    fn run_dec(args: &[&str], input: &str) -> Result<String, CliErr> {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let mut sin = Cursor::new(input.as_bytes());
        let mut sout = Vec::new();
        run_urldecode(&args, &mut sin, &mut sout)?;
        Ok(String::from_utf8(sout).unwrap())
    }

    #[test]
    fn urlencode_and_urldecode_roundtrip() {
        let enc = run_enc(&["hello world/测试?a=1&b=2"], "");
        assert_eq!(enc, "hello%20world%2F%E6%B5%8B%E8%AF%95%3Fa%3D1%26b%3D2\n");

        let dec = run_dec(&[enc.trim()], "").unwrap();
        assert_eq!(dec, "hello world/测试?a=1&b=2\n");

        let form = run_enc(&["--form", "hello world+1"], "");
        assert_eq!(form, "hello+world%2B1\n");
        let dec_form = run_dec(&["--form", form.trim()], "").unwrap();
        assert_eq!(dec_form, "hello world+1\n");

        let path = run_enc(&["--path", "-n", "/api/v1/my file.txt"], "");
        assert_eq!(path, "/api/v1/my%20file.txt");

        let all = run_enc(&["-a", "-n", "Az"], "");
        assert_eq!(all, "%41%7A");
    }

    #[test]
    fn stdin_lines_and_strict_decode() {
        let enc_pipe = run_enc(&[], "hello world\n");
        assert_eq!(enc_pipe, "hello%20world\n");

        let enc_lines = run_enc(&["-l"], "a b\nc d\n");
        assert_eq!(enc_lines, "a%20b\nc%20d\n");

        let dec_lines = run_dec(&["-l"], "a%20b\nc%20d\n").unwrap();
        assert_eq!(dec_lines, "a b\nc d\n");

        assert!(run_dec(&["--strict", "bad%2G"], "").is_err());
        assert_eq!(run_dec(&["bad%2G"], "").unwrap(), "bad%2G\n");
    }
}
