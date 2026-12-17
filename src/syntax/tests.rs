#![cfg(feature = "treesitter")]

use super::loader::LanguageLoader;
use super::{build_syntax, Syntax};
use crate::buffer::TextBuffer;
use std::ops::Range;
use std::sync::Arc;
use tree_sitter::Query;

fn buffer(text: &str) -> TextBuffer {
    let mut buffer = TextBuffer::new(text.len() + 64).unwrap();
    crate::document::ops::Edit::type_text(text).apply_to(&mut buffer);
    buffer
}

fn syntax(loader: &Arc<LanguageLoader>, language: &str, buffer: &TextBuffer) -> Syntax {
    let grammar = loader.load_language(language).unwrap();
    let query = loader.load_query(language, "highlights").unwrap();
    let query = Arc::new(Query::new(&grammar.language, &query).unwrap());
    let mut syntax = build_syntax(grammar, Some(query), loader);
    assert!(syntax.incremental_parse(buffer));
    syntax
}

fn point(text: &str, byte: usize) -> (usize, usize) {
    let prefix = &text[..byte];
    let row = prefix.bytes().filter(|&b| b == b'\n').count();
    let column = prefix
        .rfind('\n')
        .map_or(byte, |newline| byte - newline - 1);
    (row, column)
}

fn edit(
    syntax: &mut Syntax,
    buffer: &mut TextBuffer,
    text: &mut String,
    range: Range<usize>,
    replacement: &str,
) {
    let old_end_point = point(text, range.end);
    let start_char = text[..range.start].chars().count();
    let old_chars = text[range.clone()].chars().count();
    if old_chars > 0 {
        assert!(
            crate::document::ops::Edit::delete(start_char..start_char + old_chars).apply_to(buffer)
        );
    }
    assert!(crate::document::ops::standalone::place_cursor(
        buffer, start_char
    ));
    crate::document::ops::Edit::type_text(replacement).apply_to(buffer);
    text.replace_range(range.clone(), replacement);
    syntax.notify_edit(
        buffer,
        range.start,
        range.end,
        range.start + replacement.len(),
        old_end_point,
    );
}

fn paint(captures: &[(Range<usize>, String)], viewport: Range<usize>) -> Vec<Option<&str>> {
    let mut painted = vec![None; viewport.len()];
    for (range, name) in captures {
        for byte in range.start.max(viewport.start)..range.end.min(viewport.end) {
            painted[byte - viewport.start].get_or_insert(name.as_str());
        }
    }
    painted
}

fn assert_matches_fresh(
    incremental: &mut Syntax,
    loader: &Arc<LanguageLoader>,
    language: &str,
    buffer: &TextBuffer,
    len: usize,
    viewport: Range<usize>,
) {
    let mut fresh = syntax(loader, language, buffer);
    let all = fresh.injection_highlights_named(buffer, 0..len);
    let actual = incremental.injection_highlights_named(buffer, viewport.clone());
    assert_eq!(
        paint(&actual, viewport.clone()),
        paint(&all, viewport.clone())
    );
    assert_eq!(actual, fresh.injection_highlights_named(buffer, viewport));
}

#[test]
fn html_closing_comment_refreshes_injection_captures_before_edit() {
    let loader = Arc::new(LanguageLoader::new(".".into()));
    let mut text = format!(
        "<script>\n/*\n{}const visible = 7;\n</script>\n",
        "comment payload\n".repeat(900),
    );
    let mut buffer = buffer(&text);
    let mut syntax = syntax(&loader, "html", &buffer);
    let _ = syntax.highlights(&buffer, 0..text.len());
    let _ = syntax.injection_highlights_named(&buffer, 0..text.len());

    let close = text.find("const visible").unwrap();
    edit(&mut syntax, &mut buffer, &mut text, close..close, "*/\n");
    assert!(syntax.incremental_parse(&buffer));

    let deep = 9000..9100;
    let captures = syntax.injection_highlights_named(&buffer, deep.clone());
    assert!(paint(&captures, deep.clone())
        .iter()
        .all(|name| name.is_some_and(|name| name.starts_with("comment"))));
    assert_matches_fresh(&mut syntax, &loader, "html", &buffer, text.len(), deep);
    assert_matches_fresh(
        &mut syntax,
        &loader,
        "html",
        &buffer,
        text.len(),
        0..text.len(),
    );
}

