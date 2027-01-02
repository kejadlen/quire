//! Handler for the repository tree browser and file (blob) view.

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

use super::super::db;
use super::super::error::WebError;
use super::super::highlight;
use super::super::preview::{self, LineRange};
use super::super::templates::{
    CommitId, Crumb, FileViewTemplate, PageMeta, TreeEntry, TreeEntryKind, TreeTemplate,
    nav_sections,
};
use super::git::RepoView;
use super::render;
use crate::Quire;
use crate::quire::web::paths::{TreePath, TreeRootPath};

pub async fn tree_view(
    TreeRootPath { repo }: TreeRootPath,
    State(quire): State<Quire>,
) -> Result<Response, WebError> {
    tree_or_file_at_path(quire, repo, String::new(), None).await
}

/// Query parameters on tree/file URLs.
#[derive(serde::Deserialize)]
pub struct TreeQuery {
    /// Selected lines in a file view (`42` or `10-20`). The browser keeps
    /// the selection in the `#L…` fragment, which never reaches the server;
    /// file-view.js mirrors it here so link unfurlers can show a snippet.
    lines: Option<String>,
}

pub async fn tree_view_path(
    TreePath { repo, path }: TreePath,
    Query(query): Query<TreeQuery>,
    State(quire): State<Quire>,
) -> Result<Response, WebError> {
    let lines = query.lines.as_deref().and_then(LineRange::parse);
    tree_or_file_at_path(quire, repo, path, lines).await
}

async fn tree_or_file_at_path(
    quire: Quire,
    repo: String,
    path: String,
    lines: Option<LineRange>,
) -> Result<Response, WebError> {
    let repo_display = repo.trim_end_matches(".git").to_string();
    let repo_name = db::resolve_repo_name(&repo);
    let git_repo = quire.repo(&repo_name)?;
    let archived = super::is_archived(&quire, &repo_name).await?;

    let path_clone = path.clone();
    let repo_d = repo_display.clone();
    let result = tokio::task::spawn_blocking(move || {
        let reader = RepoView::new(&git_repo);

        // Try ls-tree first — if it succeeds, this is a directory.
        if let Some(tree_data) = read_tree_data(&reader, &path_clone) {
            let recent_changes = reader.recent_changes_for(Some(&path_clone), &repo_d);
            Some(Ok((tree_data, recent_changes)))
        } else {
            // ls-tree failed — try reading as a file blob.
            read_file_data(&reader, &path_clone).map(Err)
        }
    })
    .await?;

    let Some(result) = result else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };

    Ok(match result {
        Ok((tree_data, recent_changes)) => {
            let crumbs = build_tree_crumbs(&repo_display, &path);
            let (url_path, title) = if path.is_empty() {
                (format!("/{repo_display}/tree"), repo_display.clone())
            } else {
                (
                    format!("/{repo_display}/tree/{path}"),
                    format!("{path}/ · {repo_display}"),
                )
            };
            let meta = PageMeta::new(&quire.config.host, &url_path, title, "");
            let tmpl = TreeTemplate {
                meta,
                sections: nav_sections(&repo_display, "tree"),
                repo: repo_display,
                crumbs: Some(crumbs),
                archived,
                path,
                bookmark: tree_data.bookmark,
                head: tree_data.head,
                entries: tree_data.entries,
                recent_changes,
            };
            render(&tmpl)
        }
        Err(file_data) => {
            let crumbs = build_file_crumbs(&repo_display, &path);
            let meta = file_meta(&quire.config.host, &repo_display, &path, &file_data, lines);
            let tmpl = FileViewTemplate {
                meta,
                sections: nav_sections(&repo_display, "tree"),
                repo: repo_display.clone(),
                crumbs: Some(crumbs),
                archived,
                path,
                bookmark: file_data.bookmark,
                sha_short: file_data.head.sha_short().to_string(),
                sha_head: file_data.head.head().to_string(),
                sha_tail: file_data.head.tail().to_string(),
                last_change_sha: file_data.last_change.sha.clone(),
                last_change_head: file_data.last_change.head().to_string(),
                last_change_tail: file_data.last_change.tail().to_string(),
                last_change_msg: file_data.last_change_msg,
                last_change_author: file_data.last_change_author,
                last_change_age: file_data.last_change_age,
                line_count: file_data.line_count,
                file_size: file_data.file_size,
                language: file_data.language,
                mode: file_data.mode,
                encoding: file_data.encoding,
                line_ending: file_data.line_ending,
                lines: file_data.lines,
            };
            render(&tmpl)
        }
    })
}

