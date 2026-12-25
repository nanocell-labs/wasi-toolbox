use std::cmp::Ordering;
use std::io::{Read, Write};

use lexopt::prelude::*;
use semver::{BuildMetadata, Prerelease, Version, VersionReq};

use crate::common::{CliErr, CliResult, lexopt_os, lexopt_str, read_all_input, write_checked};

fn parse_version(raw: &str, strict: bool) -> Result<Version, CliErr> {
    let trimmed = raw.trim();
    let cleaned = if strict {
        trimmed
    } else {
        trimmed
            .strip_prefix('v')
            .or_else(|| trimmed.strip_prefix('V'))
            .or_else(|| trimmed.strip_prefix('='))
            .unwrap_or(trimmed)
    };
    Version::parse(cleaned).map_err(|e| CliErr::msg(format!("invalid semver '{raw}': {e}")))
}

/// Evaluate a range expression supporting Cargo/npm syntax:
/// - `||` OR branches
/// - space- or comma-separated AND comparators
/// - hyphen ranges `A - B` (converted to `>=A, <=B`)
/// - standard `^`, `~`, `>=`, `<=`, `>`, `<`, `=`, `*` via `semver::VersionReq`.
fn matches_range(ver: &Version, range: &str) -> Result<bool, CliErr> {
    for branch in range.split("||") {
        let branch = branch.trim();
        if branch.is_empty() || branch == "*" {
            return Ok(true);
        }
        let req_str = if let Some((lo, hi)) = branch.split_once(" - ") {
            let lo = lo.trim().trim_start_matches(['v', 'V']);
            let hi = hi.trim().trim_start_matches(['v', 'V']);
            format!(">={lo}, <={hi}")
        } else {
            // Normalize space-separated comparators (`>=1.0.0 <2.0.0`) into comma-separated
            // syntax expected by `semver::VersionReq`.
            let tokens: Vec<String> = branch
                .split(',')
                .flat_map(|part| {
                    let mut out = Vec::new();
                    let mut iter = part.split_whitespace().peekable();
                    while let Some(tok) = iter.next() {
                        if matches!(tok, ">" | "<" | ">=" | "<=" | "=" | "^" | "~")
                            && let Some(next) = iter.next()
                        {
                            out.push(format!("{tok}{}", next.trim_start_matches(['v', 'V'])));
                        } else {
                            let stripped = tok
                                .strip_prefix('v')
                                .or_else(|| tok.strip_prefix('V'))
                                .unwrap_or(tok);
                            out.push(stripped.to_string());
                        }
                    }
                    out
                })
                .collect();
            tokens.join(", ")
        };

        let req = VersionReq::parse(&req_str)
            .map_err(|e| CliErr::msg(format!("invalid semver range '{range}': {e}")))?;
        if req.matches(ver) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn next_prerelease(current: &Prerelease, preid: Option<&str>) -> Result<Prerelease, CliErr> {
    if current.is_empty() {
        let s = match preid {
            Some(id) if !id.is_empty() => format!("{id}.0"),
            _ => "0".to_string(),
        };
        return Prerelease::new(&s).map_err(|e| CliErr::msg(format!("invalid prerelease '{s}': {e}")));
    }

    let mut parts: Vec<String> = current.as_str().split('.').map(ToString::to_string).collect();
    if let Some(id) = preid
        && !id.is_empty()
        && parts.first().map(String::as_str) != Some(id)
    {
        let s = format!("{id}.0");
        return Prerelease::new(&s).map_err(|e| CliErr::msg(format!("invalid prerelease '{s}': {e}")));
    }

    if let Some(last) = parts.last_mut()
        && let Ok(n) = last.parse::<u64>()
    {
        *last = (n + 1).to_string();
    } else {
        parts.push("0".to_string());
    }
    let s = parts.join(".");
    Prerelease::new(&s).map_err(|e| CliErr::msg(format!("invalid prerelease '{s}': {e}")))
}

fn bump_version(
    ver: &Version,
    part: &str,
    preid: Option<&str>,
    build: Option<&str>,
) -> Result<Version, CliErr> {
    let mut out = ver.clone();
    out.build = BuildMetadata::EMPTY;

    match part {
        "major" => {
            if out.minor != 0 || out.patch != 0 || out.pre.is_empty() {
                out.major += 1;
                out.minor = 0;
                out.patch = 0;
            }
            out.pre = Prerelease::EMPTY;
        }
        "minor" => {
            if out.patch != 0 || out.pre.is_empty() {
                out.minor += 1;
                out.patch = 0;
            }
            out.pre = Prerelease::EMPTY;
        }
        "patch" => {
            if out.pre.is_empty() {
                out.patch += 1;
            }
            out.pre = Prerelease::EMPTY;
        }
        "premajor" => {
            out.major += 1;
            out.minor = 0;
            out.patch = 0;
            out.pre = next_prerelease(&Prerelease::EMPTY, preid)?;
        }
        "preminor" => {
            out.minor += 1;
            out.patch = 0;
            out.pre = next_prerelease(&Prerelease::EMPTY, preid)?;
        }
        "prepatch" => {
            out.patch += 1;
            out.pre = next_prerelease(&Prerelease::EMPTY, preid)?;
        }
        "prerelease" | "pre" => {
            if out.pre.is_empty() {
                out.patch += 1;
            }
            out.pre = next_prerelease(&out.pre, preid)?;
        }
        "release" | "finalize" => {
            out.pre = Prerelease::EMPTY;
        }
        other => {
            return Err(CliErr::msg(format!(
                "unknown bump level '{other}' (expected major, minor, patch, premajor, preminor, prepatch, prerelease, release)"
            )));
        }
    }

    if let Some(b) = build
        && !b.is_empty()
    {
        out.build =
            BuildMetadata::new(b).map_err(|e| CliErr::msg(format!("invalid build metadata '{b}': {e}")))?;
    }

    Ok(out)
}

fn diff_versions(a: &Version, b: &Version) -> Option<&'static str> {
    if a == b {
        return None;
    }
    let has_pre = !a.pre.is_empty() || !b.pre.is_empty();
    if a.major != b.major {
        return Some(if has_pre { "premajor" } else { "major" });
    }
    if a.minor != b.minor {
        return Some(if has_pre { "preminor" } else { "minor" });
    }
    if a.patch != b.patch {
        return Some(if has_pre { "prepatch" } else { "patch" });
    }
    if a.pre != b.pre {
        return Some("prerelease");
    }
    Some("build")
}

fn coerce_version(raw: &str) -> Option<Version> {
    // Find first digit run of up to 3 dot-separated numeric segments.
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            let mut nums = Vec::new();
            let mut pos = start;
            while nums.len() < 3 && pos < bytes.len() && bytes[pos].is_ascii_digit() {
                let seg_start = pos;
                while pos < bytes.len() && bytes[pos].is_ascii_digit() {
                    pos += 1;
                }
                if let Ok(n) = raw[seg_start..pos].parse::<u64>() {
                    nums.push(n);
                } else {
                    nums.clear();
                    break;
                }
                if pos < bytes.len() && bytes[pos] == b'.' && pos + 1 < bytes.len() && bytes[pos + 1].is_ascii_digit() {
                    pos += 1;
                } else {
                    break;
                }
            }
            if !nums.is_empty() {
                let major = nums[0];
                let minor = *nums.get(1).unwrap_or(&0);
                let patch = *nums.get(2).unwrap_or(&0);
                return Some(Version::new(major, minor, patch));
            }
        }
        i += 1;
    }
    None
}

