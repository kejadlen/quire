mod commands;
mod server;

use clap::{CommandFactory, Parser, Subcommand};
use clap_complete::Shell;
use miette::IntoDiagnostic;
use miette::Result;
use quire::Quire;
use quire::quire::RepoName;
use quire_core::telemetry::{self, FmtMode, MietteLayer};

const VERSION: &str = env!("QUIRE_VERSION");

#[derive(Parser)]
#[command(name = "quire", version = VERSION, about = "A personal source forge")]
struct Cli {
    /// Output JSON instead of human-readable text.
    #[arg(long, global = true)]
    json: bool,

    /// Root directory for quire data.
    #[arg(
        long,
        global = true,
        env = "QUIRE_BASE_DIR",
        default_value = "/var/quire"
    )]
    base_dir: String,

    /// Generate shell completions and exit.
    #[arg(long, value_enum)]
    completions: Option<Shell>,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Start the HTTP server.
    Serve {
        /// Seed the database with dev data and disable auth on CI routes.
        #[cfg(feature = "dev")]
        #[arg(long)]
        dev: bool,
    },

    /// Dispatch an SSH-originated command.
    Exec {
        /// The original SSH command string (e.g. git-receive-pack '/foo.git').
        /// Pass as a single argument: quire exec "git-receive-pack '/foo.git'"
        command: Vec<String>,
    },

    /// Invoked by git hooks configured via hook.<name>.command.
    Hook {
        /// The hook name (e.g. post-receive).
        hook_name: crate::commands::hook::HookName,
    },

    /// Manage repositories.
    Repo {
        #[command(subcommand)]
        command: RepoCommands,
    },

    /// CI pipeline operations.
    Ci {
        #[command(subcommand)]
        command: CiCommands,
    },

    /// Mirror operations.
    Mirror {
        #[command(subcommand)]
        command: MirrorCommands,
    },
}

#[derive(Subcommand)]
enum RepoCommands {
    /// Create a new bare repository.
    New {
        /// Repository name (e.g. foo.git or work/foo.git).
        /// The .git suffix is added automatically if omitted.
        name: String,
    },

    /// List all repositories.
    List,

    /// Delete a repository.
    Rm {
        /// Repository name (e.g. foo.git or work/foo.git).
        name: RepoName,
    },

    /// Mark a repository read-only and stop its CI and mirroring.
    Archive {
        /// Repository name (e.g. foo.git or work/foo.git).
        name: RepoName,
    },

    /// Reverse `archive`, accepting pushes again.
    Unarchive {
        /// Repository name (e.g. foo.git or work/foo.git).
        name: RepoName,
    },
}

#[derive(Subcommand)]
enum CiCommands {
    /// Validate a repo's ci.fnl without running any jobs.
    Validate {
        /// Commit SHA to validate. Defaults to HEAD.
        #[arg(short, long)]
        sha: Option<String>,
    },

    /// Execute a repo's ci.fnl locally for testing.
    Run {
        /// Commit SHA to run. Defaults to the working-copy revision.
        #[arg(short, long)]
        sha: Option<String>,
    },
}

#[derive(Subcommand)]
enum MirrorCommands {
    /// Push a single ref to the repo's configured mirrors.
    Push {
        /// Repository name (e.g. foo.git or work/foo.git).
        repo: RepoName,
        /// Full ref name to mirror (e.g. refs/heads/main).
        r#ref: String,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    let quire = Quire::load(cli.base_dir.into())?;

    let miette_layer = MietteLayer::new()
        .with_type::<quire::Error>()
        .with_type::<quire::ci::Error>()
        .with_type::<quire::db::MigrationError>()
        .with_type::<quire_core::fennel::FennelError>();
    let _guard = telemetry::init_telemetry(
        miette_layer,
        FmtMode::AutoJson,
        quire.config.sentry.as_ref(),
        VERSION,
    )?;

    if let Some(shell) = cli.completions {
        clap_complete::generate(shell, &mut Cli::command(), "quire", &mut std::io::stdout());
        return Ok(());
    }

    let Some(command) = cli.command else {
        Cli::command().print_help().into_diagnostic()?;
        return Ok(());
    };

    match command {
        Commands::Serve {
            #[cfg(feature = "dev")]
            dev,
        } => {
            #[cfg(not(feature = "dev"))]
            let dev = false;

            #[cfg(feature = "dev")]
            let quire = if dev { commands::dev::seed()? } else { quire };

            let web_routes = {
                let public = quire::quire::web::public_router(quire.clone());
                let ci = quire::quire::web::ci_router(quire.clone());
                let ci = ci.layer(axum::middleware::from_fn(
                    quire::quire::web::auth::require_auth,
                ));
                let merged = public.merge(ci);
                #[cfg(feature = "dev")]
                let merged = if dev {
                    merged.layer(axum::middleware::from_fn(
                        quire::quire::web::auth::inject_dev_user,
                    ))
                } else {
                    merged
                };
                merged
            };
            let api_routes = quire::quire::web::api::router(quire.clone());
            commands::serve::run(&quire, web_routes, api_routes).await?
        }
        Commands::Exec { command } => commands::exec::run(&quire, command).await?,
        Commands::Hook { hook_name } => commands::hook::run(&quire, hook_name).await?,
        Commands::Repo { command } => match command {
            RepoCommands::New { name } => commands::repo::new(&quire, &name).await?,
            RepoCommands::List => commands::repo::list(&quire, cli.json).await?,
            RepoCommands::Rm { name } => commands::repo::rm(&quire, &name).await?,
            RepoCommands::Archive { name } => {
                commands::repo::set_archived(&quire, &name, true).await?
            }
            RepoCommands::Unarchive { name } => {
                commands::repo::set_archived(&quire, &name, false).await?
            }
        },
        Commands::Ci { command } => match command {
            CiCommands::Validate { sha } => commands::ci::validate(sha.as_deref()).await?,
            CiCommands::Run { sha } => commands::ci::run(sha.as_deref()).await?,
        },
        Commands::Mirror { command } => match command {
            MirrorCommands::Push { repo, r#ref } => {
                commands::mirror::push(&quire, &repo, &r#ref).await?
            }
        },
    }

    Ok(())
}
