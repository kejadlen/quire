# Clone over HTTPS

Read-only git access over HTTPS, served by `quire serve` wrapping git's own
`git http-backend` CGI program. Fetch and clone only; pushes stay on SSH.

Drafted as an implementation plan on 2026-11-05 and not built. The design
is detailed enough to pick up as-is; check the routes against the current
router first.

## Scope

In scope:

- `git clone` and `git fetch` over smart HTTP, including protocol v2.
- Ungrouped (`foo.git`) and grouped (`work/foo.git`) repos.
- Clone URLs with and without the `.git` suffix.

Out of scope:

- Push over HTTPS. `git-receive-pack` over HTTP would bypass `quire exec`,
  where the command allowlist and the archived-repo check live, and it
  contradicts the read-only web decision in
  [`architecture.md`](../architecture.md).
- The dumb HTTP protocol. It serves raw object files, including objects no
  ref reaches. jj force-pushes routinely, so rewritten commits would stay
  downloadable until the next gc.
- The `(private true)` flag. `architecture.md` documents it, but no code
  implements it, so the web UI already serves every repo to anonymous
  readers. HTTPS clone inherits that gap. When the flag lands, the clone
  handler must check it alongside the web handlers.

## Background

The repo sidebar already renders `https://{host}/{repo}.git` as the clone
URL (`RepoHomeTemplate::clone_url` in
`quire-server/src/quire/web/templates.rs`), but no route serves it. Today the only transport is SSH: host sshd dispatches
into `quire exec`, which runs `git-upload-pack` or `git-receive-pack`.

Git ships `git http-backend`, a CGI program that implements the server side
of smart HTTP. Given CGI environment variables and the request body on
stdin, it writes CGI headers and the response body to stdout. It handles the
service advertisement, pkt-line framing, gzip-compressed request bodies, and
protocol v2 negotiation, so quire only translates HTTP to CGI and back. The
container image already includes it: the Dockerfile copies all of
`/usr/local/libexec/git-core/` from the git build stage.

The reverse proxy needs no change. It already forwards every path to port
3000, and the access matrix already makes repo content public.

## Design

### Routes

Git clients append two paths to the clone URL. Quire routes exactly these
and nothing else:

| Method | Path suffix                           | Purpose                |
|--------|---------------------------------------|------------------------|
| `GET`  | `/info/refs?service=git-upload-pack`  | Ref advertisement      |
| `POST` | `/git-upload-pack`                    | Pack negotiation, data |

A `GET /info/refs` with any other `service` value, or none, returns 404.
Without `service`, `http-backend` would fall back to the dumb protocol;
with `service=git-receive-pack`, it would start a push.

Repo names go through `db::resolve_repo_name` and then `Quire::repo`, the
same path the web handlers use. That gives `RepoName` validation (no
traversal, at most one grouping level) and a 404 for unknown repos, and it
lets `https://host/foo` clone the same repo as `https://host/foo.git`.

axum 0.8 matches whole path segments only, so the routes cannot be
`/{repo}.git/info/refs`. The planned routes are:

- `/{repo}/info/refs` and `/{repo}/git-upload-pack`.
- `/{repo}/{name}/info/refs` and `/{repo}/{name}/git-upload-pack`, joined
  as `{repo}/{name}` for grouped repos.

Naming the first segment `{repo}` everywhere keeps it consistent with the
existing web routes. Verify that matchit accepts the grouped routes next to
`/{repo}/tree/{*path}` before building on them.
If it rejects them, use a `Router::fallback` handler that strips the known
suffix and parses the remainder as a `RepoName`. No existing route matches
a clone URL, so the fallback would only see unmatched requests.

### Running `http-backend`

The handler spawns the following command:

```
git -c http.receivepack=false -c http.getanyfile=false http-backend
```

The `-c` flags reach `http-backend` through `GIT_CONFIG_PARAMETERS`. They
are a second layer under the route allowlist: if a route mistake ever
forwards a push or a dumb-protocol path, `http-backend` refuses it.

