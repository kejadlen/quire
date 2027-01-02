//! Read-only repository web view.
//!
//! Server-rendered HTML via Askama templates. JavaScript-optional.

pub mod db;
pub mod diff;
pub mod error;
pub mod format;
pub mod handlers;
pub mod highlight;
pub mod preview;
pub mod templates;

use axum::{Router, routing::get};
use axum_extra::routing::RouterExt;

use crate::{
    Quire,
    quire::web::handlers::{
        commit_view, config, file_view_script, log_view, repo_home, repo_home_slash, repo_list,
        stylesheet, tree_view, tree_view_path,
    },
};

pub use paths::{CommitPath, LogPath, RepoPath, TreePath, TreeRootPath};

pub mod paths {
    use axum_extra::routing::TypedPath;
    use serde::Deserialize;

    #[derive(TypedPath, Deserialize)]
    #[typed_path("/{repo}")]
    pub struct RepoPath {
        pub repo: String,
    }

    #[derive(TypedPath, Deserialize)]
    #[typed_path("/{repo}/tree")]
    pub struct TreeRootPath {
        pub repo: String,
    }

    #[derive(TypedPath, Deserialize)]
    #[typed_path("/{repo}/tree/{*path}")]
    pub struct TreePath {
        pub repo: String,
        pub path: String,
    }

    #[derive(TypedPath, Deserialize)]
    #[typed_path("/{repo}/log")]
    pub struct LogPath {
        pub repo: String,
    }

    #[derive(TypedPath, Deserialize)]
    #[typed_path("/{repo}/commits/{sha}")]
    pub struct CommitPath {
        pub repo: String,
        pub sha: String,
    }
}

/// Public routes with no auth required.
pub fn public_router(quire: Quire) -> Router {
    Router::new()
        .route("/style.css", get(stylesheet))
        .route("/file-view.js", get(file_view_script))
        .typed_get(repo_home)
        .route("/{repo}/", get(repo_home_slash))
        .typed_get(tree_view)
        .typed_get(tree_view_path)
        .typed_get(log_view)
        .typed_get(commit_view)
        .route("/config", get(config))
        .route("/", get(repo_list))
        .with_state(quire)
}