#[test]
fn html_removing_script_drops_cached_injection_and_moves_survivor() {
    let loader = Arc::new(LanguageLoader::new(".".into()));
    let mut text = format!(
        "<p>before</p>\n<script>\n{}</script>\n<p>after</p>\n<script>\nconst survivor = 7;\n</script>\n",
        "const removed = 1;\n".repeat(700),
    );
    let mut buffer = buffer(&text);
    let mut syntax = syntax(&loader, "html", &buffer);
    let _ = syntax.highlights(&buffer, 0..text.len());
    assert_ne!(
        syntax.injection_highlights_named(&buffer, 0..text.len()),
        Vec::new()
    );

    let start = text.find("<script>").unwrap();
    let end = text.find("</script>\n").unwrap() + "</script>\n".len();
    edit(&mut syntax, &mut buffer, &mut text, start..end, "");
    assert!(syntax.incremental_parse(&buffer));

    let captures = syntax.injection_highlights_named(&buffer, 0..text.len());
    let survivor = text.find("7;").unwrap();
    assert!(captures
        .iter()
        .any(|(range, name)| range.contains(&survivor) && name.starts_with("number")));
    let content = text.find("const survivor").unwrap();
    assert!(captures.iter().all(|(range, _)| range.start >= content));
    assert_matches_fresh(
        &mut syntax,
        &loader,
        "html",
        &buffer,
        text.len(),
        0..text.len(),
    );
}

#[test]
fn markdown_deep_fenced_rust_capture_disappears_when_language_changes() {
    let loader = Arc::new(LanguageLoader::new(".".into()));
    let mut text = format!(
        "# Example\n\n```rust\nconst MESSAGE: &str = r#\"\n{}\"#;\n```\n",
        "a long raw string payload\n".repeat(600),
    );
    let mut buffer = buffer(&text);
    let mut syntax = syntax(&loader, "markdown", &buffer);
    let deep = 10000..10100;
    let captures = syntax.injection_highlights_named(&buffer, deep.clone());
    assert!(paint(&captures, deep.clone())
        .iter()
        .all(|name| name.is_some_and(|name| name.starts_with("string"))));
    assert_matches_fresh(&mut syntax, &loader, "markdown", &buffer, text.len(), deep);
    let _ = syntax.highlights(&buffer, 0..text.len());
    let _ = syntax.injection_highlights_named(&buffer, 0..text.len());

    let language = text.find("rust").unwrap();
    edit(
        &mut syntax,
        &mut buffer,
        &mut text,
        language..language + "rust".len(),
        "text",
    );
    assert!(syntax.incremental_parse(&buffer));
    assert_eq!(
        syntax.injection_highlights_named(&buffer, 0..text.len()),
        Vec::new()
    );
    assert_matches_fresh(
        &mut syntax,
        &loader,
        "markdown",
        &buffer,
        text.len(),
        0..text.len(),
    );
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % n as u64).unwrap()
    }
}

fn assert_cache_matches_uncached(syntax: &mut Syntax, buffer: &TextBuffer, range: Range<usize>) {
    let mut uncached = syntax.uncached();
    assert_eq!(
        syntax.highlights(buffer, range.clone()),
        uncached.highlights(buffer, range.clone()),
        "host highlights in {range:?}"
    );
    assert_eq!(
        syntax.injection_highlights_named(buffer, range.clone()),
        uncached.injection_highlights_named(buffer, range.clone()),
        "injection highlights in {range:?}"
    );
}

fn random_window(rng: &mut Rng, len: usize) -> Range<usize> {
    let start = rng.below(len + 1);
    start..(start + 1 + rng.below(1500)).min(len)
}

