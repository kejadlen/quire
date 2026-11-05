//! Askama template structs and their formatting methods.

use askama::Template;

use super::format;

/// The build version, exposed to every template for the footer.
fn pkg_version() -> &'static str {
    env!("QUIRE_VERSION")
}

// ── Commit ID ─────────────────────────────────────────────────────────

/// A git commit SHA paired with an optional jj change ID.
///
/// Display methods prefer the change ID when present, falling back to the
/// git SHA. Used wherever a commit badge or reference is shown in templates.
pub struct CommitId {
    pub sha: String,
    pub change_id: Option<String>,
}

impl CommitId {
    pub fn new(sha: String, change_id: Option<String>) -> Self {
        Self { sha, change_id }
    }

    fn display(&self) -> &str {
        self.change_id.as_deref().unwrap_or(self.sha.as_str())
    }

    /// First 4 chars of the display ID (bold prefix in commit badges).
    pub fn head(&self) -> &str {
        let s = self.display();
        &s[..s.len().min(4)]
    }

    /// Chars 4–8 of the display ID (dimmed suffix in commit badges).
    pub fn tail(&self) -> &str {
        let s = self.display();
        let start = s.len().min(4);
        &s[start..s.len().min(8)]
    }

    /// First 8 chars of the git SHA, used for tooltips and secondary display.
    pub fn sha_short(&self) -> &str {
        &self.sha[..self.sha.len().min(8)]
    }

    pub fn sha_full(&self) -> &str {
        &self.sha
    }
}

/// A section nav link in the repo tab bar.
pub struct SectionLink {
    pub label: &'static str,
    pub href: String,
    pub active: bool,
}

/// Build the section nav links for a repo page.
///
/// CI is included only when `authed` — the decision belongs here, not in the
/// template.
pub fn nav_sections(repo: &str, active: &str, authed: bool) -> Vec<SectionLink> {
    let mut sections = vec![
        SectionLink {
            label: "overview",
            href: format!("/{repo}"),
            active: active == "overview",
        },
        SectionLink {
            label: "tree",
            href: format!("/{repo}/tree"),
            active: active == "tree",
        },
        SectionLink {
            label: "log",
            href: format!("/{repo}/log"),
            active: active == "log",
        },
    ];
    if authed {
        sections.push(SectionLink {
            label: "ci",
            href: format!("/{repo}/ci"),
            active: active == "ci",
        });
    }
    sections
}

/// A navigation breadcrumb entry.
///
/// When `href` is `Some`, the crumb renders as a clickable link.
pub struct Crumb {
    pub label: String,
    pub href: Option<String>,
}

impl Crumb {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            href: None,
        }
    }

    pub fn with_href(label: impl Into<String>, href: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            href: Some(href.into()),
        }
    }
}

// ── Run list ───────────────────────────────────────────────────────

#[derive(Template)]
#[template(path = "ci/run_list.html")]
pub struct RunListTemplate {
    pub repo: String,
    pub crumbs: Option<Vec<Crumb>>,
    pub archived: bool,
    pub runs: Vec<RunListRow>,
    pub sections: Vec<SectionLink>,
}

impl RunListTemplate {
    pub fn version(&self) -> &'static str {
        pkg_version()
    }
}

pub struct RunListRow {
    pub id: String,
    pub outcome: Option<String>,
    pub sha: String,
    pub ref_name: String,
    pub created_at: i64,
    pub dispatched_at: Option<i64>,
    pub resolved_at: Option<i64>,
}

impl RunListRow {
    pub fn state(&self) -> &str {
        format::derive_run_state(self.outcome.as_deref(), self.dispatched_at)
    }

    pub fn state_class(&self) -> &'static str {
        format::state_class(self.state())
    }

    pub fn sha_short(&self) -> &str {
        &self.sha[..self.sha.len().min(8)]
    }

    pub fn branch_short(&self) -> &str {
        self.ref_name.trim_start_matches("refs/heads/")
    }

    pub fn queued_relative(&self) -> String {
        format::format_timestamp_relative(self.created_at)
    }

    pub fn queued_iso(&self) -> String {
        format::format_timestamp_iso(self.created_at)
    }

    pub fn duration_display(&self) -> String {
        format::format_duration(self.dispatched_at, self.resolved_at)
    }
}

