use std::cell::RefCell;
use std::io::IsTerminal;
use std::sync::Arc;

use opentelemetry::trace::{TraceContextExt as _, TracerProvider as _};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::filter::{LevelFilter, Targets};
use tracing_subscriber::registry::Registry;

/// The level traces and Sentry see. `QUIRE_LOG` only sets what is written to
/// stderr, so that quieting the logs does not also drop spans or error reports.
const TELEMETRY_LEVEL: LevelFilter = LevelFilter::INFO;

/// Errors that can occur during telemetry initialization.
#[derive(Debug, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    #[error("invalid log filter")]
    Filter(#[from] tracing_subscriber::filter::FromEnvError),

    #[error(transparent)]
    Secret(#[from] crate::secret::Error),

    #[error("failed to build the OTLP trace exporter")]
    Exporter(#[from] opentelemetry_otlp::ExporterBuildError),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Sentry configuration extracted from the global config.
#[derive(serde::Deserialize, Debug, Clone)]
pub struct SentryConfig {
    pub dsn: crate::secret::SecretString,
}

use tracing_subscriber::Layer;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

thread_local! {
    static MIETTE_RENDER: RefCell<Option<String>> = const { RefCell::new(None) };
}

type RenderFn = Box<dyn (Fn(&(dyn std::error::Error + 'static)) -> Option<String>) + Send + Sync>;

/// A [`tracing_subscriber::Layer`] that intercepts `record_error` calls,
/// renders the error as a naratable miette diagnostic, and stashes the
/// result in a thread-local for [`before_send`] to attach to the Sentry event.
///
/// Register concrete error types with [`MietteLayer::with_type`]. The layer
/// walks the full source chain at each registered type, so transparent wrapper
/// errors don't need separate registration — registering the outermost type is
/// sufficient when it carries `#[diagnostic(transparent)]`.
///
/// # Sentry data scrubbing
///
/// The rendering arrives in Sentry as `extra["diagnostic"]`. For most
/// errors this is fine, but the miette `NarratableReportHandler` renders
/// source snippets inline: if a CI pipeline error references a
/// `(secret …)` call in `ci.fnl`, Sentry's data-scrubber replaces the
/// entire value with `"[Filtered]"`. Errors without source spans (e.g.
/// mirror push failures) are unaffected. A fuller fix would move the
/// rendering into the exception value or send it as an attachment.
///
/// # Layer ordering
///
/// Register this layer **before** `sentry_tracing::layer()` in the `.with()`
/// chain. `tracing_subscriber::Layered::on_event` dispatches inner-first, so
/// the layer added earlier fires first — and this layer must set the
/// thread-local before sentry-tracing's `on_event` calls `capture_event`
/// (which invokes `before_send` synchronously).
///
/// ```ignore
/// tracing_subscriber::registry()
///     .with(miette_layer)              // fires first — sets thread-local
///     .with(sentry_tracing::layer())   // fires next — capture_event reads it
///     .with(fmt_layer)
///     .init();
/// ```
pub struct MietteLayer {
    renderers: Arc<Vec<RenderFn>>,
}

impl Default for MietteLayer {
    fn default() -> Self {
        Self::new()
    }
}

impl MietteLayer {
    pub fn new() -> Self {
        Self {
            renderers: Arc::new(Vec::new()),
        }
    }

    /// Register a concrete error type for miette rendering.
    ///
    /// When an error field is recorded via `record_error`, the layer tries
    /// `downcast_ref::<T>` at each level of the source chain. The first match
    /// is rendered with [`miette::NarratableReportHandler`] and stashed in the
    /// thread-local for [`before_send`] to attach.
    pub fn with_type<T>(mut self) -> Self
    where
        T: miette::Diagnostic + 'static,
    {
        Arc::get_mut(&mut self.renderers)
            .expect("no other Arc refs at construction time")
            .push(Box::new(|err: &(dyn std::error::Error + 'static)| {
                let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(err);
                while let Some(e) = cur {
                    if let Some(diag) = e.downcast_ref::<T>() {
                        let mut buf = String::new();
                        if miette::NarratableReportHandler::new()
                            .render_report(&mut buf, diag)
                            .is_ok()
                            && !buf.trim().is_empty()
                        {
                            return Some(buf);
                        }
                    }
                    cur = e.source();
                }
                None
            }));
        self
    }

    fn try_render(&self, err: &(dyn std::error::Error + 'static)) -> Option<String> {
        self.renderers.iter().find_map(|r| r(err))
    }
}

struct ErrorVisitor<'a> {
    layer: &'a MietteLayer,
}

impl tracing::field::Visit for ErrorVisitor<'_> {
    fn record_error(
        &mut self,
        _field: &tracing::field::Field,
        value: &(dyn std::error::Error + 'static),
    ) {
        if let Some(rendered) = self.layer.try_render(value) {
            MIETTE_RENDER.with(|cell| *cell.borrow_mut() = Some(rendered));
        }
    }

    fn record_debug(&mut self, _: &tracing::field::Field, _: &dyn std::fmt::Debug) {}
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for MietteLayer {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        // Clear stale data first — handles the case where a previous error
        // was not captured by Sentry (e.g. a WARN that becomes a breadcrumb
        // rather than an event, so before_send never fires to clear it).
        MIETTE_RENDER.with(|cell| *cell.borrow_mut() = None);

        if *event.metadata().level() > tracing::Level::WARN {
            return;
        }

        let mut visitor = ErrorVisitor { layer: self };
        event.record(&mut visitor);
    }
}

/// Sentry `before_send` hook: attaches the thread-local miette rendering to
/// `extra["diagnostic"]`, and the current OpenTelemetry trace and span ids to
/// the event's trace context, so an error can be looked up in the trace store.
///
/// Install at Sentry init time:
///
/// ```ignore
/// sentry::init((dsn, sentry::ClientOptions {
///     before_send: Some(std::sync::Arc::new(quire_telemetry::before_send)),
///     ..Default::default()
/// }));
/// ```
///
/// The hook consumes the thread-local so each event gets at most one attachment
/// and stale data from un-captured events is cleaned up automatically.
pub fn before_send(
    mut event: sentry::protocol::Event<'static>,
) -> Option<sentry::protocol::Event<'static>> {
    if let Some(rendered) = MIETTE_RENDER.with(|cell| cell.borrow_mut().take()) {
        event
            .extra
            .insert("diagnostic".into(), serde_json::Value::String(rendered));
    }
    attach_trace_context(&mut event);
    Some(event)
}

/// Replace Sentry's own trace context with the active OpenTelemetry span's.
/// Leaves the event alone when no span is active.
fn attach_trace_context(event: &mut sentry::protocol::Event<'static>) {
    let context = opentelemetry::Context::current();
    let span = context.span();
    let span_context = span.span_context();
    if !span_context.is_valid() {
        return;
    }
    let trace = sentry::protocol::TraceContext {
        trace_id: span_context.trace_id().to_bytes().into(),
        span_id: span_context.span_id().to_bytes().into(),
        ..Default::default()
    };
    event.contexts.insert("trace".into(), trace.into());
}

/// How the stderr fmt layer formats events.
pub enum FmtMode {
    /// Human-readable text on stderr.
    Plain,
    /// Plain text when stderr is a TTY, JSON otherwise — so a console user
    /// gets a readable stream while a log collector capturing the pipe gets
    /// structured output.
    AutoJson,
}

/// Crates between a `tracing` call and sentry-tracing's stack capture. Sentry
/// titles an issue after its innermost in-app frame, so these must not count as
/// in-app. Each appears twice because sentry-backtrace only strips 16-digit
/// `[hash]` crate disambiguators, and v0 symbols drop leading zeros from them.
const CAPTURE_PATH_CRATES: &[&str] = &[
    "backtrace::",
    "backtrace[",
    "sentry_backtrace::",
    "sentry_backtrace[",
    "sentry_core::",
    "sentry_core[",
    "sentry_tracing::",
    "sentry_tracing[",
    "tracing::",
    "tracing[",
    "tracing_core::",
    "tracing_core[",
    "tracing_log::",
    "tracing_log[",
    "tracing_subscriber::",
    "tracing_subscriber[",
];

/// Common Sentry [`ClientOptions`] with the [`before_send`] hook pre-wired
/// to attach miette renderings.
///
/// Events logged with an `error` field get the stack of the `tracing` call
/// that emitted them, not of the error's origin: our error types don't
/// capture a `Backtrace`.
///
/// [`ClientOptions`]: sentry::ClientOptions
pub fn sentry_client_options(release: &'static str) -> sentry::ClientOptions {
    let mut options = sentry::ClientOptions::default();
    options.release = Some(release.into());
    options.attach_stacktrace = true;
    options.in_app_exclude = CAPTURE_PATH_CRATES.to_vec();
    options.before_send = Some(std::sync::Arc::new(before_send));
    options
}

/// Returned by `init_telemetry`; flushes traces and Sentry events on drop.
pub struct TelemetryGuard {
    provider: opentelemetry_sdk::trace::SdkTracerProvider,
    /// Dropped after [`Drop::drop`] runs, flushing events to Sentry.
    _sentry: Option<sentry::ClientInitGuard>,
}

impl Drop for TelemetryGuard {
    fn drop(&mut self) {
        // The global provider and the tracing layer hold clones, so dropping
        // this handle alone would not flush buffered spans.
        if let Err(error) = self.provider.shutdown() {
            tracing::warn!(%error, "failed to flush traces");
        }
    }
}

/// Whether the standard OTLP environment variables name somewhere to send
/// traces. Without one the exporter would default to localhost.
fn trace_export_configured() -> bool {
    [
        "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT",
        "OTEL_EXPORTER_OTLP_ENDPOINT",
    ]
    .iter()
    .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
}

/// Build the tracer provider. Spans are exported over OTLP/HTTP when an
/// endpoint is configured; either way they get ids, so trace context still
/// propagates and Sentry events still carry a trace id.
fn tracer_provider(
    service_name: &'static str,
    release: &'static str,
) -> Result<opentelemetry_sdk::trace::SdkTracerProvider> {
    let resource = opentelemetry_sdk::Resource::builder()
        .with_service_name(service_name)
        .with_attribute(opentelemetry::KeyValue::new("service.version", release))
        .build();
    let mut builder =
        opentelemetry_sdk::trace::SdkTracerProvider::builder().with_resource(resource);
    if trace_export_configured() {
        let exporter = opentelemetry_otlp::SpanExporter::builder()
            .with_http()
            .build()?;
        builder = builder.with_batch_exporter(exporter);
    }
    Ok(builder.build())
}

/// What Sentry sees: everything at [`TELEMETRY_LEVEL`], except the certificate
/// verifier. It logs an error for every connection attempt whose certificate it
/// rejects, on top of the error from whatever made the request, so a trace
/// endpoint with an untrusted certificate would report several events per export.
fn sentry_filter() -> Targets {
    Targets::new()
        .with_default(TELEMETRY_LEVEL)
        .with_target("rustls_platform_verifier", LevelFilter::OFF)
}

/// Assemble the subscriber, filtering each layer on its own: stderr output by
/// `log_filter`, tracing and error reporting at [`TELEMETRY_LEVEL`].
fn subscriber(
    log_filter: EnvFilter,
    fmt_layer: Box<dyn Layer<Registry> + Send + Sync>,
    miette_layer: MietteLayer,
    tracer: opentelemetry_sdk::trace::SdkTracer,
) -> impl tracing::Subscriber + Send + Sync {
    tracing_subscriber::registry()
        .with(fmt_layer.with_filter(log_filter))
        .with(miette_layer.with_filter(TELEMETRY_LEVEL))
        .with(
            sentry_tracing::layer()
                .span_filter(|_| false)
                .with_filter(sentry_filter()),
        )
        .with(
            tracing_opentelemetry::layer()
                .with_tracer(tracer)
                .with_filter(TELEMETRY_LEVEL),
        )
}

/// Initialize both tracing and Sentry.
///
/// Sets up the global tracing subscriber (OTEL + stderr fmt) and, if a
/// Sentry config is provided, initializes the Sentry client. Sentry receives
/// errors only; spans go to the OTLP endpoint.
pub fn init_telemetry(
    service_name: &'static str,
    miette_layer: MietteLayer,
    fmt_mode: FmtMode,
    sentry_config: Option<&SentryConfig>,
    release: &'static str,
) -> Result<TelemetryGuard> {
    // Build the tracing subscriber first (same as init_tracing).
    let filter = EnvFilter::builder().with_env_var("QUIRE_LOG").from_env()?;
    let provider = tracer_provider(service_name, release)?;
    let tracer = provider.tracer("quire");

    let layer = tracing_subscriber::fmt::layer().with_writer(std::io::stderr);
    let fmt_layer = match fmt_mode {
        FmtMode::Plain => layer.boxed(),
        FmtMode::AutoJson => {
            if std::io::stderr().is_terminal() {
                layer.boxed()
            } else {
                layer.json().boxed()
            }
        }
    };

    opentelemetry::global::set_text_map_propagator(
        opentelemetry_sdk::propagation::TraceContextPropagator::new(),
    );
    opentelemetry::global::set_tracer_provider(provider.clone());

    subscriber(filter, fmt_layer, miette_layer, tracer).init();

    let sentry = match sentry_config {
        Some(config) => {
            let dsn = config.dsn.reveal()?;
            Some(sentry::init((dsn, sentry_client_options(release))))
        }
        None => None,
    };

    Ok(TelemetryGuard {
        provider,
        _sentry: sentry,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Debug, thiserror::Error, miette::Diagnostic)]
    #[error("outer message")]
    struct TestDiag {
        #[help]
        help: String,
    }

    /// Reads the thread-local in its `on_event` to simulate what
    /// sentry-tracing's layer does (capture_event → before_send reads the
    /// thread-local). Lets us verify that MietteLayer fires *before* this
    /// layer in the chain.
    struct CaptureLayer {
        seen: Arc<Mutex<Option<String>>>,
    }

    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for CaptureLayer {
        fn on_event(
            &self,
            _event: &tracing::Event<'_>,
            _ctx: tracing_subscriber::layer::Context<'_, S>,
        ) {
            MIETTE_RENDER.with(|cell| {
                if let Some(v) = cell.borrow().as_ref() {
                    *self.seen.lock().unwrap() = Some(v.clone());
                }
            });
        }
    }

    #[test]
    fn error_events_carry_a_stacktrace() {
        let subscriber = tracing_subscriber::registry().with(sentry_tracing::layer());
        let events = tracing::subscriber::with_default(subscriber, || {
            sentry::test::with_captured_events_options(
                || {
                    let err = std::io::Error::other("boom");
                    tracing::error!(error = &err as &(dyn std::error::Error + 'static), "failed");
                },
                sentry_client_options("test"),
            )
        });

        let [event] = events.as_slice() else {
            panic!("expected one event, got {events:?}");
        };
        let frames = event
            .exception
            .iter()
            .filter_map(|e| e.stacktrace.as_ref())
            .flat_map(|s| &s.frames)
            .count();
        assert!(frames > 0, "event has no stack frames: {event:?}");
    }

    #[test]
    fn error_events_are_titled_by_the_logging_call() {
        let subscriber = tracing_subscriber::registry().with(sentry_tracing::layer());
        let events = tracing::subscriber::with_default(subscriber, || {
            sentry::test::with_captured_events_options(
                || {
                    let err = std::io::Error::other("boom");
                    tracing::error!(error = &err as &(dyn std::error::Error + 'static), "failed");
                },
                // The test client skips the integration that marks frames in-app.
                sentry::apply_defaults(sentry_client_options("test")),
            )
        });

        let [event] = events.as_slice() else {
            panic!("expected one event, got {events:?}");
        };
        let innermost_in_app = event
            .exception
            .iter()
            .filter_map(|e| e.stacktrace.as_ref())
            .flat_map(|s| &s.frames)
            .filter(|f| f.in_app == Some(true))
            .filter_map(|f| f.function.as_deref())
            .last();
        assert!(
            innermost_in_app
                .is_some_and(|f| f.contains("error_events_are_titled_by_the_logging_call")),
            "innermost in-app frame is {innermost_in_app:?}"
        );
    }

    #[test]
    fn before_send_attaches_the_active_trace_context() {
        use tracing_opentelemetry::OpenTelemetrySpanExt as _;

        let provider = opentelemetry_sdk::trace::SdkTracerProvider::builder().build();
        let subscriber = tracing_subscriber::registry()
            .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("test")));

        tracing::subscriber::with_default(subscriber, || {
            let span = tracing::info_span!("work");
            let _entered = span.enter();

            let event = before_send(Default::default()).expect("the event is kept");

            let Some(sentry::protocol::Context::Trace(trace)) = event.contexts.get("trace") else {
                panic!("no trace context: {:?}", event.contexts);
            };
            let context = span.context();
            let expected = context.span().span_context().clone();
            assert_eq!(trace.trace_id.to_string(), expected.trace_id().to_string());
            assert_eq!(trace.span_id.to_string(), expected.span_id().to_string());
        });
    }

    #[test]
    fn before_send_adds_no_trace_context_outside_a_span() {
        let event = before_send(Default::default()).expect("the event is kept");
        assert!(!event.contexts.contains_key("trace"));
    }

    #[test]
    fn log_filter_does_not_gate_traces_or_error_reports() {
        use tracing_opentelemetry::OpenTelemetrySpanExt as _;

        let provider = opentelemetry_sdk::trace::SdkTracerProvider::builder().build();
        let miette = MietteLayer::new().with_type::<TestDiag>();
        let subscriber = subscriber(
            EnvFilter::new("off"),
            tracing_subscriber::fmt::layer().with_test_writer().boxed(),
            miette,
            provider.tracer("test"),
        );
        let options = sentry_client_options("test");

        let mut trace_id = None;
        let events = tracing::subscriber::with_default(subscriber, || {
            sentry::test::with_captured_events_options(
                || {
                    let span = tracing::info_span!("work");
                    let _entered = span.enter();
                    trace_id = Some(span.context().span().span_context().trace_id());

                    let err = TestDiag {
                        help: "try again".into(),
                    };
                    tracing::error!(error = &err as &(dyn std::error::Error + 'static), "failed");
                },
                options,
            )
        });

        let trace_id = trace_id.expect("the span was entered");
        assert_ne!(trace_id, opentelemetry::trace::TraceId::INVALID);
        let [event] = events.as_slice() else {
            panic!("expected one event: {events:?}");
        };
        assert!(event.extra.contains_key("diagnostic"), "{:?}", event.extra);
        let Some(sentry::protocol::Context::Trace(trace)) = event.contexts.get("trace") else {
            panic!("no trace context: {:?}", event.contexts);
        };
        assert_eq!(trace.trace_id.to_string(), trace_id.to_string());
    }

    #[test]
    fn certificate_verifier_errors_are_not_reported() {
        let provider = opentelemetry_sdk::trace::SdkTracerProvider::builder().build();
        let subscriber = subscriber(
            EnvFilter::new("off"),
            tracing_subscriber::fmt::layer().with_test_writer().boxed(),
            MietteLayer::new(),
            provider.tracer("test"),
        );

        // The verifier logs through the `log` crate, so go through the bridge.
        let log_error = |target: &str| {
            tracing_log::format_trace(
                &log::Record::builder()
                    .target(target)
                    .level(log::Level::Error)
                    .args(format_args!("logged by {target}"))
                    .build(),
            )
            .expect("the record is dispatched");
        };
        let events = tracing::subscriber::with_default(subscriber, || {
            sentry::test::with_captured_events(|| {
                log_error("rustls_platform_verifier::verification::others");
                log_error("another_crate");
                tracing::error!("export failed");
            })
        });

        let messages: Vec<_> = events.iter().filter_map(|e| e.message.as_deref()).collect();
        assert_eq!(messages, ["logged by another_crate", "export failed"]);
    }

    /// Regression test: tracing_subscriber dispatches `on_event` inner-first,
    /// so the layer registered *earlier* via `.with()` fires first. The
    /// MietteLayer must be registered before `sentry_tracing::layer()` so its
    /// thread-local is populated by the time sentry-tracing's `on_event`
    /// calls `capture_event` (and thus `before_send`).
    #[test]
    fn miette_layer_fires_before_downstream_layers() {
        let seen = Arc::new(Mutex::new(None));
        let capture = CaptureLayer { seen: seen.clone() };
        let miette = MietteLayer::new().with_type::<TestDiag>();

        let subscriber = tracing_subscriber::registry().with(miette).with(capture);

        tracing::subscriber::with_default(subscriber, || {
            let err = TestDiag {
                help: "try again".into(),
            };
            tracing::error!(error = &err as &(dyn std::error::Error + 'static), "failed",);
        });

        let rendered = seen
            .lock()
            .unwrap()
            .clone()
            .expect("downstream layer should have observed the rendered diagnostic");
        assert!(
            rendered.contains("outer message"),
            "rendering should include the diagnostic message: {rendered}"
        );
    }
}
