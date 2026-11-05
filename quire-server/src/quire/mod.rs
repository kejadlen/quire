use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

pub mod web;

use crate::ci::{Ci, Executor, Runs};
use crate::{RepoNameError, Result};
pub use quire_core::telemetry::SentryConfig;

use quire_core::fennel::{Fennel, FennelError};
use quire_core::secret::SecretString;

/// Parsed global configuration (`/var/quire/config.fnl`).
///
/// Top-level stays open for future keys (notifications defaults, SMTP, etc.).
#[derive(serde::Deserialize, Debug, Clone)]
#[serde(rename_all = "kebab-case")]
pub struct GlobalConfig {
    #[serde(default)]
    pub sentry: Option<SentryConfig>,
    /// Named secrets exposed to `ci.fnl` jobs as `(secret :name)`.
    /// Each value is a `SecretString` (plain literal or `{:file "..."}`).
    #[serde(default)]
    pub secrets: HashMap<String, SecretString>,
    /// TCP port the HTTP server binds to on all interfaces (`0.0.0.0`).
    /// The API transport derives `http://127.0.0.1:{port}` from this for
    /// quire-ci's bootstrap URL.
    #[serde(default = "default_port")]
    pub port: u16,
    /// Hostname used in the clone URL shown in the repo sidebar.
    /// E.g. `"quire.local"` renders as `https://quire.local/{repo}.git`.
    #[serde(default = "default_host")]
    pub host: String,
    /// CI configuration.
    #[serde(default)]
    pub ci: CiConfig,
}

impl Default for GlobalConfig {
    fn default() -> Self {
        Self {
            sentry: None,
            secrets: HashMap::new(),
            port: default_port(),
            host: default_host(),
            ci: CiConfig::default(),
        }
    }
}

fn default_port() -> u16 {
    3000
}

fn default_host() -> String {
    "quire".to_string()
}

#[derive(serde::Deserialize, Debug, Default, Clone)]
pub struct CiConfig {
    /// How the orchestrator dispatches CI runs. Defaults to shelling
    /// out to the `quire-ci` binary via `Executor::Process`.
    #[serde(default)]
    pub executor: Executor,
}

/// A validated repository name.
///
/// Implements `FromStr` so clap rejects malformed names at parse time,
/// before `Quire` is loaded. Resolve to a `Repo` with `Quire::repo`.
#[derive(Clone, Debug)]
pub struct RepoName(String);

impl std::ops::Deref for RepoName {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl AsRef<Path> for RepoName {
    fn as_ref(&self) -> &Path {
        Path::new(&self.0)
    }
}

impl std::str::FromStr for RepoName {
    type Err = RepoNameError;

    /// Validate a repository name.
    ///
    /// Allows at most one level of grouping (e.g. `foo.git` or `work/foo.git`).
    /// Rejects path traversal, missing `.git` suffix, empty segments, and
    /// reserved path components.
    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        if s.is_empty() {
            return Err(RepoNameError::Empty);
        }
        if s.contains("..") {
            return Err(RepoNameError::Invalid(s.to_string()));
        }
        if !s.ends_with(".git") {
            return Err(RepoNameError::MissingGitSuffix(s.to_string()));
        }
        if s.contains("//") {
            return Err(RepoNameError::Invalid(s.to_string()));
        }

        let segments = s.split('/').collect::<Vec<_>>();
        if segments.len() > 2 {
            return Err(RepoNameError::TooManySegments(s.to_string()));
        }

        for seg in &segments {
            if seg.is_empty() || *seg == "." || *seg == ".." || *seg == ".git" {
                return Err(RepoNameError::Invalid(s.to_string()));
            }
        }

        Ok(Self(s.to_string()))
    }
}

impl std::fmt::Display for RepoName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Git config key in a bare repo marking it archived.
const ARCHIVED_KEY: &str = "quire.archived";

/// A resolved repository path.
///
/// Created by `Quire::repo` after validating the name.
pub struct Repo {
    /// The quire root directory (e.g. `/var/quire`).
    quire_root: PathBuf,
    name: RepoName,
}

