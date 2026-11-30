//! Handler for the repository home page.

use axum::extract::{Path, State};
use axum::response::{Redirect, Response};

use super::super::db;
use super::super::error::WebError;
use super::super::templates::{RepoHomeTemplate, nav_sections};
use super::git::RepoView;
use super::render;
use crate::Quire;
use crate::quire::web::paths::RepoPath;

/// Redirect `/{repo}/` to the canonical `/{repo}`.
///
/// Nothing links to the trailing-slash form, but people type it and paste it.
pub async fn repo_home_slash(Path(repo): Path<String>) -> Redirect {
    Redirect::permanent(&format!("/{repo}"))
}

pub async fn repo_home(
    RepoPath { repo }: RepoPath,
    State(quire): State<Quire>,
) -> Result<Response, WebError> {
    let repo_display = repo.trim_end_matches(".git").to_string();
    let repo_name = db::resolve_repo_name(&repo);
    let git_repo = quire.repo(&repo_name)?;
    let archived = super::is_archived(&quire, &repo_name).await?;

    let rd = repo_display.clone();
    let (head, readme_html, recent_changes, mirrors) = tokio::task::spawn_blocking(move || {
        let view = RepoView::new(&git_repo);
        let (head, readme_html, recent_changes) = view.read_all(&rd);
        let mirrors = view.mirrors(head.as_ref());
        (head, readme_html, recent_changes, mirrors)
    })
    .await?;

    let tmpl = RepoHomeTemplate {
        sections: nav_sections(&repo_display, "overview"),
        repo: repo_display,
        crumbs: None,
        head,
        readme_html,
        recent_changes,
        clone_host: quire.config.host.clone(),
        mirrors,
        archived,
    };
    Ok(render(&tmpl))
}