// ── Run detail ─────────────────────────────────────────────────────

#[derive(Template)]
#[template(path = "ci/run_detail.html")]
pub struct RunDetailTemplate {
    pub repo: String,
    pub crumbs: Option<Vec<Crumb>>,
    pub archived: bool,
    pub run: DetailRun,
    pub jobs: Vec<DetailJob>,
    pub quire_ci_log: String,
    pub sections: Vec<SectionLink>,
}

impl RunDetailTemplate {
    pub fn version(&self) -> &'static str {
        pkg_version()
    }
}

pub struct DetailRun {
    pub outcome: Option<String>,
    pub sha: String,
    pub ref_name: String,
    pub created_at: i64,
    pub dispatched_at: Option<i64>,
    pub resolved_at: Option<i64>,
}

impl DetailRun {
    pub fn state(&self) -> &str {
        format::derive_run_state(self.outcome.as_deref(), self.dispatched_at)
    }

    pub fn state_class(&self) -> &'static str {
        format::state_class(self.state())
    }

    pub fn sha_short(&self) -> &str {
        &self.sha[..self.sha.len().min(8)]
    }

    pub fn branch_short(&self) -> &str {
        self.ref_name.trim_start_matches("refs/heads/")
    }

    pub fn queued_relative(&self) -> String {
        format::format_timestamp_relative(self.created_at)
    }

    pub fn queued_iso(&self) -> String {
        format::format_timestamp_iso(self.created_at)
    }

    pub fn started_display(&self) -> String {
        self.dispatched_at
            .map(format::format_timestamp_relative)
            .unwrap_or_else(|| "—".to_string())
    }

    pub fn started_iso(&self) -> String {
        self.dispatched_at
            .map(format::format_timestamp_iso)
            .unwrap_or_default()
    }

    pub fn has_started(&self) -> bool {
        self.dispatched_at.is_some()
    }

    pub fn finished_display(&self) -> String {
        self.resolved_at
            .map(format::format_timestamp_relative)
            .unwrap_or_else(|| "—".to_string())
    }

    pub fn finished_iso(&self) -> String {
        self.resolved_at
            .map(format::format_timestamp_iso)
            .unwrap_or_default()
    }

    pub fn has_finished(&self) -> bool {
        self.resolved_at.is_some()
    }

    pub fn is_resolved(&self) -> bool {
        self.outcome.is_some()
    }

    pub fn is_terminal(&self) -> bool {
        self.is_resolved()
    }

    pub fn duration_display(&self) -> String {
        format::format_duration(self.dispatched_at, self.resolved_at)
    }
}

pub struct DetailJob {
    pub job_id: String,
    pub state: String,
    pub exit_code: Option<i32>,
    pub started_at_ms: Option<i64>,
    pub finished_at_ms: Option<i64>,
    pub sh_events: Vec<DetailShEvent>,
}

impl DetailJob {
    pub fn state_class(&self) -> &'static str {
        format::state_class(&self.state)
    }

    pub fn duration_display(&self) -> String {
        format::format_duration(self.started_at_ms, self.finished_at_ms)
    }

    pub fn exit_code_filter_nonzero(&self) -> Option<i32> {
        self.exit_code.filter(|&c| c != 0)
    }
}

pub struct DetailShEvent {
    pub started_at_ms: i64,
    pub finished_at_ms: i64,
    pub exit_code: i32,
    pub cmd: String,
    pub log_content: String,
}

impl DetailShEvent {
    pub fn duration_display(&self) -> String {
        format::format_duration(Some(self.started_at_ms), Some(self.finished_at_ms))
    }

    pub fn cmd_display(&self) -> &str {
        &self.cmd
    }
}

// ── Repo list ─────────────────────────────────────────────────────

#[derive(Template)]
#[template(path = "repo_list.html")]
pub struct RepoListTemplate {
    pub repos: Vec<ListedRepo>,
    pub archived: Vec<ListedRepo>,
}