impl Repo {
    /// Create a `Repo` at the given path from an already-validated name.
    ///
    /// Infallible: a `RepoName` cannot exist unless it passed validation,
    /// so there is no unvalidated path to a `Repo`.
    pub fn new(repos_base: &Path, name: &RepoName) -> Self {
        Self {
            quire_root: repos_base.parent().unwrap_or(repos_base).to_path_buf(),
            name: name.clone(),
        }
    }

    /// Create a `Repo` from an already-resolved filesystem path.
    ///
    /// Verifies the path falls under `base` and passes name validation.
    /// Used by hooks that receive `GIT_DIR` from git.
    pub fn from_path(repos_base: &Path, path: &Path) -> Result<Self> {
        let Ok(relative) = path.strip_prefix(repos_base) else {
            return Err(RepoNameError::PathOutsideBase(path.display().to_string()).into());
        };
        let name: RepoName = relative.to_string_lossy().parse()?;
        Ok(Self::new(repos_base, &name))
    }

    pub fn path(&self) -> PathBuf {
        self.quire_root.join("repos").join(&self.name)
    }

    /// The repo name relative to the repos directory (e.g. `foo.git`).
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn exists(&self) -> bool {
        self.path().is_dir()
    }

    /// Start a git command rooted in this bare repo.
    ///
    /// Returns a `Command` with `current_dir` set. The caller decides
    /// `.status()`, `.output()`, or anything else.
    pub fn git(&self, args: &[&str]) -> std::process::Command {
        let mut cmd = std::process::Command::new("git");
        cmd.args(args).current_dir(self.path());
        cmd
    }

    /// Whether the repo is archived: read-only, with CI and mirroring off.
    ///
    /// Stored in the bare repo's own git config so the flag lives and dies
    /// with the repo directory. Addressed as `--file config` rather than
    /// `--local` so git never walks up into an enclosing repo's config.
    pub fn is_archived(&self) -> Result<bool> {
        let out = self
            .git(&[
                "config",
                "--file",
                "config",
                "--type=bool",
                "--get",
                ARCHIVED_KEY,
            ])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .output()?;
        match out.status.code() {
            Some(0) => Ok(String::from_utf8(out.stdout)?.trim() == "true"),
            // git config exits 1 when the key is unset.
            Some(1) => Ok(false),
            _ => Err(self.git_config_error(&out)),
        }
    }

    /// Set or clear the archived flag. Clearing an unset flag is a no-op.
    pub fn set_archived(&self, archived: bool) -> Result<()> {
        let args: &[&str] = if archived {
            &["config", "--file", "config", ARCHIVED_KEY, "true"]
        } else {
            &["config", "--file", "config", "--unset", ARCHIVED_KEY]
        };
        let out = self
            .git(args)
            .stderr(std::process::Stdio::piped())
            .output()?;
        // git config --unset exits 5 when the key is already absent.
        let already_unset = !archived && out.status.code() == Some(5);
        if out.status.success() || already_unset {
            Ok(())
        } else {
            Err(self.git_config_error(&out))
        }
    }

    fn git_config_error(&self, out: &std::process::Output) -> crate::Error {
        crate::Error::GitConfig {
            repo: self.name().to_owned(),
            key: ARCHIVED_KEY,
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        }
    }

    /// Access CI operations for this repo.
    pub fn ci(&self) -> Ci {
        Ci::new(self.path())
    }

    /// Read and parse `.quire/config.fnl` at the given commit SHA.
    ///
    /// Returns defaults if the file does not exist at that commit.
    pub fn repo_config(&self, sha: &str) -> Result<RepoConfig> {
        let path = format!("{sha}:.quire/config.fnl");

        // cat-file -e: exit 0 if the object exists, non-zero if absent.
        // Absence is the expected case; silence git's "fatal: path ... does
        // not exist" so it doesn't land in the server log.
        let exists = self
            .git(&["cat-file", "-e", &path])
            .stderr(std::process::Stdio::null())
            .status()?
            .success();
        if !exists {
            return Ok(RepoConfig::default());
        }

        let out = self
            .git(&["show", &path])
            .stdout(std::process::Stdio::piped())
            .output()?;
        let source = String::from_utf8(out.stdout)?;
        Ok(Fennel::load_config_str(&source, ".quire/config.fnl")?)
    }

