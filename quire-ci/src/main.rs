mod sink;

use std::cell::RefCell;
use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::rc::Rc;

use clap::Parser;
use clap::Subcommand;
use miette::{IntoDiagnostic, Result, bail};
use quire_core::ci::event::{Event, EventKind, JobOutcome, RunOutcome};
use quire_core::ci::pipeline::{self, Pipeline, RunFn};
use quire_core::ci::run::RunMeta;
use quire_core::ci::runtime::{Runtime, RuntimeError, RuntimeEvent, RuntimeHandle};
use quire_core::fennel::FennelError;
use quire_core::secret::SecretRegistry;
use quire_core::telemetry::{self, FmtMode, MietteLayer};

/// Errors from running a job's `run_fn`. Lua errors are re-wrapped
/// via [`FennelError::from_lua`] so they carry the same source-code
/// annotation that compile-time errors get — both miette (terminal)
/// and `%err` (tracing/Sentry) see the full diagnostic.
#[derive(Debug, thiserror::Error, miette::Diagnostic)]
enum JobError {
    #[error(transparent)]
    #[diagnostic(transparent)]
    Fennel(#[from] Box<FennelError>),

    #[error(transparent)]
    #[diagnostic(transparent)]
    Runtime(#[from] RuntimeError),
}

use crate::sink::{EventSink, JsonlSink, NullSink};

const VERSION: &str = env!("QUIRE_VERSION");

/// Run and validate quire CI pipelines.
#[derive(Parser)]
#[command(name = "quire-ci", version = VERSION)]
struct Cli {
    /// Workspace root containing .quire/ci.fnl. Defaults to cwd.
    #[arg(short, long, global = true, default_value = ".")]
    workspace: PathBuf,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Compile and validate a ci.fnl pipeline.
    Validate,

    /// Execute a pipeline locally, deriving the run identity from a
    /// git directory.
    Run {
        /// Where to send the structured event stream. Accepts:
        ///   `null`   — drop events (default).
        ///   `stdout` — write JSONL to stdout.
        ///   `<path>` — write JSONL to this file.
        #[arg(long, default_value = "null", verbatim_doc_comment)]
        events: EventsTarget,

        /// Directory for per-sh CRI log files. Defaults to a fresh
        /// tempdir whose path is printed on stdout at the end of the
        /// run.
        #[arg(long)]
        out_dir: Option<PathBuf>,

        /// Path to the git dir the run is identified by (e.g.
        /// `.git`, or a bare repo). The commit SHA and ref are read
        /// from it.
        #[arg(long)]
        git_dir: PathBuf,
    },
}

/// RAII wrapper around a tempdir holding captured sh logs. On drop,
/// prints each log file's contents to stdout, then lets the underlying
/// [`tempfile::TempDir`] clean up the directory. Drop fires whether
/// the run succeeded or failed.
struct DumpLogsOnDrop {
    dir: tempfile::TempDir,
}

impl DumpLogsOnDrop {
    fn path(&self) -> &std::path::Path {
        self.dir.path()
    }

    /// Walk `<path>/jobs/<job_id>/sh-<n>.log` in alphabetical order
    /// and print each file's contents to stdout, stripping the CRI
    /// line prefix so the output reads like the original sh
    /// stdout/stderr.
    fn dump(&self) -> std::io::Result<()> {
        let jobs_dir = self.path().join("jobs");
        let mut jobs: Vec<_> = fs_err::read_dir(&jobs_dir)?
            .filter_map(Result::ok)
            .collect();
        jobs.sort_by_key(|e| e.file_name());
        for job in jobs {
            let mut shes: Vec<_> = fs_err::read_dir(job.path())?
                .filter_map(Result::ok)
                .collect();
            shes.sort_by_key(|e| e.file_name());
            for sh in shes {
                println!(
                    "==> {}/{}",
                    job.file_name().to_string_lossy(),
                    sh.file_name().to_string_lossy(),
                );
                let contents = fs_err::read_to_string(sh.path())?;
                for line in contents.lines() {
                    // CRI: "<ts> <stream> <tag> <text>"
                    let stripped = line.splitn(4, ' ').nth(3).unwrap_or(line);
                    println!("{stripped}");
                }
            }
        }
        Ok(())
    }
}

impl Drop for DumpLogsOnDrop {
    fn drop(&mut self) {
        // Field drops run after this body, so `self.dir` cleans up
        // the directory after we've finished reading from it.
        let _ = self.dump();
    }
}

/// Where the event stream is written. Resolved into a concrete
/// [`EventSink`] at run time.
#[derive(Clone, Debug)]
enum EventsTarget {
    Null,
    Stdout,
    File(PathBuf),
}

impl std::str::FromStr for EventsTarget {
    type Err = std::convert::Infallible;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s {
            "null" => EventsTarget::Null,
            "stdout" => EventsTarget::Stdout,
            path => EventsTarget::File(PathBuf::from(path)),
        })
    }
}

