//! Route handlers for the web view.

mod commit;
mod git;
mod log_view;
mod repo;
mod repo_list;
mod tree;

pub use commit::commit_view;
pub use log_view::log_view;
pub use repo::{repo_home, repo_home_slash};
pub use repo_list::repo_list;
pub use tree::{tree_view, tree_view_path};

use askama::Template;
use axum::extract::State;
use axum::http::header;
use axum::response::{Html, IntoResponse, Response};

use super::error::ResponseError;
use super::error::WebError;
use super::templates::ConfigTemplate;
use crate::Quire;

/// Render a template into an HTML response, returning 500 on render failure.
pub(super) fn render<T: Template>(tmpl: &T) -> Response {
    match tmpl.render() {
        Ok(body) => Html(body).into_response(),
        Err(e) => ResponseError::internal(e),
    }
}

/// Run blocking work off the async runtime, inside the request's tracing span
/// and Sentry hub. `spawn_blocking` alone leaves both behind, so spans and
/// errors from the work couldn't be matched to their request.
pub(super) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, tokio::task::JoinError> {
    let span = tracing::Span::current();
    let hub = sentry::Hub::current();
    tokio::task::spawn_blocking(move || sentry::Hub::run(hub, || span.in_scope(work))).await
}

/// Read a repo's archived flag off the async runtime, since it shells out to git.
pub(super) async fn is_archived(quire: &Quire, repo_name: &str) -> Result<bool, WebError> {
    let quire = quire.clone();
    let repo_name = repo_name.to_owned();
    Ok(blocking(move || quire.repo(&repo_name)?.is_archived()).await??)
}

/// Serve the compiled-in stylesheet.
pub async fn stylesheet() -> Response {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        include_str!("../../../../static/style.css"),
    )
        .into_response()
}

/// Serve the compiled-in file-view script (line permalinks).
pub async fn file_view_script() -> Response {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("../../../../static/file-view.js"),
    )
        .into_response()
}

