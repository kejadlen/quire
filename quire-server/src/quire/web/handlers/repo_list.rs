//! Handler for the repository list (home) page.

use axum::extract::State;
use axum::response::Response;

use super::super::templates::{ListedRepo, RepoListTemplate};
use super::git::RepoView;
use super::render;
use crate::Quire;

pub async fn repo_list(State(quire): State<Quire>) -> Response {
    let (archived, repos): (Vec<ListedRepo>, Vec<ListedRepo>) = match quire.repos() {
        Ok(iter) => iter
            .map(|repo| listed_repo(&repo))
            .partition(|r| r.archived),
        Err(e) => {
            tracing::error!(
                error = &e as &(dyn std::error::Error + 'static),
                "failed to list repos"
            );
            (vec![], vec![])
        }
    };

    let tmpl = RepoListTemplate { repos, archived };
    render(&tmpl)
}

fn listed_repo(repo: &crate::quire::Repo) -> ListedRepo {
    let name = repo.name().trim_end_matches(".git").to_string();
    let description = if repo.exists() {
        RepoView::new(repo).run(&["log", "-1", "--format=%s"])
    } else {
        None
    };
    // Display only: an unreadable flag lists the repo as active rather
    // than hiding it.
    let archived = repo.is_archived().unwrap_or_else(|e| {
        tracing::error!(
            repo = %repo.name(),
            error = &e as &(dyn std::error::Error + 'static),
            "failed to read archived flag"
        );
        false
    });
    ListedRepo {
        name,
        description,
        archived,
    }
}
