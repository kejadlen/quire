//! Data access helpers for the web view.

/// Resolve a URL slug to the on-disk repo name.
///
/// URLs use clean names (`foo`), disk uses `foo.git`.
pub fn resolve_repo_name(slug: &str) -> String {
    if slug.ends_with(".git") {
        slug.to_string()
    } else {
        format!("{slug}.git")
    }
}

/// True if the given string is safe to use as a single filesystem path
/// component.
///
/// Rejects empty strings, path separators, NUL, and the `.`/`..` traversal
/// segments. Used to gate git-sourced names before they touch `Path::join`.
pub fn is_safe_path_segment(s: &str) -> bool {
    !s.is_empty()
        && !s.contains('/')
        && !s.contains('\\')
        && !s.contains('\0')
        && s != "."
        && s != ".."
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_repo_name_appends_git() {
        assert_eq!(resolve_repo_name("foo"), "foo.git");
    }

    #[test]
    fn resolve_repo_name_preserves_git_suffix() {
        assert_eq!(resolve_repo_name("foo.git"), "foo.git");
    }

    #[test]
    fn resolve_repo_name_handles_grouped_repo() {
        assert_eq!(resolve_repo_name("work/proj"), "work/proj.git");
    }

    #[test]
    fn safe_path_segment_accepts_normal_names() {
        assert!(is_safe_path_segment("build"));
        assert!(is_safe_path_segment("test-job"));
        assert!(is_safe_path_segment("job_1"));
    }

    #[test]
    fn safe_path_segment_rejects_traversal_and_separators() {
        assert!(!is_safe_path_segment(""));
        assert!(!is_safe_path_segment("."));
        assert!(!is_safe_path_segment(".."));
        assert!(!is_safe_path_segment("a/b"));
        assert!(!is_safe_path_segment("a\\b"));
        assert!(!is_safe_path_segment("a\0b"));
    }
}
