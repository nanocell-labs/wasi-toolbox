use std::io::{Read, Write};
use std::time::{Duration, UNIX_EPOCH};

use lexopt::prelude::*;
use ulid::{Generator as UlidGenerator, Ulid};
use uuid::{ContextV7, Timestamp, Uuid};

use crate::common::{CliErr, CliResult, lexopt_os, lexopt_str, read_all_input, write_checked};

/// Format Unix epoch milliseconds as RFC 3339 / ISO-8601 UTC string (`YYYY-MM-DDTHH:MM:SS.mmmZ`).
fn format_epoch_ms_utc(ms: u64) -> String {
    let secs = (ms / 1000) as i64;
    let millis = ms % 1000;
    let days = secs.div_euclid(86_400);
    let sec_of_day = secs.rem_euclid(86_400);
    let hour = sec_of_day / 3600;
    let min = (sec_of_day % 3600) / 60;
    let sec = sec_of_day % 60;

    // Howard Hinnant's civil_from_days algorithm (proleptic Gregorian calendar).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };

    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}.{millis:03}Z")
}

fn read_value_or_stdin<R: Read>(raw: &str, stdin: &mut R) -> Result<String, CliErr> {
    if raw == "-" {
        let mut stdin_used = false;
        let bytes = read_all_input("-", stdin, &mut stdin_used)?;
        let s = String::from_utf8(bytes).map_err(|_| CliErr::msg("invalid UTF-8 input"))?;
        Ok(s.trim().to_string())
    } else {
        Ok(raw.trim().to_string())
    }
}

// ==================== `uuidgen` ====================

