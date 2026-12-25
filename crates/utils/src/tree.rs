use std::collections::HashSet;
use std::fs::{self, Metadata};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use glob_match::glob_match;
use lexopt::prelude::*;
use serde_json::{Map as JsonMap, Value as JsonValue, json};

use crate::common::{CliErr, CliResult, lexopt_os, lexopt_str, write_checked};

const MAX_DEPTH: usize = 256;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortOrder {
    Name,
    Mtime,
    Unsorted,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GroupMode {
    None,
    DirsFirst,
    FilesFirst,
}

#[derive(Clone)]
struct TreeOpts {
    all: bool,
    dirs_only: bool,
    max_depth: Option<usize>,
    full_path: bool,
    no_indent: bool,
    classify: bool,
    show_size: bool,
    human_size: bool,
    reverse: bool,
    sort: SortOrder,
    group: GroupMode,
    follow_symlinks: bool,
    ignore_patterns: Vec<String>,
    include_patterns: Vec<String>,
    prune: bool,
    no_report: bool,
    gitignore: bool,
    ascii: bool,
    json: bool,
}

impl Default for TreeOpts {
    fn default() -> Self {
        Self {
            all: false,
            dirs_only: false,
            max_depth: None,
            full_path: false,
            no_indent: false,
            classify: false,
            show_size: false,
            human_size: false,
            reverse: false,
            sort: SortOrder::Name,
            group: GroupMode::None,
            follow_symlinks: false,
            ignore_patterns: Vec::new(),
            include_patterns: Vec::new(),
            prune: false,
            no_report: false,
            gitignore: false,
            ascii: false,
            json: false,
        }
    }
}

#[derive(Clone)]
struct GitIgnoreRule {
    base_dir: PathBuf,
    pattern: String,
    negated: bool,
    dir_only: bool,
    anchored: bool,
}

struct TreeNode {
    name: String,
    display_path: String,
    is_dir: bool,
    is_symlink: bool,
    symlink_target: Option<String>,
    size: u64,
    mtime: Option<SystemTime>,
    error: Option<String>,
    children: Vec<TreeNode>,
}

#[derive(Default)]
struct TreeCounts {
    dirs: usize,
    files: usize,
}

fn split_patterns(raw: &str) -> Vec<String> {
    raw.split('|')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect()
}

fn matches_any_glob(patterns: &[String], name: &str) -> bool {
    patterns.iter().any(|p| glob_match(p, name))
}

fn load_gitignore(dir: &Path) -> Vec<GitIgnoreRule> {
    let path = dir.join(".gitignore");
    let Ok(content) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let mut rules = Vec::new();
    for raw_line in content.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut pat = line;
        let negated = if let Some(rest) = pat.strip_prefix('!') {
            pat = rest;
            true
        } else {
            false
        };
        let dir_only = if let Some(rest) = pat.strip_suffix('/') {
            pat = rest;
            true
        } else {
            false
        };
        if pat.is_empty() {
            continue;
        }
        let anchored = pat.starts_with('/') || pat.contains('/');
        let pat = pat.strip_prefix('/').unwrap_or(pat).to_string();
        rules.push(GitIgnoreRule {
            base_dir: dir.to_path_buf(),
            pattern: pat,
            negated,
            dir_only,
            anchored,
        });
    }
    rules
}

fn is_gitignored(rules: &[GitIgnoreRule], path: &Path, name: &str, is_dir: bool) -> bool {
    let mut ignored = false;
    for rule in rules {
        if rule.dir_only && !is_dir {
            continue;
        }
        let matched = if rule.anchored {
            path.strip_prefix(&rule.base_dir)
                .ok()
                .and_then(|rel| rel.to_str())
                .map(|rel| {
                    let norm = rel.replace('\\', "/");
                    glob_match(&rule.pattern, &norm)
                })
                .unwrap_or(false)
        } else {
            glob_match(&rule.pattern, name)
        };
        if matched {
            ignored = !rule.negated;
        }
    }
    ignored
}