fn main() -> Result<()> {
    miette::set_panic_hook();

    let cli = Cli::parse();
    let workspace = cli.workspace;

    match cli.command {
        Commands::Validate => validate(workspace),
        Commands::Run {
            events,
            out_dir,
            git_dir,
        } => {
            let sink: Box<dyn EventSink> = match events {
                EventsTarget::Null => Box::new(NullSink),
                EventsTarget::Stdout => Box::new(JsonlSink::new(io::stdout())),
                EventsTarget::File(path) => {
                    let file = fs_err::File::create(&path).into_diagnostic()?;
                    Box::new(JsonlSink::new(io::BufWriter::new(file.into_parts().0)))
                }
            };
            let (log_dir, _dump) = match out_dir {
                Some(path) => {
                    fs_err::create_dir_all(&path).into_diagnostic()?;
                    (path, None)
                }
                None => {
                    let dir = tempfile::tempdir().into_diagnostic()?;
                    let path = dir.path().to_path_buf();
                    (path, Some(DumpLogsOnDrop { dir }))
                }
            };
            // No type registrations: quire-ci's user-level errors
            // (CompileError, JobError, FennelError) are not logged at
            // tracing::error, so the miette renderer would never fire
            // for them. The layer stays installed in case future ops
            // errors want to register types.
            let miette_layer = MietteLayer::new();
            // _guard must be declared AFTER _sentry so it drops BEFORE it:
            // a failure to flush traces can then still reach Sentry.
            let _guard =
                telemetry::init_telemetry("quire-ci", miette_layer, FmtMode::Plain, None, VERSION)?;

            let sha = git_rev_parse(&git_dir, "HEAD")?;
            let git_ref = git_symbolic_ref(&git_dir).unwrap_or_else(|_| "@".to_string());
            let meta = RunMeta {
                sha,
                r#ref: git_ref,
                pushed_at: jiff::Timestamp::now(),
            };

            let run_span =
                tracing::info_span!("quire.ci.run", sha = %meta.sha, r#ref = %meta.r#ref);
            let _run_span = run_span.entered();

            // No secret source in local runs: the server transport that
            // served them was removed pending the CI rearchitecture, so
            // every `(secret ...)` call resolves to an unknown-secret
            // error.
            let registry = SecretRegistry::from(HashMap::new());

            run_pipeline(workspace, sink, log_dir, meta, registry)
        }
    }
}

fn git_rev_parse(git_dir: &std::path::Path, rev: &str) -> Result<String> {
    let out = std::process::Command::new("git")
        .arg("--git-dir")
        .arg(git_dir)
        .arg("rev-parse")
        .arg(rev)
        .output()
        .into_diagnostic()?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("git rev-parse {rev} failed: {stderr}");
    }
    Ok(String::from_utf8(out.stdout)
        .into_diagnostic()?
        .trim()
        .to_string())
}

