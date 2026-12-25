mod column_rev;
mod common;
mod envsubst;
mod id_util;
mod inspect;
mod patch;
mod semver_util;
mod strings;
mod text_util;
mod tree;
mod url_util;

use std::io::{self, Write};
use std::path::Path;
use std::process;

fn argv0_name(raw: &str) -> &str {
    Path::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(raw)
}

fn main() {
    nanocell_init_cwd::init_cwd();
    let all_args: Vec<String> = std::env::args().collect();
    let prog = all_args.first().map(|s| argv0_name(s)).unwrap_or("utils");
    let args = if all_args.len() > 1 {
        &all_args[1..]
    } else {
        &[]
    };

    let res = match prog {
        "strings" => strings::run_strings(args),
        _ => {
            let stdin = io::stdin();
            let stdout = io::stdout();
            let stderr = io::stderr();
            let mut sin = stdin.lock();
            let mut sout = io::BufWriter::new(stdout.lock());
            let mut serr = stderr.lock();

            let r = match prog {
                "iconv" => text_util::run_iconv(args, &mut sin, &mut sout),
                "dos2unix" => {
                    text_util::run_line_ending_conv(false, args, &mut sin, &mut sout, &mut serr)
                }
                "unix2dos" => {
                    text_util::run_line_ending_conv(true, args, &mut sin, &mut sout, &mut serr)
                }
                "jo" => text_util::run_jo(args, &mut sin, &mut sout),
                "gron" => text_util::run_gron(args, &mut sin, &mut sout),
                "patch" => patch::run_patch(args, &mut sin, &mut sout, &mut serr),
                "file" => inspect::run_file(args, &mut sin, &mut sout),
                "xxd" => inspect::run_xxd(args, &mut sin, &mut sout),
                "column" => column_rev::run_column(args, &mut sin, &mut sout, &mut serr),
                "rev" => column_rev::run_rev(args, &mut sin, &mut sout, &mut serr),
                "tree" => tree::run_tree(args, &mut sout, &mut serr),
                "envsubst" => envsubst::run_envsubst(args, &mut sin, &mut sout),
                "uuidgen" | "uuid" => id_util::run_uuidgen(args, &mut sin, &mut sout),
                "ulid" => id_util::run_ulid(args, &mut sin, &mut sout),
                "urlencode" => url_util::run_urlencode(args, &mut sin, &mut sout),
                "urldecode" => url_util::run_urldecode(args, &mut sin, &mut sout),
                "semver" => semver_util::run_semver(args, &mut sin, &mut sout),
                _ => Err(common::CliErr::msg(format!(
                    "unknown applet '{prog}' (expected iconv, dos2unix, unix2dos, jo, gron, patch, file, xxd, column, rev, strings, tree, envsubst, uuidgen, ulid, urlencode, urldecode, semver)"
                ))),
            };
            let _ = sout.flush();
            r
        }
    };

    match res {
        Ok(0) => {}
        Ok(code) => process::exit(code),
        Err(e) => {
            if !e.msg.is_empty() {
                let stderr = io::stderr();
                let mut serr = stderr.lock();
                if e.raw {
                    let _ = writeln!(serr, "{}", e.msg.trim_end_matches('\n'));
                } else {
                    let _ = writeln!(serr, "{prog}: {}", e.msg);
                }
            }
            process::exit(e.code);
        }
    }
}
