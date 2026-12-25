use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};

use lexopt::prelude::*;

use crate::common::{
    CliErr, CliResult, lexopt_os, lexopt_str, read_all_input, write_checked, write_file_bytes,
};

#[derive(Default)]
struct EnvsubstOpts {
    list_variables: bool,
    no_unset: bool,
    no_empty: bool,
    keep_unset: bool,
    input_file: Option<String>,
    output_file: Option<String>,
    shell_format: Option<String>,
}

fn extract_variables(template: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut vars = Vec::new();
    let _ = shellexpand::env_with_context(template, |name| {
        if !name.is_empty() && seen.insert(name.to_string()) {
            vars.push(name.to_string());
        }
        Ok::<Option<&str>, ()>(None)
    });
    vars
}

fn substitute_with_env(
    input: &str,
    env: &HashMap<String, String>,
    allowed: Option<&HashSet<String>>,
    opts: &EnvsubstOpts,
) -> Result<String, CliErr> {
    let expanded = shellexpand::env_with_context(input, |name| -> Result<Option<String>, String> {
        if let Some(filter) = allowed
            && !filter.contains(name)
        {
            return Ok(None);
        }
        match env.get(name) {
            Some(val) => {
                if opts.no_empty && val.is_empty() {
                    Err(format!("variable '{name}' is set but empty"))
                } else {
                    Ok(Some(val.clone()))
                }
            }
            None => {
                if opts.no_unset || opts.no_empty {
                    Err(format!("variable '{name}' is not set"))
                } else if opts.keep_unset {
                    Ok(None)
                } else {
                    Ok(Some(String::new()))
                }
            }
        }
    })
    .map_err(|e| CliErr::msg(e.cause))?;

    Ok(expanded.into_owned())
}

pub fn run_envsubst<R: Read, W: Write>(
    args: &[String],
    stdin: &mut R,
    stdout: &mut W,
) -> CliResult {
    let env: HashMap<String, String> = std::env::vars().collect();
    run_envsubst_with_env(args, stdin, stdout, &env)
}

fn run_envsubst_with_env<R: Read, W: Write>(
    args: &[String],
    stdin: &mut R,
    stdout: &mut W,
    env: &HashMap<String, String>,
) -> CliResult {
    let mut opts = EnvsubstOpts::default();
    let mut positionals: Vec<String> = Vec::new();

    let mut parser = lexopt::Parser::from_args(args.iter());
    while let Some(arg) = parser.next()? {
        match arg {
            Short('v') | Long("variables") => opts.list_variables = true,
            Long("no-unset") | Long("fail-fast") => opts.no_unset = true,
            Long("no-empty") => opts.no_empty = true,
            Long("keep-unset") => opts.keep_unset = true,
            Short('i') | Long("input") => opts.input_file = Some(lexopt_str(&mut parser)?),
            Short('o') | Long("output") => opts.output_file = Some(lexopt_str(&mut parser)?),
            Short('h') | Long("help") => {
                let help = "Usage: envsubst [OPTION]... [SHELL-FORMAT]\n\n\
Substitutes the values of environment variables ($VAR, ${VAR}, ${VAR:-default}).\n\n\
Options:\n\
  -v, --variables       Output the variables occurring in SHELL-FORMAT (or stdin)\n\
  -i, --input <FILE>    Read template from FILE instead of stdin\n\
  -o, --output <FILE>   Write output to FILE instead of stdout\n\
      --no-unset        Fail if a substituted variable is unset (unless :-default)\n\
      --no-empty        Fail if a substituted variable is unset or empty\n\
      --keep-unset      Leave unset variables verbatim instead of replacing with empty\n\
  -V, --version         Print version\n\
  -h, --help            Show this help\n";
                let _ = write_checked(stdout, help.as_bytes())?;
                return Ok(0);
            }
            Short('V') | Long("version") => {
                let _ = write_checked(stdout, b"envsubst (nanocell-utils) 0.3.0\n")?;
                return Ok(0);
            }
            Value(val) => positionals.push(lexopt_os(val)?),
            other => return Err(other.unexpected().into()),
        }
    }

    if positionals.len() > 1 {
        return Err(CliErr::msg("too many arguments"));
    }
    opts.shell_format = positionals.into_iter().next();

    if opts.list_variables {
        let source = if let Some(ref fmt) = opts.shell_format {
            fmt.clone()
        } else {
            let mut stdin_used = false;
            let path = opts.input_file.as_deref().unwrap_or("-");
            let bytes = read_all_input(path, stdin, &mut stdin_used)?;
            String::from_utf8(bytes).map_err(|_| CliErr::msg("input is not valid UTF-8"))?
        };
        let mut out_str = String::new();
        for var in extract_variables(&source) {
            out_str.push_str(&var);
            out_str.push('\n');
        }
        if let Some(ref out_path) = opts.output_file {
            write_file_bytes(out_path, out_str.as_bytes(), true)?;
        } else {
            let _ = write_checked(stdout, out_str.as_bytes())?;
        }
        return Ok(0);
    }

    let allowed: Option<HashSet<String>> = opts
        .shell_format
        .as_deref()
        .map(|fmt| extract_variables(fmt).into_iter().collect());

    let mut stdin_used = false;
    let in_path = opts.input_file.as_deref().unwrap_or("-");
    let input_bytes = read_all_input(in_path, stdin, &mut stdin_used)?;
    let input =
        String::from_utf8(input_bytes).map_err(|_| CliErr::msg("input is not valid UTF-8"))?;

    let result = substitute_with_env(&input, env, allowed.as_ref(), &opts)?;

    if let Some(ref out_path) = opts.output_file {
        write_file_bytes(out_path, result.as_bytes(), true)?;
    } else if !write_checked(stdout, result.as_bytes())? {
        return Ok(141);
    }

    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn run(args: &[&str], input: &str, vars: &[(&str, &str)]) -> Result<String, CliErr> {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let env: HashMap<String, String> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let mut sin = Cursor::new(input.as_bytes());
        let mut sout = Vec::new();
        run_envsubst_with_env(&args, &mut sin, &mut sout, &env)?;
        Ok(String::from_utf8(sout).unwrap())
    }

    #[test]
    fn basic_and_shell_format_filter() {
        let out = run(
            &[],
            "Hello $USER, host=${HOST}, missing=$NONE!",
            &[("USER", "alice"), ("HOST", "example.com")],
        )
        .unwrap();
        assert_eq!(out, "Hello alice, host=example.com, missing=!");

        let filtered = run(
            &["$USER"],
            "Hello $USER, host=${HOST}",
            &[("USER", "alice"), ("HOST", "example.com")],
        )
        .unwrap();
        assert_eq!(filtered, "Hello alice, host=${HOST}");
    }

    #[test]
    fn list_variables_and_strict_modes() {
        let vars = run(&["-v", "$FOO ${BAR} $FOO ${BAZ:-x}"], "", &[]).unwrap();
        assert_eq!(vars, "FOO\nBAR\nBAZ\n");

        let with_default = run(&["--no-unset"], "${MISSING:-fallback}", &[]).unwrap();
        assert_eq!(with_default, "fallback");

        assert!(run(&["--no-unset"], "$MISSING", &[]).is_err());
        assert!(run(&["--no-empty"], "$EMPTY", &[("EMPTY", "")]).is_err());

        let kept = run(&["--keep-unset"], "a=$MISSING b=$OK", &[("OK", "1")]).unwrap();
        assert_eq!(kept, "a=$MISSING b=1");
    }
}
