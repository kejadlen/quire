//! Syntax highlighting with tree-sitter.
//!
//! Output is HTML with `hl-*` classes rather than colors, so one rendering
//! works in light and dark. Each grammar loads on first use.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, mpsc};
use std::time::Duration;

use tree_sitter_highlight::{HighlightConfiguration, Highlighter, HtmlRenderer};
use tree_sitter_language::LanguageFn;

/// The query captures that get a class, and the attribute each one renders.
///
/// These are the classes of the Alabaster theme, which colors little on
/// purpose: keywords, calls, and variables keep the default text color. A name
/// also matches its dotted children, so `string` covers `string.special`.
const CAPTURES: [(&str, &str); 11] = [
    ("boolean", r#"class="hl-constant""#),
    ("comment", r#"class="hl-comment""#),
    ("constant", r#"class="hl-constant""#),
    ("definition", r#"class="hl-definition""#),
    ("escape", r#"class="hl-punctuation""#),
    ("float", r#"class="hl-constant""#),
    ("number", r#"class="hl-constant""#),
    ("punctuation", r#"class="hl-punctuation""#),
    ("string", r#"class="hl-string""#),
    ("string.escape", r#"class="hl-punctuation""#),
    ("text.title", r#"class="hl-definition""#),
];

struct Language {
    /// Names used by file detection, code fences, and grammar injections.
    names: &'static [&'static str],
    config: LazyLock<HighlightConfiguration>,
}

/// One of quire's own queries, from `quire-server/queries/`.
macro_rules! query {
    ($name:literal) => {
        include_str!(concat!("../../../queries/", $name, ".scm"))
    };
}

/// Where several highlight patterns match a node, the last one wins. Grammars
/// don't tell definitions from calls, so quire's queries follow theirs and do.
macro_rules! language {
    ($names:expr, $grammar:expr, $highlights:expr, $injections:expr $(,)?) => {
        Language {
            names: &$names,
            config: LazyLock::new(|| configure($names[0], $grammar, &$highlights, $injections)),
        }
    };
}

static LANGUAGES: [Language; 29] = [
    language!(
        ["shell", "bash", "sh", "zsh"],
        tree_sitter_bash::LANGUAGE,
        [tree_sitter_bash::HIGHLIGHT_QUERY, query!("bash")],
        ""
    ),
    language!(
        ["c"],
        tree_sitter_c::LANGUAGE,
        [tree_sitter_c::HIGHLIGHT_QUERY, query!("c")],
        ""
    ),
    language!(
        ["cpp", "c++"],
        tree_sitter_cpp::LANGUAGE,
        [
            tree_sitter_c::HIGHLIGHT_QUERY,
            tree_sitter_cpp::HIGHLIGHT_QUERY,
            query!("c"),
            query!("cpp")
        ],
        ""
    ),
    language!(
        ["css"],
        tree_sitter_css::LANGUAGE,
        [tree_sitter_css::HIGHLIGHTS_QUERY, query!("css")],
        ""
    ),
    language!(
        ["dockerfile", "containerfile"],
        tree_sitter_containerfile::LANGUAGE,
        [
            tree_sitter_containerfile::HIGHLIGHTS_QUERY,
            query!("dockerfile")
        ],
        tree_sitter_containerfile::INJECTIONS_QUERY
    ),
    language!(
        ["elisp", "emacs-lisp"],
        tree_sitter_elisp::LANGUAGE,
        [tree_sitter_elisp::HIGHLIGHTS_QUERY, query!("elisp")],
        ""
    ),
    language!(["fennel", "fnl"], FENNEL, [query!("fennel")], ""),
    language!(
        ["go", "golang"],
        tree_sitter_go::LANGUAGE,
        [tree_sitter_go::HIGHLIGHTS_QUERY, query!("go")],
        ""
    ),
    language!(
        ["hcl", "terraform", "tf"],
        tree_sitter_hcl::LANGUAGE,
        [query!("hcl")],
        ""
    ),
    language!(
        ["html"],
        tree_sitter_html::LANGUAGE,
        [tree_sitter_html::HIGHLIGHTS_QUERY],
        tree_sitter_html::INJECTIONS_QUERY
    ),
    language!(
        ["ini"],
        tree_sitter_ini::LANGUAGE,
        [tree_sitter_ini::HIGHLIGHTS_QUERY, query!("ini")],
        ""
    ),
    language!(
        ["java"],
        tree_sitter_java::LANGUAGE,
        [tree_sitter_java::HIGHLIGHTS_QUERY, query!("java")],
        ""
    ),
    language!(
        ["javascript", "js"],
        tree_sitter_javascript::LANGUAGE,
        [
            tree_sitter_javascript::HIGHLIGHT_QUERY,
            query!("javascript")
        ],
        tree_sitter_javascript::INJECTIONS_QUERY
    ),
    language!(
        ["jsx"],
        tree_sitter_javascript::LANGUAGE,
        [
            tree_sitter_javascript::HIGHLIGHT_QUERY,
            tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
            query!("javascript")
        ],
        tree_sitter_javascript::INJECTIONS_QUERY
    ),
    language!(
        ["json"],
        tree_sitter_json::LANGUAGE,
        [tree_sitter_json::HIGHLIGHTS_QUERY],
        ""
    ),
    language!(
        ["lua"],
        tree_sitter_lua::LANGUAGE,
        [tree_sitter_lua::HIGHLIGHTS_QUERY, query!("lua")],
        tree_sitter_lua::INJECTIONS_QUERY
    ),
    language!(
        ["makefile", "make"],
        tree_sitter_make::LANGUAGE,
        [tree_sitter_make::HIGHLIGHTS_QUERY, query!("make")],
        ""
    ),
    language!(
        ["markdown", "md"],
        tree_sitter_md::LANGUAGE,
        [tree_sitter_md::HIGHLIGHT_QUERY_BLOCK],
        tree_sitter_md::INJECTION_QUERY_BLOCK
    ),
    // Injected by the markdown grammar for the text inside blocks.
    language!(
        ["markdown_inline"],
        tree_sitter_md::INLINE_LANGUAGE,
        [tree_sitter_md::HIGHLIGHT_QUERY_INLINE],
        tree_sitter_md::INJECTION_QUERY_INLINE
    ),
    language!(
        ["nix"],
        tree_sitter_nix::LANGUAGE,
        [tree_sitter_nix::HIGHLIGHTS_QUERY, query!("nix")],
        tree_sitter_nix::INJECTIONS_QUERY
    ),
    language!(
        ["python", "py"],
        tree_sitter_python::LANGUAGE,
        [tree_sitter_python::HIGHLIGHTS_QUERY, query!("python")],
        ""
    ),
    language!(
        ["ruby", "rb"],
        tree_sitter_ruby::LANGUAGE,
        [tree_sitter_ruby::HIGHLIGHTS_QUERY, query!("ruby")],
        ""
    ),
    language!(
        ["rust", "rs"],
        tree_sitter_rust::LANGUAGE,
        [tree_sitter_rust::HIGHLIGHTS_QUERY, query!("rust")],
        tree_sitter_rust::INJECTIONS_QUERY
    ),
    language!(
        ["sql"],
        tree_sitter_sequel::LANGUAGE,
        [tree_sitter_sequel::HIGHLIGHTS_QUERY, query!("sql")],
        ""
    ),
    language!(
        ["toml"],
        tree_sitter_toml_ng::LANGUAGE,
        [tree_sitter_toml_ng::HIGHLIGHTS_QUERY, query!("toml")],
        ""
    ),
    language!(
        ["typescript", "ts"],
        tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
        [
            tree_sitter_javascript::HIGHLIGHT_QUERY,
            tree_sitter_typescript::HIGHLIGHTS_QUERY,
            query!("javascript"),
            query!("typescript")
        ],
        tree_sitter_javascript::INJECTIONS_QUERY
    ),
    language!(
        ["tsx"],
        tree_sitter_typescript::LANGUAGE_TSX,
        [
            tree_sitter_javascript::HIGHLIGHT_QUERY,
            tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
            tree_sitter_typescript::HIGHLIGHTS_QUERY,
            query!("javascript"),
            query!("typescript")
        ],
        tree_sitter_javascript::INJECTIONS_QUERY
    ),
    language!(
        ["xml"],
        tree_sitter_xml::LANGUAGE_XML,
        [tree_sitter_xml::XML_HIGHLIGHT_QUERY],
        ""
    ),
    language!(
        ["yaml", "yml"],
        tree_sitter_yaml::LANGUAGE,
        [tree_sitter_yaml::HIGHLIGHTS_QUERY],
        ""
    ),
];

unsafe extern "C" {
    fn tree_sitter_fennel() -> *const ();
}

/// The vendored Fennel grammar, compiled by `build.rs`.
// SAFETY: `tree_sitter_fennel` is the entry point tree-sitter generates,
// which returns a pointer to a static language definition.
const FENNEL: LanguageFn = unsafe { LanguageFn::from_raw(tree_sitter_fennel) };

fn configure(
    name: &str,
    grammar: LanguageFn,
    highlights: &[&str],
    injections: &str,
) -> HighlightConfiguration {
    let mut config =
        HighlightConfiguration::new(grammar.into(), name, &highlights.join("\n"), injections, "")
            .expect("bundled query should match its grammar");
    config.configure(&CAPTURES.map(|(name, _)| name));
    config
}

fn find(name: &str) -> Option<&'static HighlightConfiguration> {
    LANGUAGES
        .iter()
        .find(|language| language.names.contains(&name))
        .map(|language| &*language.config)
}

/// How long to wait for one file. Ordinary files need milliseconds, but deep
/// nesting and long runs of unclosed brackets take quadratic time.
const BUDGET: Duration = Duration::from_secs(1);

/// Larger files aren't highlighted. This bounds how long a worker that missed
/// its budget can keep running.
const MAX_BYTES: usize = 256 * 1024;

/// Render source as HTML, one string per line without its newline.
///
/// Spans never cross lines: a token that does is closed and reopened. Text is
/// escaped and left plain if its language is unknown, or if it's too large or
/// too slow to highlight.
pub fn lines(language: &str, source: &str) -> Vec<String> {
    lines_within(BUDGET, language, source)
}

fn lines_within(budget: Duration, language: &str, source: &str) -> Vec<String> {
    let span = tracing::info_span!(
        "highlight",
        language,
        bytes = source.len(),
        plain_reason = tracing::field::Empty,
    );
    let _entered = span.enter();

    try_lines(budget, language, source).unwrap_or_else(|reason| {
        span.record("plain_reason", tracing::field::display(&reason));
        if matches!(reason, Plain::TimedOut | Plain::Failed) {
            tracing::warn!("couldn't highlight file, showing plain text");
        }
        source.lines().map(super::format::html_escape).collect()
    })
}

/// Why source was left plain.
#[derive(Debug, thiserror::Error)]
enum Plain {
    #[error("unknown language")]
    UnknownLanguage,
    #[error("too large")]
    TooLarge,
    #[error("timed out")]
    TimedOut,
    #[error("highlighter failed")]
    Failed,
}

fn try_lines(budget: Duration, language: &str, source: &str) -> Result<Vec<String>, Plain> {
    let config = find(language).ok_or(Plain::UnknownLanguage)?;
    if source.len() > MAX_BYTES {
        return Err(Plain::TooLarge);
    }
    // A crash in a grammar takes the process down, and this is then the last
    // line logged, with the request's path.
    tracing::debug!("highlighting");
    highlight_within(budget, config, source)
}

/// Highlight on a separate thread, giving up on it after `budget`.
///
/// Giving up sets the cancellation flag, but tree-sitter-highlight doesn't
/// check it while running a query, so the thread may outlive this call.
fn highlight_within(
    budget: Duration,
    config: &'static HighlightConfiguration,
    source: &str,
) -> Result<Vec<String>, Plain> {
    let cancel = Arc::new(AtomicUsize::new(0));
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn({
        let cancel = Arc::clone(&cancel);
        let source = source.to_string();
        move || {
            // The receiver is gone if the budget ran out.
            let _ = sender.send(highlight(config, &source, &cancel));
        }
    });
    let result = receiver.recv_timeout(budget);
    cancel.store(1, Ordering::Relaxed);
    match result {
        Ok(lines) => lines.ok_or(Plain::Failed),
        Err(mpsc::RecvTimeoutError::Timeout) => Err(Plain::TimedOut),
        // The worker panicked, which the panic hook has reported.
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(Plain::Failed),
    }
}

/// Returns `None` if cancelled or if tree-sitter rejects the source.
fn highlight(
    config: &'static HighlightConfiguration,
    source: &str,
    cancel: &AtomicUsize,
) -> Option<Vec<String>> {
    let mut highlighter = Highlighter::new();
    let events = highlighter
        .highlight(config, source.as_bytes(), None, Some(cancel), |name| {
            find(name)
        })
        .ok()?;
    let mut renderer = HtmlRenderer::new();
    renderer
        .render(events, source.as_bytes(), &|highlight, html| {
            html.extend_from_slice(CAPTURES[highlight.0].1.as_bytes());
        })
        .ok()?;
    Some(
        renderer
            .lines()
            // A span that closes after the last newline leaves an extra line.
            .take(source.lines().count())
            .map(|line| line.trim_end_matches('\n').to_string())
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use regex::Regex;

    use super::*;

    #[test]
    fn every_grammar_loads_with_its_queries() {
        for language in &LANGUAGES {
            LazyLock::force(&language.config);
        }
    }

    /// The colored tokens as `class:text`, leaving out punctuation.
    fn spans(language: &str, source: &str) -> Vec<String> {
        let html = lines(language, source).join("\n");
        let punctuation = Regex::new(r#"<span class="hl-punctuation">([^<]*)</span>"#).unwrap();
        let html = punctuation.replace_all(&html, "$1");
        Regex::new(r#"<span class="hl-([a-z]+)">([^<]*)</span>"#)
            .unwrap()
            .captures_iter(&html)
            .filter(|span| &span[1] != "punctuation")
            .map(|span| format!("{}:{}", &span[1], &span[2]))
            .collect()
    }

    #[test]
    fn colors_definitions_but_not_calls_or_keywords() {
        for (language, source, expected) in [
            ("c", "int *f(int a) { return g(a); }", "f"),
            ("cpp", "class A { int f() { return g(); } };", "A f"),
            ("dockerfile", "FROM base AS build", "build"),
            ("elisp", "(defun f () (g))", "f"),
            ("fennel", "(local a b) (fn f [] (g))", "a f"),
            ("go", "func f() { g() }", "f"),
            ("ini", "[a]", "a"),
            ("java", "class A { void f() { g(); } }", "A f"),
            ("javascript", "const a = b; function f() { g(); }", "a f"),
            ("lua", "function f() g() end", "f"),
            ("makefile", "a: b\n\tc\n", "a"),
            ("markdown", "# a\n\nb", "a"),
            ("python", "class A:\n    def f(self): g()", "A f"),
            ("ruby", "class A\n  def f = g()\nend", "A f"),
            ("rust", "struct A; fn f() { g() }", "A f"),
            ("shell", "f() { g; }", "f"),
            ("sql", "CREATE TABLE a (b TEXT);", "a"),
            ("toml", "[a]\nb = c", "a"),
            ("tsx", "function f() { return <p>a</p>; }", "f"),
            (
                "typescript",
                "interface A {} class B { f() { g(); } }",
                "A B f",
            ),
        ] {
            let expected: Vec<_> = expected
                .split(' ')
                .map(|name| format!("definition:{name}"))
                .collect();
            assert_eq!(spans(language, source), expected, "{language}");
        }
    }

    #[test]
    fn colors_comments_strings_and_constants() {
        for (language, source, expected) in [
            (
                "css",
                "a { color: #fff; } /* b */",
                ["constant:#fff", "comment:/* b */"].as_slice(),
            ),
            (
                "fennel",
                "(f :a 1 nil) ; b",
                &["string::a", "constant:1", "constant:nil", "comment:; b"],
            ),
            ("hcl", "a = 1 # b", &["constant:1", "comment:# b"]),
            ("json", r#"[true, 1]"#, &["constant:true", "constant:1"]),
            (
                "nix",
                "[ true 1 ] # a",
                &["constant:true", "constant:1", "comment:# a"],
            ),
            (
                "ruby",
                "f :a, 'b' # c",
                &["constant::a", "string:&#39;b&#39;", "comment:# c"],
            ),
            ("xml", "<!-- a --><b/>", &["comment:&lt;!-- a --&gt;"]),
            ("yaml", "a: 1 # b", &["constant:1", "comment:# b"]),
        ] {
            assert_eq!(spans(language, source), expected, "{language}");
        }
    }

    #[test]
    fn reopens_spans_on_each_line() {
        assert_eq!(
            lines("rust", "/* a\nb */\n"),
            [
                r#"<span class="hl-comment">/* a</span>"#,
                r#"<span class="hl-comment">b */</span>"#,
            ]
        );
    }

    #[test]
    fn highlights_languages_embedded_in_markdown() {
        assert_eq!(
            spans("markdown", "```rust\nlet x = 1;\n```\n"),
            ["constant:1"]
        );
    }

    #[test]
    fn returns_one_entry_per_source_line() {
        for source in ["```\na\n```\n", "# a", "# a\r\n\r\nb\r\n", "\n\n"] {
            assert_eq!(
                lines("markdown", source).len(),
                source.lines().count(),
                "{source:?}"
            );
        }
    }

    #[test]
    fn escapes_markup_in_known_and_unknown_languages() {
        let source = r#"<b a="1">&'"#;
        let escaped = "&lt;b a=&quot;1&quot;&gt;&amp;&#39;";
        assert_eq!(lines("no-such-language", source), [escaped]);
        assert_eq!(lines("fennel", "<&>"), ["&lt;&amp;&gt;"]);
    }

    /// Crashes the process without the tree-sitter-bash patch in Cargo.toml.
    #[test]
    fn shell_braces_before_high_code_points_do_not_crash() {
        assert_eq!(lines("shell", "''{\u{10FFFF}").len(), 1);
    }

    #[test]
    fn leaves_slow_files_plain() {
        let source = "(".repeat(20_000);
        assert_eq!(
            lines_within(Duration::from_millis(1), "fennel", &source),
            [source]
        );
    }

    #[test]
    fn traces_why_source_was_left_plain() {
        use tracing_subscriber::fmt::format::FmtSpan;

        let large = "1".repeat(MAX_BYTES + 1);
        let slow = "(".repeat(20_000);
        for (language, source, reason, warns) in [
            ("rust", "a", None, false),
            ("no-such-language", "a", Some("unknown language"), false),
            ("json", large.as_str(), Some("too large"), false),
            ("fennel", slow.as_str(), Some("timed out"), true),
        ] {
            let (log, writer) = crate::quire::web::test_log::buffer();
            let subscriber = tracing_subscriber::fmt()
                .with_writer(writer)
                .with_span_events(FmtSpan::CLOSE)
                .finish();
            // Loading a grammar doesn't count against the budget.
            find(language);
            let budget = Duration::from_millis(if warns { 1 } else { 1000 });
            tracing::subscriber::with_default(subscriber, || {
                lines_within(budget, language, source)
            });

            let log = log.text();
            assert!(log.contains(&format!("bytes={}", source.len())), "{log}");
            match reason {
                Some(reason) => {
                    assert!(log.contains(&format!("plain_reason={reason}")), "{log}")
                }
                None => assert!(!log.contains("plain_reason"), "{log}"),
            }
            assert_eq!(log.contains("WARN"), warns, "{log}");
        }
    }

    #[test]
    fn leaves_large_files_plain() {
        let fits = "1".repeat(MAX_BYTES);
        let too_large = "1".repeat(MAX_BYTES + 1);
        assert_eq!(
            lines("json", &fits),
            [format!(r#"<span class="hl-constant">{fits}</span>"#)]
        );
        assert_eq!(lines("json", &too_large), [too_large]);
    }
}
