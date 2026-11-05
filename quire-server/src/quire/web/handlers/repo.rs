//! Handler for the repository home page.

use axum::extract::{Path, State};
use axum::response::{Redirect, Response};

use super::super::auth::Auth;
use super::super::db;
use super::super::error::WebError;
use super::super::templates::{RepoHomeTemplate, RunListRow, nav_sections};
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
    auth: Auth,
) -> Result<Response, WebError> {
    let repo_display = repo.trim_end_matches(".git").to_string();
    let repo_name = db::resolve_repo_name(&repo);
    let git_repo = quire.repo(&repo_name)?;

    let q = quire.clone();
    let rn = repo_name.clone();
    let is_authed = auth.is_authenticated();
    let recent_runs: Vec<RunListRow> = if is_authed {
        tokio::task::spawn_blocking(move || db::load_runs(&q, &rn))
            .await??
            .into_iter()
            .take(5)
            .map(|r| RunListRow {
                id: r.id,
                outcome: r.outcome,
                sha: r.sha,
                ref_name: r.ref_name,
                created_at: r.created_at,
                dispatched_at: r.dispatched_at,
                resolved_at: r.resolved_at,
            })
            .collect()
    } else {
        vec![]
    };

    let rd = repo_display.clone();
    let (head, readme_html, recent_changes, mirrors, archived) =
        tokio::task::spawn_blocking(move || {
            let view = RepoView::new(&git_repo);
            let (head, readme_html, recent_changes) = view.read_all(&rd);
            let mirrors = view.mirrors(head.as_ref());
            let archived = git_repo.is_archived();
            (head, readme_html, recent_changes, mirrors, archived)
        })
        .await?;

    let tmpl = RepoHomeTemplate {
        sections: nav_sections(&repo_display, "overview", is_authed),
        repo: repo_display,
        crumbs: None,
        head,
        readme_html,
        recent_runs,
        recent_changes,
        clone_host: quire.config.host.clone(),
        mirrors,
        archived: archived?,
    };
    Ok(render(&tmpl))
}