fn read_versions_from_args_or_stdin<R: Read>(
    args: &[String],
    stdin: &mut R,
) -> Result<Vec<String>, CliErr> {
    if !args.is_empty() {
        return Ok(args.to_vec());
    }
    let mut stdin_used = false;
    let bytes = read_all_input("-", stdin, &mut stdin_used)?;
    let text = String::from_utf8(bytes).map_err(|_| CliErr::msg("invalid UTF-8 input"))?;
    Ok(text
        .split_whitespace()
        .map(ToString::to_string)
        .collect())
}

fn print_help<W: Write>(stdout: &mut W) -> CliResult {
    let help = "Usage: semver <COMMAND> [ARGS...]\n\n\
Semantic Versioning 2.0.0 validator, comparator, bumper, sorter, and range matcher.\n\n\
Commands:\n\
  validate [--strict] <VER...>              Validate and normalize version(s)\n\
  compare <A> <B>                           Print -1, 0, or 1\n\
  lt | le | eq | ne | gt | ge <A> <B>       Compare versions (exit 0 if true, 1 if false)\n\
  bump <LEVEL> <VER> [--preid ID] [--build M]\n\
                                            Bump version (major/minor/patch/premajor/preminor/prepatch/prerelease/release)\n\
  sort [-r|--reverse] [VER...]              Sort versions (reads stdin if omitted)\n\
  satisfies <VER> <RANGE>                   Check if VER satisfies RANGE (exit 0/1)\n\
  filter [-r|--reverse] <RANGE> [VER...]    Filter matching versions (reads stdin if omitted)\n\
  get <FIELD> <VER>                         Extract major|minor|patch|prerelease|build|core\n\
  diff <A> <B>                              Print change level between A and B\n\
  coerce <STRING>                           Coerce loose version string into SemVer\n\n\
Shortcuts (npm semver style):\n\
  -r, --range <RANGE> [VER...]              Same as 'filter'\n\
  -i, --increment <LEVEL> <VER>             Same as 'bump'\n";
    let _ = write_checked(stdout, help.as_bytes())?;
    Ok(0)
}