// ── Tree (directory) view ──────────────────────────────────────

struct TreeData {
    bookmark: String,
    head: CommitId,
    entries: Vec<TreeEntry>,
}

fn build_tree_crumbs(repo: &str, path: &str) -> Vec<Crumb> {
    let mut c = vec![];
    if path.is_empty() {
        return c;
    }
    let segments: Vec<&str> = path.split('/').collect();
    for (i, seg) in segments.iter().enumerate() {
        let href = format!("/{}/tree/{}", repo, segments[..=i].join("/"));
        c.push(Crumb::with_href(*seg, href));
    }
    c
}

fn read_tree_data(reader: &RepoView<'_>, path: &str) -> Option<TreeData> {
    let bookmark = reader
        .run(&["symbolic-ref", "--short", "HEAD"])
        .unwrap_or_else(|| "main".to_string());

    let head_sha = reader.run(&["rev-parse", "HEAD"]).unwrap_or_default();
    let head = CommitId::new(head_sha.clone(), reader.change_id(&head_sha));

    let ls_target = if path.is_empty() {
        "HEAD".to_string()
    } else {
        format!("HEAD:{path}")
    };

    let ls_out = reader.run(&["ls-tree", &ls_target])?;

    let mut raw: Vec<(TreeEntryKind, String)> = Vec::new();
    for line in ls_out.lines() {
        let Some((meta, name)) = line.split_once('\t') else {
            continue;
        };
        let mut parts = meta.split_whitespace();
        let mode = parts.next().unwrap_or("");
        let obj_type = parts.next().unwrap_or("");
        let kind = if mode == "160000" || obj_type == "commit" {
            TreeEntryKind::Submodule
        } else if obj_type == "tree" {
            TreeEntryKind::Dir
        } else {
            TreeEntryKind::File
        };
        raw.push((kind, name.to_string()));
    }

    raw.sort_by(|(ak, an), (bk, bn)| {
        let ao = matches!(ak, TreeEntryKind::Dir | TreeEntryKind::Submodule) as u8;
        let bo = matches!(bk, TreeEntryKind::Dir | TreeEntryKind::Submodule) as u8;
        bo.cmp(&ao).then(an.cmp(bn))
    });

    let mut entries: Vec<TreeEntry> = Vec::new();

    if !path.is_empty() {
        entries.push(TreeEntry {
            kind: TreeEntryKind::Up,
            name: "..".to_string(),
            last_msg: String::new(),
            age: String::new(),
        });
    }

    for (kind, name) in raw {
        let entry_path = if path.is_empty() {
            name.clone()
        } else {
            format!("{path}/{name}")
        };
        let commit_info = reader.run(&["log", "-1", "--format=%s|%cr", "HEAD", "--", &entry_path]);
        let (last_msg, age) = commit_info
            .and_then(|s| {
                let mut it = s.splitn(2, '|');
                Some((it.next()?.to_string(), it.next()?.to_string()))
            })
            .unwrap_or_default();
        entries.push(TreeEntry {
            kind,
            name,
            last_msg,
            age,
        });
    }

    Some(TreeData {
        bookmark,
        head,
        entries,
    })
}

// ── File (blob) view ───────────────────────────────────────────

/// Preview metadata for a file: the selected lines as a snippet when a
/// range is given, otherwise a one-line summary of the file.
fn file_meta(
    host: &str,
    repo: &str,
    path: &str,
    file: &FileData,
    lines: Option<LineRange>,
) -> PageMeta {
    let url_path = format!("/{repo}/tree/{path}");
    match lines.and_then(|r| r.clamp(file.line_count)) {
        Some(range) => PageMeta::new(
            host,
            &format!("{url_path}?lines={}", range.label()),
            format!("{path}:{} · {repo}", range.label()),
            &preview::snippet(&file.text, range),
        ),
        None => {
            let mut description = format!("{} lines · {}", file.line_count, file.language);
            if !file.last_change_msg.is_empty() {
                description.push_str(&format!(
                    " · last change: {} ({})",
                    file.last_change_msg, file.last_change_age
                ));
            }
            PageMeta::new(host, &url_path, format!("{path} · {repo}"), &description)
        }
    }
}

struct FileData {
    bookmark: String,
    head: CommitId,
    last_change: CommitId,
    last_change_msg: String,
    last_change_author: String,
    last_change_age: String,
    line_count: usize,
    file_size: String,
    language: String,
    mode: String,
    encoding: String,
    line_ending: String,
    /// The blob's lines as highlighted HTML.
    lines: Vec<String>,
    /// The blob as rendered, for building preview snippets.
    text: String,
}