fn git_symbolic_ref(git_dir: &std::path::Path) -> Result<String> {
    let out = std::process::Command::new("git")
        .arg("--git-dir")
        .arg(git_dir)
        .arg("symbolic-ref")
        .arg("HEAD")
        .output()
        .into_diagnostic()?;
    if !out.status.success() {
        bail!("HEAD is detached");
    }
    Ok(String::from_utf8(out.stdout)
        .into_diagnostic()?
        .trim()
        .to_string())
}

fn validate(workspace: PathBuf) -> Result<()> {
    let pipeline = compile_at(&workspace)?;

    if pipeline.job_count() == 0 {
        println!("No jobs registered.");
        return Ok(());
    }

    if let Some(image) = pipeline.image() {
        println!("Image: {image}");
    }

    println!("Jobs (topological order):");
    for job in pipeline.jobs() {
        let inputs = job.inputs.join(", ");
        println!("  {} <- [{inputs}]", job.id);
    }

    println!("\nAll validations passed.");
    Ok(())
}

fn run_pipeline(
    workspace: PathBuf,
    mut sink: Box<dyn EventSink>,
    log_dir: PathBuf,
    meta: RunMeta,
    registry: SecretRegistry,
) -> Result<()> {
    let pipeline = match compile_at(&workspace) {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(
                error = &*e as &(dyn std::error::Error + 'static),
                "ci.fnl failed to compile"
            );
            sink.emit(Event {
                at_ms: jiff::Timestamp::now().as_millisecond(),
                kind: EventKind::RunFinished {
                    outcome: RunOutcome::PipelineFailure,
                },
            })
            .expect("emit run_finished");
            return Ok(());
        }
    };

    let job_ids: Vec<String> = pipeline.jobs().iter().map(|j| j.id.clone()).collect();
    if job_ids.is_empty() {
        sink.emit(Event {
            at_ms: jiff::Timestamp::now().as_millisecond(),
            kind: EventKind::RunFinished {
                outcome: RunOutcome::Succeeded,
            },
        })
        .expect("emit run_finished");
        return Ok(());
    }

    // Keep the source around so a Lua failure inside a run-fn can be
    // wrapped via `FennelError::from_lua` — same source-code-annotated
    // diagnostic that compile-time errors get.
    let source = pipeline.source().to_string();
    let source_name = pipeline.source_name().to_string();

    let sink: Rc<RefCell<Box<dyn EventSink>>> = Rc::new(RefCell::new(sink));

    let runtime = Rc::new(Runtime::new(pipeline, registry, &meta, workspace, log_dir));

    // Active job pointer, shared between the main loop and the
    // runtime callback. The callback translates RuntimeEvent into
    // wire events; consumers pair ShStarted/ShFinished by job_id +
    // sequence to assemble a per-sh DB row.
    let current_job: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));

    {
        let cb_sink = sink.clone();
        let cb_current_job = current_job.clone();
        runtime.set_event_callback(Box::new(move |event| {
            let job_id = cb_current_job
                .borrow()
                .clone()
                .expect("runtime fires sh events only inside enter_job/leave_job");
            let kind = match event {
                RuntimeEvent::ShStarted { cmd } => EventKind::ShStarted {
                    job_id,
                    cmd: cmd.to_string(),
                },
                RuntimeEvent::ShFinished { exit } => EventKind::ShFinished {
                    job_id,
                    exit_code: exit,
                },
            };
            let wire = Event {
                at_ms: jiff::Timestamp::now().as_millisecond(),
                kind,
            };
            cb_sink.borrow_mut().emit(wire).expect("emit sh event");
        }));
    }

    // Install the runtime on the Lua VM for the duration of this
    // function. Dropping `_runtime_guard` at end of scope tears the
    // install down — including on the early `Err(err.into())` return
    // below.
    let _runtime_guard =
        RuntimeHandle::install(runtime.clone(), runtime.lua()).expect("install runtime on Lua VM");

    let mut failed_job: Option<(String, JobError)> = None;
    for job_id in &job_ids {
        *current_job.borrow_mut() = Some(job_id.clone());

        sink.borrow_mut()
            .emit(Event {
                at_ms: jiff::Timestamp::now().as_millisecond(),
                kind: EventKind::JobStarted {
                    job_id: job_id.clone(),
                },
            })
            .expect("emit job_started");

        let run_fn = runtime
            .job(job_id)
            .expect("pipeline.jobs() returns valid ids")
            .run_fn
            .clone();

        runtime.enter_job(job_id);
        let rt =
            RuntimeHandle::runtime_table(runtime.lua()).expect("runtime table should be installed");
        let result: Result<(), JobError> = match run_fn {
            RunFn::Lua(func) => func.call::<mlua::Value>(rt).map(|_| ()).map_err(|lua_err| {
                JobError::Fennel(Box::new(FennelError::from_lua(
                    &source,
                    &source_name,
                    lua_err,
                )))
            }),
            RunFn::Rust(func) => func(&runtime).map_err(JobError::from),
        };
        runtime.leave_job();

        let outcome = if result.is_ok() {
            JobOutcome::Succeeded
        } else {
            JobOutcome::Failed
        };
        sink.borrow_mut()
            .emit(Event {
                at_ms: jiff::Timestamp::now().as_millisecond(),
                kind: EventKind::JobFinished {
                    job_id: job_id.clone(),
                    outcome,
                },
            })
            .expect("emit job_finished");

        *current_job.borrow_mut() = None;

        if let Err(e) = result {
            failed_job = Some((job_id.clone(), e));
            break;
        }
    }

    let run_outcome = if let Some((job_id, err)) = &failed_job {
        // Log at warn so it appears in stderr (and the run's log viewed
        // in the UI) without tripping sentry-tracing's ERROR → Event
        // mapping. Job failures are user-pipeline issues, not ops.
        tracing::warn!(job = %job_id, error = err as &(dyn std::error::Error + 'static), "job run-fn failed");
        RunOutcome::PipelineFailure
    } else {
        RunOutcome::Succeeded
    };

    sink.borrow_mut()
        .emit(Event {
            at_ms: jiff::Timestamp::now().as_millisecond(),
            kind: EventKind::RunFinished {
                outcome: run_outcome,
            },
        })
        .expect("emit run_finished");

    Ok(())
}

/// Read and compile the ci.fnl at `<workspace>/.quire/ci.fnl`.
fn compile_at(workspace: &std::path::Path) -> Result<Pipeline> {
    let path = workspace.join(".quire").join("ci.fnl");
    let source = fs_err::read_to_string(&path).into_diagnostic()?;
    Ok(pipeline::compile(&source, &path.display().to_string())?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_events_target_classifies_input() {
        assert!(matches!("null".parse(), Ok(EventsTarget::Null)));
        assert!(matches!("stdout".parse(), Ok(EventsTarget::Stdout)));
        let Ok(EventsTarget::File(path)) = "/tmp/run.jsonl".parse::<EventsTarget>() else {
            panic!("expected File target");
        };
        assert_eq!(path, PathBuf::from("/tmp/run.jsonl"));
    }

    #[test]
    fn run_requires_git_dir() {
        let Err(err) = Cli::try_parse_from(["quire-ci", "run"]) else {
            panic!("expected a missing --git-dir to be rejected");
        };
        assert_eq!(err.kind(), clap::error::ErrorKind::MissingRequiredArgument);
    }

    #[test]
    fn workspace_is_accepted_on_either_side_of_the_subcommand() {
        for args in [
            ["quire-ci", "-w", "/ws", "validate"],
            ["quire-ci", "validate", "-w", "/ws"],
        ] {
            let Ok(cli) = Cli::try_parse_from(args) else {
                panic!("expected {args:?} to parse");
            };
            assert_eq!(cli.workspace, PathBuf::from("/ws"));
        }
    }
}
