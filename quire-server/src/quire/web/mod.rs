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

/// Captures formatted log output in tests.
#[cfg(test)]
mod test_log {
    use std::io::Write;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    pub struct Log(Arc<Mutex<Vec<u8>>>);

    impl Log {
        /// What's been logged so far, without terminal colors.
        pub fn text(&self) -> String {
            let bytes = self.0.lock().expect("lock").clone();
            let text = String::from_utf8(bytes).expect("utf-8");
            regex::Regex::new("\x1b\\[[0-9;]*m")
                .expect("regex")
                .replace_all(&text, "")
                .into_owned()
        }
    }

    impl Write for Log {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().expect("lock").write(bytes)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// A log and a writer for `fmt::layer().with_writer`.
    pub fn buffer() -> (Log, impl Fn() -> Log + Send + Sync + 'static) {
        let log = Log::default();
        let writer = log.clone();
        (log, move || writer.clone())
    }
}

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
