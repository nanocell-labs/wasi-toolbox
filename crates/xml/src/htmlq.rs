use std::io::{Read, Write};

use dom_smoothie::dom_query::Document;
use lexopt::prelude::*;
use serde_json::{Map as JsonMap, Value as JsonValue, json};

use crate::html_common::{
    CliErr, CliResult, compile_selector, lexopt_os, lexopt_str, parse_base_url, read_html_input,
    remove_matching_nodes, rewrite_base_urls, write_output,
};

pub fn run_htmlq<R: Read, W: Write>(args: &[String], stdin: &mut R, stdout: &mut W) -> CliResult {
    let mut input_file: Option<String> = None;
    let mut output_file: Option<String> = None;
    let mut attribute: Option<String> = None;
    let mut text_only = false;
    let mut formatted_text = false;
    let mut inner_html = false;
    let mut ignore_whitespace = false;
    let mut remove_nodes: Vec<String> = Vec::new();
    let mut base_url: Option<String> = None;
    let mut json_mode = false;
    let mut count_only = false;
    let mut limit: Option<usize> = None;
    let mut selectors: Vec<String> = Vec::new();

    let mut parser = lexopt::Parser::from_args(args.iter());
    while let Some(arg) = parser.next()? {
        match arg {
            Short('f') | Long("filename") => input_file = Some(lexopt_str(&mut parser)?),
            Short('o') | Long("output") => output_file = Some(lexopt_str(&mut parser)?),
            Short('a') | Long("attribute") => attribute = Some(lexopt_str(&mut parser)?),
            Short('t') | Long("text") => text_only = true,
            Long("formatted") => {
                text_only = true;
                formatted_text = true;
            }
            Short('i') | Long("inner") => inner_html = true,
            Short('w') | Long("ignore-whitespace") => ignore_whitespace = true,
            Short('r') | Long("remove-nodes") => remove_nodes.push(lexopt_str(&mut parser)?),
            Short('b') | Long("base") => base_url = Some(lexopt_str(&mut parser)?),
            Long("json") => json_mode = true,
            Short('c') | Long("count") => count_only = true,
            Long("first") => limit = Some(1),
            Short('n') | Long("limit") => {
                let raw = lexopt_str(&mut parser)?;
                let n: usize = raw
                    .parse()
                    .map_err(|_| CliErr::msg(format!("invalid limit '{raw}'")))?;
                limit = Some(n);
            }
            Short('h') | Long("help") => {
                let help = "Usage: htmlq [OPTIONS] [SELECTOR...]\n\n\
Query and extract content from HTML5 documents using CSS selectors.\n\n\
Options:\n\
  -f, --filename <FILE>       Input HTML file (default: stdin)\n\
  -o, --output <FILE>         Output file (default: stdout)\n\
  -a, --attribute <ATTR>      Only return this attribute from matched elements\n\
  -t, --text                  Output only text content inside matched elements\n\
      --formatted             Like --text, with whitespace normalized\n\
  -i, --inner                 Output inner HTML instead of outer HTML\n\
  -w, --ignore-whitespace     Skip empty or whitespace-only text results\n\
  -r, --remove-nodes <SEL>    Remove nodes matching CSS selector (repeatable)\n\
  -b, --base <URL>            Resolve relative links/assets against base URL\n\
      --first                 Return only the first matched element\n\
  -n, --limit <N>             Return at most N matched elements\n\
  -c, --count                 Print only the count of matched elements\n\
      --json                  Output matched elements as JSON array\n\
  -V, --version               Print version\n\
  -h, --help                  Show this help\n";
                let _ = write_output(output_file.as_deref(), stdout, help.as_bytes())?;
                return Ok(0);
            }
            Short('V') | Long("version") => {
                let _ = write_output(
                    output_file.as_deref(),
                    stdout,
                    b"htmlq (nanocell-html dom_query) 0.3.0\n",
                )?;
                return Ok(0);
            }
            Value(val) => selectors.push(lexopt_os(val)?),
            other => return Err(other.unexpected().into()),
        }
    }

    let parsed_base = match base_url.as_deref() {
        Some(raw) => Some(parse_base_url(raw)?),
        None => None,
    };

    let selector_str = if selectors.is_empty() {
        "html".to_string()
    } else {
        selectors.join(", ")
    };
    let matcher = compile_selector(&selector_str)?;

    let html = read_html_input(input_file.as_deref(), stdin)?;
    let doc = Document::from(html);

    if let Some(ref base) = parsed_base {
        rewrite_base_urls(&doc, base);
    }
    if !remove_nodes.is_empty() {
        remove_matching_nodes(&doc, &remove_nodes)?;
    }

    let selection = doc.select_matcher(&matcher);
    let mut nodes: Vec<_> = selection.nodes().to_vec();
    if let Some(max) = limit {
        nodes.truncate(max);
    }

    if count_only {
        let out = format!("{}\n", nodes.len());
        if !write_output(output_file.as_deref(), stdout, out.as_bytes())? {
            return Ok(141);
        }
        return Ok(0);
    }

    if json_mode {
        let mut items = Vec::with_capacity(nodes.len());
        for node in &nodes {
            let mut attrs = JsonMap::new();
            for attr in node.attrs() {
                attrs.insert(
                    attr.name.local.to_string(),
                    JsonValue::String(attr.value.to_string()),
                );
            }
            let tag = node
                .node_name()
                .map(|n| n.to_string())
                .unwrap_or_default();
            let text = if formatted_text {
                node.formatted_text().to_string()
            } else {
                node.text().to_string()
            };
            let html_val = if inner_html {
                node.inner_html().to_string()
            } else {
                node.html().to_string()
            };
            if let Some(ref attr_name) = attribute {
                if let Some(val) = node.attr(attr_name) {
                    items.push(JsonValue::String(val.to_string()));
                }
            } else {
                items.push(json!({
                    "tag": tag,
                    "attrs": attrs,
                    "text": text,
                    "html": html_val,
                }));
            }
        }
        let encoded = serde_json::to_string_pretty(&items)
            .map_err(|e| CliErr::msg(e.to_string()))?
            + "\n";
        if !write_output(output_file.as_deref(), stdout, encoded.as_bytes())? {
            return Ok(141);
        }
        return Ok(0);
    }

    let mut out = String::new();
    for node in &nodes {
        if let Some(ref attr_name) = attribute {
            if let Some(val) = node.attr(attr_name) {
                if ignore_whitespace && val.trim().is_empty() {
                    continue;
                }
                out.push_str(&val);
                out.push('\n');
            }
        } else if text_only {
            let txt = if formatted_text {
                node.formatted_text()
            } else {
                node.text()
            };
            if ignore_whitespace && txt.trim().is_empty() {
                continue;
            }
            out.push_str(&txt);
            if !txt.ends_with('\n') {
                out.push('\n');
            }
        } else {
            let snippet = if inner_html {
                node.inner_html()
            } else {
                node.html()
            };
            if ignore_whitespace && snippet.trim().is_empty() {
                continue;
            }
            out.push_str(&snippet);
            if !snippet.ends_with('\n') {
                out.push('\n');
            }
        }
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

    const SAMPLE_HTML: &str = r#"<!doctype html>
<html>
<head><title>Demo Page</title></head>
<body>
  <nav><a href="/home">Home</a></nav>
  <main>
    <h1>Welcome</h1>
    <p class="intro">Hello <b>WASI</b>!</p>
    <ul class="links">
      <li><a href="/docs/intro">Docs</a></li>
      <li><a href="https://example.org/ext">External</a></li>
    </ul>
    <script>var x = 1 < 2 && 3 > 1;</script>
  </main>
</body>
</html>"#;

    fn run(args: &[&str], input: &str) -> (i32, String) {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let mut sin = Cursor::new(input.as_bytes());
        let mut sout = Vec::new();
        let code = run_htmlq(&args, &mut sin, &mut sout).unwrap();
        (code, String::from_utf8(sout).unwrap())
    }

    #[test]
    fn htmlq_text_attr_base_remove_and_json() {
        let (code, text) = run(&["-t", "h1, .intro"], SAMPLE_HTML);
        assert_eq!(code, 0);
        assert_eq!(text, "Welcome\nHello WASI!\n");

        let (code, links) = run(
            &["-b", "https://nanocell.dev/blog/", "-r", "nav", "-a", "href", "a"],
            SAMPLE_HTML,
        );
        assert_eq!(code, 0);
        assert_eq!(
            links,
            "https://nanocell.dev/docs/intro\nhttps://example.org/ext\n"
        );

        let (code, count) = run(&["-c", "li"], SAMPLE_HTML);
        assert_eq!(code, 0);
        assert_eq!(count, "2\n");

        let (code, json_out) = run(&["--json", "--first", "ul.links a"], SAMPLE_HTML);
        assert_eq!(code, 0);
        let parsed: JsonValue = serde_json::from_str(&json_out).unwrap();
        assert_eq!(parsed.as_array().unwrap().len(), 1);
        assert_eq!(parsed[0]["tag"], "a");
        assert_eq!(parsed[0]["attrs"]["href"], "/docs/intro");
        assert_eq!(parsed[0]["text"], "Docs");
    }
}