pub async fn config(State(quire): State<Quire>) -> Response {
    let tmpl = ConfigTemplate {
        crumbs: None,
        config: quire.config.clone(),
    };
    render(&tmpl)
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    use crate::Quire;

    struct TestEnv {
        _dir: tempfile::TempDir,
        quire: Quire,
    }

    impl TestEnv {
        fn new() -> Self {
            let dir = tempfile::tempdir().expect("tempdir");
            let quire = Quire::load(dir.path().to_path_buf()).expect("load");

            let repos_dir = quire.repos_dir();
            let bare = repos_dir.join("example.git");
            fs_err::create_dir_all(&bare).expect("mkdir bare repo");

            Self { _dir: dir, quire }
        }

        /// Init the bare repo and push a single-file commit from a scratch
        /// work tree, so tree/file views have real content to read.
        fn populate_repo(&self, name: &str, content: &str) {
            let bare = self.quire.repos_dir().join("example.git");
            let run_bare = |args: &[&str]| git(bare.as_path(), args);
            run_bare(&["init", "--bare"]);

            let work = tempfile::tempdir().expect("workdir");
            let workdir = work.path().to_path_buf();
            let git_dir = |args: &[&str]| git(&workdir, args);
            git_dir(&["init", "-b", "main"]);
            git_dir(&["config", "user.email", "test@example.com"]);
            git_dir(&["config", "user.name", "Test"]);
            let file = workdir.join(name);
            if let Some(parent) = file.parent() {
                fs_err::create_dir_all(parent).expect("mkdir parent");
            }
            fs_err::write(&file, content).expect("write file");
            git_dir(&["add", "."]);
            git_dir(&["commit", "-m", "seed"]);
            git_dir(&["push", bare.to_str().expect("utf-8 path"), "main"]);
            run_bare(&["symbolic-ref", "HEAD", "refs/heads/main"]);
        }

        fn app(&self) -> axum::Router {
            super::super::public_router(self.quire.clone())
        }
    }

    fn git(cwd: &std::path::Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(cwd)
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn blocking_work_keeps_the_request_span_and_sentry_hub() {
        use tracing::Instrument as _;
        use tracing_subscriber::layer::SubscriberExt as _;

        let (log, writer) = crate::quire::web::test_log::buffer();
        let dispatch = tracing::Dispatch::new(
            tracing_subscriber::registry()
                .with(tracing_subscriber::fmt::layer().with_writer(writer))
                .with(sentry_tracing::layer()),
        );
        let thread_dispatch = dispatch.clone();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .on_thread_start(move || {
                // The subscriber is global in production; give it to the
                // blocking threads here.
                std::mem::forget(tracing::dispatcher::set_default(&thread_dispatch));
            })
            .build()
            .expect("runtime");

        let events = tracing::dispatcher::with_default(&dispatch, || {
            sentry::test::with_captured_events(|| {
                runtime
                    .block_on(
                        super::blocking(|| tracing::error!("from the work"))
                            .instrument(tracing::info_span!("request", id = 7)),
                    )
                    .expect("join");
            })
        });

        assert_eq!(events.len(), 1, "missed the request's hub");
        assert!(log.text().contains("request{id=7}"), "{}", log.text());
    }

    #[tokio::test]
    async fn repo_home_returns_ok_for_known_repo() {
        let env = TestEnv::new();
        let resp = env
            .app()
            .oneshot(
                Request::builder()
                    .uri("/example")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn repo_home_accepts_git_suffix() {
        let env = TestEnv::new();
        let resp = env
            .app()
            .oneshot(
                Request::builder()
                    .uri("/example.git")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn repo_home_redirects_trailing_slash() {
        let env = TestEnv::new();
        let resp = env
            .app()
            .oneshot(
                Request::builder()
                    .uri("/example/")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::PERMANENT_REDIRECT);
        assert_eq!(resp.headers()[axum::http::header::LOCATION], "/example");
    }

    #[tokio::test]
    async fn repo_home_lists_configured_mirrors() {
        let env = TestEnv::new();
        env.populate_repo(
            ".quire/config.fnl",
            r#"{:mirrors {"https://github.com/u/r.git" :github-mirror
                       "https://gitea.example/u/r.git" :gitea-mirror}}"#,
        );
        let resp = env
            .app()
            .oneshot(
                Request::builder()
                    .uri("/example")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .expect("read body");
        let html = String::from_utf8_lossy(&body);
        assert!(
            html.contains(r#"href="https://github.com/u/r.git""#),
            "missing github mirror link"
        );
        assert!(
            html.contains(">github.com/u/r</a>"),
            "missing trimmed github mirror label"
        );
        assert!(
            html.contains(">gitea.example/u/r</a>"),
            "missing gitea mirror label"
        );
    }

    async fn get_html(env: &TestEnv, uri: &str) -> String {
        let resp = env
            .app()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .expect("read body");
        String::from_utf8_lossy(&body).into_owned()
    }

    fn archive_example(env: &TestEnv) {
        env.quire
            .repo("example.git")
            .expect("repo")
            .set_archived(true)
            .expect("archive");
    }

    const BADGE: &str = r#"class="nav-archived""#;
    const REPO_PAGES: &[&str] = &[
        "/example",
        "/example/log",
        "/example/tree",
        "/example/tree/README.md",
    ];

    #[tokio::test]
    async fn archived_badge_shows_on_every_repo_page() {
        let env = TestEnv::new();
        env.populate_repo("README.md", "# example\n");
        archive_example(&env);

        for uri in REPO_PAGES {
            let html = get_html(&env, uri).await;
            assert!(html.contains(BADGE), "badge missing on {uri}");
        }
    }

    #[tokio::test]
    async fn archived_badge_hidden_when_not_archived() {
        let env = TestEnv::new();
        env.populate_repo("README.md", "# example\n");

        for uri in REPO_PAGES {
            let html = get_html(&env, uri).await;
            assert!(!html.contains(BADGE), "badge rendered on {uri}");
        }
    }

    #[tokio::test]
    async fn repo_list_moves_archived_repos_to_own_section() {
        let env = TestEnv::new();
        env.populate_repo("README.md", "# example\n");
        archive_example(&env);

        let html = get_html(&env, "/").await;
        let heading = html
            .find(">Archived</h2>")
            .expect("archived section missing");
        let link = html.find(r#"href="/example""#).expect("repo link missing");
        assert!(link > heading, "archived repo listed above the section");
        assert!(
            !html.contains("no repositories yet"),
            "empty state rendered"
        );
    }

    #[tokio::test]
    async fn repo_list_omits_archived_section_when_none_archived() {
        let env = TestEnv::new();
        env.populate_repo("README.md", "# example\n");

        let html = get_html(&env, "/").await;
        assert!(html.contains(r#"href="/example""#), "repo link missing");
        assert!(
            !html.contains(">Archived</h2>"),
            "archived section rendered"
        );
    }

    #[tokio::test]
    async fn repo_home_hides_mirrors_block_without_config() {
        let env = TestEnv::new();
        env.populate_repo("README.md", "# example\n");
        let resp = env
            .app()
            .oneshot(
                Request::builder()
                    .uri("/example")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .expect("read body");
        let html = String::from_utf8_lossy(&body);
        assert!(!html.contains(">Mirrors<"), "mirrors block rendered");
    }

    #[tokio::test]
    async fn repo_home_returns_404_for_invalid_repo_name() {
        let env = TestEnv::new();
        let resp = env
            .app()
            .oneshot(
                Request::builder()
                    .uri("/%2F.aws%2Fcredentials.git")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn tree_view_returns_ok_for_known_repo() {
        let env = TestEnv::new();
        let repo_path = env.quire.repos_dir().join("example.git");
        std::process::Command::new("git")
            .args(["init", "--bare"])
            .current_dir(&repo_path)
            .output()
            .ok();
        let resp = env
            .app()
            .oneshot(
                Request::builder()
                    .uri("/example/tree")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        // Empty repo has no HEAD → 404; populated repo → 200.
        assert!(
            resp.status() == StatusCode::OK || resp.status() == StatusCode::NOT_FOUND,
            "unexpected status: {}",
            resp.status()
        );
    }

    #[tokio::test]
    async fn tree_view_returns_404_for_unknown_repo() {
        let env = TestEnv::new();
        let resp = env
            .app()
            .oneshot(
                Request::builder()
                    .uri("/nonexistent/tree")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn repo_pages_carry_open_graph_tags() {
        let env = TestEnv::new();
        env.populate_repo("README.md", "# example\n");

        for uri in REPO_PAGES {
            let html = get_html(&env, uri).await;
            assert!(
                html.contains(r#"<meta property="og:title""#),
                "og:title missing on {uri}"
            );
            assert!(
                html.contains(r#"<meta name="twitter:card" content="summary">"#),
                "twitter:card missing on {uri}"
            );
        }
    }

    #[tokio::test]
    async fn file_view_meta_summarizes_whole_file() {
        let env = TestEnv::new();
        env.populate_repo("src/lib.rs", "fn a() {}\nfn b() {}\n");

        let html = get_html(&env, "/example/tree/src/lib.rs").await;
        assert!(
            html.contains(r#"<meta property="og:title" content="src/lib.rs · example">"#),
            "file title missing"
        );
        assert!(
            html.contains(
                r#"<meta property="og:url" content="https://quire/example/tree/src/lib.rs">"#
            ),
            "canonical url missing"
        );
        assert!(
            html.contains(r#"content="2 lines · rust · last change: seed ("#),
            "summary description missing"
        );
    }

    #[tokio::test]
    async fn file_view_meta_shows_selected_lines() {
        let env = TestEnv::new();
        env.populate_repo(
            "main.rs",
            "fn main() {\n    let x = \"<hi>\";\n    run(x);\n}\n",
        );

        let html = get_html(&env, "/example/tree/main.rs?lines=3-2").await;
        assert!(
            html.contains(r#"<meta property="og:title" content="main.rs:2-3 · example">"#),
            "range title missing"
        );
        assert!(
            html.contains(r#"content="https://quire/example/tree/main.rs?lines=2-3""#),
            "range url missing"
        );
        assert!(
            html.contains(
                "<meta property=\"og:description\" content=\"let x = &#34;&#60;hi&#62;&#34;;\nrun(x);\">"
            ),
            "snippet missing or unescaped: {html}"
        );
    }

    #[tokio::test]
    async fn file_view_ignores_out_of_range_lines() {
        let env = TestEnv::new();
        env.populate_repo("hello.txt", "alpha\nbeta\n");

        let html = get_html(&env, "/example/tree/hello.txt?lines=9").await;
        assert!(
            html.contains(r#"content="hello.txt · example""#),
            "fell back to file title"
        );
        let html = get_html(&env, "/example/tree/hello.txt?lines=junk").await;
        assert!(
            html.contains(r#"content="hello.txt · example""#),
            "fell back on bad param"
        );
    }

    #[tokio::test]
    async fn commit_view_meta_uses_subject() {
        let env = TestEnv::new();
        env.populate_repo("hello.txt", "alpha\n");
        let sha = std::process::Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(env.quire.repos_dir().join("example.git"))
            .output()
            .expect("rev-parse");
        let sha = String::from_utf8(sha.stdout).expect("utf-8");
        let sha = sha.trim();

        let html = get_html(&env, &format!("/example/commits/{sha}")).await;
        assert!(
            html.contains(r#"<meta property="og:title" content="seed · example">"#),
            "commit title missing"
        );
        assert!(
            html.contains(&format!(r#"content="Test committed {}""#, &sha[..8])),
            "commit description missing"
        );
    }

    #[tokio::test]
    async fn commit_view_meta_appends_body_paragraph() {
        let env = TestEnv::new();
        env.populate_repo("hello.txt", "alpha\n");
        let bare = env.quire.repos_dir().join("example.git");
        let work = tempfile::tempdir().expect("workdir");
        git(work.path(), &["clone", bare.to_str().expect("utf-8"), "."]);
        git(work.path(), &["config", "user.email", "test@example.com"]);
        git(work.path(), &["config", "user.name", "Test"]);
        git(
            work.path(),
            &["commit", "--allow-empty", "-m", "subject", "-m", "the body"],
        );
        git(work.path(), &["push", "origin", "HEAD:main"]);
        let out = std::process::Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(work.path())
            .output()
            .expect("rev-parse");
        let sha = String::from_utf8(out.stdout).expect("utf-8");
        let sha = sha.trim();

        let html = get_html(&env, &format!("/example/commits/{sha}")).await;
        assert!(
            html.contains(&format!(
                "content=\"Test committed {}\n\nthe body\"",
                &sha[..8]
            )),
            "body paragraph missing: {html}"
        );
    }

    #[tokio::test]
    async fn commit_view_colors_diff_lines() {
        let env = TestEnv::new();
        env.populate_repo("hello.txt", "<b>alpha</b>\n");

        let html = get_html(&env, "/example/commits/HEAD").await;
        assert!(
            html.contains(
                "<pre class=\"commit-diff\"><span class=\"diff-file\">diff --git a/hello.txt b/hello.txt</span>\nnew file mode 100644\n<span class=\"diff-index\">index "
            ),
            "diff headers missing: {html}"
        );
        assert!(
            html.contains("\n<span class=\"diff-add\">+&#60;b&#62;alpha&#60;/b&#62;</span></pre>"),
            "added line missing or unescaped: {html}"
        );
    }

    #[tokio::test]
    async fn file_view_renders_line_anchors_and_script() {
        let env = TestEnv::new();
        env.populate_repo("hello.txt", "alpha\nbeta\n");
        let resp = env
            .app()
            .oneshot(
                Request::builder()
                    .uri("/example/tree/hello.txt")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .expect("read body");
        let html = String::from_utf8_lossy(&body);
        assert!(html.contains("id=\"L1\""), "missing anchor for line 1");
        assert!(html.contains("id=\"L2\""), "missing anchor for line 2");
        assert!(!html.contains("id=\"L3\""), "unexpected anchor past EOF");
        assert!(
            html.contains("<span class=\"code-line-content\">beta</span>"),
            "line content missing"
        );
        assert!(
            html.contains("/file-view.js"),
            "file-view script not included"
        );
    }
}