    /// The base directory for CI runs (`runs/<repo>/`).
    pub fn runs_base(&self) -> PathBuf {
        self.quire_root.join("runs").join(&self.name)
    }

    /// Access CI runs for this repo.
    pub fn runs(&self, db_path: &Path) -> Runs {
        Runs::new(
            db_path.to_path_buf(),
            self.name().to_string(),
            self.runs_base(),
        )
    }
}

/// Per-repo CI configuration parsed from `.quire/config.fnl`.
#[derive(serde::Deserialize, Debug, Default, Clone)]
#[serde(default, rename_all = "kebab-case")]
pub struct RepoConfig {
    /// Remotes to mirror every pushed ref to, keyed by remote URL. Each
    /// value names the global `:secrets` entry holding that remote's push
    /// token. Empty disables mirroring.
    pub mirrors: HashMap<String, String>,
}

/// Application runtime context.
///
/// Carries configuration and provides resolved paths to repositories.
/// Commands receive a `&Quire` instead of threading config around.
#[derive(Clone)]
pub struct Quire {
    base_dir: PathBuf,
    pub config: GlobalConfig,
    db_pool: Arc<OnceLock<Mutex<rusqlite::Connection>>>,
}

impl Quire {
    /// Load config from `base_dir/config.fnl` and create a `Quire` rooted there.
    ///
    /// Returns built-in defaults if the file is absent; propagates parse errors.
    pub fn load(base_dir: PathBuf) -> Result<Self> {
        let config_path = base_dir.join("config.fnl");
        let config = match Fennel::load_config::<GlobalConfig>(&config_path) {
            Ok(config) => config,
            Err(FennelError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                tracing::warn!(path = %config_path.display(), "config file not found, using defaults");
                GlobalConfig::default()
            }
            Err(e) => return Err(e.into()),
        };
        Ok(Self {
            base_dir,
            config,
            db_pool: Arc::new(OnceLock::new()),
        })
    }

    pub fn base_dir(&self) -> &Path {
        &self.base_dir
    }

    pub fn repos_dir(&self) -> PathBuf {
        self.base_dir.join("repos")
    }

    pub fn config_path(&self) -> PathBuf {
        self.base_dir.join("config.fnl")
    }

    pub fn db_path(&self) -> PathBuf {
        self.base_dir.join("quire.db")
    }

    pub fn socket_path(&self) -> PathBuf {
        self.base_dir.join("server.sock")
    }

    /// Return the shared DB connection for the web view.
    ///
    /// Lazily initialises the connection on first call. Once open, the
    /// same connection is reused for all subsequent requests.
    pub fn db_pool(&self) -> std::sync::MutexGuard<'_, rusqlite::Connection> {
        let mutex = self.db_pool.get_or_init(|| {
            let conn = crate::db::open(&self.db_path()).expect("failed to open database");
            Mutex::new(conn)
        });
        mutex.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Look up an existing repository by name.
    ///
    /// Returns an error if the name fails validation or the repo does not
    /// exist on disk.
    pub fn repo(&self, name: &str) -> Result<Repo> {
        let name: RepoName = name.parse()?;
        let repo = Repo::new(&self.repos_dir(), &name);
        if repo.exists() {
            Ok(repo)
        } else {
            Err(crate::Error::RepoNotFound(name.to_string()))
        }
    }

    /// Resolve a filesystem path to a `Repo`.
    ///
    /// Delegates to `Repo::from_path` for path and name validation.
    pub fn repo_from_path(&self, path: &Path) -> Result<Repo> {
        Repo::from_path(&self.repos_dir(), path)
    }

