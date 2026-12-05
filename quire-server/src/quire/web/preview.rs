//! Link-preview metadata (Open Graph / Twitter card tags).
//!
//! Slack, Discord, and friends unfurl a pasted link by fetching the page
//! without JS and reading `og:*` meta tags out of `<head>`. They never see
//! the URL fragment, so a `#L10-L20` permalink can't tell the server which
//! lines were linked; the file view mirrors the selection into a `?lines=`
//! query parameter for that reason, and this module turns it into a
//! snippet.

/// Longest description we emit. Discord truncates around 350 characters
/// and Slack shows less, so anything past this is wasted bytes.
const MAX_DESCRIPTION_CHARS: usize = 300;

/// Most lines of code a snippet description carries.
const MAX_SNIPPET_LINES: usize = 12;

/// Values for the link-preview meta tags rendered by `_meta.html`.
pub struct PageMeta {
    pub title: String,
    /// Empty means no description tag is emitted.
    pub description: String,
    /// Absolute canonical URL for `og:url`.
    pub url: String,
}

impl PageMeta {
    /// Build preview metadata for the page at `path` (absolute, starting
    /// with `/`) on `host`. The description is truncated to fit unfurlers.
    pub fn new(host: &str, path: &str, title: impl Into<String>, description: &str) -> Self {
        Self {
            title: title.into(),
            description: truncate(description, MAX_DESCRIPTION_CHARS),
            url: format!("https://{host}{path}"),
        }
    }
}

/// An inclusive, 1-based line range selected in the file view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineRange {
    pub start: usize,
    pub end: usize,
}

impl LineRange {
    /// Parse the `lines` query value: `"42"` or `"10-20"`. Reversed ranges
    /// are normalized; zero and garbage are rejected.
    pub fn parse(s: &str) -> Option<Self> {
        let (a, b) = match s.split_once('-') {
            Some((a, b)) => (a, b),
            None => (s, s),
        };
        let a: usize = a.trim().parse().ok()?;
        let b: usize = b.trim().parse().ok()?;
        if a == 0 || b == 0 {
            return None;
        }
        Some(Self {
            start: a.min(b),
            end: a.max(b),
        })
    }

    /// Clamp to a file of `line_count` lines, or `None` if the range starts
    /// past the end.
    pub fn clamp(self, line_count: usize) -> Option<Self> {
        if self.start > line_count {
            return None;
        }
        Some(Self {
            start: self.start,
            end: self.end.min(line_count),
        })
    }

    /// Display form used in titles and the query string: `42` or `10-20`.
    pub fn label(&self) -> String {
        if self.start == self.end {
            self.start.to_string()
        } else {
            format!("{}-{}", self.start, self.end)
        }
    }
}

/// The selected lines of `text`, dedented and capped for a preview.
///
/// `range` must already be clamped to the text's line count.
pub fn snippet(text: &str, range: LineRange) -> String {
    let selected: Vec<&str> = text
        .lines()
        .skip(range.start - 1)
        .take(range.end - range.start + 1)
        .collect();
    let shown = &selected[..selected.len().min(MAX_SNIPPET_LINES)];

    let indent = shown
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.len() - l.trim_start().len())
        .min()
        .unwrap_or(0);

    let mut out: Vec<&str> = shown
        .iter()
        .map(|l| l.get(indent..).unwrap_or("").trim_end())
        .collect();
    if selected.len() > shown.len() {
        out.push("…");
    }
    out.join("\n")
}

/// Truncate to at most `max` chars, ending in `…` when cut.
fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max - 1).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_single_line_and_ranges() {
        assert_eq!(
            LineRange::parse("42"),
            Some(LineRange { start: 42, end: 42 })
        );
        assert_eq!(
            LineRange::parse("10-20"),
            Some(LineRange { start: 10, end: 20 })
        );
        assert_eq!(
            LineRange::parse("20-10"),
            Some(LineRange { start: 10, end: 20 })
        );
    }

    #[test]
    fn rejects_bad_ranges() {
        for s in ["", "0", "0-3", "a", "1-b", "-", "1-2-3"] {
            assert_eq!(LineRange::parse(s), None, "accepted {s:?}");
        }
    }

    #[test]
    fn clamps_to_file_length() {
        let r = LineRange { start: 3, end: 99 };
        assert_eq!(r.clamp(5), Some(LineRange { start: 3, end: 5 }));
        assert_eq!(r.clamp(2), None);
    }

    #[test]
    fn labels_ranges() {
        assert_eq!(LineRange { start: 4, end: 4 }.label(), "4");
        assert_eq!(LineRange { start: 4, end: 9 }.label(), "4-9");
    }

    #[test]
    fn snippet_dedents_selected_lines() {
        let text = "fn main() {\n    let x = 1;\n\n        y(x);\n}\n";
        let s = snippet(text, LineRange { start: 2, end: 4 });
        assert_eq!(s, "let x = 1;\n\n    y(x);");
    }

    #[test]
    fn snippet_marks_overflow() {
        let text: String = (1..=20).map(|n| format!("line {n}\n")).collect();
        let s = snippet(&text, LineRange { start: 1, end: 20 });
        assert_eq!(s.lines().count(), MAX_SNIPPET_LINES + 1);
        assert!(s.ends_with("line 12\n…"));
    }

    #[test]
    fn meta_truncates_long_descriptions() {
        let long = "x".repeat(MAX_DESCRIPTION_CHARS + 50);
        let meta = PageMeta::new("quire.example", "/r", "t", &long);
        assert_eq!(meta.description.chars().count(), MAX_DESCRIPTION_CHARS);
        assert!(meta.description.ends_with('…'));
        assert_eq!(meta.url, "https://quire.example/r");
    }

    #[test]
    fn meta_keeps_short_descriptions() {
        let meta = PageMeta::new("h", "/r", "t", "short");
        assert_eq!(meta.description, "short");
    }
}
