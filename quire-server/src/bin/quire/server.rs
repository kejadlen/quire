use std::net::SocketAddr;
use std::os::unix::net::UnixListener as StdUnixListener;
use std::time::Duration;

use axum::Router;
use axum::extract::MatchedPath;
use axum::http::Request;
use axum::response::Response;
use axum::routing::get;
use miette::{Context, IntoDiagnostic, Result};
use quire::Quire;
use quire::event::PushEvent;
use quire::mirror;
use sentry::integrations::tower::{NewSentryLayer, SentryHttpLayer};
use sentry::{Hub, SentryFutureExt};
use tokio::signal::unix::{SignalKind, signal};
use tower_http::trace::TraceLayer;
use tracing::info_span;

async fn health() -> &'static str {
    "ok"
}

pub async fn run(quire: &Quire, web_routes: axum::Router) -> Result<()> {
    let addr = SocketAddr::from(([0, 0, 0, 0], quire.config.port));

    // Set up event socket.
    let socket_path = quire.socket_path();

    // Clean up stale socket from previous run.
    if socket_path.exists() {
        fs_err::remove_file(&socket_path).into_diagnostic()?;
    }

    let std_listener = StdUnixListener::bind(&socket_path)
        .into_diagnostic()
        .context(format!(
            "failed to bind event socket at {}",
            socket_path.display()
        ))?;
    std_listener.set_nonblocking(true).into_diagnostic()?;
    let listener = tokio::net::UnixListener::from_std(std_listener).into_diagnostic()?;

    tracing::info!(path = %socket_path.display(), "listening on event socket");

    // Open and migrate the database.
    let db_path = quire.db_path();
    tracing::info!(path = %db_path.display(), "opening database");
    let mut db = quire::db::open(&db_path).into_diagnostic()?;
    if let Err(e) = quire::db::migrate(&mut db) {
        tracing::error!(
            error = &e as &(dyn std::error::Error + 'static),
            "migration failed"
        );
        return Err(e.into());
    }
    drop(db);

    // Registered before serving so that a stop request returns from `run`,
    // which lets the telemetry guard flush. As a container's PID 1, quire
    // would otherwise ignore SIGTERM until it was killed.
    let mut sigterm = signal(SignalKind::terminate()).into_diagnostic()?;
    let shutdown = async move {
        tokio::select! {
            _ = sigterm.recv() => {}
            _ = tokio::signal::ctrl_c() => {}
        }
        tracing::info!("shutting down");
    };

    let app = with_layers(
        Router::new()
            .route("/health", get(health))
            .merge(web_routes),
    );

    tracing::info!(%addr, "starting HTTP server");

    let tcp_listener = tokio::net::TcpListener::bind(addr)
        .await
        .into_diagnostic()?;

    let quire_handle = quire.clone();
    let event_handle =
        tokio::spawn(event_listener(listener, quire_handle).bind_hub(isolated_hub()));

    // Run HTTP server. When it finishes, abort the event listener.
    let result = axum::serve(tcp_listener, app)
        .with_graceful_shutdown(shutdown)
        .await
        .into_diagnostic();
    event_handle.abort();
    // Clean up socket on shutdown.
    let _ = fs_err::remove_file(&socket_path);
    result
}

fn with_layers(app: Router) -> Router {
    app.layer(
        TraceLayer::new_for_http()
            .make_span_with(|request: &Request<_>| {
                let matched_path = request
                    .extensions()
                    .get::<MatchedPath>()
                    .map(MatchedPath::as_str);
                info_span!(
                    "http_request",
                    method = ?request.method(),
                    matched_path,
                    path = request.uri().path(),
                    status = tracing::field::Empty,
                )
            })
            // Every 5xx is logged here, once, with the cause the handler
            // attached; on_failure would only repeat it without one.
            .on_response(
                |response: &Response, latency: Duration, span: &tracing::Span| {
                    span.record("status", response.status().as_u16());
                    tracing::debug!(?latency, "request finished");
                    quire::quire::web::error::log_server_error(response);
                },
            )
            .on_failure(()),
    )
    // Outermost: each request gets its own hub, then its request data,
    // before the trace layer can report a 5xx.
    .layer(SentryHttpLayer::new())
    .layer(NewSentryLayer::new_from_top())
}

/// A hub forked from the main one, so a task's breadcrumbs stay out of the
/// worker thread's hub that requests on that thread fork from.
fn isolated_hub() -> std::sync::Arc<Hub> {
    std::sync::Arc::new(Hub::new_from_top(Hub::main()))
}

async fn event_listener(listener: tokio::net::UnixListener, quire: Quire) {
    loop {
        match listener.accept().await {
            Ok((stream, _addr)) => {
                let quire = quire.clone();
                tokio::spawn(handle_event_connection(stream, quire).bind_hub(isolated_hub()));
            }
            Err(e) => {
                tracing::error!(
                    error = &e as &(dyn std::error::Error + 'static),
                    "failed to accept event connection"
                );
            }
        }
    }
}

async fn handle_event_connection(mut stream: tokio::net::UnixStream, quire: Quire) {
    use tokio::io::AsyncBufReadExt;

    let (reader, _writer) = stream.split();
    let mut reader = tokio::io::BufReader::new(reader);
    let mut line = String::new();

    match reader.read_line(&mut line).await {
        Ok(0) => return, // empty connection, ignore
        Ok(_) => {}
        Err(e) => {
            tracing::error!(
                error = &e as &(dyn std::error::Error + 'static),
                "failed to read event from socket"
            );
            return;
        }
    }

    let event: PushEvent = match serde_json::from_str(&line) {
        Ok(e) => e,
        Err(e) => {
            tracing::error!(
                error = &e as &(dyn std::error::Error + 'static),
                "failed to parse push event"
            );
            return;
        }
    };

    tracing::info!(repo = %event.repo, r#type = %event.r#type, "received event");

    if event.r#type != "push" {
        tracing::warn!(r#type = %event.r#type, "unknown event type, ignoring");
        return;
    }

    // A mirror push blocks on git, so it must not occupy an async worker thread.
    let dispatched = tokio::task::spawn_blocking(move || mirror::trigger(&quire, &event));
    if let Err(e) = dispatched.await {
        tracing::error!(
            error = &e as &(dyn std::error::Error + 'static),
            "event dispatch task failed"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use quire::quire::web::error::ResponseError;
    use tower::ServiceExt;
    use tracing_subscriber::layer::SubscriberExt;

    async fn ok() -> &'static str {
        tracing::info!("from another request");
        "ok"
    }

    async fn fail() -> Response {
        tracing::info!("from the failing request");
        ResponseError::internal(std::io::Error::other("boom"))
    }

    fn get_request(uri: &str) -> Request<Body> {
        Request::get(uri)
            .header("host", "quire.test")
            .header("authorization", "Bearer hunter2")
            .body(Body::empty())
            .unwrap()
    }

    #[test]
    fn server_error_event_carries_only_its_own_request() {
        let subscriber = tracing_subscriber::registry().with(sentry_tracing::layer());
        let events = tracing::subscriber::with_default(subscriber, || {
            sentry::test::with_captured_events(|| {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .build()
                    .unwrap();
                runtime.block_on(async {
                    let app = with_layers(
                        Router::new()
                            .route("/ok", get(ok))
                            .route("/fail", get(fail)),
                    );
                    app.clone().oneshot(get_request("/ok")).await.unwrap();
                    app.oneshot(get_request("/fail")).await.unwrap();
                });
            })
        });

        let [event] = events.as_slice() else {
            panic!("expected one event, got {events:?}");
        };
        let request = event.request.as_ref().expect("request attached");
        assert_eq!(request.method.as_deref(), Some("GET"));
        assert_eq!(
            request.url.as_ref().map(|u| u.as_str()),
            Some("http://quire.test/fail")
        );
        assert!(!request.headers.contains_key("authorization"));

        let crumbs: Vec<_> = event
            .breadcrumbs
            .iter()
            .filter_map(|b| b.message.as_deref())
            .collect();
        assert_eq!(crumbs, ["from the failing request"]);
    }
}