    /// List all repositories under the repos directory.
    ///
    /// Walks at most two levels deep, collecting directories ending in `.git`.
    /// This enforces the "at most one level of grouping" rule structurally.
    pub fn repos(&self) -> Result<impl Iterator<Item = Repo>> {
        let repos_dir = self.repos_dir();

        let mut repos: Vec<Repo> = walkdir::WalkDir::new(&repos_dir)
            .max_depth(2)
            .into_iter()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_type().is_dir())
            .filter_map(|entry| {
                let name = entry.path().strip_prefix(&repos_dir).ok()?;
                name.to_string_lossy().parse::<RepoName>().ok()
            })
            .map(|name| Repo::new(&repos_dir, &name))
            .collect::<Vec<_>>();

        repos.sort_by(|a, b| a.name().cmp(b.name()));
        Ok(repos.into_iter())
    }
}

#[cfg(test)]
impl Default for Quire {
    fn default() -> Self {
        Self {
            base_dir: PathBuf::from("/var/quire"),
            config: GlobalConfig::default(),
            db_pool: Arc::new(OnceLock::new()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quire() -> Quire {
        Quire::default()
    }

    #[test]
    fn default_paths() {
        let q = Quire::default();
        assert_eq!(q.base_dir(), Path::new("/var/quire"));
        assert_eq!(q.repos_dir(), PathBuf::from("/var/quire/repos"));
        assert_eq!(q.config_path(), PathBuf::from("/var/quire/config.fnl"));
        assert_eq!(q.socket_path(), PathBuf::from("/var/quire/server.sock"));
    }

    #[test]
    fn repo_name_valid() {
        assert!("foo.git".parse::<RepoName>().is_ok());
        assert!("work/foo.git".parse::<RepoName>().is_ok());
    }

    #[test]
    fn repo_name_returns_name() {
        let q = quire();
        let name: RepoName = "foo.git".parse().unwrap();
        let repo = Repo::new(&q.repos_dir(), &name);
        assert_eq!(repo.name(), "foo.git");
    }

    #[test]
    fn repos_lists_bare_repos() {
        let dir = tempfile::tempdir().expect("tempdir");
        let q = Quire::load(dir.path().to_path_buf()).expect("load");
        let repos_dir = q.repos_dir();

        // Create two bare repos.
        for name in ["alpha.git", "work/bravo.git"] {
            let bare = repos_dir.join(name);
            fs_err::create_dir_all(&bare).expect("mkdir");
            git_in(&bare, &["init", "--bare", "-b", "main"]);
        }

        let repos: Vec<_> = q.repos().expect("repos").collect();
        assert_eq!(repos.len(), 2);
        assert_eq!(repos[0].name(), "alpha.git");
        assert_eq!(repos[1].name(), "work/bravo.git");
    }

    fn bare_repo(dir: &tempfile::TempDir, name: &str) -> Repo {
        let q = Quire::load(dir.path().to_path_buf()).expect("load");
        let bare = q.repos_dir().join(name);
        fs_err::create_dir_all(&bare).expect("mkdir");
        git_in(&bare, &["init", "--bare", "-b", "main"]);
        q.repo(name).expect("repo")
    }

    #[test]
    fn new_repo_is_not_archived() {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = bare_repo(&dir, "foo.git");
        assert!(!repo.is_archived().expect("is_archived"));
    }

    #[test]
    fn set_archived_round_trips() {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = bare_repo(&dir, "foo.git");

        repo.set_archived(true).expect("archive");
        assert!(repo.is_archived().expect("is_archived"));

        repo.set_archived(false).expect("unarchive");
        assert!(!repo.is_archived().expect("is_archived"));
    }

    #[test]
    fn set_archived_is_idempotent() {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = bare_repo(&dir, "foo.git");

        repo.set_archived(false).expect("unarchive unset flag");
        repo.set_archived(true).expect("archive");
        repo.set_archived(true).expect("archive again");
        assert!(repo.is_archived().expect("is_archived"));
    }

    #[test]
    fn uninitialized_repo_dir_is_not_archived() {
        let dir = tempfile::tempdir().expect("tempdir");
        let q = Quire::load(dir.path().to_path_buf()).expect("load");
        fs_err::create_dir_all(q.repos_dir().join("foo.git")).expect("mkdir");

        let repo = q.repo("foo.git").expect("repo");
        assert!(!repo.is_archived().expect("is_archived"));
    }

    #[test]
    fn archived_flag_is_per_repo() {
        let dir = tempfile::tempdir().expect("tempdir");
        let foo = bare_repo(&dir, "foo.git");
        let bar = bare_repo(&dir, "bar.git");

        foo.set_archived(true).expect("archive");
        assert!(!bar.is_archived().expect("is_archived"));
    }

    #[test]
    fn is_archived_rejects_non_boolean_value() {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = bare_repo(&dir, "foo.git");
        git_in(
            &repo.path(),
            &["config", "--file", "config", ARCHIVED_KEY, "banana"],
        );

        let err = repo.is_archived().expect_err("non-boolean should error");
        assert!(matches!(err, crate::Error::GitConfig { .. }), "{err:?}");
    }

    #[test]
    fn repos_empty_when_no_dirs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let q = Quire::load(dir.path().to_path_buf()).expect("load");
        let repos: Vec<_> = q.repos().expect("repos").collect();
        assert!(repos.is_empty());
    }

    #[test]
    fn repo_resolves_path() {
        let q = quire();
        let name: RepoName = "foo.git".parse().unwrap();
        assert_eq!(
            Repo::new(&q.repos_dir(), &name).path(),
            Path::new("/var/quire/repos/foo.git")
        );
    }

    #[test]
    fn rejects_empty() {
        let q = quire();
        assert!(q.repo("").is_err());
    }

    #[test]
    fn rejects_traversal() {
        let q = quire();
        assert!(q.repo("../foo.git").is_err());
        assert!(q.repo("foo/../../bar.git").is_err());
        assert!(q.repo("./foo.git").is_err());
    }

    #[test]
    fn rejects_no_git_suffix() {
        let q = quire();
        assert!(q.repo("foo").is_err());
    }

    #[test]
    fn rejects_deep_nesting() {
        let q = quire();
        assert!(q.repo("a/b/c.git").is_err());
    }

    #[test]
    fn rejects_double_slash() {
        let q = quire();
        assert!(q.repo("foo//bar.git").is_err());
    }

    #[test]
    fn rejects_dot_git_segment() {
        let q = quire();
        assert!(q.repo("foo/.git").is_err());
    }

    #[test]
    fn repo_from_path_valid() {
        let dir = tempfile::tempdir().expect("tempdir");
        let q = Quire::load(dir.path().to_path_buf()).expect("load");
        let path = dir.path().join("repos").join("foo.git");
        let repo = q.repo_from_path(&path).expect("should resolve");
        assert_eq!(repo.path(), path);
    }

    #[test]
    fn repo_from_path_outside_repos() {
        let dir = tempfile::tempdir().expect("tempdir");
        let q = Quire::load(dir.path().to_path_buf()).expect("load");
        let path = PathBuf::from("/tmp/evil.git");
        assert!(q.repo_from_path(&path).is_err());
    }

    #[test]
    fn repo_from_path_rejects_bad_name() {
        let dir = tempfile::tempdir().expect("tempdir");
        let q = Quire::load(dir.path().to_path_buf()).expect("load");
        let path = dir.path().join("repos").join("foo"); // missing .git
        assert!(q.repo_from_path(&path).is_err());
    }

    #[test]
    fn global_config_ci_defaults() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs_err::write(dir.path().join("config.fnl"), "{}").expect("write");

        let q = Quire::load(dir.path().to_path_buf()).expect("should load");
        assert_eq!(q.config.ci.executor, Executor::Process);
        assert_eq!(q.config.port, 3000);
    }

    #[test]
    fn global_config_parses_custom_port() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs_err::write(dir.path().join("config.fnl"), r#"{:port 4000}"#).expect("write");

        let q = Quire::load(dir.path().to_path_buf()).expect("should load");
        assert_eq!(q.config.port, 4000);
    }

    #[test]
    fn global_config_loads_from_fennel_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs_err::write(dir.path().join("config.fnl"), "{}").expect("write");

        let q = Quire::load(dir.path().to_path_buf()).expect("should load");
        assert!(q.config.secrets.is_empty());
    }

