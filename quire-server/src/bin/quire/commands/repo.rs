use std::process::Command;

use miette::{IntoDiagnostic, Result, ensure};

use quire::Quire;
use quire::quire::{Repo, RepoName};

pub async fn new(quire: &Quire, raw: &str) -> Result<()> {
    // Accept names with or without the .git suffix.
    let normalized = if raw.ends_with(".git") {
        raw.to_string()
    } else {
        format!("{raw}.git")
    };
    let name: RepoName = normalized.parse()?;

    let repo = Repo::new(&quire.repos_dir(), &name);
    ensure!(!repo.exists(), "repository already exists: {name}");

    // Create parent directory for grouped repos (e.g. work/foo.git).
    if let Some(parent) = repo.path().parent() {
        fs_err::create_dir_all(parent).into_diagnostic()?;
    }

    let status = Command::new("git")
        .args(["init", "--bare", "--initial-branch=main", &name[..]])
        .current_dir(quire.repos_dir())
        .status()
        .into_diagnostic()?;

    ensure!(status.success(), "git init failed");

    tracing::info!(%name, "created repository");
    println!("{name}");

    Ok(())
}

#[derive(serde::Serialize)]
struct ListedRepo {
    name: String,
    archived: bool,
}

pub async fn list(quire: &Quire, json: bool) -> Result<()> {
    let repos = quire
        .repos()?
        .map(|repo| {
            Ok(ListedRepo {
                archived: repo.is_archived()?,
                name: repo.name().to_owned(),
            })
        })
        .collect::<Result<Vec<_>>>()?;

    if json {
        println!("{}", serde_json::to_string(&repos).into_diagnostic()?);
        return Ok(());
    }

    for repo in repos {
        if repo.archived {
            println!("{} (archived)", repo.name);
        } else {
            println!("{}", repo.name);
        }
    }
    Ok(())
}

pub async fn rm(quire: &Quire, name: &RepoName) -> Result<()> {
    let repo = quire.repo(name)?;

    fs_err::remove_dir_all(repo.path()).into_diagnostic()?;

    // Clean up empty parent directory for grouped repos.
    if let Some(parent) = repo.path().parent()
        && parent != quire.repos_dir()
    {
        let _ = fs_err::remove_dir(parent);
    }

    tracing::info!(%name, "removed repository");

    Ok(())
}

pub async fn set_archived(quire: &Quire, name: &RepoName, archived: bool) -> Result<()> {
    quire.repo(name)?.set_archived(archived)?;
    tracing::info!(%name, archived, "set repository archived flag");
    Ok(())
}
