//! Dev utilities: seed data for local development.

use miette::{Context, IntoDiagnostic, Result};

use quire::Quire;

/// Seed a tempdir with repo data and return a `Quire` pointing at it.
///
/// Creates a fresh tempdir under `std::env::temp_dir()`, clones the
/// current working directory into it as bare repos (one live, one
/// archived) so the web view has real git data to render. Idempotent —
/// same input, same output.
pub fn seed() -> Result<Quire> {
    let dir = tempfile::tempdir()
        .into_diagnostic()
        .context("failed to create tempdir")?;

    // Leak the TempDir so it outlives the function. The server will
    // clean up on shutdown, or the OS will when the process exits.
    let base_dir = dir.keep();
    tracing::info!(path = %base_dir.display(), "seeded tempdir");

    let quire = Quire::load(base_dir)?;

    // Clone the current working directory as a bare repo so the web view
    // has real git data to render.
    fs_err::create_dir_all(quire.repos_dir())
        .into_diagnostic()
        .context("failed to create repos dir")?;
    let bare_repo = quire.repos_dir().join("example.git");
    let src = std::env::current_dir()
        .into_diagnostic()
        .context("failed to get current directory")?;
    clone_bare(&src, &bare_repo)?;

    // A local clone of the first is cheap (hardlinked objects) and gives
    // the archived badge and list section something to render.
    clone_bare(&bare_repo, &quire.repos_dir().join("retired.git"))?;
    quire.repo("retired.git")?.set_archived(true)?;

    let mut db = quire::db::open(&quire.db_path())
        .into_diagnostic()
        .context("failed to open database")?;
    quire::db::migrate(&mut db).context("failed to run migrations")?;

    Ok(quire)
}

fn clone_bare(src: &std::path::Path, dest: &std::path::Path) -> Result<()> {
    let status = std::process::Command::new("git")
        .args(["clone", "--bare"])
        .arg(src)
        .arg(dest)
        .status()
        .into_diagnostic()
        .context("failed to run git clone")?;
    if !status.success() {
        miette::bail!("git clone --bare failed with {status}");
    }
    Ok(())
}