    #[test]
    fn global_config_missing_file_uses_defaults() {
        let dir = tempfile::tempdir().expect("tempdir");

        let q = Quire::load(dir.path().to_path_buf()).expect("missing file should use defaults");
        assert_eq!(q.config.port, 3000);
        assert!(q.config.sentry.is_none());
        assert!(q.config.secrets.is_empty());
    }

    #[test]
    fn global_config_loads_with_sentry() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs_err::write(
            dir.path().join("config.fnl"),
            r#"{:sentry {:dsn "https://key@sentry.io/123"}}"#,
        )
        .expect("write");

        let q = Quire::load(dir.path().to_path_buf()).expect("should load");
        let sentry = q.config.sentry.expect("sentry should be present");
        assert_eq!(sentry.dsn.reveal().unwrap(), "https://key@sentry.io/123");
    }

    #[test]
    fn global_config_sentry_is_optional() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs_err::write(dir.path().join("config.fnl"), "{}").expect("write");

        let q = Quire::load(dir.path().to_path_buf()).expect("should load");
        assert!(q.config.sentry.is_none());
    }

    #[test]
    fn global_config_secrets_default_empty() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs_err::write(dir.path().join("config.fnl"), "{}").expect("write");

        let q = Quire::load(dir.path().to_path_buf()).expect("should load");
        assert!(q.config.secrets.is_empty());
    }

    #[test]
    fn global_config_loads_secrets_map() {
        let dir = tempfile::tempdir().expect("tempdir");
        let secret_file = dir.path().join("gh_token");
        fs_err::write(&secret_file, "ghp_from_file\n").expect("write secret");
        fs_err::write(
            dir.path().join("config.fnl"),
            format!(
                r#"{{:secrets {{:github_token {{:file "{}"}}
                   :slack_webhook "https://hooks.slack.com/abc"}}}}"#,
                secret_file.display()
            ),
        )
        .expect("write");

        let q = Quire::load(dir.path().to_path_buf()).expect("should load");
        assert_eq!(q.config.secrets.len(), 2);
        assert_eq!(
            q.config.secrets["github_token"].reveal().unwrap(),
            "ghp_from_file"
        );
        assert_eq!(
            q.config.secrets["slack_webhook"].reveal().unwrap(),
            "https://hooks.slack.com/abc"
        );
    }

    #[test]
    fn repo_config_defaults_to_no_mirrors() {
        let config: RepoConfig = Fennel::load_config_str("{}", ".quire/config.fnl").expect("parse");
        assert!(config.mirrors.is_empty());
    }

    #[test]
    fn repo_config_parses_mirror_targets() {
        let source = r#"{:mirrors {"https://github.com/u/r.git" :github-mirror
                                   "https://gitea.example/u/r.git" :gitea-mirror}}"#;
        let config: RepoConfig =
            Fennel::load_config_str(source, ".quire/config.fnl").expect("parse");
        assert_eq!(config.mirrors.len(), 2);
        assert_eq!(
            config
                .mirrors
                .get("https://github.com/u/r.git")
                .map(String::as_str),
            Some("github-mirror")
        );
        assert_eq!(
            config
                .mirrors
                .get("https://gitea.example/u/r.git")
                .map(String::as_str),
            Some("gitea-mirror")
        );
    }

    /// Helper: run a git subcommand in `cwd` with hermetic env, panicking on failure.
    fn git_in(cwd: &Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(cwd)
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@test")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@test")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .output()
            .expect("git command");
        assert!(output.status.success());
    }
}