impl RepoListTemplate {
    pub fn version(&self) -> &'static str {
        pkg_version()
    }
}

pub struct ListedRepo {
    pub name: String,
    pub description: Option<String>,
    pub archived: bool,
}

// ── Repo Home ──────────────────────────────────────────────────────

#[derive(Template)]
#[template(path = "repo_home.html")]
pub struct RepoHomeTemplate {
    pub repo: String,
    pub crumbs: Option<Vec<Crumb>>,
    pub head: Option<HeadInfo>,
    pub readme_html: Option<String>,
    pub recent_runs: Vec<RunListRow>,
    pub recent_changes: Vec<ChangeRow>,
    pub sections: Vec<SectionLink>,
    pub clone_host: String,
    pub mirrors: Vec<MirrorLink>,
    pub archived: bool,
}

impl RepoHomeTemplate {
    pub fn version(&self) -> &'static str {
        pkg_version()
    }

    pub fn latest_ci_state(&self) -> &str {
        self.recent_runs
            .first()
            .map(|r| r.state())
            .unwrap_or("none")
    }

    pub fn latest_ci_state_class(&self) -> &'static str {
        self.recent_runs
            .first()
            .map(|r| r.state_class())
            .unwrap_or("")
    }

    pub fn clone_url(&self) -> String {
        format!("https://{}/{}.git", self.clone_host, self.repo)
    }
}

pub struct HeadInfo {
    pub id: CommitId,
    pub description: String,
    pub age: String,
    pub bookmark: String,
}

pub struct ChangeRow {
    pub id: CommitId,
    pub description: String,
    pub age: String,
    pub commit_url: String,
}

/// A mirror remote linked from the repo sidebar.
pub struct MirrorLink {
    /// The configured push URL, used as the link target.
    pub url: String,
    /// Display form: scheme and trailing `.git` stripped.
    pub label: String,
}

impl MirrorLink {
    pub fn new(url: String) -> Self {
        let stripped = url
            .strip_prefix("https://")
            .or_else(|| url.strip_prefix("http://"))
            .unwrap_or(&url);
        let label = stripped
            .trim_end_matches(".git")
            .trim_end_matches('/')
            .to_owned();
        Self { url, label }
    }
}

// ── Config ─────────────────────────────────────────────────────────

#[derive(Template)]
#[template(path = "config.html")]
pub struct ConfigTemplate {
    pub crumbs: Option<Vec<Crumb>>,
    pub config: crate::GlobalConfig,
}

impl ConfigTemplate {
    pub fn version(&self) -> &'static str {
        pkg_version()
    }

    pub fn sorted_secrets(&self) -> Vec<(&String, &quire_core::secret::SecretString)> {
        let mut pairs: Vec<_> = self.config.secrets.iter().collect();
        pairs.sort_by_key(|(k, _)| *k);
        pairs
    }
}

// ── Tree view ─────────────────────────────────────────────────────

#[derive(Template)]
#[template(path = "tree.html")]
pub struct TreeTemplate {
    pub repo: String,
    pub crumbs: Option<Vec<Crumb>>,
    pub archived: bool,
    pub sections: Vec<SectionLink>,
    /// Current directory path relative to repo root ("" = root).
    pub path: String,
    /// Active bookmark name (e.g. "main").
    pub bookmark: String,
    pub head: CommitId,
    pub entries: Vec<TreeEntry>,
    pub recent_changes: Vec<ChangeRow>,
}

impl TreeTemplate {
    pub fn version(&self) -> &'static str {
        pkg_version()
    }

    pub fn parent_url(&self) -> String {
        if self.path.is_empty() {
            return format!("/{}", self.repo);
        }
        match self.path.rfind('/') {
            Some(idx) => format!("/{}/tree/{}", self.repo, &self.path[..idx]),
            None => format!("/{}/tree", self.repo),
        }
    }

    pub fn dir_entry_url(&self, name: &str) -> String {
        if self.path.is_empty() {
            format!("/{}/tree/{}", self.repo, name)
        } else {
            format!("/{}/tree/{}/{}", self.repo, self.path, name)
        }
    }

    pub fn dir_count(&self) -> usize {
        self.entries.iter().filter(|e| e.is_dir()).count()
    }

    pub fn submodule_count(&self) -> usize {
        self.entries.iter().filter(|e| e.is_submodule()).count()
    }

    pub fn file_count(&self) -> usize {
        self.entries.iter().filter(|e| e.is_file()).count()
    }
}