fn randomized_edits_match_fresh(language: &str, mut text: String, tokens: &[&str], steps: usize) {
    let loader = Arc::new(LanguageLoader::new(".".into()));
    let mut buffer = buffer(&text);
    let mut syntax = syntax(&loader, language, &buffer);
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let _ = syntax.highlights(&buffer, 0..text.len());
    let _ = syntax.injection_highlights_named(&buffer, 0..text.len());

    for step in 0..steps {
        for _ in 0..=rng.below(4) {
            let at = rng.below(text.len() + 1);
            if at < text.len() && rng.below(3) == 0 {
                let end = (at + 1 + rng.below(40)).min(text.len());
                edit(&mut syntax, &mut buffer, &mut text, at..end, "");
            } else {
                let token = tokens[rng.below(tokens.len())];
                edit(&mut syntax, &mut buffer, &mut text, at..at, token);
            }
            let window = random_window(&mut rng, text.len());
            assert_cache_matches_uncached(&mut syntax, &buffer, window);
        }

        assert!(syntax.incremental_parse(&buffer));
        let window = random_window(&mut rng, text.len());
        assert_cache_matches_uncached(&mut syntax, &buffer, window);
        if step % 4 == 3 {
            let mut fresh = self::syntax(&loader, language, &buffer);
            let all = 0..text.len();
            assert_eq!(
                syntax.highlights(&buffer, all.clone()),
                fresh.highlights(&buffer, all.clone()),
                "host highlights after step {step}"
            );
            assert_eq!(
                syntax.injection_highlights_named(&buffer, all.clone()),
                fresh.injection_highlights_named(&buffer, all),
                "injection highlights after step {step}"
            );
        }
    }
}

#[test]
fn randomized_rust_edits_keep_cached_highlights_equal_to_fresh() {
    use std::fmt::Write;

    let text = (0..140).fold(String::new(), |mut out, i| {
        let _ = writeln!(
            out,
            "/// Doc {i}\nfn f{i}(x: u32) -> &'static str {{\n    // note {i}\n    let s = \"v{i}\"; /* c */\n    if x > {i} {{ s }} else {{ CONST_{i} }}\n}}"
        );
        out
    });
    randomized_edits_match_fresh(
        "rust",
        text,
        &[
            "\"",
            "/*",
            "*/",
            "//",
            "\n",
            "'",
            "r#\"",
            "\"#",
            "{",
            "}",
            "(",
            ")",
            "x",
            " ",
            "\\",
            "let a = 1;",
            "fn g() {}",
            "/// doc\n",
            "CONST",
            "b'",
            "#[attr]",
            "m!()",
        ],
        160,
    );
}

#[test]
fn randomized_markdown_edits_keep_injected_highlights_equal_to_fresh() {
    use std::fmt::Write;

    let text = (0..60).fold(String::from("# Title\n\n"), |mut out, i| {
        let _ = writeln!(
            out,
            "Para {i} with `code` and *em*.\n\n```rust\nfn f{i}() {{ let s = \"v{i}\"; /* c */ }}\n```\n"
        );
        out
    });
    randomized_edits_match_fresh(
        "markdown",
        text,
        &[
            "```",
            "```rust\n",
            "\n",
            "*",
            "`",
            "\"",
            "/*",
            "*/",
            "# ",
            "x",
            " ",
            "let a = 1;",
            "```\n",
        ],
        80,
    );
}

#[test]
fn nested_capture_wins_over_the_capture_around_it() {
    let loader = Arc::new(LanguageLoader::new(".".into()));
    let text = "fn f() { let s = \"a\\nb\"; }\n";
    let buffer = buffer(text);
    let mut syntax = syntax(&loader, "rust", &buffer);
    let names: Vec<String> = syntax
        .capture_names()
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    let spans = syntax.highlights(&buffer, 0..text.len());
    let name_at = |byte: usize| {
        spans
            .iter()
            .find(|(r, _)| r.contains(&byte))
            .map(|(_, c)| names[*c as usize].as_str())
    };

    let escape = text.find("\\n").unwrap();
    assert_eq!(name_at(escape - 1), Some("string"));
    assert_eq!(name_at(escape), Some("escape"));
    assert_eq!(name_at(escape + 2), Some("string"));
    assert!(
        spans.windows(2).all(|w| w[0].0.end <= w[1].0.start),
        "spans must be sorted and non-overlapping: {spans:?}"
    );
}