pub fn run_semver<R: Read, W: Write>(args: &[String], stdin: &mut R, stdout: &mut W) -> CliResult {
    if args.is_empty() {
        return print_help(stdout);
    }

    let first = args[0].as_str();
    match first {
        "-h" | "--help" | "help" => return print_help(stdout),
        "-V" | "--version" => {
            let _ = write_checked(stdout, b"semver (nanocell-utils) 0.3.0\n")?;
            return Ok(0);
        }
        "-r" | "--range" => {
            let mut forwarded = vec!["filter".to_string()];
            forwarded.extend_from_slice(&args[1..]);
            return run_semver(&forwarded, stdin, stdout);
        }
        "-i" | "--increment" => {
            let mut forwarded = vec!["bump".to_string()];
            forwarded.extend_from_slice(&args[1..]);
            return run_semver(&forwarded, stdin, stdout);
        }
        _ => {}
    }

    let sub = first;
    let rest = &args[1..];

    match sub {
        "validate" | "check" => {
            let mut strict = false;
            let mut vers = Vec::new();
            let mut parser = lexopt::Parser::from_args(rest.iter());
            while let Some(arg) = parser.next()? {
                match arg {
                    Long("strict") => strict = true,
                    Value(v) => vers.push(lexopt_os(v)?),
                    other => return Err(other.unexpected().into()),
                }
            }
            let inputs = read_versions_from_args_or_stdin(&vers, stdin)?;
            if inputs.is_empty() {
                return Err(CliErr::msg("expected at least one version"));
            }
            let mut ok = true;
            for raw in inputs {
                match parse_version(&raw, strict) {
                    Ok(v) => {
                        let line = format!("{v}\n");
                        if !write_checked(stdout, line.as_bytes())? {
                            return Ok(141);
                        }
                    }
                    Err(_) => ok = false,
                }
            }
            Ok(if ok { 0 } else { 1 })
        }

        "compare" | "cmp" => {
            if rest.len() != 2 {
                return Err(CliErr::msg("usage: semver compare <A> <B>"));
            }
            let a = parse_version(&rest[0], false)?;
            let b = parse_version(&rest[1], false)?;
            let n = match a.cmp(&b) {
                Ordering::Less => "-1\n",
                Ordering::Equal => "0\n",
                Ordering::Greater => "1\n",
            };
            let _ = write_checked(stdout, n.as_bytes())?;
            Ok(0)
        }

        "lt" | "le" | "eq" | "ne" | "gt" | "ge" => {
            if rest.len() != 2 {
                return Err(CliErr::msg(format!("usage: semver {sub} <A> <B>")));
            }
            let a = parse_version(&rest[0], false)?;
            let b = parse_version(&rest[1], false)?;
            let matched = match sub {
                "lt" => a < b,
                "le" => a <= b,
                "eq" => a == b,
                "ne" => a != b,
                "gt" => a > b,
                "ge" => a >= b,
                _ => unreachable!(),
            };
            Ok(if matched { 0 } else { 1 })
        }

        "bump" | "inc" => {
            let mut preid: Option<String> = None;
            let mut build: Option<String> = None;
            let mut pos = Vec::new();
            let mut parser = lexopt::Parser::from_args(rest.iter());
            while let Some(arg) = parser.next()? {
                match arg {
                    Long("preid") => preid = Some(lexopt_str(&mut parser)?),
                    Long("build") => build = Some(lexopt_str(&mut parser)?),
                    Value(v) => pos.push(lexopt_os(v)?),
                    other => return Err(other.unexpected().into()),
                }
            }
            if pos.len() != 2 {
                return Err(CliErr::msg(
                    "usage: semver bump <LEVEL> <VER> [--preid ID] [--build META]",
                ));
            }
            let ver = parse_version(&pos[1], false)?;
            let bumped = bump_version(&ver, &pos[0], preid.as_deref(), build.as_deref())?;
            let line = format!("{bumped}\n");
            let _ = write_checked(stdout, line.as_bytes())?;
            Ok(0)
        }

        "sort" => {
            let mut reverse = false;
            let mut pos = Vec::new();
            let mut parser = lexopt::Parser::from_args(rest.iter());
            while let Some(arg) = parser.next()? {
                match arg {
                    Short('r') | Long("reverse") => reverse = true,
                    Value(v) => pos.push(lexopt_os(v)?),
                    other => return Err(other.unexpected().into()),
                }
            }
            let raw_list = read_versions_from_args_or_stdin(&pos, stdin)?;
            let mut parsed: Vec<Version> = Vec::with_capacity(raw_list.len());
            for s in raw_list {
                parsed.push(parse_version(&s, false)?);
            }
            parsed.sort();
            if reverse {
                parsed.reverse();
            }
            for v in parsed {
                let line = format!("{v}\n");
                if !write_checked(stdout, line.as_bytes())? {
                    return Ok(141);
                }
            }
            Ok(0)
        }

        "satisfies" | "match" => {
            if rest.len() != 2 {
                return Err(CliErr::msg("usage: semver satisfies <VER> <RANGE>"));
            }
            let ver = parse_version(&rest[0], false)?;
            let ok = matches_range(&ver, &rest[1])?;
            Ok(if ok { 0 } else { 1 })
        }

        "filter" => {
            let mut reverse = false;
            let mut pos = Vec::new();
            let mut parser = lexopt::Parser::from_args(rest.iter());
            while let Some(arg) = parser.next()? {
                match arg {
                    Short('r') | Long("reverse") => reverse = true,
                    Value(v) => pos.push(lexopt_os(v)?),
                    other => return Err(other.unexpected().into()),
                }
            }
            if pos.is_empty() {
                return Err(CliErr::msg("usage: semver filter [-r] <RANGE> [VER...]"));
            }
            let range = pos[0].clone();
            let raw_list = read_versions_from_args_or_stdin(&pos[1..], stdin)?;
            let mut matched = Vec::new();
            for s in raw_list {
                if let Ok(v) = parse_version(&s, false)
                    && matches_range(&v, &range)?
                {
                    matched.push(v);
                }
            }
            matched.sort();
            if reverse {
                matched.reverse();
            }
            for v in &matched {
                let line = format!("{v}\n");
                if !write_checked(stdout, line.as_bytes())? {
                    return Ok(141);
                }
            }
            Ok(if matched.is_empty() { 1 } else { 0 })
        }

        "get" => {
            if rest.len() != 2 {
                return Err(CliErr::msg(
                    "usage: semver get <major|minor|patch|prerelease|build|core> <VER>",
                ));
            }
            let ver = parse_version(&rest[1], false)?;
            let val = match rest[0].as_str() {
                "major" => ver.major.to_string(),
                "minor" => ver.minor.to_string(),
                "patch" => ver.patch.to_string(),
                "prerelease" | "pre" => ver.pre.to_string(),
                "build" => ver.build.to_string(),
                "core" => format!("{}.{}.{}", ver.major, ver.minor, ver.patch),
                other => {
                    return Err(CliErr::msg(format!(
                        "unknown field '{other}' (expected major, minor, patch, prerelease, build, core)"
                    )));
                }
            };
            let line = format!("{val}\n");
            let _ = write_checked(stdout, line.as_bytes())?;
            Ok(0)
        }

        "diff" => {
            if rest.len() != 2 {
                return Err(CliErr::msg("usage: semver diff <A> <B>"));
            }
            let a = parse_version(&rest[0], false)?;
            let b = parse_version(&rest[1], false)?;
            match diff_versions(&a, &b) {
                Some(kind) => {
                    let line = format!("{kind}\n");
                    let _ = write_checked(stdout, line.as_bytes())?;
                    Ok(0)
                }
                None => Ok(1),
            }
        }

        "coerce" => {
            if rest.len() != 1 {
                return Err(CliErr::msg("usage: semver coerce <STRING>"));
            }
            match coerce_version(&rest[0]) {
                Some(v) => {
                    let line = format!("{v}\n");
                    let _ = write_checked(stdout, line.as_bytes())?;
                    Ok(0)
                }
                None => Ok(1),
            }
        }

        // Fall back to validating a single version argument if user invokes `semver 1.2.3`.
        maybe_ver => match parse_version(maybe_ver, false) {
            Ok(v) => {
                let line = format!("{v}\n");
                let _ = write_checked(stdout, line.as_bytes())?;
                Ok(0)
            }
            Err(_) => Err(CliErr::msg(format!(
                "unknown subcommand '{maybe_ver}' (run 'semver --help' for usage)"
            ))),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn run(args: &[&str], input: &str) -> (i32, String) {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let mut sin = Cursor::new(input.as_bytes());
        let mut sout = Vec::new();
        let code = run_semver(&args, &mut sin, &mut sout).unwrap();
        (code, String::from_utf8(sout).unwrap())
    }

    #[test]
    fn semver_validate_compare_and_sort() {
        assert_eq!(run(&["validate", "v1.2.3-alpha.1+build.5"], ""), (0, "1.2.3-alpha.1+build.5\n".into()));
        assert_eq!(run(&["validate", "--strict", "v1.2.3"], "").0, 1);

        assert_eq!(run(&["compare", "1.2.3", "1.2.4"], ""), (0, "-1\n".into()));
        assert_eq!(run(&["compare", "1.0.0-alpha.1", "1.0.0-alpha.beta"], ""), (0, "-1\n".into()));
        assert_eq!(run(&["gt", "2.0.0", "1.9.9"], "").0, 0);
        assert_eq!(run(&["lt", "2.0.0", "1.9.9"], "").0, 1);

        let (code, sorted) = run(&["sort"], "1.10.0\n1.2.0\n1.2.0-alpha.1\n0.9.0\n");
        assert_eq!(code, 0);
        assert_eq!(sorted, "0.9.0\n1.2.0-alpha.1\n1.2.0\n1.10.0\n");
    }

    #[test]
    fn semver_bump_diff_get_and_coerce() {
        assert_eq!(run(&["bump", "minor", "1.2.3"], ""), (0, "1.3.0\n".into()));
        assert_eq!(
            run(&["bump", "prerelease", "1.2.3", "--preid", "rc"], ""),
            (0, "1.2.4-rc.0\n".into())
        );
        assert_eq!(
            run(&["bump", "prerelease", "1.2.4-rc.0"], ""),
            (0, "1.2.4-rc.1\n".into())
        );
        assert_eq!(
            run(&["bump", "release", "1.2.4-rc.1"], ""),
            (0, "1.2.4\n".into())
        );
        assert_eq!(run(&["diff", "1.2.3", "2.0.0"], ""), (0, "major\n".into()));
        assert_eq!(run(&["diff", "1.2.3", "1.2.3"], "").0, 1);
        assert_eq!(run(&["get", "prerelease", "1.2.3-beta.2+sha"], ""), (0, "beta.2\n".into()));
        assert_eq!(run(&["coerce", "release-v2.5"], ""), (0, "2.5.0\n".into()));
    }

    #[test]
    fn semver_satisfies_and_filter() {
        assert_eq!(run(&["satisfies", "1.5.2", "^1.2.0"], "").0, 0);
        assert_eq!(run(&["satisfies", "2.0.0", "^1.2.0"], "").0, 1);
        assert_eq!(run(&["satisfies", "2.1.0", "^1.2.0 || >=2.0.0 <3.0.0"], "").0, 0);
        assert_eq!(run(&["satisfies", "1.5.0", "1.0.0 - 2.0.0"], "").0, 0);

        let (code, filtered) = run(&["-r", "^1.2.0", "0.9.0", "1.2.0", "1.9.1", "2.0.0"], "");
        assert_eq!(code, 0);
        assert_eq!(filtered, "1.2.0\n1.9.1\n");
    }
}
