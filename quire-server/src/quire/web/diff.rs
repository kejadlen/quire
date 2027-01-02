//! Line classification for coloring unified diffs.

/// A diff line and the CSS class that colors it, if any.
#[derive(Debug, PartialEq, Eq)]
pub struct DiffLine<'a> {
    pub class: Option<&'static str>,
    pub text: &'a str,
}

impl<'a> DiffLine<'a> {
    /// Classify a line by its prefix.
    ///
    /// File content in a diff always follows a `+`, `-`, or space, so it
    /// can't be mistaken for a header. A removed `-- comment` does look like
    /// a `---` header, but both take the same color.
    fn new(text: &'a str) -> Self {
        let class = if text.starts_with("diff --git ") {
            Some("diff-file")
        } else if text.starts_with("index ") {
            Some("diff-index")
        } else if text.starts_with("@@") {
            Some("diff-hunk")
        } else if text.starts_with('+') {
            Some("diff-add")
        } else if text.starts_with('-') {
            Some("diff-del")
        } else {
            None
        };
        Self { class, text }
    }
}

/// Split a diff into classified lines. Only `\n` separates lines, so a
/// carriage return in the file's content is kept.
pub fn lines(diff: &str) -> impl Iterator<Item = DiffLine<'_>> {
    diff.split('\n').map(DiffLine::new)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn class(text: &str) -> Option<&'static str> {
        DiffLine::new(text).class
    }

    #[test]
    fn classifies_headers() {
        assert_eq!(class("diff --git a/x b/x"), Some("diff-file"));
        assert_eq!(class("index 0123abc..4567def 100644"), Some("diff-index"));
        assert_eq!(class("--- a/x"), Some("diff-del"));
        assert_eq!(class("+++ b/x"), Some("diff-add"));
        assert_eq!(class("@@ -1,2 +1,2 @@ fn main() {"), Some("diff-hunk"));
    }

    #[test]
    fn classifies_changed_lines() {
        assert_eq!(class("+added"), Some("diff-add"));
        assert_eq!(class("-removed"), Some("diff-del"));
        assert_eq!(class("--- removed sql comment"), Some("diff-del"));
    }

    #[test]
    fn leaves_other_lines_plain() {
        for text in [
            "",
            " context",
            " diff --git a/x b/x",
            " index 0123abc",
            " @@ -1 +1 @@",
            "new file mode 100644",
            "rename from x",
            "\\ No newline at end of file",
        ] {
            assert_eq!(class(text), None, "{text:?}");
        }
    }

    #[test]
    fn lines_preserve_the_diff_text() {
        let diff = "@@ -1 +1 @@\n-a\r\n+b\n \n";
        let texts: Vec<_> = lines(diff).map(|line| line.text).collect();
        assert_eq!(texts.join("\n"), diff);
    }
}