fn build_file_crumbs(repo: &str, path: &str) -> Vec<Crumb> {
    let mut crumbs = vec![];
    if path.is_empty() {
        return crumbs;
    }
    let segments: Vec<&str> = path.split('/').collect();
    for (i, seg) in segments.iter().enumerate() {
        let href = format!("/{}/tree/{}", repo, segments[..=i].join("/"));
        crumbs.push(Crumb::with_href(*seg, href));
    }
    crumbs
}

fn read_file_data(reader: &RepoView<'_>, path: &str) -> Option<FileData> {
    let bookmark = reader
        .run(&["symbolic-ref", "--short", "HEAD"])
        .unwrap_or_else(|| "main".to_string());

    let head_sha = reader.run(&["rev-parse", "HEAD"]).unwrap_or_default();
    let head = CommitId::new(head_sha.clone(), reader.change_id(&head_sha));

    let blob = reader.run(&["show", &format!("HEAD:{path}")])?;

    let mode = reader
        .run(&["ls-tree", "--format=%(objectmode)", "HEAD", path])
        .unwrap_or_else(|| "100644".to_string());

    let log = reader.run(&["log", "-1", "--format=%H|%s|%an|%cr", "HEAD", "--", path])?;
    let mut log_parts = log.splitn(4, '|');
    let last_sha = log_parts.next()?.to_string();
    let last_change = CommitId::new(last_sha.clone(), reader.change_id(&last_sha));
    let last_change_msg = log_parts.next().unwrap_or("").to_string();
    let last_change_author = log_parts.next().unwrap_or("").to_string();
    let last_change_age = log_parts.next().unwrap_or("").to_string();

    let file_size = reader
        .run(&["cat-file", "-s", &format!("HEAD:{path}")])
        .unwrap_or_default();
    let file_size = format_file_size(file_size.parse().unwrap_or(0));

    let language = detect_language(path);

    let raw = reader.run(&["cat-file", "-p", &format!("HEAD:{path}")])?;
    let encoding = if raw.is_ascii() { "ascii" } else { "utf-8" };
    let line_ending = if raw.contains("\r\n") { "crlf" } else { "lf" };

    let lines = highlight::lines(&language, &blob);
    let line_count = lines.len();

    Some(FileData {
        bookmark,
        head,
        last_change,
        last_change_msg,
        last_change_author,
        last_change_age,
        line_count,
        file_size,
        language,
        mode,
        encoding: encoding.to_string(),
        line_ending: line_ending.to_string(),
        lines,
        text: blob,
    })
}

fn format_file_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

fn detect_language(path: &str) -> String {
    // A name without an extension, like `Dockerfile`, stands in for one.
    let name = path.rsplit('/').next().unwrap_or(path);
    let ext = name.rsplit('.').next().unwrap_or(name);
    match ext.to_ascii_lowercase().as_str() {
        "rs" => "rust",
        "toml" => "toml",
        "md" => "markdown",
        "js" => "javascript",
        "ts" => "typescript",
        "tsx" => "tsx",
        "jsx" => "jsx",
        "py" => "python",
        "go" => "go",
        "c" => "c",
        "h" => "c",
        "cpp" => "cpp",
        "hpp" => "cpp",
        "java" => "java",
        "rb" | "rake" | "gemspec" | "gemfile" | "rakefile" => "ruby",
        "tf" | "tfvars" | "hcl" => "hcl",
        "sh" => "shell",
        "bash" => "shell",
        "zsh" => "shell",
        "fish" => "shell",
        "html" => "html",
        "css" => "css",
        "scss" => "scss",
        "json" => "json",
        "yaml" | "yml" => "yaml",
        "xml" => "xml",
        "sql" => "sql",
        "fnl" => "fennel",
        "lua" => "lua",
        "el" => "elisp",
        "dockerfile" => "dockerfile",
        "makefile" => "makefile",
        "lock" => "toml",
        "txt" => "text",
        "gitignore" => "gitignore",
        "gitattributes" => "gitignore",
        "editorconfig" => "ini",
        "justfile" => "just",
        "nix" => "nix",
        _ => "text",
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_language_from_the_extension_or_bare_name() {
        for (path, language) in [
            ("src/lib.rs", "rust"),
            ("Dockerfile", "dockerfile"),
            (".quire/Dockerfile", "dockerfile"),
            ("docs/justfile", "just"),
            ("Gemfile", "ruby"),
            ("infra/main.tf", "hcl"),
            ("LICENSE", "text"),
        ] {
            assert_eq!(detect_language(path), language, "{path}");
        }
    }
}