fn format_human_size(bytes: u64) -> String {
    const UNITS: &[&str] = &["B", "K", "M", "G", "T", "P"];
    if bytes < 1024 {
        return format!("{bytes}");
    }
    let mut val = bytes as f64;
    let mut idx = 0usize;
    while val >= 1024.0 && idx + 1 < UNITS.len() {
        val /= 1024.0;
        idx += 1;
    }
    if val >= 10.0 {
        format!("{:.0}{}", val, UNITS[idx])
    } else {
        format!("{:.1}{}", val, UNITS[idx])
    }
}

fn format_size_bracket(bytes: u64, human: bool) -> String {
    if human {
        format!("[{:>5}]  ", format_human_size(bytes))
    } else {
        format!("[{:>11}]  ", bytes)
    }
}

fn meta_mtime(meta: &Metadata) -> Option<SystemTime> {
    meta.modified().ok()
}

fn build_children(
    dir: &Path,
    display_prefix: &str,
    depth: usize,
    opts: &TreeOpts,
    gitignore_rules: &[GitIgnoreRule],
    visited: &mut HashSet<PathBuf>,
) -> Result<Vec<TreeNode>, String> {
    if depth >= MAX_DEPTH {
        return Ok(Vec::new());
    }
    if let Some(limit) = opts.max_depth
        && depth >= limit
    {
        return Ok(Vec::new());
    }

    let read_dir = fs::read_dir(dir).map_err(|_| "error opening dir".to_string())?;

    let mut local_rules;
    let effective_rules: &[GitIgnoreRule] = if opts.gitignore {
        let added = load_gitignore(dir);
        if added.is_empty() {
            gitignore_rules
        } else {
            local_rules = gitignore_rules.to_vec();
            local_rules.extend(added);
            &local_rules
        }
    } else {
        gitignore_rules
    };

    let mut raw_entries: Vec<(String, PathBuf)> = Vec::new();
    for entry in read_dir {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        if !opts.all && name.starts_with('.') {
            continue;
        }
        raw_entries.push((name, entry.path()));
    }

    let mut nodes = Vec::new();
    for (name, path) in raw_entries {
        let sym_meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        let is_symlink = sym_meta.file_type().is_symlink();
        let symlink_target = if is_symlink {
            fs::read_link(&path)
                .ok()
                .map(|p| p.to_string_lossy().into_owned())
        } else {
            None
        };
        let target_meta = if is_symlink && opts.follow_symlinks {
            fs::metadata(&path).ok()
        } else {
            None
        };
        let effective_meta = target_meta.as_ref().unwrap_or(&sym_meta);
        let is_dir = effective_meta.is_dir();

        if opts.dirs_only && !is_dir {
            continue;
        }
        if !opts.ignore_patterns.is_empty() && matches_any_glob(&opts.ignore_patterns, &name) {
            continue;
        }
        if opts.gitignore && is_gitignored(effective_rules, &path, &name, is_dir) {
            continue;
        }
        if !is_dir
            && !opts.include_patterns.is_empty()
            && !matches_any_glob(&opts.include_patterns, &name)
        {
            continue;
        }

        let display_path = if display_prefix.ends_with('/') {
            format!("{display_prefix}{name}")
        } else {
            format!("{display_prefix}/{name}")
        };

        let mut error = None;
        let mut children = Vec::new();
        let should_descend = is_dir && (!is_symlink || opts.follow_symlinks);
        if should_descend {
            let can_descend = if opts.follow_symlinks {
                match fs::canonicalize(&path) {
                    Ok(canon) => visited.insert(canon),
                    Err(_) => true,
                }
            } else {
                true
            };

            if can_descend {
                match build_children(
                    &path,
                    &display_path,
                    depth + 1,
                    opts,
                    effective_rules,
                    visited,
                ) {
                    Ok(c) => children = c,
                    Err(e) => error = Some(e),
                }
                if opts.follow_symlinks
                    && let Ok(canon) = fs::canonicalize(&path)
                {
                    visited.remove(&canon);
                }
            } else {
                error = Some("recursive, not followed".to_string());
            }
        }

        if opts.prune && is_dir && children.is_empty() && error.is_none() {
            let at_depth_limit = opts.max_depth.is_some_and(|limit| depth + 1 >= limit);
            if !at_depth_limit {
                continue;
            }
        }

        nodes.push(TreeNode {
            name,
            display_path,
            is_dir,
            is_symlink,
            symlink_target,
            size: effective_meta.len(),
            mtime: meta_mtime(effective_meta),
            error,
            children,
        });
    }

    if opts.sort != SortOrder::Unsorted {
        nodes.sort_by(|a, b| {
            let grp = match opts.group {
                GroupMode::None => std::cmp::Ordering::Equal,
                GroupMode::DirsFirst => b.is_dir.cmp(&a.is_dir),
                GroupMode::FilesFirst => a.is_dir.cmp(&b.is_dir),
            };
            if grp != std::cmp::Ordering::Equal {
                return grp;
            }
            let ord = match opts.sort {
                SortOrder::Name => a.name.cmp(&b.name),
                SortOrder::Mtime => a.mtime.cmp(&b.mtime).then_with(|| a.name.cmp(&b.name)),
                SortOrder::Unsorted => std::cmp::Ordering::Equal,
            };
            if opts.reverse { ord.reverse() } else { ord }
        });
    }

    Ok(nodes)
}

