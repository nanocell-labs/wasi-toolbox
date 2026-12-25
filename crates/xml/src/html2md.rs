use std::io::{Read, Write};

use dom_smoothie::dom_query::Document;
use dom_smoothie::{Config, Readability, TextMode};
use lexopt::prelude::*;
use serde_json::json;

use crate::html_common::{
    CliErr, CliResult, compile_selector, lexopt_os, lexopt_str, parse_base_url, read_html_input,
    remove_matching_nodes, rewrite_base_urls, write_output,
};

const DEFAULT_SKIP_TAGS: &[&str] = &["script", "style", "noscript", "template"];

fn yaml_quote(s: &str) -> String {
    let escaped = s.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

fn format_frontmatter(article: &dom_smoothie::Article) -> String {
    let mut fm = String::from("---\n");
    if !article.title.is_empty() {
        fm.push_str(&format!("title: {}\n", yaml_quote(&article.title)));
    }
    if let Some(ref byline) = article.byline
        && !byline.is_empty()
    {
        fm.push_str(&format!("byline: {}\n", yaml_quote(byline)));
    }
    if let Some(ref site) = article.site_name
        && !site.is_empty()
    {
        fm.push_str(&format!("site_name: {}\n", yaml_quote(site)));
    }
    if let Some(ref published) = article.published_time
        && !published.is_empty()
    {
        fm.push_str(&format!("published_time: {}\n", yaml_quote(published)));
    }
    if let Some(ref excerpt) = article.excerpt
        && !excerpt.is_empty()
    {
        fm.push_str(&format!("excerpt: {}\n", yaml_quote(excerpt)));
    }
    if let Some(ref url) = article.url
        && !url.is_empty()
    {
        fm.push_str(&format!("url: {}\n", yaml_quote(url)));
    }
    fm.push_str("---\n\n");
    fm
}

pub fn run_html2md<R: Read, W: Write>(args: &[String], stdin: &mut R, stdout: &mut W) -> CliResult {
    let mut input_file: Option<String> = None;
    let mut output_file: Option<String> = None;
    let mut readability = false;
    let mut frontmatter = false;
    let mut json_mode = false;
    let mut base_url: Option<String> = None;
    let mut selector: Option<String> = None;
    let mut remove_nodes: Vec<String> = Vec::new();
    let mut skip_tags_override: Option<Vec<String>> = None;

    let mut parser = lexopt::Parser::from_args(args.iter());
    while let Some(arg) = parser.next()? {
        match arg {
            Short('f') | Long("filename") => input_file = Some(lexopt_str(&mut parser)?),
            Short('o') | Long("output") => output_file = Some(lexopt_str(&mut parser)?),
            Short('R') | Long("readability") => readability = true,
            Short('m') | Long("frontmatter") | Long("metadata") => frontmatter = true,
            Long("json") => json_mode = true,
            Short('b') | Long("base") | Long("url") => base_url = Some(lexopt_str(&mut parser)?),
            Short('s') | Long("selector") => selector = Some(lexopt_str(&mut parser)?),
            Short('r') | Long("remove-nodes") => remove_nodes.push(lexopt_str(&mut parser)?),
            Long("skip-tags") => {
                let raw = lexopt_str(&mut parser)?;
                let tags = raw
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .collect();
                skip_tags_override = Some(tags);
            }
            Short('h') | Long("help") => {
                let help = "Usage: html2md [OPTIONS] [FILE]\n\n\
Convert HTML5 documents into clean Markdown (with optional Mozilla Readability extraction).\n\n\
Options:\n\
  -f, --filename <FILE>      Input HTML file (default: stdin, or positional FILE)\n\
  -o, --output <FILE>        Output file (default: stdout)\n\
  -R, --readability          Extract main article content via Readability before converting\n\
  -m, --frontmatter          Prepend YAML metadata frontmatter (with -R)\n\
      --json                 Output extracted article/markdown + metadata as JSON\n\
  -b, --base, --url <URL>    Resolve relative links/assets against base URL\n\
  -s, --selector <SEL>       Convert only elements matching CSS selector\n\
  -r, --remove-nodes <SEL>   Remove nodes matching CSS selector before converting (repeatable)\n\
      --skip-tags <LIST>     Comma-separated HTML tags to omit (default: script,style,noscript,template)\n\
  -V, --version              Print version\n\
  -h, --help                 Show this help\n";
                let _ = write_output(output_file.as_deref(), stdout, help.as_bytes())?;
                return Ok(0);
            }
            Short('V') | Long("version") => {
                let _ = write_output(
                    output_file.as_deref(),
                    stdout,
                    b"html2md (nanocell-html dom_query + dom_smoothie) 0.3.0\n",
                )?;
                return Ok(0);
            }
            Value(val) => {
                if input_file.is_some() {
                    return Err(CliErr::msg("expected at most one input file"));
                }
                input_file = Some(lexopt_os(val)?);
            }
            other => return Err(other.unexpected().into()),
        }
    }

    let parsed_base = match base_url.as_deref() {
        Some(raw) => Some(parse_base_url(raw)?),
        None => None,
    };

    let html = read_html_input(input_file.as_deref(), stdin)?;

    let skip_refs: Vec<&str> = match &skip_tags_override {
        Some(tags) => tags.iter().map(String::as_str).collect(),
        None => DEFAULT_SKIP_TAGS.to_vec(),
    };

    if readability {
        let doc = Document::from(html);
        if !remove_nodes.is_empty() {
            remove_matching_nodes(&doc, &remove_nodes)?;
        }
        let cfg = Config {
            text_mode: TextMode::Markdown,
            ..Config::default()
        };
        let mut reader = Readability::with_document(doc, base_url.as_deref(), Some(cfg))
            .map_err(|e| CliErr::msg(format!("readability init failed: {e}")))?;
        let article = reader
            .parse()
            .map_err(|e| CliErr::msg(format!("readability parse failed: {e}")))?;

        let md_body = article.text_content.trim().to_string();

        if json_mode {
            let payload = json!({
                "title": article.title,
                "byline": article.byline,
                "excerpt": article.excerpt,
                "site_name": article.site_name,
                "published_time": article.published_time,
                "modified_time": article.modified_time,
                "lang": article.lang,
                "url": article.url,
                "length": article.length,
                "markdown": md_body,
                "html": article.content.as_ref(),
            });
            let encoded = serde_json::to_string_pretty(&payload)
                .map_err(|e| CliErr::msg(e.to_string()))?
                + "\n";
            if !write_output(output_file.as_deref(), stdout, encoded.as_bytes())? {
                return Ok(141);
            }
            return Ok(0);
        }

        let mut out = String::new();
        if frontmatter {
            out.push_str(&format_frontmatter(&article));
        } else if !article.title.is_empty() && !md_body.starts_with("# ") {
            out.push_str(&format!("# {}\n\n", article.title.trim()));
        }
        out.push_str(&md_body);
        if !out.ends_with('\n') {
            out.push('\n');
        }
        if !write_output(output_file.as_deref(), stdout, out.as_bytes())? {
            return Ok(141);
        }
        return Ok(0);
    }

    let doc = Document::from(html);
    if let Some(ref base) = parsed_base {
        rewrite_base_urls(&doc, base);
    }
    if !remove_nodes.is_empty() {
        remove_matching_nodes(&doc, &remove_nodes)?;
    }

    let md = if let Some(ref sel) = selector {
        let matcher = compile_selector(sel)?;
        let selected = doc.select_matcher(&matcher);
        let mut parts = Vec::new();
        for node in selected.nodes() {
            let chunk = node.md(Some(&skip_refs));
            let trimmed = chunk.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_string());
            }
        }
        parts.join("\n\n")
    } else {
        doc.md(Some(&skip_refs)).trim().to_string()
    };

    if json_mode {
        let title = doc
            .select("title")
            .nodes()
            .first()
            .map(|n| n.text().trim().to_string())
            .unwrap_or_default();
        let payload = json!({
            "title": title,
            "markdown": md,
        });
        let encoded = serde_json::to_string_pretty(&payload)
            .map_err(|e| CliErr::msg(e.to_string()))?
            + "\n";
        if !write_output(output_file.as_deref(), stdout, encoded.as_bytes())? {
            return Ok(141);
        }
        return Ok(0);
    }

    let mut out = md;
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    if !write_output(output_file.as_deref(), stdout, out.as_bytes())? {
        return Ok(141);
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    const ARTICLE_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
  <title>WASI 0.3 Deep Dive</title>
  <meta name="author" content="Alice">
  <style>.ad { display: block; }</style>
</head>
<body>
  <header><nav><a href="/">Home</a> | <a href="/about">About</a></nav></header>
  <div class="ad">Buy our widgets now!</div>
  <article>
    <h1>WASI 0.3 Deep Dive</h1>
    <p>WebAssembly System Interface 0.3 introduces native async streams and futures across component boundaries, enabling clean composable sandboxes.</p>
    <p>Learn more in the <a href="/guide">developer guide</a> or inspect <code>wasi:cli/run@0.3.0</code> directly.</p>
    <ul>
      <li>Pure Rust components</li>
      <li>Zero C FFI friction</li>
    </ul>
  </article>
  <footer>Copyright 2026</footer>
  <script>console.log("ignore");</script>
</body>
</html>"#;

    fn run(args: &[&str], input: &str) -> (i32, String) {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let mut sin = Cursor::new(input.as_bytes());
        let mut sout = Vec::new();
        let code = run_html2md(&args, &mut sin, &mut sout).unwrap();
        (code, String::from_utf8(sout).unwrap())
    }

    #[test]
    fn html2md_selector_remove_and_base_url() {
        let (code, md) = run(
            &[
                "-s",
                "article",
                "-b",
                "https://nanocell.dev/docs/",
            ],
            ARTICLE_HTML,
        );
        assert_eq!(code, 0);
        assert!(md.contains("# WASI 0.3 Deep Dive"));
        assert!(md.contains("[developer guide](https://nanocell.dev/guide)"));
        assert!(md.contains("`wasi:cli/run@0.3.0`"));
        assert!(!md.contains("Buy our widgets"));
        assert!(!md.contains("console.log"));
    }

    #[test]
    fn html2md_readability_frontmatter_and_json() {
        let (code, md) = run(
            &["-R", "-m", "-b", "https://nanocell.dev/posts/wasi"],
            ARTICLE_HTML,
        );
        assert_eq!(code, 0);
        assert!(md.starts_with("---\n"));
        assert!(md.contains("title: \"WASI 0.3 Deep Dive\""));
        assert!(md.contains("WebAssembly System Interface 0.3"));
        assert!(!md.contains("Buy our widgets"));

        let (code, json_out) = run(
            &["-R", "--json", "-b", "https://nanocell.dev/posts/wasi"],
            ARTICLE_HTML,
        );
        assert_eq!(code, 0);
        let parsed: serde_json::Value = serde_json::from_str(&json_out).unwrap();
        assert_eq!(parsed["title"], "WASI 0.3 Deep Dive");
        assert!(
            parsed["markdown"]
                .as_str()
                .unwrap()
                .contains("WebAssembly System Interface 0.3")
        );
    }
}