pub struct TreeEntry {
    pub kind: TreeEntryKind,
    pub name: String,
    pub last_msg: String,
    pub age: String,
}

pub enum TreeEntryKind {
    Up,
    Dir,
    File,
    Submodule,
}

impl TreeEntry {
    pub fn is_dir(&self) -> bool {
        matches!(self.kind, TreeEntryKind::Dir)
    }

    pub fn is_file(&self) -> bool {
        matches!(self.kind, TreeEntryKind::File)
    }

    pub fn is_submodule(&self) -> bool {
        matches!(self.kind, TreeEntryKind::Submodule)
    }

    pub fn is_up(&self) -> bool {
        matches!(self.kind, TreeEntryKind::Up)
    }

    pub fn is_dir_like(&self) -> bool {
        matches!(self.kind, TreeEntryKind::Dir | TreeEntryKind::Submodule)
    }
}

// ── Commit view ───────────────────────────────────────────────────

#[derive(Template)]
#[template(path = "commit.html")]
pub struct CommitTemplate {
    pub repo: String,
    pub crumbs: Option<Vec<Crumb>>,
    pub archived: bool,
    pub sections: Vec<SectionLink>,
    pub sha: String,
    pub sha_short: String,
    pub sha_head: String,
    pub sha_tail: String,
    pub author: String,
    pub email: String,
    pub date_relative: String,
    pub date_iso: String,
    pub subject: String,
    pub body: String,
    pub parents: Vec<CommitParent>,
    pub diff: String,
    pub change_id: String,
}

impl CommitTemplate {
    pub fn version(&self) -> &'static str {
        pkg_version()
    }

    pub fn change_id_head(&self) -> &str {
        &self.change_id[..self.change_id.len().min(12)]
    }

    pub fn change_id_tail(&self) -> &str {
        &self.change_id[self.change_id.len().min(12)..]
    }
}

pub struct CommitParent {
    pub id: CommitId,
    pub commit_url: String,
}

// ── Commit log ────────────────────────────────────────────────────

#[derive(Template)]
#[template(path = "log.html")]
pub struct LogTemplate {
    pub repo: String,
    pub crumbs: Option<Vec<Crumb>>,
    pub archived: bool,
    pub sections: Vec<SectionLink>,
    pub changes: Vec<ChangeRow>,
    pub bookmark: String,
    pub head: CommitId,
}

impl LogTemplate {
    pub fn version(&self) -> &'static str {
        pkg_version()
    }
}

// ── Error ──────────────────────────────────────────────────────────

#[derive(Template)]
#[template(path = "error.html")]
pub struct ErrorTemplate {
    pub repo: String,
    pub crumbs: Option<Vec<Crumb>>,
    pub archived: bool,
    pub title: String,
    pub detail: String,
}

impl ErrorTemplate {
    pub fn version(&self) -> &'static str {
        pkg_version()
    }
}

// ── File view ─────────────────────────────────────────────────────

#[derive(Template)]
#[template(path = "file.html")]
pub struct FileViewTemplate {
    pub repo: String,
    pub crumbs: Option<Vec<Crumb>>,
    pub archived: bool,
    pub sections: Vec<SectionLink>,
    pub path: String,
    pub bookmark: String,
    pub sha_short: String,
    pub sha_head: String,
    pub sha_tail: String,
    pub last_change_sha: String,
    pub last_change_head: String,
    pub last_change_tail: String,
    pub last_change_msg: String,
    pub last_change_author: String,
    pub last_change_age: String,
    pub line_count: usize,
    pub file_size: String,
    pub language: String,
    pub mode: String,
    pub encoding: String,
    pub line_ending: String,
    pub line_nums: Vec<usize>,
    pub lines: Vec<String>,
}

impl FileViewTemplate {
    pub fn version(&self) -> &'static str {
        pkg_version()
    }
}