fn render_label(node: &TreeNode, opts: &TreeOpts) -> String {
    let mut s = String::new();
    if opts.show_size || opts.human_size {
        s.push_str(&format_size_bracket(node.size, opts.human_size));
    }
    if opts.full_path {
        s.push_str(&node.display_path);
    } else {
        s.push_str(&node.name);
    }
    if opts.classify {
        if node.is_symlink {
            s.push('@');
        } else if node.is_dir {
            s.push('/');
        }
    }
    if let Some(target) = &node.symlink_target {
        s.push_str(" -> ");
        s.push_str(target);
    }
    if let Some(err) = &node.error {
        s.push_str(&format!("  [{err}]"));
    }
    s
}

fn render_text_children<W: Write>(
    children: &[TreeNode],
    prefix: &str,
    opts: &TreeOpts,
    counts: &mut TreeCounts,
    stdout: &mut W,
) -> Result<bool, CliErr> {
    let (tee, elbow, vert, space) = if opts.ascii {
        ("|-- ", "`-- ", "|   ", "    ")
    } else {
        ("├── ", "└── ", "│   ", "    ")
    };

    let len = children.len();
    for (idx, node) in children.iter().enumerate() {
        if node.is_dir {
            counts.dirs += 1;
        } else {
            counts.files += 1;
        }
        let is_last = idx + 1 == len;
        let line = if opts.no_indent {
            format!("{}\n", render_label(node, opts))
        } else {
            let connector = if is_last { elbow } else { tee };
            format!("{prefix}{connector}{}\n", render_label(node, opts))
        };
        if !write_checked(stdout, line.as_bytes())? {
            return Ok(false);
        }
        if !node.children.is_empty() {
            let next_prefix = if opts.no_indent {
                String::new()
            } else {
                format!("{prefix}{}", if is_last { space } else { vert })
            };
            if !render_text_children(&node.children, &next_prefix, opts, counts, stdout)? {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn node_to_json(node: &TreeNode, opts: &TreeOpts, counts: &mut TreeCounts, is_root: bool) -> JsonValue {
    if !is_root {
        if node.is_dir {
            counts.dirs += 1;
        } else {
            counts.files += 1;
        }
    }
    let mut obj = JsonMap::new();
    let kind = if node.is_symlink {
        "link"
    } else if node.is_dir {
        "directory"
    } else {
        "file"
    };
    obj.insert("type".to_string(), JsonValue::String(kind.to_string()));
    obj.insert(
        "name".to_string(),
        JsonValue::String(if opts.full_path {
            node.display_path.clone()
        } else {
            node.name.clone()
        }),
    );
    if let Some(target) = &node.symlink_target {
        obj.insert("target".to_string(), JsonValue::String(target.clone()));
    }
    if opts.show_size || opts.human_size {
        obj.insert("size".to_string(), json!(node.size));
    }
    if let Some(err) = &node.error {
        obj.insert("error".to_string(), JsonValue::String(err.clone()));
    }
    if node.is_dir && !node.children.is_empty() {
        let contents: Vec<JsonValue> = node
            .children
            .iter()
            .map(|c| node_to_json(c, opts, counts, false))
            .collect();
        obj.insert("contents".to_string(), JsonValue::Array(contents));
    }
    JsonValue::Object(obj)
}

pub fn run_tree<W1: Write, W2: Write>(
    args: &[String],
    stdout: &mut W1,
    stderr: &mut W2,
) -> CliResult {
    let mut opts = TreeOpts::default();
    let mut roots: Vec<String> = Vec::new();

    let mut parser = lexopt::Parser::from_args(args.iter());
    while let Some(arg) = parser.next()? {
        match arg {
            Short('a') => opts.all = true,
            Short('d') => opts.dirs_only = true,
            Short('L') => {
                let raw = lexopt_str(&mut parser)?;
                let depth: usize = raw
                    .parse()
                    .map_err(|_| CliErr::msg("Invalid level, must be greater than 0."))?;
                if depth == 0 {
                    return Err(CliErr::msg("Invalid level, must be greater than 0."));
                }
                opts.max_depth = Some(depth);
            }
            Short('f') => opts.full_path = true,
            Short('i') => opts.no_indent = true,
            Short('F') => opts.classify = true,
            Short('s') => opts.show_size = true,
            Short('h') => opts.human_size = true,
            Short('r') => opts.reverse = true,
            Short('t') => opts.sort = SortOrder::Mtime,
            Short('U') => opts.sort = SortOrder::Unsorted,
            Short('l') => opts.follow_symlinks = true,
            Short('I') => {
                let pat = lexopt_str(&mut parser)?;
                opts.ignore_patterns.extend(split_patterns(&pat));
            }
            Short('P') => {
                let pat = lexopt_str(&mut parser)?;
                opts.include_patterns.extend(split_patterns(&pat));
            }
            Short('J') => opts.json = true,
            Long("prune") => opts.prune = true,
            Long("dirsfirst") => opts.group = GroupMode::DirsFirst,
            Long("filesfirst") => opts.group = GroupMode::FilesFirst,
            Long("noreport") => opts.no_report = true,
            Long("gitignore") => opts.gitignore = true,
            Long("ascii") => opts.ascii = true,
            Long("charset") => {
                let cs = lexopt_str(&mut parser)?.to_ascii_lowercase();
                opts.ascii = matches!(cs.as_str(), "ascii" | "us-ascii");
            }
            Long("help") => {
                let help = "Usage: tree [OPTIONS] [DIRECTORY...]\n\n\
List contents of directories in a tree-like format.\n\n\
Options:\n\
  -a                All files are listed (including hidden dotfiles)\n\
  -d                List directories only\n\
  -L <level>        Descend only <level> directories deep\n\
  -f                Print the full path prefix for each file\n\
  -i                Don't print indentation lines\n\
  -F                Append '/' for directories, '@' for symlinks\n\
  -s                Print the size in bytes of each file\n\
  -h                Print the size in a human-readable way\n\
  -r                Reverse the order of the sort\n\
  -t                Sort files by last modification time\n\
  -U                Leave files unsorted\n\
  -l                Follow symbolic links like directories\n\
  -I <pattern>      Do not list entries matching glob pattern (| separated)\n\
  -P <pattern>      List only files matching glob pattern (| separated)\n\
  --prune           Prune empty directories from output\n\
  --dirsfirst       List directories before files\n\
  --filesfirst      List files before directories\n\
  --gitignore       Respect .gitignore rules\n\
  --noreport        Omit file/directory count summary\n\
  --ascii           Use ASCII line graphics instead of UTF-8\n\
  --charset <name>  Line graphics charset (utf-8 or ascii)\n\
  -J                Output a JSON representation of the tree\n\
  --version         Print version\n\
  --help            Show this help\n";
                let _ = write_checked(stdout, help.as_bytes())?;
                return Ok(0);
            }
            Long("version") => {
                let _ = write_checked(stdout, b"tree (nanocell-utils) 0.3.0\n")?;
                return Ok(0);
            }
            Value(val) => roots.push(lexopt_os(val)?),
            other => return Err(other.unexpected().into()),
        }
    }

    if roots.is_empty() {
        roots.push(".".to_string());
    }

    let mut counts = TreeCounts::default();
    let mut json_roots: Vec<JsonValue> = Vec::new();
    let mut had_err = false;

    for root_str in &roots {
        let root_path = Path::new(root_str);
        let mut visited = HashSet::new();
        if opts.follow_symlinks
            && let Ok(canon) = fs::canonicalize(root_path)
        {
            visited.insert(canon);
        }

        let (root_node, root_err) = match fs::metadata(root_path) {
            Ok(meta) if meta.is_dir() => {
                let children = match build_children(
                    root_path,
                    root_str,
                    0,
                    &opts,
                    &[],
                    &mut visited,
                ) {
                    Ok(c) => c,
                    Err(e) => {
                        had_err = true;
                        let node = TreeNode {
                            name: root_str.clone(),
                            display_path: root_str.clone(),
                            is_dir: true,
                            is_symlink: false,
                            symlink_target: None,
                            size: meta.len(),
                            mtime: meta_mtime(&meta),
                            error: Some(e),
                            children: Vec::new(),
                        };
                        if opts.json {
                            json_roots.push(node_to_json(&node, &opts, &mut counts, true));
                        } else {
                            let line = format!("{}  [error opening dir]\n", root_str);
                            if !write_checked(stdout, line.as_bytes())? {
                                return Ok(141);
                            }
                        }
                        continue;
                    }
                };
                (
                    TreeNode {
                        name: root_str.clone(),
                        display_path: root_str.clone(),
                        is_dir: true,
                        is_symlink: false,
                        symlink_target: None,
                        size: meta.len(),
                        mtime: meta_mtime(&meta),
                        error: None,
                        children,
                    },
                    false,
                )
            }
            Ok(meta) => (
                TreeNode {
                    name: root_str.clone(),
                    display_path: root_str.clone(),
                    is_dir: false,
                    is_symlink: false,
                    symlink_target: None,
                    size: meta.len(),
                    mtime: meta_mtime(&meta),
                    error: None,
                    children: Vec::new(),
                },
                false,
            ),
            Err(_) => {
                had_err = true;
                (
                    TreeNode {
                        name: root_str.clone(),
                        display_path: root_str.clone(),
                        is_dir: false,
                        is_symlink: false,
                        symlink_target: None,
                        size: 0,
                        mtime: None,
                        error: Some("error opening dir".to_string()),
                        children: Vec::new(),
                    },
                    true,
                )
            }
        };

        if opts.json {
            json_roots.push(node_to_json(&root_node, &opts, &mut counts, true));
        } else {
            let header = if root_err {
                format!("{root_str}  [error opening dir]\n")
            } else {
                format!("{root_str}\n")
            };
            if !write_checked(stdout, header.as_bytes())? {
                return Ok(141);
            }
            if !root_err
                && !render_text_children(&root_node.children, "", &opts, &mut counts, stdout)?
            {
                return Ok(141);
            }
        }
    }

    if opts.json {
        if !opts.no_report {
            let report = if opts.dirs_only {
                json!({ "type": "report", "directories": counts.dirs })
            } else {
                json!({ "type": "report", "directories": counts.dirs, "files": counts.files })
            };
            json_roots.push(report);
        }
        let formatted = serde_json::to_string_pretty(&json_roots)
            .map_err(|e| CliErr::msg(e.to_string()))?;
        if !write_checked(stdout, formatted.as_bytes())?
            || !write_checked(stdout, b"\n")?
        {
            return Ok(141);
        }
    } else if !opts.no_report {
        let dir_word = if counts.dirs == 1 {
            "directory"
        } else {
            "directories"
        };
        let file_word = if counts.files == 1 { "file" } else { "files" };
        let report = if opts.dirs_only {
            format!("\n{} {dir_word}\n", counts.dirs)
        } else {
            format!("\n{} {dir_word}, {} {file_word}\n", counts.dirs, counts.files)
        };
        if !write_checked(stdout, report.as_bytes())? {
            return Ok(141);
        }
    }

    let _ = stderr;
    Ok(if had_err { 2 } else { 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_temp_tree(name: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!(
            "nanocell_utils_tree_{name}_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("src/nested")).unwrap();
        fs::create_dir_all(base.join("empty_dir")).unwrap();
        fs::create_dir_all(base.join("node_modules/pkg")).unwrap();
        fs::write(base.join("README.md"), b"hello").unwrap();
        fs::write(base.join(".hidden"), b"secret").unwrap();
        fs::write(base.join(".gitignore"), b"node_modules/\n*.log\n").unwrap();
        fs::write(base.join("debug.log"), b"log").unwrap();
        fs::write(base.join("src/main.rs"), b"fn main() {}").unwrap();
        fs::write(base.join("src/nested/lib.rs"), b"").unwrap();
        fs::write(base.join("node_modules/pkg/index.js"), b"").unwrap();
        base
    }

    fn run(args: &[&str]) -> (i32, String) {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_tree(&args, &mut out, &mut err).unwrap();
        (code, String::from_utf8(out).unwrap())
    }

    #[test]
    fn tree_basic_and_depth_and_ignore() {
        let dir = make_temp_tree("basic");
        let p = dir.to_str().unwrap();

        let (code, out) = run(&["-I", "node_modules|empty_dir|debug.log", p]);
        assert_eq!(code, 0);
        assert!(out.contains("├── README.md"));
        assert!(out.contains("└── src"));
        assert!(out.contains("    ├── main.rs"));
        assert!(!out.contains(".hidden"));
        assert!(out.contains("2 directories, 3 files"));

        let (code, out_l1) = run(&["-L", "1", "--ascii", "--noreport", p]);
        assert_eq!(code, 0);
        assert!(out_l1.contains("|-- README.md"));
        assert!(!out_l1.contains("main.rs"));
        assert!(!out_l1.contains("directories"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tree_gitignore_prune_and_json() {
        let dir = make_temp_tree("json");
        let p = dir.to_str().unwrap();

        let (code, out) = run(&["--gitignore", "--prune", "-P", "*.rs", p]);
        assert_eq!(code, 0);
        assert!(out.contains("main.rs"));
        assert!(out.contains("lib.rs"));
        assert!(!out.contains("node_modules"));
        assert!(!out.contains("debug.log"));
        assert!(!out.contains("empty_dir"));
        assert!(!out.contains("README.md"));

        let (code, json_out) = run(&["-J", "--gitignore", p]);
        assert_eq!(code, 0);
        let parsed: JsonValue = serde_json::from_str(&json_out).unwrap();
        let arr = parsed.as_array().unwrap();
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[1]["type"], "report");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tree_all_dirs_only_and_dirsfirst() {
        let dir = make_temp_tree("dirs");
        let p = dir.to_str().unwrap();

        let (code, out) = run(&["-d", "-I", "node_modules", p]);
        assert_eq!(code, 0);
        assert!(out.contains("src"));
        assert!(!out.contains("README.md"));
        assert!(out.contains("3 directories"));

        let (code, out_all) = run(&["-a", "-L", "1", "--dirsfirst", p]);
        assert_eq!(code, 0);
        assert!(out_all.contains(".hidden"));
        let pos_src = out_all.find("src").unwrap();
        let pos_readme = out_all.find("README.md").unwrap();
        assert!(pos_src < pos_readme);

        let _ = fs::remove_dir_all(&dir);
    }
}