#[derive(Clone, Copy, PartialEq, Eq)]
enum UuidMode {
    V4,
    V7,
    V5,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UuidFormat {
    Hyphenated,
    Simple,
    Urn,
    Braced,
}

fn resolve_namespace(raw: &str) -> Result<Uuid, CliErr> {
    match raw.to_ascii_lowercase().as_str() {
        "@dns" | "dns" => Ok(Uuid::NAMESPACE_DNS),
        "@url" | "url" => Ok(Uuid::NAMESPACE_URL),
        "@oid" | "oid" => Ok(Uuid::NAMESPACE_OID),
        "@x500" | "x500" => Ok(Uuid::NAMESPACE_X500),
        other => Uuid::parse_str(other)
            .map_err(|e| CliErr::msg(format!("invalid namespace '{raw}': {e}"))),
    }
}

fn format_uuid(u: &Uuid, fmt: UuidFormat, upper: bool) -> String {
    let s = match fmt {
        UuidFormat::Hyphenated => u.hyphenated().to_string(),
        UuidFormat::Simple => u.simple().to_string(),
        UuidFormat::Urn => u.urn().to_string(),
        UuidFormat::Braced => u.braced().to_string(),
    };
    if upper {
        if fmt == UuidFormat::Urn {
            format!("urn:uuid:{}", u.hyphenated().to_string().to_ascii_uppercase())
        } else {
            s.to_ascii_uppercase()
        }
    } else {
        s
    }
}

pub fn run_uuidgen<R: Read, W: Write>(args: &[String], stdin: &mut R, stdout: &mut W) -> CliResult {
    let mut mode = UuidMode::V4;
    let mut fmt = UuidFormat::Hyphenated;
    let mut upper = false;
    let mut count: usize = 1;
    let mut namespace: Option<String> = None;
    let mut name: Option<String> = None;
    let mut parse_target: Option<String> = None;
    let mut validate_target: Option<String> = None;

    let mut parser = lexopt::Parser::from_args(args.iter());
    while let Some(arg) = parser.next()? {
        match arg {
            Short('r') | Long("random") | Short('4') | Long("v4") => mode = UuidMode::V4,
            Short('t') | Long("time") | Short('7') | Long("v7") => mode = UuidMode::V7,
            Short('s') | Long("sha1") | Short('5') | Long("v5") => mode = UuidMode::V5,
            Short('N') | Long("name") => name = Some(lexopt_str(&mut parser)?),
            Long("namespace") => namespace = Some(lexopt_str(&mut parser)?),
            Short('n') | Long("count") => {
                let raw = lexopt_str(&mut parser)?;
                count = raw
                    .parse()
                    .map_err(|_| CliErr::msg(format!("invalid count '{raw}'")))?;
            }
            Short('U') | Long("upper") => upper = true,
            Long("simple") | Long("no-hyphens") => fmt = UuidFormat::Simple,
            Long("urn") => fmt = UuidFormat::Urn,
            Long("braced") => fmt = UuidFormat::Braced,
            Short('p') | Long("parse") | Long("inspect") => {
                parse_target = Some(lexopt_str(&mut parser)?);
            }
            Long("validate") => validate_target = Some(lexopt_str(&mut parser)?),
            Short('h') | Long("help") => {
                let help = "Usage: uuidgen [OPTIONS]\n\n\
Generate, validate, or inspect RFC 9562 UUIDs.\n\n\
Options:\n\
  -r, --random, -4, --v4      Generate random UUID v4 (default)\n\
  -t, --time, -7, --v7        Generate time-ordered UUID v7\n\
  -s, --sha1, -5, --v5        Generate SHA-1 name-based UUID v5 (needs --namespace and --name)\n\
      --namespace <NS>        Namespace for v5: dns, url, oid, x500, or UUID\n\
  -N, --name <NAME>           Name string for v5\n\
  -n, --count <COUNT>         Number of UUIDs to generate (default: 1)\n\
  -U, --upper                 Uppercase hex output\n\
      --simple, --no-hyphens  Output 32-character hex without hyphens\n\
      --urn                   Output as urn:uuid:...\n\
      --braced                Output as {xxxxxxxx-...}\n\
  -p, --parse <UUID|->        Inspect a UUID (version, variant, v7 timestamp)\n\
      --validate <UUID|->     Validate a UUID (exit 0 if valid, 1 otherwise)\n\
  -V, --version               Print version\n\
  -h, --help                  Show this help\n";
                let _ = write_checked(stdout, help.as_bytes())?;
                return Ok(0);
            }
            Short('V') | Long("version") => {
                let _ = write_checked(stdout, b"uuidgen (nanocell-utils) 0.3.0\n")?;
                return Ok(0);
            }
            Value(val) => {
                return Err(CliErr::msg(format!(
                    "unexpected argument '{}'",
                    lexopt_os(val)?
                )));
            }
            other => return Err(other.unexpected().into()),
        }
    }

    if let Some(raw) = validate_target {
        let s = read_value_or_stdin(&raw, stdin)?;
        return Ok(if Uuid::parse_str(&s).is_ok() { 0 } else { 1 });
    }

    if let Some(raw) = parse_target {
        let s = read_value_or_stdin(&raw, stdin)?;
        let u = Uuid::parse_str(&s).map_err(|e| CliErr::msg(format!("invalid UUID '{s}': {e}")))?;
        let mut out = format!(
            "uuid: {}\nversion: {:?}\nvariant: {:?}\nsimple: {}\nurn: {}\n",
            u.hyphenated(),
            u.get_version_num(),
            u.get_variant(),
            u.simple(),
            u.urn(),
        );
        if let Some(ts) = u.get_timestamp() {
            let (secs, nanos) = ts.to_unix();
            let ms = secs.saturating_mul(1000).saturating_add(u64::from(nanos / 1_000_000));
            out.push_str(&format!(
                "timestamp_ms: {ms}\ntimestamp_utc: {}\n",
                format_epoch_ms_utc(ms)
            ));
        }
        let _ = write_checked(stdout, out.as_bytes())?;
        return Ok(0);
    }

    if mode == UuidMode::V5 {
        let ns_str = namespace
            .as_deref()
            .ok_or_else(|| CliErr::msg("--namespace is required for UUID v5"))?;
        let name_str = name
            .as_deref()
            .ok_or_else(|| CliErr::msg("--name is required for UUID v5"))?;
        let ns = resolve_namespace(ns_str)?;
        let u = Uuid::new_v5(&ns, name_str.as_bytes());
        let line = format!("{}\n", format_uuid(&u, fmt, upper));
        let _ = write_checked(stdout, line.as_bytes())?;
        return Ok(0);
    }

    let v7_ctx = ContextV7::new();
    for _ in 0..count {
        let u = match mode {
            UuidMode::V4 => Uuid::new_v4(),
            UuidMode::V7 => Uuid::new_v7(Timestamp::now(&v7_ctx)),
            UuidMode::V5 => unreachable!(),
        };
        let line = format!("{}\n", format_uuid(&u, fmt, upper));
        if !write_checked(stdout, line.as_bytes())? {
            return Ok(141);
        }
    }

    Ok(0)
}

// ==================== `ulid` ====================

pub fn run_ulid<R: Read, W: Write>(args: &[String], stdin: &mut R, stdout: &mut W) -> CliResult {
    let mut count: usize = 1;
    let mut lower = false;
    let mut timestamp_ms: Option<u64> = None;
    let mut parse_target: Option<String> = None;
    let mut validate_target: Option<String> = None;
    let mut to_uuid_target: Option<String> = None;
    let mut from_uuid_target: Option<String> = None;

    let mut parser = lexopt::Parser::from_args(args.iter());
    while let Some(arg) = parser.next()? {
        match arg {
            Short('n') | Long("count") => {
                let raw = lexopt_str(&mut parser)?;
                count = raw
                    .parse()
                    .map_err(|_| CliErr::msg(format!("invalid count '{raw}'")))?;
            }
            Short('l') | Long("lower") => lower = true,
            Short('t') | Long("timestamp") => {
                let raw = lexopt_str(&mut parser)?;
                timestamp_ms = Some(
                    raw.parse()
                        .map_err(|_| CliErr::msg(format!("invalid timestamp ms '{raw}'")))?,
                );
            }
            Short('p') | Long("parse") | Long("inspect") => {
                parse_target = Some(lexopt_str(&mut parser)?);
            }
            Long("validate") => validate_target = Some(lexopt_str(&mut parser)?),
            Long("to-uuid") => to_uuid_target = Some(lexopt_str(&mut parser)?),
            Long("from-uuid") => from_uuid_target = Some(lexopt_str(&mut parser)?),
            Short('h') | Long("help") => {
                let help = "Usage: ulid [OPTIONS]\n\n\
Generate, validate, inspect, or convert ULIDs (Crockford Base32).\n\n\
Options:\n\
  -n, --count <COUNT>        Generate COUNT monotonic ULIDs (default: 1)\n\
  -t, --timestamp <MS>       Use explicit Unix timestamp in milliseconds\n\
  -l, --lower                Lowercase output\n\
  -p, --parse <ULID|->       Inspect ULID (timestamp, UTC time, randomness, UUID)\n\
      --validate <ULID|->    Validate a ULID (exit 0 if valid, 1 otherwise)\n\
      --to-uuid <ULID|->     Convert ULID to canonical UUID\n\
      --from-uuid <UUID|->   Convert UUID to ULID\n\
  -V, --version              Print version\n\
  -h, --help                 Show this help\n";
                let _ = write_checked(stdout, help.as_bytes())?;
                return Ok(0);
            }
            Short('V') | Long("version") => {
                let _ = write_checked(stdout, b"ulid (nanocell-utils) 0.3.0\n")?;
                return Ok(0);
            }
            Value(val) => {
                return Err(CliErr::msg(format!(
                    "unexpected argument '{}'",
                    lexopt_os(val)?
                )));
            }
            other => return Err(other.unexpected().into()),
        }
    }

    if let Some(raw) = validate_target {
        let s = read_value_or_stdin(&raw, stdin)?;
        return Ok(if Ulid::from_string(&s).is_ok() { 0 } else { 1 });
    }

    if let Some(raw) = to_uuid_target {
        let s = read_value_or_stdin(&raw, stdin)?;
        let id = Ulid::from_string(&s).map_err(|e| CliErr::msg(format!("invalid ULID '{s}': {e}")))?;
        let u = Uuid::from(id);
        let line = format!("{}\n", u.hyphenated());
        let _ = write_checked(stdout, line.as_bytes())?;
        return Ok(0);
    }

    if let Some(raw) = from_uuid_target {
        let s = read_value_or_stdin(&raw, stdin)?;
        let u = Uuid::parse_str(&s).map_err(|e| CliErr::msg(format!("invalid UUID '{s}': {e}")))?;
        let id = Ulid::from(u);
        let text = if lower {
            id.to_string().to_ascii_lowercase()
        } else {
            id.to_string()
        };
        let line = format!("{text}\n");
        let _ = write_checked(stdout, line.as_bytes())?;
        return Ok(0);
    }

    if let Some(raw) = parse_target {
        let s = read_value_or_stdin(&raw, stdin)?;
        let id = Ulid::from_string(&s).map_err(|e| CliErr::msg(format!("invalid ULID '{s}': {e}")))?;
        let ms = id.timestamp_ms();
        let u = Uuid::from(id);
        let out = format!(
            "ulid: {id}\ntimestamp_ms: {ms}\ntimestamp_utc: {}\nrandom: {:020x}\nuuid: {}\n",
            format_epoch_ms_utc(ms),
            id.random(),
            u.hyphenated(),
        );
        let _ = write_checked(stdout, out.as_bytes())?;
        return Ok(0);
    }

    let mut generator = UlidGenerator::new();
    for _ in 0..count {
        let res = match timestamp_ms {
            Some(ms) => generator.generate_from_datetime(UNIX_EPOCH + Duration::from_millis(ms)),
            None => generator.generate(),
        };
        let id = match res {
            Ok(id) => id,
            Err(overflow) => overflow.commit_overflow_increment(),
        };
        let text = if lower {
            id.to_string().to_ascii_lowercase()
        } else {
            id.to_string()
        };
        let line = format!("{text}\n");
        if !write_checked(stdout, line.as_bytes())? {
            return Ok(141);
        }
    }

    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn run_uuid(args: &[&str], input: &str) -> (i32, String) {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let mut sin = Cursor::new(input.as_bytes());
        let mut sout = Vec::new();
        let code = run_uuidgen(&args, &mut sin, &mut sout).unwrap();
        (code, String::from_utf8(sout).unwrap())
    }

    fn run_ulid_cmd(args: &[&str], input: &str) -> (i32, String) {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let mut sin = Cursor::new(input.as_bytes());
        let mut sout = Vec::new();
        let code = run_ulid(&args, &mut sin, &mut sout).unwrap();
        (code, String::from_utf8(sout).unwrap())
    }

    #[test]
    fn uuidgen_v4_v7_v5_and_parse() {
        let (code, v4) = run_uuid(&["-n", "2"], "");
        assert_eq!(code, 0);
        let lines: Vec<&str> = v4.lines().collect();
        assert_eq!(lines.len(), 2);
        assert_ne!(lines[0], lines[1]);
        assert_eq!(Uuid::parse_str(lines[0]).unwrap().get_version_num(), 4);

        let (code, v7) = run_uuid(&["-7", "-n", "3"], "");
        assert_eq!(code, 0);
        let v7_lines: Vec<&str> = v7.lines().collect();
        assert_eq!(v7_lines.len(), 3);
        assert!(v7_lines[0] < v7_lines[1] && v7_lines[1] < v7_lines[2]);

        let (code, parsed) = run_uuid(&["--parse", v7_lines[0]], "");
        assert_eq!(code, 0);
        assert!(parsed.contains("version: 7"));
        assert!(parsed.contains("timestamp_utc:"));

        // RFC 9562 deterministic UUID v5 for DNS + "www.example.com"
        let (code, v5) = run_uuid(&["-5", "--namespace", "dns", "--name", "www.example.com"], "");
        assert_eq!(code, 0);
        assert_eq!(v5.trim(), "2ed6657d-e927-568b-95e1-2665a8aea6a2");

        let (valid_code, _) = run_uuid(&["--validate", "2ed6657d-e927-568b-95e1-2665a8aea6a2"], "");
        assert_eq!(valid_code, 0);
        let (invalid_code, _) = run_uuid(&["--validate", "not-a-uuid"], "");
        assert_eq!(invalid_code, 1);
    }

    #[test]
    fn ulid_monotonic_and_uuid_roundtrip() {
        let (code, out) = run_ulid_cmd(&["-t", "1700000000000", "-n", "5"], "");
        assert_eq!(code, 0);
        let ids: Vec<&str> = out.lines().collect();
        assert_eq!(ids.len(), 5);
        for w in ids.windows(2) {
            assert!(w[0] < w[1], "{} should be < {}", w[0], w[1]);
        }

        let (code, parsed) = run_ulid_cmd(&["--parse", ids[0]], "");
        assert_eq!(code, 0);
        assert!(parsed.contains("timestamp_ms: 1700000000000"));
        assert!(parsed.contains("timestamp_utc: 2023-11-14T22:13:20.000Z"));

        let (code, as_uuid) = run_ulid_cmd(&["--to-uuid", ids[0]], "");
        assert_eq!(code, 0);
        let (code, back) = run_ulid_cmd(&["--from-uuid", as_uuid.trim()], "");
        assert_eq!(code, 0);
        assert_eq!(back.trim(), ids[0]);
    }
}