The child runs with `env_clear()` and only the following variables, so
neither server state nor stray `GIT_*` variables reach git:

| Variable                | Value                                              |
|-------------------------|----------------------------------------------------|
| `PATH`, `HOME`          | Copied from the server process.                    |
| `GIT_PROJECT_ROOT`      | `Quire::repos_dir()`.                              |
| `GIT_HTTP_EXPORT_ALL`   | Set, so repos need no `git-daemon-export-ok` file. |
| `PATH_INFO`             | `/{repo_name}/info/refs` or `/{repo_name}/git-upload-pack`, from the validated `RepoName`, never the raw request path. |
| `REQUEST_METHOD`        | The request method.                                |
| `QUERY_STRING`          | The raw query string.                              |
| `CONTENT_TYPE`          | The `Content-Type` header, if present.             |
| `CONTENT_LENGTH`        | The `Content-Length` header, if present.           |
| `HTTP_CONTENT_ENCODING` | The `Content-Encoding` header, if present.         |
| `HTTP_GIT_PROTOCOL`     | The `Git-Protocol` header, if present.             |

`REMOTE_USER` is never set. Leaving it unset is also what disables
`receive-pack` by default in `http-backend`.

### Streaming

Packs can be large, so neither direction buffers:

- A spawned task copies the axum request body stream into the child's
  stdin, then closes stdin. Writing and reading run concurrently, so a full
  pipe cannot deadlock.
- The handler reads stdout until the blank line that ends the CGI headers.
  It turns a `Status:` header into the response status (default 200) and
  copies the other headers to the response. The rest of stdout becomes the
  response body through `tokio_util::io::ReaderStream`.
- The child is spawned with `kill_on_drop(true)`, so a client disconnect
  kills `http-backend` and its `upload-pack`.
- stderr is collected and logged at `warn` when the child exits non-zero.
  If the child exits before writing headers, the handler returns 500
  through `WebError`. After headers are sent, the status cannot change, so
  the failure is only logged.

axum's `DefaultBodyLimit` applies to buffering extractors, not to a raw
`Body` stream, so large negotiation requests are not cut off.

### Code layout

- `quire-server/src/quire/web/git_http.rs` holds the handlers, the CGI
  environment builder, and the CGI header parser. The module is library
  code, so it gets a `thiserror` enum for spawn failures, malformed CGI
  headers, and early child exit.
- `git_http_router(quire)` is merged in `main.rs` next to `public_router`.
  It takes no auth layer.
- `tokio-util` becomes a direct dependency of `quire-server` for
  `ReaderStream`.

## Tests

The integration tests start the router on an ephemeral port and drive it
with the real `git` binary:

- `git clone http://127.0.0.1:{port}/foo.git` produces a working tree that
  matches the repo.
- Cloning `/foo` without the suffix gives the same result.
- Cloning a grouped repo `work/bar.git` works.
- `git -c protocol.version=2 ls-remote` succeeds and the server sees
  `Git-Protocol: version=2`.
- `git fetch` after a new push picks up the new commit.
- `git push` to the HTTP remote fails.
- `GET /foo.git/info/refs?service=git-receive-pack` returns 404.
- `GET /foo.git/info/refs` without `service` returns 404.
- `GET /foo.git/HEAD` and `GET /foo.git/objects/info/packs` return 404.
- A nonexistent repo and a traversal attempt like `/../x.git/info/refs`
  return 404.
- Cloning an archived repo works.

Unit tests cover the CGI header parser: `Status:` handling, the default
status, CRLF and LF line endings, and malformed input.

After deploying, clone through the real proxy once to confirm that Caddy
streams the response instead of buffering it.

## Documentation

Update the following docs in the same change:

- `README.md`: list HTTPS clone among the features.
- `docs/architecture.md`: add an HTTPS clone column to the access matrix,
  add a locked-in decision that HTTPS is fetch-only through
  `git http-backend`, and note under "Git" that `quire serve` also invokes
  `http-backend`.
- `docs/host/README.md`: add an HTTPS clone step to the setup test and note
  that the proxy needs no extra config.