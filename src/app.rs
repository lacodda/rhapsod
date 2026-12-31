//! The router: what the browser asks the server for.

use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use axum::{
    Json, Router,
    extract::{Path as UrlPath, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::SqlitePool;
use tower_http::services::ServeDir;
use tower_http::trace::TraceLayer;

use crate::auth::{self, Reader};
use crate::bookmarks;
use crate::feedback;
use crate::journal;
use crate::library::{Library, PieceSummary, Section};
use crate::marks;
use crate::moment::{self, Moment};
use crate::next;
use crate::progress;
use crate::report;
use crate::requests;
use crate::reviews;
use crate::revisions::{self, Counts, Publication};
use crate::search;
use crate::topics::{self, Plan};

#[derive(Clone)]
pub struct AppState {
    pub pool: SqlitePool,
    /// The index, rebuilt by `POST /api/reindex` while the server keeps
    /// answering. A read lock is held only long enough to clone what a
    /// response needs, so publishing content never blocks a reader mid-page.
    pub library: Arc<RwLock<Library>>,
    /// The plan of topics published beside the library, rebuilt by the same
    /// reindex. Empty when no plan was published, which is not an error.
    pub plan: Arc<RwLock<Plan>>,
    /// When the index was last built, so health can say how old it is.
    ///
    /// A stand that answers correctly from a library published three weeks ago
    /// looks exactly like one publishing reached this morning; the difference
    /// only shows in a number nobody was keeping.
    pub indexed_at: Arc<RwLock<std::time::Instant>>,
    /// Where the library is read from, so a reindex knows what to re-read.
    pub content_dir: PathBuf,
    /// Argon2 hash of the reading password; `None` leaves the stand open.
    pub password_hash: Option<String>,
}

/// The router: the API under `/api`, the reading app everywhere else.
///
/// The SPA is served from `web_dir` as real files when they exist and as
/// `index.html` otherwise, so a deep link into a novella loads the app rather
/// than a 404. The API never falls through to it: a misspelled endpoint has to
/// look like a mistake, not like a page.
pub fn router(pool: SqlitePool, web_dir: &Path, library: Library, content_dir: PathBuf, password_hash: Option<String>) -> Router {
    let state = AppState {
        pool,
        library: Arc::new(RwLock::new(library)),
        // Read here rather than passed in: a stand without a plan is the
        // ordinary case, and a failure to read one must not stop the server
        // from serving the library.
        plan: Arc::new(RwLock::new(topics::load(&content_dir).unwrap_or_else(|error| {
            tracing::warn!(%error, "the plan of topics could not be read; nothing will be offered to request");
            Plan::default()
        }))),
        indexed_at: Arc::new(RwLock::new(std::time::Instant::now())),
        content_dir,
        password_hash,
    };
    router_with(state, web_dir)
}

/// The router over a state that is already built.
///
/// Split out so a caller can hold the state it hands over - which is what
/// lets a test age the index instead of sleeping until it is old.
pub fn router_with(state: AppState, web_dir: &Path) -> Router {
    let api = Router::new()
        .route("/health", get(health))
        .route("/library", get(library_index))
        .route("/sections", get(sections))
        .route("/sections/{section}", get(section_pieces))
        .route("/pieces/{section}/{piece}", get(piece))
        .route("/reindex", post(reindex))
        .route("/session", get(session).post(sign_in).delete(sign_out))
        .route("/sessions", get(sessions).delete(sign_out_everywhere))
        .route("/progress", get(read_progress))
        .route("/progress/{section}/{piece}", post(record_progress))
        .route("/next", get(what_next))
        .route("/search", get(find))
        .route("/notes", get(read_notes))
        .route("/notes/{section}/{piece}", post(write_note))
        .route("/quotes", get(read_quotes).post(keep_quote))
        .route("/quotes/{id}", post(edit_quote).delete(drop_quote))
        .route("/topics", get(read_topics))
        .route("/requests", get(read_requests))
        .route("/requests/{shelf}/{topic}", post(ask_for).delete(withdraw_request))
        .route("/requests/{shelf}/{topic}/heard", post(hear_request))
        .route("/bookmarks", get(read_bookmarks))
        .route("/bookmarks/{section}/{piece}", post(set_bookmark).delete(clear_bookmark))
        .route("/reactions", get(read_reactions))
        .route("/reactions/{section}/{piece}", post(set_reaction).delete(clear_reaction))
        .route("/typos", get(read_typos).post(report_typo))
        .route("/typos/{id}", delete(withdraw_typo))
        .route("/report", get(read_report))
        .route("/journal", get(read_journal))
        .route("/reviews", get(read_due))
        .route("/reviews/{section}/{piece}", post(answer_review))
        .route("/export", get(export))
        .fallback(api_not_found)
        .with_state(state);

    // `ServeDir`'s own `not_found_service` is deliberately not used: it serves
    // the fallback body but keeps the 404 of the request that missed, which a
    // browser renders fine and every crawler and uptime monitor reads as
    // "broken". Routing the miss through the router's fallback gives the
    // handler's own status.
    let index = web_dir.join("index.html");
    let files = ServeDir::new(web_dir);
    let spa = get(move || serve_index(index.clone()));

    // The build's own files are served apart from the client routes: a name
    // under `/assets/` that is not there is a file from a build that has been
    // replaced, not a page, and answering it with the app would hand a script
    // tag a document - one a browser told to keep it for a year would keep.
    let app = Router::new()
        .nest_service("/assets", ServeDir::new(web_dir.join("assets")))
        .fallback_service(files.fallback(spa))
        .layer(middleware::from_fn(cache_policy));

    Router::new().nest("/api", api).merge(app).layer(TraceLayer::new_for_http())
}

/// What the build names by its content: a new build is a new name, so the
/// bytes behind one never change and a year is as good as forever.
const KEPT: &str = "public, max-age=31536000, immutable";

/// Everything else the app is made of - the entry, the worker, the manifest,
/// the icons - keeps its name across builds, so a copy is used only once the
/// stand has said it is still the one it serves.
///
/// Without a word the browser guesses, from how old the file is, and an entry
/// guessed fresh after a deploy names scripts the stand no longer has.
const ASK_FIRST: &str = "no-cache";

/// Says how long the browser may keep each file of the app.
///
/// A `304` is told the same as the `200` it stands for, because the headers of
/// a `304` replace those of the copy it confirms. The API is not under this:
/// it sends no validators, so nothing of it is kept by guesswork, and the
/// worker decides what of it travels.
async fn cache_policy(request: axum::extract::Request, next: Next) -> Response {
    let hashed = request.uri().path().starts_with("/assets/");
    let mut response = next.run(request).await;
    let status = response.status();
    let kept = hashed && (status.is_success() || status == StatusCode::NOT_MODIFIED);
    let policy = HeaderValue::from_static(if kept { KEPT } else { ASK_FIRST });
    response.headers_mut().insert(header::CACHE_CONTROL, policy);
    response
}

/// The SPA's entry point, answered with 200 for any client-side route.
///
/// A missing entry point is not an error in the process but in what was
/// deployed next to it: the reading app was not built, or `RHAPSOD_WEB_DIR`
/// points elsewhere. Saying so beats a blank page.
async fn serve_index(path: PathBuf) -> Response {
    match tokio::fs::read(&path).await {
        Ok(bytes) => ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], bytes).into_response(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (
            StatusCode::NOT_FOUND,
            "the reading app is not built; run `pnpm build` in web/ or set RHAPSOD_WEB_DIR",
        )
            .into_response(),
        Err(error) => {
            tracing::error!(%error, path = %path.display(), "the SPA entry point could not be read");
            (StatusCode::INTERNAL_SERVER_ERROR, "the application could not be loaded").into_response()
        }
    }
}

/// What `GET /api/health` answers.
#[derive(Serialize)]
struct Health {
    status: &'static str,
    version: &'static str,
    pieces: usize,
    /// Seconds since the library was last indexed.
    ///
    /// Publishing ends in a reindex, so this is how long ago the stand last
    /// heard from the vault. A number that keeps growing past a day means a
    /// publish did not arrive - which a piece count cannot tell you, because
    /// an old library has a perfectly good count of its own.
    indexed_seconds_ago: u64,
}

/// Liveness and readiness in one place: the process answers, the database
/// round-trip tells whether the server can do its job, and the piece count
/// tells whether the library it was pointed at is the one that was published.
async fn health(State(state): State<AppState>) -> Response {
    let version = env!("CARGO_PKG_VERSION");
    let pieces = state.library.read().map_or(0, |library| library.len());
    let indexed_seconds_ago = state.indexed_at.read().map_or(0, |stamped| stamped.elapsed().as_secs());
    match sqlx::query("SELECT 1").execute(&state.pool).await {
        Ok(_) => (
            StatusCode::OK,
            Json(Health {
                status: "ok",
                version,
                pieces,
                indexed_seconds_ago,
            }),
        )
            .into_response(),
        Err(error) => {
            tracing::error!(%error, "health check: database unreachable");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(Health {
                    status: "degraded",
                    version,
                    pieces,
                    indexed_seconds_ago,
                }),
            )
                .into_response()
        }
    }
}

/// What `GET /api/library` answers: everything the app needs to render its
/// shelves and to cache the library offline, in one request.
#[derive(Serialize)]
struct LibraryIndex {
    sections: Vec<Section>,
    pieces: Vec<PieceSummary>,
}

/// The whole index in one response.
///
/// Behind the reader gate like everything else about the library: a password
/// that protects the reading state but hands out the text protects nothing
/// that matters. On an open stand the gate lets everyone through.
///
/// One request rather than one per section: the app caches the library for
/// offline reading, and a phone on a home network pays for round trips more
/// than for bytes.
async fn library_index(_: Reader, State(state): State<AppState>) -> Response {
    with_library(&state, |library| {
        Json(LibraryIndex {
            sections: library.sections().to_vec(),
            pieces: library.summaries(),
        })
        .into_response()
    })
}

async fn sections(_: Reader, State(state): State<AppState>) -> Response {
    with_library(&state, |library| Json(library.sections().to_vec()).into_response())
}

async fn section_pieces(_: Reader, State(state): State<AppState>, UrlPath(section): UrlPath<String>) -> Response {
    with_library(&state, |library| {
        if library.sections().iter().all(|shelf| shelf.id != section) {
            return not_found("no such section");
        }
        Json(library.summaries_in(&section)).into_response()
    })
}

/// One piece with its text.
///
/// The id is two path segments rather than one escaped string: it is a shelf
/// and a piece on it, and a URL that shows that is one a person can edit.
async fn piece(_: Reader, State(state): State<AppState>, UrlPath((section, piece)): UrlPath<(String, String)>) -> Response {
    let id = format!("{section}/{piece}");
    with_library(&state, |library| {
        library
            .piece(&id)
            .map_or_else(|| not_found("no such piece"), |piece| Json(piece.clone()).into_response())
    })
}

/// Rebuilds the index from the content directory.
///
/// Called by the publishing script after it copies new files onto the stand.
/// It is the one endpoint that changes what the server holds, and it changes
/// nothing on disk: the library is read, never written (ADR 0002).
async fn reindex(caller: Option<Reader>, State(state): State<AppState>, headers: HeaderMap) -> Response {
    let content_dir = state.content_dir.clone();
    let loaded = tokio::task::spawn_blocking(move || Library::load(&content_dir)).await;

    let library = match loaded {
        Ok(Ok(library)) => library,
        Ok(Err(error)) => {
            tracing::error!(%error, "reindex failed");
            return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "the library could not be read" }))).into_response();
        }
        Err(error) => {
            tracing::error!(%error, "the reindex task failed");
            return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "the library could not be read" }))).into_response();
        }
    };

    // Recorded before it is served, so the first reader to ask is told of a
    // change along with the text that has it. A record that could not be made
    // does not hold the publication up: the files are on the stand, and what
    // is lost is the account of what differs.
    let publication = match revisions::settle(&state.pool, &library).await {
        Ok(publication) => Some(publication),
        Err(error) => {
            tracing::warn!(%error, "what this publication changed could not be recorded");
            None
        }
    };

    let pieces = library.len();
    let sections = library.sections().len();
    match state.library.write() {
        Ok(mut held) => *held = library,
        Err(_) => return lock_poisoned(),
    }
    // The plan is published with the library and is re-read with it: an
    // author who adds topics and republishes expects both to arrive.
    match topics::load(&state.content_dir) {
        Ok(plan) => {
            if let Ok(mut held) = state.plan.write() {
                *held = plan;
            }
        }
        Err(error) => tracing::warn!(%error, "the plan of topics could not be re-read"),
    }
    if let Ok(mut stamped) = state.indexed_at.write() {
        *stamped = std::time::Instant::now();
    }
    let summary = publication.as_ref().map(Publication::summary);
    tracing::info!(pieces, sections, changes = summary.as_deref(), "library reindexed");

    // Names are for the reader. The endpoint is open so that a publishing
    // script needs no password, and on a locked stand the title of a piece is
    // as much behind the door as its text; a stranger is told how many.
    let named = caller.is_some();
    if wants_text(&headers) {
        let mut text = format!(
            "{pieces} {} on {sections} {}\n",
            if pieces == 1 { "piece" } else { "pieces" },
            if sections == 1 { "shelf" } else { "shelves" },
        );
        if let Some(publication) = &publication {
            text.push_str(&publication.summary());
            text.push('\n');
            if named {
                text.push_str(&publication.named());
            }
        }
        return text.into_response();
    }
    Json(Reindexed {
        pieces,
        sections,
        changes: publication.as_ref().map(Publication::counts),
        details: publication.filter(|_| named),
    })
    .into_response()
}

/// What a reindex answers.
///
/// The two counts come first and stay first: a script written before the rest
/// existed takes the first number of the answer for the number of pieces.
#[derive(Serialize)]
struct Reindexed {
    pieces: usize,
    sections: usize,
    /// How many pieces differ from the publication before; absent when that
    /// could not be recorded.
    #[serde(skip_serializing_if = "Option::is_none")]
    changes: Option<Counts>,
    /// Which ones, for the reader only.
    #[serde(skip_serializing_if = "Option::is_none")]
    details: Option<Publication>,
}

/// Whether the caller asked for lines to print rather than for JSON.
fn wants_text(headers: &HeaderMap) -> bool {
    headers
        .get(header::ACCEPT)
        .and_then(|accept| accept.to_str().ok())
        .is_some_and(|accept| accept.trim_start().starts_with("text/plain"))
}

/// Reads the index for the length of one response.
///
/// The lock is poisoned only if a writer panicked, which would mean the index
/// is of unknown shape; saying so is better than serving half a library.
fn with_library(state: &AppState, render: impl FnOnce(&Library) -> Response) -> Response {
    match state.library.read() {
        Ok(library) => render(&library),
        Err(_) => lock_poisoned(),
    }
}

fn lock_poisoned() -> Response {
    tracing::error!("the library lock is poisoned");
    (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "the library is unavailable" }))).into_response()
}

fn not_found(message: &'static str) -> Response {
    (StatusCode::NOT_FOUND, Json(json!({ "error": message }))).into_response()
}

/// Whether this browser is signed in, and whether it has to be.
///
/// The app asks this first: an open stand and a signed-in reader look the same
/// to it, and a locked one gets the sign-in screen.
#[derive(Serialize)]
struct SessionState {
    /// True when the stand has no password: everyone is a reader.
    open: bool,
    /// True when this browser may read.
    reader: bool,
}

async fn session(State(state): State<AppState>, headers: axum::http::HeaderMap) -> Response {
    let open = state.password_hash.is_none();
    let reader = if open {
        true
    } else {
        match auth::token_from_headers(&headers) {
            Some(token) => auth::is_live(&state.pool, &token).await.unwrap_or(false),
            None => false,
        }
    };
    Json(SessionState { open, reader }).into_response()
}

#[derive(Deserialize)]
struct SignIn {
    password: String,
}

/// Signs in, setting the session cookie.
///
/// The headers come before the body in the signature because `Json` consumes
/// the request: an extractor that takes the body has to be last, and putting
/// the header one after it does not compile.
async fn sign_in(State(state): State<AppState>, headers: axum::http::HeaderMap, Json(body): Json<SignIn>) -> Response {
    let Some(hash) = state.password_hash.as_deref() else {
        // Nothing to sign in to. Saying so beats handing out a session that
        // protects nothing and would confuse the app's own state.
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": "this stand has no password" }))).into_response();
    };

    match auth::verify(&body.password, hash) {
        Ok(true) => {}
        Ok(false) => return (StatusCode::UNAUTHORIZED, Json(json!({ "error": "that is not the password" }))).into_response(),
        Err(error) => {
            // A hash the server cannot parse is a deployment error; reading it
            // as a wrong password would leave the owner typing the right one
            // forever against a server that cannot check it.
            tracing::error!(%error, "the configured password hash cannot be used");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "the stand's password is misconfigured" })),
            )
                .into_response();
        }
    }

    let token = auth::new_token();
    // What this device is, worked out once and stored with the session: the
    // stand screen lists what is signed in, and a label read out of the user
    // agent on every request would change under the reader when their browser
    // updates itself.
    let device = auth::device_from(auth::agent_of(&headers));
    if let Err(error) = auth::start(&state.pool, &token, device.as_deref()).await {
        return failed(&error, "the session could not be started");
    }

    ([(header::SET_COOKIE, auth::cookie(&token))], Json(SessionState { open: false, reader: true })).into_response()
}

/// Signs out, ending the session rather than only forgetting the cookie.
async fn sign_out(State(state): State<AppState>, headers: axum::http::HeaderMap) -> Response {
    if let Some(token) = auth::token_from_headers(&headers)
        && let Err(error) = auth::end(&state.pool, &token).await
    {
        return failed(&error, "the session could not be ended");
    }
    let open = state.password_hash.is_none();
    ([(header::SET_COOKIE, auth::cleared_cookie())], Json(SessionState { open, reader: open })).into_response()
}

/// What `GET /api/sessions` answers: every device signed in to this stand.
#[derive(Serialize)]
struct Devices {
    devices: Vec<auth::Device>,
}

/// The devices signed in, newest first.
///
/// Behind the reader gate: who is signed in is exactly the sort of thing a
/// stand should not hand to whoever asks. On an open stand there is nothing
/// to list - no password means no sessions - and the empty list says so
/// truthfully without a special case.
async fn sessions(_: Reader, State(state): State<AppState>, headers: axum::http::HeaderMap) -> Response {
    let current = auth::token_from_headers(&headers);
    match auth::devices(&state.pool, current.as_deref()).await {
        Ok(devices) => Json(Devices { devices }).into_response(),
        Err(error) => failed(&error, "the sessions could not be read"),
    }
}

/// Ends every session on the stand, including this one.
///
/// Including this one on purpose: the case this exists for is a phone left
/// somewhere, and "all but this one" spares exactly the session that has to
/// die when the reader is signing out from a machine that is not theirs.
///
/// The cookie is cleared in the same answer, so the app the reader is holding
/// does not go on believing it is signed in against a stand that has
/// forgotten it.
async fn sign_out_everywhere(_: Reader, State(state): State<AppState>) -> Response {
    match auth::end_everywhere(&state.pool).await {
        Ok(ended) => {
            let open = state.password_hash.is_none();
            (
                [(header::SET_COOKIE, auth::cleared_cookie())],
                Json(json!({ "ended": ended, "open": open, "reader": open })),
            )
                .into_response()
        }
        Err(error) => failed(&error, "the sessions could not be ended"),
    }
}

/// Where the reader is in one piece, and whether it has changed since.
#[derive(Serialize)]
struct Standing {
    #[serde(flatten)]
    state: progress::State,
    /// For a finished piece whose text is not the one that was read: the
    /// paragraphs that differ, counted from zero. Absent when nothing did;
    /// empty when something did and there is no paragraph to point at.
    #[serde(skip_serializing_if = "Option::is_none")]
    changed: Option<Vec<usize>>,
}

/// Everything the reader has read, and what it adds up to.
#[derive(Serialize)]
struct Progress {
    pieces: Vec<Standing>,
    stats: progress::Stats,
    /// The piece to continue, if there is one.
    continue_with: Option<String>,
}

async fn read_progress(_: Reader, State(state): State<AppState>) -> Response {
    let pieces = match progress::all(&state.pool, None).await {
        Ok(pieces) => pieces,
        Err(error) => return failed(&error, "the reading state could not be read"),
    };

    // The library is cloned out of the lock rather than held across the
    // queries below: a read lock held over an await would block a reindex for
    // as long as the database takes.
    let library = {
        let Ok(held) = state.library.read() else {
            return lock_poisoned();
        };
        held.clone()
    };

    let totals = match progress::stats(&state.pool, &library).await {
        Ok(totals) => totals,
        Err(error) => return failed(&error, "the statistics could not be read"),
    };
    let continue_with = match progress::continue_with(&state.pool).await {
        Ok(unfinished) => unfinished.map(|row| row.piece_id),
        Err(error) => return failed(&error, "the reading state could not be read"),
    };

    // The mark is worth having and not worth losing the progress over.
    let mut changed = revisions::changed_since_read(&state.pool, &library).await.unwrap_or_else(|error| {
        tracing::warn!(%error, "could not work out which pieces changed after they were read");
        std::collections::BTreeMap::new()
    });
    let pieces = pieces
        .into_iter()
        .map(|state| Standing {
            changed: changed.remove(&state.piece_id),
            state,
        })
        .collect();

    Json(Progress {
        pieces,
        stats: totals,
        continue_with,
    })
    .into_response()
}

/// What the app reports as the reader moves.
#[derive(Deserialize)]
struct Moved {
    /// Paragraph last seen, if the report is about position.
    paragraph: Option<i64>,
    /// Set to finish or unfinish the piece.
    read: Option<bool>,
    /// Which version of the piece was on the screen, as its `rev`. A piece
    /// finished on a train is reported after it may have changed at home, and
    /// what was read is the version the phone had. Absent from an app older
    /// than the field, which is taken to have read what the stand serves.
    rev: Option<String>,
    /// When the device recorded this, so a report drained from an offline
    /// queue does not overwrite a newer one (ADR 0003). Absent from a report
    /// sent live, which is the same thing as "now".
    marked_at: Option<Moment>,
}

/// Records where the reader is in a piece.
///
/// One endpoint for both kinds of report: they arrive from the same screen,
/// often in the same second, and splitting them would only make the app choose
/// between two calls.
async fn record_progress(_: Reader, State(state): State<AppState>, UrlPath((section, piece)): UrlPath<(String, String)>, Json(moved): Json<Moved>) -> Response {
    let id = format!("{section}/{piece}");

    // A report about a piece that is not in the library is a stale phone or a
    // typed URL; storing it would leave rows no screen can ever show.
    let piece = {
        let Ok(library) = state.library.read() else {
            return lock_poisoned();
        };
        match library.piece(&id) {
            Some(piece) => piece.clone(),
            None => return not_found("no such piece"),
        }
    };

    let marked_at = moment::text(moved.marked_at.as_ref());

    if let Some(paragraph) = moved.paragraph {
        if let Err(error) = progress::at_paragraph(&state.pool, &id, paragraph, marked_at).await {
            return failed(&error, "the reading position could not be saved");
        }
    } else if moved.read.is_none()
        && let Err(error) = progress::opened(&state.pool, &id, marked_at).await
    {
        return failed(&error, "the reading state could not be saved");
    }

    if let Some(read) = moved.read {
        let text = match revisions::text_of(&state.pool, &piece, moved.rev.as_deref()).await {
            Ok(text) => text,
            Err(error) => return failed(&error, "the version that was read could not be looked up"),
        };
        if let Err(error) = progress::set_read(&state.pool, &id, read, marked_at, Some(&text)).await {
            return failed(&error, "the reading state could not be saved");
        }
        // Finishing a piece enrols it in the schedule and unfinishing takes it
        // out again, in the same request: the schedule follows from having
        // read something, and making the reader enrol a piece separately
        // would be a second decision about one act.
        if let Err(error) = reviews::follow(&state.pool, &id, read).await {
            return failed(&error, "the review schedule could not be saved");
        }
    }

    StatusCode::NO_CONTENT.into_response()
}

/// What the reader asks for at the end of a piece.
#[derive(Deserialize)]
struct After {
    /// The piece just finished, so the answer can come from another shelf.
    after: Option<String>,
}

/// What to read next.
///
/// The rule is in [`next`]. The app applies the same one to what it holds, on
/// the road and at home, so the offer does not depend on where it was asked.
async fn what_next(_: Reader, State(state): State<AppState>, axum::extract::Query(after): axum::extract::Query<After>) -> Response {
    let touched = match progress::all(&state.pool, None).await {
        Ok(states) => states,
        Err(error) => return failed(&error, "the reading state could not be read"),
    };
    let read: std::collections::HashSet<String> = touched.into_iter().filter(|row| row.status == "read").map(|row| row.piece_id).collect();

    with_library(&state, |library| {
        Json(next::pick(&library.summaries(), &read, after.after.as_deref())).into_response()
    })
}

fn failed(error: &anyhow::Error, message: &'static str) -> Response {
    tracing::error!(%error, message);
    (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": message }))).into_response()
}

/// Every note the reader has written.
async fn read_notes(_: Reader, State(state): State<AppState>) -> Response {
    match marks::notes(&state.pool, None).await {
        Ok(notes) => Json(notes).into_response(),
        Err(error) => failed(&error, "the notes could not be read"),
    }
}

/// What the app sends when a note changes.
#[derive(Deserialize)]
struct NoteBody {
    body: String,
    /// When the device wrote this; see `Moved::marked_at`.
    marked_at: Option<Moment>,
    /// The text the edit started from, in three states: absent (an app from
    /// before bases, still cached on a phone), `null` (the note was not known
    /// when the edit started) and a text. See `marks::settle_note`.
    #[serde(default, deserialize_with = "present")]
    #[expect(clippy::option_option, reason = "absent, null and a text are three different answers here")]
    base: Option<Option<String>>,
}

/// Reads a field that was sent, `null` or not, as `Some`.
///
/// serde reads an absent field and a `null` one both as `None`. With
/// `#[serde(default)]` an absent field never reaches this function and stays
/// `None`, so a field that arrives - even as `null` - is told apart from one
/// that did not.
#[expect(clippy::option_option, reason = "the three states of `NoteBody::base` are its whole point")]
fn present<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// Writes the note on a piece.
///
/// The whole note every time rather than a diff: it is a few hundred words at
/// most, typed by one person on one device at a time. What the edit started
/// from comes with it, so a note written where the reader could not see the
/// stored one goes after it instead of over it (see `marks::settle`).
async fn write_note(_: Reader, State(state): State<AppState>, UrlPath((section, piece)): UrlPath<(String, String)>, Json(note): Json<NoteBody>) -> Response {
    let id = format!("{section}/{piece}");
    {
        let Ok(library) = state.library.read() else {
            return lock_poisoned();
        };
        if library.piece(&id).is_none() {
            return not_found("no such piece");
        }
    }

    let written = match &note.base {
        // An app from before bases: the newest stamp wins, as it always did.
        None => marks::set_note(&state.pool, &id, &note.body, moment::text(note.marked_at.as_ref())).await,
        Some(base) => marks::settle_note(&state.pool, &id, &note.body, moment::text(note.marked_at.as_ref()), base.as_deref()).await,
    };
    match written {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => failed(&error, "the note could not be saved"),
    }
}

/// Every quote the reader has kept.
async fn read_quotes(_: Reader, State(state): State<AppState>) -> Response {
    match marks::quotes(&state.pool, None).await {
        Ok(quotes) => Json(quotes).into_response(),
        Err(error) => failed(&error, "the quotes could not be read"),
    }
}

/// What the app sends when a line is kept.
#[derive(Deserialize)]
struct NewQuote {
    piece_id: String,
    paragraph: i64,
    text: String,
    comment: Option<String>,
    /// The identity the device minted for this act of keeping. It is the
    /// quote's id: a highlight made away from home is addressable there, and
    /// a delivery retried after a dropped connection lands once (ADR 0003).
    client_id: String,
    /// When the line was kept, by the device. A line kept on a train is dated
    /// by the train, not by the evening it reached the stand.
    created_at: Option<Moment>,
}

/// Keeps a line.
async fn keep_quote(_: Reader, State(state): State<AppState>, Json(quote): Json<NewQuote>) -> Response {
    {
        let Ok(library) = state.library.read() else {
            return lock_poisoned();
        };
        if library.piece(&quote.piece_id).is_none() {
            return not_found("no such piece");
        }
    }

    match marks::add_quote(
        &state.pool,
        &quote.client_id,
        &quote.piece_id,
        quote.paragraph,
        &quote.text,
        quote.comment.as_deref(),
        moment::text(quote.created_at.as_ref()),
    )
    .await
    {
        Ok(kept) => (StatusCode::CREATED, Json(kept)).into_response(),
        // A quote with no text is the app sending a mis-tap, not a server
        // failure: saying so as a 400 lets it tell the difference.
        Err(error) => (StatusCode::BAD_REQUEST, Json(json!({ "error": error.to_string() }))).into_response(),
    }
}

/// What the app sends when a comment changes.
#[derive(Deserialize)]
struct CommentBody {
    comment: Option<String>,
}

/// Changes what the reader said about a quote.
async fn edit_quote(_: Reader, State(state): State<AppState>, UrlPath(id): UrlPath<String>, Json(body): Json<CommentBody>) -> Response {
    match marks::comment_on(&state.pool, &id, body.comment.as_deref()).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => not_found("no such quote"),
        Err(error) => failed(&error, "the comment could not be saved"),
    }
}

/// Removes a quote.
async fn drop_quote(_: Reader, State(state): State<AppState>, UrlPath(id): UrlPath<String>) -> Response {
    match marks::remove_quote(&state.pool, &id).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => not_found("no such quote"),
        Err(error) => failed(&error, "the quote could not be removed"),
    }
}

/// What the caller asks for: everything, or only what changed.
#[derive(Deserialize)]
struct Since {
    /// An `exported_at` from a previous run. Rows that have not changed since
    /// are left out, so the ritual that folds marks into the vault does not
    /// rewrite three hundred files to carry two edits.
    since: Option<String>,
}

/// Everything the reader has left behind, in one document.
#[derive(Serialize)]
struct Export {
    /// When the export was taken, so a vault knows what it is merging.
    exported_at: String,
    /// The bound this document answers for, echoed back. `null` means the
    /// export is everything; a value means it carries only what changed after
    /// it, and a script can tell the two apart without remembering what it
    /// asked for.
    since: Option<String>,
    version: &'static str,
    reading: Vec<progress::State>,
    notes: Vec<marks::Note>,
    quotes: Vec<marks::Quote>,
    reviews: Vec<reviews::Review>,
    bookmarks: Vec<bookmarks::Bookmark>,
    requests: Vec<requests::Request>,
    reactions: Vec<feedback::Reaction>,
    typos: Vec<feedback::Typo>,
    /// Every opening on record. The journal collapses these to a line per
    /// piece per day; the export carries the rows themselves, because a
    /// restore has to put back what was there and not a summary of it.
    openings: Vec<progress::Opening>,
}

/// What `GET /api/search` is asked.
#[derive(Deserialize)]
struct Sought {
    #[serde(default)]
    q: String,
}

/// Looks for words in the library, in the reader's own notes and kept lines,
/// and in the plan of topics.
///
/// One question for all of them: "where was that about the salt" is asked by
/// somebody who does not remember whether they read it or wrote it.
async fn find(_: Reader, State(state): State<AppState>, axum::extract::Query(sought): axum::extract::Query<Sought>) -> Response {
    let notes = match marks::notes(&state.pool, None).await {
        Ok(notes) => notes,
        Err(error) => return failed(&error, "the notes could not be read"),
    };
    let quotes = match marks::quotes(&state.pool, None).await {
        Ok(quotes) => quotes,
        Err(error) => return failed(&error, "the quotes could not be read"),
    };
    let Ok(plan) = state.plan.read() else {
        return lock_poisoned();
    };
    with_library(&state, |library| {
        Json(search::search(library, &plan, &notes, &quotes, &sought.q)).into_response()
    })
}

/// What could be written: the author's plan, as shelves of topics.
///
/// Behind the reader gate like the library itself: the plan is the author's
/// work in progress, and a stand that protects the novellas but hands out
/// what is coming next protects half of it.
async fn read_topics(_: Reader, State(state): State<AppState>) -> Response {
    let Ok(plan) = state.plan.read() else {
        return lock_poisoned();
    };
    Json(&*plan).into_response()
}

/// Everything the reader has asked for, newest first.
async fn read_requests(_: Reader, State(state): State<AppState>) -> Response {
    match requests::all(&state.pool, None).await {
        Ok(asked) => Json(asked).into_response(),
        Err(error) => failed(&error, "the requests could not be read"),
    }
}

/// What the app sends when a topic is asked for.
#[derive(Deserialize)]
struct Asked {
    /// When the device recorded this (ADR 0003).
    asked_at: Option<Moment>,
}

/// Records that the reader wants a topic written.
async fn ask_for(_: Reader, State(state): State<AppState>, UrlPath((shelf, topic)): UrlPath<(String, String)>, body: Option<Json<Asked>>) -> Response {
    let id = format!("{shelf}/{topic}");

    // The topic is looked up rather than trusted: a request for something the
    // plan does not offer is a stale app or a typed URL, and storing it would
    // leave a row the author cannot act on.
    let wanted = {
        let Ok(plan) = state.plan.read() else {
            return lock_poisoned();
        };
        plan.topic(&id).cloned()
    };
    let Some(wanted) = wanted else {
        return not_found("no such topic");
    };

    let asked_at = body.and_then(|Json(body)| body.asked_at);
    match requests::ask(&state.pool, &wanted, moment::text(asked_at.as_ref())).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => failed(&error, "the request could not be saved"),
    }
}

/// Takes a request back.
async fn withdraw_request(_: Reader, State(state): State<AppState>, UrlPath((shelf, topic)): UrlPath<(String, String)>) -> Response {
    let id = format!("{shelf}/{topic}");
    match requests::withdraw(&state.pool, &id).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => not_found("no such request"),
        Err(error) => failed(&error, "the request could not be withdrawn"),
    }
}

/// Records that the author has a request in hand.
///
/// Called by whatever carries requests to the vault, once it has delivered
/// one: the next delivery passes over it, and the reader sees it was heard.
async fn hear_request(_: Reader, State(state): State<AppState>, UrlPath((shelf, topic)): UrlPath<(String, String)>) -> Response {
    let id = format!("{shelf}/{topic}");
    match requests::hear(&state.pool, &id).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => not_found("no such request"),
        Err(error) => failed(&error, "the request could not be marked as heard"),
    }
}

/// Every piece the reader marked, newest first.
async fn read_bookmarks(_: Reader, State(state): State<AppState>) -> Response {
    match bookmarks::all(&state.pool, None).await {
        Ok(marked) => Json(marked).into_response(),
        Err(error) => failed(&error, "the bookmarks could not be read"),
    }
}

/// What the app sends when a piece is marked.
#[derive(Deserialize)]
struct NewBookmark {
    /// One of the four kinds; anything else is refused.
    kind: String,
    /// When the device recorded this, so a mark drained from an offline queue
    /// does not overwrite a newer one (ADR 0003).
    marked_at: Option<Moment>,
}

/// Marks a piece, or changes which kind of mark it carries.
async fn set_bookmark(
    _: Reader,
    State(state): State<AppState>,
    UrlPath((section, piece)): UrlPath<(String, String)>,
    Json(body): Json<NewBookmark>,
) -> Response {
    let id = format!("{section}/{piece}");
    {
        let Ok(library) = state.library.read() else {
            return lock_poisoned();
        };
        if library.piece(&id).is_none() {
            return not_found("no such piece");
        }
    }

    match bookmarks::mark(&state.pool, &id, &body.kind, moment::text(body.marked_at.as_ref())).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        // An unknown kind is the app sending something no screen can draw,
        // not a server failure; 400 lets it tell the difference.
        Err(error) => (StatusCode::BAD_REQUEST, Json(json!({ "error": error.to_string() }))).into_response(),
    }
}

/// Takes the mark off a piece.
async fn clear_bookmark(_: Reader, State(state): State<AppState>, UrlPath((section, piece)): UrlPath<(String, String)>) -> Response {
    let id = format!("{section}/{piece}");
    match bookmarks::unmark(&state.pool, &id).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => not_found("no such bookmark"),
        Err(error) => failed(&error, "the bookmark could not be removed"),
    }
}

/// Every reaction the reader left, newest first.
async fn read_reactions(_: Reader, State(state): State<AppState>) -> Response {
    match feedback::reactions(&state.pool, None).await {
        Ok(felt) => Json(felt).into_response(),
        Err(error) => failed(&error, "the reactions could not be read"),
    }
}

/// What the app sends when a piece is reacted to.
#[derive(Deserialize)]
struct NewReaction {
    /// One of the two kinds; anything else is refused.
    kind: String,
    /// When the device recorded this, so a reaction drained from an offline
    /// queue does not overwrite a newer one (ADR 0003).
    felt_at: Option<Moment>,
}

/// Records how a piece landed, or changes the reaction it carries.
async fn set_reaction(
    _: Reader,
    State(state): State<AppState>,
    UrlPath((section, piece)): UrlPath<(String, String)>,
    Json(body): Json<NewReaction>,
) -> Response {
    let id = format!("{section}/{piece}");
    {
        let Ok(library) = state.library.read() else {
            return lock_poisoned();
        };
        if library.piece(&id).is_none() {
            return not_found("no such piece");
        }
    }

    match feedback::react(&state.pool, &id, &body.kind, moment::text(body.felt_at.as_ref())).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        // An unknown kind is the app sending something no screen can draw and
        // no report can count, not a server failure.
        Err(error) => (StatusCode::BAD_REQUEST, Json(json!({ "error": error.to_string() }))).into_response(),
    }
}

/// Takes a reaction back.
async fn clear_reaction(_: Reader, State(state): State<AppState>, UrlPath((section, piece)): UrlPath<(String, String)>) -> Response {
    let id = format!("{section}/{piece}");
    match feedback::unreact(&state.pool, &id).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => not_found("no such reaction"),
        Err(error) => failed(&error, "the reaction could not be removed"),
    }
}

/// Every typo reported and not yet withdrawn, newest first.
async fn read_typos(_: Reader, State(state): State<AppState>) -> Response {
    let misspelt = match feedback::typos(&state.pool, None).await {
        Ok(misspelt) => misspelt,
        Err(error) => return failed(&error, "the typos could not be read"),
    };
    let Ok(library) = state.library.read() else {
        return lock_poisoned();
    };
    let located: Vec<LocatedTypo> = misspelt
        .into_iter()
        .map(|typo| LocatedTypo {
            found: library.locate(&typo.piece_id, &typo.quoted),
            typo,
        })
        .collect();
    Json(located).into_response()
}

/// A typo report with where its words stand in the published text.
///
/// The reader selected rendered words; the author edits markdown. Finding one
/// in the other takes the parse the server already made, so the stand answers
/// with the paragraph as written rather than leaving a script in the vault to
/// guess at the markers - which it did, and called a bold word "already
/// corrected".
#[derive(Serialize)]
struct LocatedTypo {
    #[serde(flatten)]
    typo: feedback::Typo,
    /// Every paragraph whose visible text holds the words, with its source.
    /// None: corrected and published since, or a selection across paragraphs.
    /// More than one: the words alone do not say which.
    found: Vec<crate::library::Found>,
}

/// What the app sends when a misspelling is spotted.
#[derive(Deserialize)]
struct NewTypo {
    piece_id: String,
    paragraph: i64,
    /// The words as the reader selected them. Without these the report names
    /// a position in a piece that may since have been edited.
    quoted: String,
    /// The identity the device minted, so a report queued away from home is
    /// the same report when it arrives and a retried delivery lands once
    /// (ADR 0003).
    client_id: String,
    /// When the device saw it.
    spotted_at: Option<Moment>,
}

/// Reports a misspelling.
async fn report_typo(_: Reader, State(state): State<AppState>, Json(spotted): Json<NewTypo>) -> Response {
    {
        let Ok(library) = state.library.read() else {
            return lock_poisoned();
        };
        if library.piece(&spotted.piece_id).is_none() {
            return not_found("no such piece");
        }
    }

    match feedback::report_typo(
        &state.pool,
        &spotted.client_id,
        &spotted.piece_id,
        spotted.paragraph,
        &spotted.quoted,
        moment::text(spotted.spotted_at.as_ref()),
    )
    .await
    {
        Ok(reported) => (StatusCode::CREATED, Json(reported)).into_response(),
        // A report with no words is the app sending a mis-tap: the author
        // would get a position and nothing to search for.
        Err(error) => (StatusCode::BAD_REQUEST, Json(json!({ "error": error.to_string() }))).into_response(),
    }
}

/// Withdraws a typo report.
async fn withdraw_typo(_: Reader, State(state): State<AppState>, UrlPath(id): UrlPath<String>) -> Response {
    match feedback::drop_typo(&state.pool, &id).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => not_found("no such typo"),
        Err(error) => failed(&error, "the typo report could not be withdrawn"),
    }
}

/// What the reading looked like: how the pieces landed and where they lost the
/// reader.
///
/// Computed on the way out rather than kept: every number here is read from
/// rows that were being written anyway, and a stored statistic is one that can
/// come to disagree with what it counts.
async fn read_report(_: Reader, State(state): State<AppState>) -> Response {
    let library = {
        let Ok(library) = state.library.read() else {
            return lock_poisoned();
        };
        library.clone()
    };

    match report::read(&state.pool, &library).await {
        Ok(seen) => Json(seen).into_response(),
        Err(error) => failed(&error, "the report could not be read"),
    }
}

/// How far the asking device's clock is from UTC.
#[derive(Deserialize)]
struct Clock {
    /// Minutes east of UTC: `-180` for a reader three hours west. Absent
    /// means UTC, which is what a script gets and what the stand itself
    /// writes.
    offset: Option<i64>,
}

/// What the reading adds up to over time: months, the schedule, the openings.
///
/// Behind the reader gate like the report: it names titles and says which
/// days the reader was in the library.
async fn read_journal(_: Reader, State(state): State<AppState>, axum::extract::Query(clock): axum::extract::Query<Clock>) -> Response {
    let offset = clock.offset.unwrap_or(0);
    if !(-journal::FARTHEST_OFFSET..=journal::FARTHEST_OFFSET).contains(&offset) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "offset is not a place on the calendar: minutes from UTC, at most 14 hours either way" })),
        )
            .into_response();
    }

    let library = {
        let Ok(library) = state.library.read() else {
            return lock_poisoned();
        };
        library.clone()
    };

    match journal::read(&state.pool, &library, offset).await {
        Ok(kept) => Json(kept).into_response(),
        Err(error) => failed(&error, "the journal could not be read"),
    }
}

/// The schedule of returns: every card still to come, with its day.
///
/// The card is the piece title and the line it wants remembered; the text is
/// not sent, because a card that shows the piece is not a card. The app fetches
/// this once per visit and shows the cards due by its own calendar (see
/// `reviews::cards`).
async fn read_due(_: Reader, State(state): State<AppState>) -> Response {
    // The library is cloned out of the lock rather than held across the query:
    // a read lock held over an await would block a reindex for as long as the
    // database takes.
    let library = {
        let Ok(held) = state.library.read() else {
            return lock_poisoned();
        };
        held.clone()
    };

    match reviews::cards(&state.pool, &library).await {
        Ok(cards) => Json(json!({ "cards": cards })).into_response(),
        Err(error) => failed(&error, "the schedule could not be read"),
    }
}

/// What the app sends when the reader answers a card.
#[derive(Deserialize)]
struct Answer {
    /// True when the reader asked for the piece back rather than saying they
    /// remember it: the card keeps its place and returns tomorrow.
    again: bool,
    /// When the device answered. The next date is counted from this day, not
    /// from the day the answer reached the stand: a card answered on a train
    /// on Monday is due again by Monday's schedule.
    at: Option<Moment>,
}

/// Records an answer, moving the piece along its schedule or bringing it back.
async fn answer_review(_: Reader, State(state): State<AppState>, UrlPath((section, piece)): UrlPath<(String, String)>, Json(answer): Json<Answer>) -> Response {
    let id = format!("{section}/{piece}");
    match reviews::answered(&state.pool, &id, answer.again, moment::text(answer.at.as_ref())).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        // No schedule for this piece: the app is holding a stale card, and
        // saying so lets it find out rather than believing it answered.
        Ok(false) => not_found("no such review"),
        Err(error) => failed(&error, "the answer could not be saved"),
    }
}

/// The whole of the reader's side of the library, for the vault to take back.
///
/// One document rather than an endpoint per kind: this is read by a script
/// that writes the result into markdown files, and a consistent snapshot in
/// one request is what makes that safe to run at any moment.
async fn export(_: Reader, State(state): State<AppState>, axum::extract::Query(range): axum::extract::Query<Since>) -> Response {
    let since = range.since.as_deref();
    let reading = match progress::all(&state.pool, since).await {
        Ok(reading) => reading,
        Err(error) => return failed(&error, "the reading state could not be read"),
    };
    let notes = match marks::notes(&state.pool, since).await {
        Ok(notes) => notes,
        Err(error) => return failed(&error, "the notes could not be read"),
    };
    let quotes = match marks::quotes(&state.pool, since).await {
        Ok(quotes) => quotes,
        Err(error) => return failed(&error, "the quotes could not be read"),
    };
    let schedules = match reviews::all(&state.pool, since).await {
        Ok(schedules) => schedules,
        Err(error) => return failed(&error, "the review schedules could not be read"),
    };
    let marked = match bookmarks::all(&state.pool, since).await {
        Ok(marked) => marked,
        Err(error) => return failed(&error, "the bookmarks could not be read"),
    };
    let asked = match requests::all(&state.pool, since).await {
        Ok(asked) => asked,
        Err(error) => return failed(&error, "the requests could not be read"),
    };
    let felt = match feedback::reactions(&state.pool, since).await {
        Ok(felt) => felt,
        Err(error) => return failed(&error, "the reactions could not be read"),
    };
    let misspelt = match feedback::typos(&state.pool, since).await {
        Ok(misspelt) => misspelt,
        Err(error) => return failed(&error, "the typos could not be read"),
    };
    let opened = match progress::openings(&state.pool, since).await {
        Ok(opened) => opened,
        Err(error) => return failed(&error, "the openings could not be read"),
    };

    // Not defaulted away: a vault-merge script keys "as of" on this field, and
    // an empty string would pass every check it makes while meaning nothing.
    let exported_at = match sqlx::query_scalar::<_, String>("SELECT strftime('%Y-%m-%dT%H:%M:%fZ', 'now')")
        .fetch_one(&state.pool)
        .await
    {
        Ok(stamp) => stamp,
        Err(error) => return failed(&anyhow::Error::new(error), "the export could not be timestamped"),
    };

    Json(Export {
        exported_at,
        since: range.since.clone(),
        version: env!("CARGO_PKG_VERSION"),
        reading,
        notes,
        quotes,
        reviews: schedules,
        bookmarks: marked,
        requests: asked,
        reactions: felt,
        typos: misspelt,
        openings: opened,
    })
    .into_response()
}

/// Anything under `/api` that does not exist is a client's mistake, answered
/// in JSON like every other API failure.
async fn api_not_found() -> Response {
    not_found("no such endpoint")
}

#[cfg(test)]
mod tests {
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    use super::*;

    /// An in-memory database with the schema applied: the real thing, minus
    /// the file.
    async fn pool() -> SqlitePool {
        let pool = SqlitePool::connect("sqlite::memory:").await.expect("an in-memory database");
        sqlx::migrate!().run(&pool).await.expect("migrations should apply");
        pool
    }

    /// A directory laid out the way a built SPA is.
    fn web_root() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("a temporary directory");
        std::fs::write(dir.path().join("index.html"), "<!doctype html><title>rhapsod</title>").unwrap();
        std::fs::create_dir_all(dir.path().join("assets")).unwrap();
        std::fs::write(dir.path().join("assets/app.js"), "console.log('rhapsod')").unwrap();
        std::fs::write(dir.path().join("sw.js"), "self.addEventListener('fetch', () => {})").unwrap();
        std::fs::write(dir.path().join("manifest.webmanifest"), "{\"name\":\"rhapsod\"}").unwrap();
        dir
    }

    /// A library laid out the way a published one is.
    fn content_root() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("a temporary directory");
        write_piece(dir.path(), "02 — История", "Год без лета", "Июнь 1816 года.");
        dir
    }

    fn write_piece(root: &Path, section: &str, title: &str, text: &str) {
        let dir = root.join(section);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(format!("{title}.md")),
            format!("---\ntopic: {title}\nwritten: 2026-09-01\nwords: 3\n---\n\n# {title}\n\n{text}\n\n## Одной строкой\n\n**«Строка».**\n"),
        )
        .unwrap();
    }

    fn app(web: &tempfile::TempDir, content: &tempfile::TempDir, pool: SqlitePool) -> Router {
        let library = Library::load(content.path()).expect("the library should load");
        // No password: an open stand is how this runs on a home network, and
        // the locked case is exercised where it matters, in the auth tests.
        router(pool, web.path(), library, content.path().to_path_buf(), None)
    }

    async fn get_json(app: Router, uri: &str) -> (StatusCode, serde_json::Value) {
        let response = app.oneshot(Request::get(uri).body(Body::empty()).unwrap()).await.unwrap();
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null))
    }

    #[tokio::test]
    async fn health_reports_ok_with_the_version_and_the_library_size() {
        let (web, content) = (web_root(), content_root());
        let (status, body) = get_json(app(&web, &content, pool().await), "/api/health").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["status"], "ok");
        assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(body["pieces"], 1, "health should say what library the server is serving");
        assert!(body["indexed_seconds_ago"].is_u64(), "health should say how old the index is");
    }

    #[tokio::test]
    async fn publishing_resets_the_age_of_the_index() {
        // The number exists to answer "did the publish arrive?". A stand
        // serving a library published three weeks ago answers every request
        // exactly like one publishing reached this morning, so the only thing
        // that makes the field worth having is that a reindex moves it.
        let (web, content) = (web_root(), content_root());
        let library = Library::load(content.path()).expect("the library should load");
        let state = AppState {
            pool: pool().await,
            library: Arc::new(RwLock::new(library)),
            plan: Arc::new(RwLock::new(Plan::default())),
            indexed_at: Arc::new(RwLock::new(std::time::Instant::now())),
            content_dir: content.path().to_path_buf(),
            password_hash: None,
        };

        // Age the index rather than waiting for it to age: a sleep here would
        // be a second spent on every run of the suite, forever.
        let hours_ago = std::time::Instant::now()
            .checked_sub(std::time::Duration::from_mins(150))
            .expect("the clock can go back two and a half hours");
        *state.indexed_at.write().unwrap() = hours_ago;

        let app = router_with(state.clone(), web.path());
        let (_, old_index) = get_json(app.clone(), "/api/health").await;
        assert!(
            old_index["indexed_seconds_ago"].as_u64().unwrap() >= 9000,
            "health did not report a stale index: {}",
            old_index["indexed_seconds_ago"]
        );

        let response = app.clone().oneshot(Request::post("/api/reindex").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let (_, fresh) = get_json(app, "/api/health").await;
        assert!(
            fresh["indexed_seconds_ago"].as_u64().unwrap() < 60,
            "a reindex did not make the index new again: {}",
            fresh["indexed_seconds_ago"]
        );
    }

    #[tokio::test]
    async fn the_whole_index_comes_in_one_request() {
        // The app caches the library for offline reading; a request per
        // section would make that a walk over the network.
        let (web, content) = (web_root(), content_root());
        write_piece(content.path(), "19 — Любовь и пары", "Абеляр и Элоиза", "Париж.");
        let (status, body) = get_json(app(&web, &content, pool().await), "/api/library").await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["sections"].as_array().unwrap().len(), 2);
        assert_eq!(body["pieces"].as_array().unwrap().len(), 2);
        assert_eq!(body["pieces"][0]["id"], "02-istoriya/god-bez-leta");
        assert!(body["pieces"][0].get("paragraphs").is_none(), "a summary carried the text");
    }

    #[tokio::test]
    async fn a_piece_comes_with_its_paragraphs() {
        let (web, content) = (web_root(), content_root());
        let (status, body) = get_json(app(&web, &content, pool().await), "/api/pieces/02-istoriya/god-bez-leta").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["title"], "Год без лета");
        assert_eq!(body["paragraphs"][0], json!([{ "text": "Июнь 1816 года." }]));
        assert_eq!(body["one_liner"], "Строка.", "the one-liner is normalised to end in a full stop");
    }

    #[tokio::test]
    async fn a_missing_piece_says_which_thing_is_missing() {
        let (web, content) = (web_root(), content_root());
        let (status, body) = get_json(app(&web, &content, pool().await), "/api/pieces/02-istoriya/nope").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["error"], "no such piece");

        let (status, body) = get_json(app(&web, &content, pool().await), "/api/sections/nope").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["error"], "no such section", "a missing shelf is not an empty shelf");
    }

    #[tokio::test]
    async fn a_section_lists_only_its_own_pieces() {
        let (web, content) = (web_root(), content_root());
        write_piece(content.path(), "19 — Любовь и пары", "Абеляр и Элоиза", "Париж.");
        let (status, body) = get_json(app(&web, &content, pool().await), "/api/sections/19-lyubov-i-pary").await;
        assert_eq!(status, StatusCode::OK);
        let pieces = body.as_array().unwrap();
        assert_eq!(pieces.len(), 1);
        assert_eq!(pieces[0]["title"], "Абеляр и Элоиза");
    }

    #[tokio::test]
    async fn reindex_picks_up_what_was_just_published() {
        // The publishing script copies files onto the stand and calls this;
        // without it the new pieces would wait for a restart.
        let (web, content) = (web_root(), content_root());
        let app = app(&web, &content, pool().await);

        write_piece(content.path(), "19 — Любовь и пары", "Абеляр и Элоиза", "Париж.");
        let response = app.clone().oneshot(Request::post("/api/reindex").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body: serde_json::Value = serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(body["pieces"], 2);

        let (status, body) = get_json(app, "/api/pieces/19-lyubov-i-pary/abelyar-i-eloiza").await;
        assert_eq!(status, StatusCode::OK, "the piece published a moment ago is not being served");
        assert_eq!(body["title"], "Абеляр и Элоиза");
    }

    #[tokio::test]
    async fn an_open_stand_remembers_reading_without_a_sign_in() {
        // A stand with no password has no gate. The first live run showed the
        // opposite: the library answered and every progress call came back
        // "sign in to read", so an open stand could be read but never
        // remembered anything.
        let (web, content) = (web_root(), content_root());
        let app = app(&web, &content, pool().await);

        let (status, _) = get_json(app.clone(), "/api/progress").await;
        assert_eq!(status, StatusCode::OK, "an open stand refused to report progress");

        let response = app
            .clone()
            .oneshot(
                Request::post("/api/progress/02-istoriya/god-bez-leta")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"paragraph":3}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);

        let (_, body) = get_json(app, "/api/progress").await;
        assert_eq!(body["pieces"][0]["paragraph"], 3, "the position was not kept");
    }

    #[tokio::test]
    async fn a_locked_stand_asks_for_the_password_first() {
        let (web, content) = (web_root(), content_root());
        let library = Library::load(content.path()).unwrap();
        let hash = crate::auth::hash("a good passphrase").unwrap();
        let app = router(pool().await, web.path(), library, content.path().to_path_buf(), Some(hash));

        let (status, body) = get_json(app.clone(), "/api/session").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["open"], false);
        assert_eq!(body["reader"], false);

        let (status, body) = get_json(app.clone(), "/api/progress").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(body["error"], "sign in to read");

        // The wrong password does not open it, and the right one does.
        let response = app
            .clone()
            .oneshot(
                Request::post("/api/session")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"password":"not it"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

        let response = app
            .clone()
            .oneshot(
                Request::post("/api/session")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"password":"a good passphrase"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let cookie = response
            .headers()
            .get(axum::http::header::SET_COOKIE)
            .expect("signing in should set a cookie")
            .to_str()
            .unwrap()
            .to_string();

        let token = cookie.split(';').next().unwrap().to_string();
        let response = app
            .oneshot(
                Request::get("/api/progress")
                    .header(axum::http::header::COOKIE, token)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "the session did not let the reader in");
    }

    #[tokio::test]
    async fn a_locked_stand_does_not_hand_out_the_text() {
        // The first live run of a locked stand answered /api/library and every
        // piece in it without a session: the password protected the reading
        // state and gave away the library, which is the wrong way round.
        let (web, content) = (web_root(), content_root());
        let library = Library::load(content.path()).unwrap();
        let hash = crate::auth::hash("a good passphrase").unwrap();
        let app = router(pool().await, web.path(), library, content.path().to_path_buf(), Some(hash));

        for path in [
            "/api/library",
            "/api/sections",
            "/api/sections/02-istoriya",
            "/api/pieces/02-istoriya/god-bez-leta",
        ] {
            let (status, _) = get_json(app.clone(), path).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{path} was readable without signing in");
        }

        // The app has to be able to ask whether it needs a password, and the
        // stand has to be able to say it is alive, without one.
        for path in ["/api/session", "/api/health"] {
            let (status, _) = get_json(app.clone(), path).await;
            assert_eq!(status, StatusCode::OK, "{path} should answer before signing in");
        }
    }

    #[tokio::test]
    async fn what_to_read_next_comes_from_another_shelf() {
        // Reading straight down one shelf turns thirty pieces about paradoxes
        // into a textbook; the format is built for the opposite.
        let (web, content) = (web_root(), content_root());
        write_piece(content.path(), "19 — Любовь и пары", "Абеляр и Элоиза", "Париж.");
        let app = app(&web, &content, pool().await);

        let (status, body) = get_json(app.clone(), "/api/next?after=02-istoriya/god-bez-leta").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["next"]["section"], "19-lyubov-i-pary");

        // With everything else read, the shelf just finished is the answer
        // rather than nothing at all - its other piece, never the one the
        // reader has on the screen.
        app.clone()
            .oneshot(
                Request::post("/api/progress/19-lyubov-i-pary/abelyar-i-eloiza")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"read":true}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        let (_, body) = get_json(app.clone(), "/api/next?after=02-istoriya/god-bez-leta").await;
        assert_eq!(
            body,
            serde_json::json!({ "next": null, "on_shelf": null }),
            "the piece on the screen was offered as the next one"
        );

        write_piece(content.path(), "02 — История", "Соляная дорога", "Караван.");
        app.clone().oneshot(Request::post("/api/reindex").body(Body::empty()).unwrap()).await.unwrap();
        let (_, body) = get_json(app, "/api/next?after=02-istoriya/god-bez-leta").await;
        assert_eq!(body["next"]["id"], "02-istoriya/solyanaya-doroga");
        assert_eq!(body["on_shelf"]["id"], "02-istoriya/solyanaya-doroga");
    }

    async fn post_json(app: &Router, uri: &str, body: &str) -> StatusCode {
        app.clone()
            .oneshot(
                Request::post(uri)
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap()
            .status()
    }

    /// A reindex as a script asks for it: the lines, and the cookie if any.
    async fn publish(app: &Router, cookie: Option<&str>) -> String {
        let mut request = Request::post("/api/reindex").header("accept", "text/plain");
        if let Some(cookie) = cookie {
            request = request.header("cookie", cookie);
        }
        let response = app.clone().oneshot(request.body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        String::from_utf8(response.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap()
    }

    #[tokio::test]
    async fn a_piece_rewritten_after_it_was_read_says_so() {
        let (web, content) = (web_root(), content_root());
        let app = app(&web, &content, pool().await);
        publish(&app, None).await;
        assert_eq!(
            post_json(&app, "/api/progress/02-istoriya/god-bez-leta", r#"{"read":true}"#).await,
            StatusCode::NO_CONTENT
        );
        let (_, body) = get_json(app.clone(), "/api/progress").await;
        assert!(body["pieces"][0].get("changed").is_none(), "a piece just read was called changed: {body}");

        write_piece(content.path(), "02 — История", "Год без лета", "Июнь 1816 года.\n\nСнег в июле.");
        publish(&app, None).await;
        let (_, body) = get_json(app.clone(), "/api/progress").await;
        assert_eq!(
            body["pieces"][0]["changed"],
            serde_json::json!([1]),
            "the added paragraph was not named: {body}"
        );
        assert_eq!(body["pieces"][0]["status"], "read", "a change must not unread the piece");

        // Read again as it is now, and the mark is gone; the day it was
        // finished stays the first one.
        let finished = body["pieces"][0]["read_at"].clone();
        post_json(&app, "/api/progress/02-istoriya/god-bez-leta", r#"{"read":true}"#).await;
        let (_, body) = get_json(app, "/api/progress").await;
        assert!(body["pieces"][0].get("changed").is_none(), "the mark outlived the reading: {body}");
        assert_eq!(body["pieces"][0]["read_at"], finished);
    }

    #[tokio::test]
    async fn a_phone_that_read_the_old_text_is_told_of_the_new_one() {
        // Finished on the train on the copy the phone held, delivered after
        // the author published another version at home.
        let (web, content) = (web_root(), content_root());
        let app = app(&web, &content, pool().await);
        publish(&app, None).await;
        let (_, held) = get_json(app.clone(), "/api/pieces/02-istoriya/god-bez-leta").await;
        let rev = held["rev"].as_str().expect("a piece says which version it is");

        write_piece(content.path(), "02 — История", "Год без лета", "Июнь 1817 года.");
        publish(&app, None).await;
        post_json(&app, "/api/progress/02-istoriya/god-bez-leta", &format!(r#"{{"read":true,"rev":"{rev}"}}"#)).await;

        let (_, body) = get_json(app, "/api/progress").await;
        assert_eq!(
            body["pieces"][0]["changed"],
            serde_json::json!([0]),
            "the phone was taken to have read a text it never had: {body}"
        );
    }

    #[tokio::test]
    async fn publishing_answers_with_what_it_changed() {
        let (web, content) = (web_root(), content_root());
        let app = app(&web, &content, pool().await);
        let first = publish(&app, None).await;
        assert_eq!(
            first,
            "1 piece on 1 shelf\nthe first library this stand has seen; the next publication is compared with it\n"
        );
        assert_eq!(publish(&app, None).await, "1 piece on 1 shelf\nnothing changed since the last publication\n");

        write_piece(content.path(), "19 — Любовь и пары", "Абеляр и Элоиза", "Париж.");
        write_piece(content.path(), "02 — История", "Год без лета", "Июнь 1816 года.\n\nСнег в июле.");
        assert_eq!(
            publish(&app, None).await,
            "2 pieces on 2 shelves\n1 new, 1 changed\n\
             new      19-lyubov-i-pary/abelyar-i-eloiza - Абеляр и Элоиза\n\
             changed  02-istoriya/god-bez-leta - Год без лета (1 of 2 paragraphs)\n"
        );

        // The JSON answer opens with the two counts it always had: a script
        // written before the rest takes the first number for the pieces.
        std::fs::remove_file(content.path().join("19 — Любовь и пары").join("Абеляр и Элоиза.md")).unwrap();
        let response = app.oneshot(Request::post("/api/reindex").body(Body::empty()).unwrap()).await.unwrap();
        let body = String::from_utf8(response.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
        assert!(body.starts_with(r#"{"pieces":1,"sections":1,"#), "{body}");
        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(body["changes"], serde_json::json!({ "added": 0, "changed": 0, "moved": 0, "gone": 1 }));
        assert_eq!(body["details"]["gone"], serde_json::json!(["19-lyubov-i-pary/abelyar-i-eloiza"]));
    }

    #[tokio::test]
    async fn a_stranger_who_reindexes_a_locked_stand_learns_no_title() {
        let (web, content) = (web_root(), content_root());
        let pool = pool().await;
        let library = Library::load(content.path()).unwrap();
        let hash = auth::hash("correct horse").unwrap();
        let app = router(pool, web.path(), library, content.path().to_path_buf(), Some(hash));
        publish(&app, None).await;

        write_piece(content.path(), "19 — Любовь и пары", "Абеляр и Элоиза", "Париж.");
        assert_eq!(
            publish(&app, None).await,
            "2 pieces on 2 shelves\n1 new\n",
            "a title went to somebody not signed in"
        );
        write_piece(content.path(), "19 — Любовь и пары", "Абеляр и Элоиза", "Не Париж.");
        let response = app.clone().oneshot(Request::post("/api/reindex").body(Body::empty()).unwrap()).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(body["changes"]["changed"], 1);
        assert!(body.get("details").is_none(), "a title went to somebody not signed in: {body}");

        // The same script with a session is told which.
        let response = app
            .clone()
            .oneshot(
                Request::post("/api/session")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"password":"correct horse"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_string();
        write_piece(content.path(), "19 — Любовь и пары", "Абеляр и Элоиза", "Снова Париж.");
        assert!(publish(&app, Some(&cookie)).await.contains("Абеляр и Элоиза (rewritten)"));
    }

    #[tokio::test]
    async fn progress_about_a_piece_that_is_not_there_is_refused() {
        // A stale phone or a typed URL; storing it would leave rows no screen
        // can ever show.
        let (web, content) = (web_root(), content_root());
        let response = app(&web, &content, pool().await)
            .oneshot(
                Request::post("/api/progress/02-istoriya/nope")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"paragraph":1}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    /// Sends a body to an endpoint and returns the status.
    async fn post(app: Router, uri: &str, body: &str) -> (StatusCode, serde_json::Value) {
        let response = app
            .oneshot(
                Request::post(uri)
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
    }

    #[tokio::test]
    async fn a_note_is_written_read_back_and_cleared() {
        let (web, content) = (web_root(), content_root());
        let app = app(&web, &content, pool().await);

        let (status, _) = post(app.clone(), "/api/notes/02-istoriya/god-bez-leta", r#"{"body":"the letter took a year"}"#).await;
        assert_eq!(status, StatusCode::NO_CONTENT);

        let (_, body) = get_json(app.clone(), "/api/notes").await;
        assert_eq!(body[0]["piece_id"], "02-istoriya/god-bez-leta");
        assert_eq!(body[0]["body"], "the letter took a year");

        // An emptied note is no note: a marker on a piece with nothing written
        // about it would be a lie on the shelf.
        let (status, _) = post(app.clone(), "/api/notes/02-istoriya/god-bez-leta", r#"{"body":"  "}"#).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (_, body) = get_json(app, "/api/notes").await;
        assert_eq!(body.as_array().unwrap().len(), 0);
    }

    /// The app against a real database file, as a stand runs it: WAL, a pool
    /// of connections, and the write lock a note takes shared between them.
    async fn app_on_file(web: &tempfile::TempDir, content: &tempfile::TempDir, dir: &tempfile::TempDir) -> (Router, SqlitePool) {
        let url = format!("sqlite://{}?mode=rwc", dir.path().join("reader.db").display());
        let pool = crate::db::connect(&url).await.expect("the database file should open");
        (app(web, content, pool.clone()), pool)
    }

    #[tokio::test]
    async fn a_note_from_the_train_goes_after_the_note_from_home() {
        // The note written at home that evening is newer by the clock than
        // the one typed on the morning train. The train's write says it did
        // not know there was a note: it is kept, after the home note, rather
        // than dropped as older or written over the top as newer.
        let (web, content, dir) = (web_root(), content_root(), tempfile::tempdir().unwrap());
        let (app, _pool) = app_on_file(&web, &content, &dir).await;
        let piece = "/api/notes/02-istoriya/god-bez-leta";

        let (status, _) = post(app.clone(), piece, r#"{"body":"written at home","marked_at":"2026-09-02T18:00:00.000Z"}"#).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _) = post(
            app.clone(),
            piece,
            r#"{"body":"written on the train","marked_at":"2026-09-02T09:00:00.000Z","base":null}"#,
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);

        let (_, body) = get_json(app, "/api/notes").await;
        assert_eq!(body[0]["body"], "written at home\n\nwritten on the train");
    }

    #[tokio::test]
    async fn a_note_without_a_base_keeps_the_old_rule() {
        // An app from before bases is still in a phone's cache somewhere. Its
        // write is judged by the clock, as it always was: older loses.
        let (web, content, dir) = (web_root(), content_root(), tempfile::tempdir().unwrap());
        let (app, _pool) = app_on_file(&web, &content, &dir).await;
        let piece = "/api/notes/02-istoriya/god-bez-leta";

        post(app.clone(), piece, r#"{"body":"written at home","marked_at":"2026-09-02T18:00:00.000Z"}"#).await;
        post(app.clone(), piece, r#"{"body":"written on the train","marked_at":"2026-09-02T09:00:00.000Z"}"#).await;

        let (_, body) = get_json(app, "/api/notes").await;
        assert_eq!(body[0]["body"], "written at home");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn notes_delivered_at_once_each_see_the_last() {
        // Two phones come home at the same moment, each with a note on the
        // same piece and no idea of the other. Each write reads the note and
        // writes it back in one locked step, so neither settles against a
        // note that is no longer there - both texts survive, and neither
        // write is turned away as busy.
        let (web, content, dir) = (web_root(), content_root(), tempfile::tempdir().unwrap());
        let (app, _pool) = app_on_file(&web, &content, &dir).await;
        let piece = "/api/notes/02-istoriya/god-bez-leta";

        let writes = (0..16).map(|n| {
            let app = app.clone();
            tokio::spawn(async move { post(app, piece, &format!(r#"{{"body":"note {n}","base":null}}"#)).await.0 })
        });
        for write in writes.collect::<Vec<_>>() {
            assert_eq!(write.await.unwrap(), StatusCode::NO_CONTENT, "a note delivered alongside another was refused");
        }

        let (_, body) = get_json(app, "/api/notes").await;
        let stored = body[0]["body"].as_str().unwrap();
        for n in 0..16 {
            assert!(
                stored.contains(&format!(
                    "note {n}
"
                )) || stored.ends_with(&format!("note {n}")),
                "note {n} was lost: {stored:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_note_about_a_piece_that_is_not_there_is_refused() {
        let (web, content) = (web_root(), content_root());
        let (status, body) = post(app(&web, &content, pool().await), "/api/notes/02-istoriya/nope", r#"{"body":"x"}"#).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["error"], "no such piece");
    }

    #[tokio::test]
    async fn a_quote_is_kept_commented_and_removed() {
        let (web, content) = (web_root(), content_root());
        let app = app(&web, &content, pool().await);

        let (status, quote) = post(
            app.clone(),
            "/api/quotes",
            r#"{"client_id":"kept-on-a-train","piece_id":"02-istoriya/god-bez-leta","paragraph":0,"text":"Июнь 1816 года.","comment":null}"#,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(quote["text"], "Июнь 1816 года.");
        // The id is the one the device minted, not one the server chose: the
        // app addresses a highlight it made offline by the id it already has.
        let id = quote["id"].as_str().expect("a quote has an id");
        assert_eq!(id, "kept-on-a-train");

        let (status, _) = post(app.clone(), &format!("/api/quotes/{id}"), r#"{"comment":"this is the mechanism"}"#).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (_, body) = get_json(app.clone(), "/api/quotes").await;
        assert_eq!(body[0]["comment"], "this is the mechanism");

        let response = app
            .clone()
            .oneshot(Request::delete(format!("/api/quotes/{id}")).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        let (_, body) = get_json(app, "/api/quotes").await;
        assert_eq!(body.as_array().unwrap().len(), 0);
    }

    #[tokio::test]
    async fn a_quote_with_no_text_is_a_mistake_not_a_failure() {
        // A selection of nothing is a mis-tap in the app; 400 lets it tell
        // that apart from a server that broke.
        let (web, content) = (web_root(), content_root());
        let (status, _) = post(
            app(&web, &content, pool().await),
            "/api/quotes",
            r#"{"client_id":"a-mis-tap","piece_id":"02-istoriya/god-bez-leta","paragraph":0,"text":"   ","comment":null}"#,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn changing_a_quote_that_is_gone_says_so() {
        // Two devices, one stale list: the app has to learn the quote is gone
        // rather than believe it changed something.
        let (web, content) = (web_root(), content_root());
        let app = app(&web, &content, pool().await);
        let (status, body) = post(app.clone(), "/api/quotes/999", r#"{"comment":"x"}"#).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["error"], "no such quote");

        let response = app.oneshot(Request::delete("/api/quotes/999").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn finishing_a_piece_puts_it_up_for_recall() {
        // The schedule follows from having read something; nothing asks the
        // reader to enrol a piece as a second act.
        let (web, content) = (web_root(), content_root());
        let pool = pool().await;
        let app = app(&web, &content, pool.clone());

        post(app.clone(), "/api/progress/02-istoriya/god-bez-leta", r#"{"read":true}"#).await;

        // In the schedule, and due tomorrow: a card that came due the moment
        // you finished would be asking you to recall what you just put down.
        let (status, body) = get_json(app.clone(), "/api/reviews").await;
        assert_eq!(status, StatusCode::OK);
        let tomorrow: String = sqlx::query_scalar("SELECT date('now', '+1 day')").fetch_one(&pool).await.unwrap();
        assert_eq!(body["cards"].as_array().unwrap().len(), 1);
        assert_eq!(body["cards"][0]["due_on"], tomorrow.as_str());

        // The export carries the schedule, so the vault gets it back.
        let (_, body) = get_json(app, "/api/export").await;
        assert_eq!(body["reviews"][0]["piece_id"], "02-istoriya/god-bez-leta");
        assert_eq!(body["reviews"][0]["done"], 0);
    }

    #[tokio::test]
    async fn a_card_carries_the_line_and_not_the_text() {
        // A card that shows the piece is not a card.
        let (web, content) = (web_root(), content_root());
        let pool = pool().await;
        let app = app(&web, &content, pool.clone());

        post(app.clone(), "/api/progress/02-istoriya/god-bez-leta", r#"{"read":true}"#).await;
        // Bring it due, the way a day passing would.
        sqlx::query("UPDATE reviews SET due_on = date('now')").execute(&pool).await.unwrap();

        let (status, body) = get_json(app, "/api/reviews").await;
        assert_eq!(status, StatusCode::OK);
        let card = &body["cards"][0];
        assert_eq!(card["piece_id"], "02-istoriya/god-bez-leta");
        assert_eq!(card["title"], "Год без лета");
        assert_eq!(card["one_liner"], "Строка.");
        assert_eq!(card["step"], 1, "the first return is step 1");
        assert!(card.get("paragraphs").is_none(), "a card carried the text of the piece");
    }

    #[tokio::test]
    async fn answering_a_card_moves_it_along_to_its_next_day() {
        let (web, content) = (web_root(), content_root());
        let pool = pool().await;
        let app = app(&web, &content, pool.clone());

        post(app.clone(), "/api/progress/02-istoriya/god-bez-leta", r#"{"read":true}"#).await;
        sqlx::query("UPDATE reviews SET due_on = date('now')").execute(&pool).await.unwrap();

        let (status, _) = post(app.clone(), "/api/reviews/02-istoriya/god-bez-leta", r#"{"again":false}"#).await;
        assert_eq!(status, StatusCode::NO_CONTENT);

        // Still in the schedule, a week on: the card leaves today by its day
        // moving, which is what lets a phone away from home tell the two apart.
        let (_, body) = get_json(app, "/api/reviews").await;
        let week: String = sqlx::query_scalar("SELECT date('now', '+7 days')").fetch_one(&pool).await.unwrap();
        assert_eq!(body["cards"][0]["due_on"], week.as_str(), "an answered card did not move to its next return");
        assert_eq!(body["cards"][0]["step"], 2);

        let (done, due): (i64, Option<String>) = sqlx::query_as("SELECT done, due_on FROM reviews").fetch_one(&pool).await.unwrap();
        assert_eq!(done, 1);
        assert!(due.is_some(), "the piece has another return to come");
    }

    #[tokio::test]
    async fn the_schedule_carries_every_card_still_to_come_and_none_that_is_finished() {
        // The phone holds this answer for the road and works out "today" by
        // its own calendar, so a card due next week has to be in it - and a
        // schedule carried through to its end has no day left to be due on.
        let (web, content) = (web_root(), content_root());
        let pool = pool().await;
        let app = app(&web, &content, pool.clone());

        post(app.clone(), "/api/progress/02-istoriya/god-bez-leta", r#"{"read":true}"#).await;
        sqlx::query("UPDATE reviews SET due_on = date('now', '+30 days')").execute(&pool).await.unwrap();
        let (_, body) = get_json(app.clone(), "/api/reviews").await;
        assert_eq!(body["cards"].as_array().unwrap().len(), 1, "a card a month away left the schedule");

        sqlx::query("UPDATE reviews SET done = 3, due_on = NULL").execute(&pool).await.unwrap();
        let (_, body) = get_json(app, "/api/reviews").await;
        assert_eq!(body["cards"].as_array().unwrap().len(), 0, "a finished schedule was offered as a card");
    }

    #[tokio::test]
    async fn answering_for_a_piece_with_no_schedule_is_not_a_silent_success() {
        // The app can hold a stale card - the piece was marked unread on
        // another device - and a 204 would let it believe it answered.
        let (web, content) = (web_root(), content_root());
        let (status, body) = post(app(&web, &content, pool().await), "/api/reviews/02-istoriya/god-bez-leta", r#"{"again":false}"#).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["error"], "no such review");
    }

    /// A plan of topics published beside the library, the way the author
    /// publishes one.
    fn write_plan(root: &Path) {
        std::fs::write(
            root.join(crate::topics::FILE),
            "# План новелл

## 01 — Парадоксы и эффекты

- [ ] Парадокс лжеца
- [ ] Буриданов осёл
",
        )
        .unwrap();
    }

    #[tokio::test]
    async fn a_stand_without_a_plan_offers_nothing_to_ask_for() {
        // Publishing the plan is optional; a stand without one still serves
        // the library, and the topics endpoint says so rather than failing.
        let (web, content) = (web_root(), content_root());
        let (status, body) = get_json(app(&web, &content, pool().await), "/api/topics").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["shelves"].as_array().unwrap().len(), 0);
    }

    #[tokio::test]
    async fn a_published_plan_is_offered_as_shelves_of_topics() {
        let (web, content) = (web_root(), content_root());
        write_plan(content.path());
        let (status, body) = get_json(app(&web, &content, pool().await), "/api/topics").await;

        assert_eq!(status, StatusCode::OK);
        let shelves = body["shelves"].as_array().unwrap();
        assert_eq!(shelves.len(), 1);
        assert_eq!(shelves[0]["title"], "01 — Парадоксы и эффекты");
        assert_eq!(shelves[0]["topics"].as_array().unwrap().len(), 2);
        assert_eq!(shelves[0]["topics"][0]["title"], "Парадокс лжеца");
    }

    #[tokio::test]
    async fn a_topic_is_asked_for_and_the_request_reaches_the_export() {
        let (web, content) = (web_root(), content_root());
        write_plan(content.path());
        let app = app(&web, &content, pool().await);

        let (_, plan) = get_json(app.clone(), "/api/topics").await;
        let id = plan["shelves"][0]["topics"][0]["id"].as_str().expect("a topic id").to_string();

        let (status, _) = post(app.clone(), &format!("/api/requests/{id}"), "{}").await;
        assert_eq!(status, StatusCode::NO_CONTENT);

        let (_, asked) = get_json(app.clone(), "/api/requests").await;
        assert_eq!(asked.as_array().unwrap().len(), 1);
        assert_eq!(asked[0]["title"], "Парадокс лжеца", "the request did not keep the words it was made with");

        // The author reads this from the vault, so it has to be in the export.
        let (_, body) = get_json(app, "/api/export").await;
        assert_eq!(body["requests"][0]["topic_id"], id.as_str());
    }

    #[tokio::test]
    async fn a_heard_request_says_so_in_the_list_and_the_export() {
        let (web, content) = (web_root(), content_root());
        write_plan(content.path());
        let app = app(&web, &content, pool().await);

        let (_, plan) = get_json(app.clone(), "/api/topics").await;
        let id = plan["shelves"][0]["topics"][0]["id"].as_str().expect("a topic id").to_string();
        post(app.clone(), &format!("/api/requests/{id}"), "{}").await;

        let (_, asked) = get_json(app.clone(), "/api/requests").await;
        assert!(asked[0]["heard_at"].is_null(), "a request nobody delivered came out heard");

        let (status, _) = post(app.clone(), &format!("/api/requests/{id}/heard"), "{}").await;
        assert_eq!(status, StatusCode::NO_CONTENT);

        // The reader's list says it reached the author, and the export says
        // so to the next delivery, which then passes over it.
        let (_, asked) = get_json(app.clone(), "/api/requests").await;
        assert!(asked[0]["heard_at"].is_string(), "the reader's list did not show the hearing");
        let (_, body) = get_json(app.clone(), "/api/export").await;
        assert!(body["requests"][0]["heard_at"].is_string(), "the export did not carry the hearing");

        // Hearing what nobody asked for is not a success.
        let (status, body) = post(app, "/api/requests/01-paradoksy-i-effekty/nothing-like-this/heard", "{}").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["error"], "no such request");
    }

    #[tokio::test]
    async fn asking_for_something_the_plan_does_not_offer_is_refused() {
        // A request for a topic nobody published would leave a row the author
        // cannot act on - and would look, in the export, exactly like one they
        // could.
        let (web, content) = (web_root(), content_root());
        write_plan(content.path());
        let (status, body) = post(
            app(&web, &content, pool().await),
            "/api/requests/01-paradoksy-i-effekty/nothing-like-this",
            "{}",
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["error"], "no such topic");
    }

    #[tokio::test]
    async fn a_request_is_withdrawn_and_saying_so_twice_is_not_a_success() {
        let (web, content) = (web_root(), content_root());
        write_plan(content.path());
        let app = app(&web, &content, pool().await);

        let (_, plan) = get_json(app.clone(), "/api/topics").await;
        let id = plan["shelves"][0]["topics"][0]["id"].as_str().unwrap().to_string();
        post(app.clone(), &format!("/api/requests/{id}"), "{}").await;

        let response = app
            .clone()
            .oneshot(Request::delete(format!("/api/requests/{id}")).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);

        // Again: there is nothing left to withdraw, and saying so lets an app
        // with a stale list find out.
        let response = app
            .oneshot(Request::delete(format!("/api/requests/{id}")).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn republishing_the_plan_brings_new_topics() {
        // The plan is published with the library and re-read with it: an
        // author who adds topics and republishes expects both to arrive.
        let (web, content) = (web_root(), content_root());
        let app = app(&web, &content, pool().await);

        let (_, before) = get_json(app.clone(), "/api/topics").await;
        assert_eq!(before["shelves"].as_array().unwrap().len(), 0);

        write_plan(content.path());
        let response = app.clone().oneshot(Request::post("/api/reindex").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let (_, after) = get_json(app, "/api/topics").await;
        assert_eq!(after["shelves"].as_array().unwrap().len(), 1, "a republished plan did not reach the stand");
    }

    #[tokio::test]
    async fn the_export_carries_everything_the_reader_left() {
        // One document, because a script writes it back into markdown files
        // and a snapshot taken in one request is what makes that safe.
        let (web, content) = (web_root(), content_root());
        let app = app(&web, &content, pool().await);

        post(app.clone(), "/api/progress/02-istoriya/god-bez-leta", r#"{"read":true}"#).await;
        post(app.clone(), "/api/notes/02-istoriya/god-bez-leta", r#"{"body":"a note"}"#).await;
        post(
            app.clone(),
            "/api/quotes",
            r#"{"client_id":"a-line-kept","piece_id":"02-istoriya/god-bez-leta","paragraph":0,"text":"a line","comment":"why"}"#,
        )
        .await;

        let (status, body) = get_json(app, "/api/export").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(body["reading"][0]["status"], "read");
        assert_eq!(body["notes"][0]["body"], "a note");
        assert_eq!(body["quotes"][0]["text"], "a line");
        // Finishing wrote the reading state without an opening: the log
        // holds only what was reported as opened, and nothing was.
        assert_eq!(body["openings"].as_array().map(Vec::len), Some(0), "{}", body["openings"]);
        // The field a vault-merge script keys "as of" on: an empty string
        // would pass a naive check while meaning nothing.
        let stamp = body["exported_at"].as_str().expect("the export is timestamped");
        assert!(stamp.ends_with('Z') && stamp.len() >= 20, "not a usable timestamp: {stamp:?}");
    }

    #[tokio::test]
    async fn an_opening_reaches_the_journal_and_the_export_with_the_devices_clock() {
        let (web, content) = (web_root(), content_root());
        let app = app(&web, &content, pool().await);

        // The empty report is what the app sends on opening a piece; the
        // stamp is the phone's, hours before the stand heard about it.
        post(
            app.clone(),
            "/api/progress/02-istoriya/god-bez-leta",
            r#"{"marked_at":"2026-05-03T07:15:00.000Z"}"#,
        )
        .await;

        let (status, body) = get_json(app.clone(), "/api/journal").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["history"][0]["day"], "2026-05-03", "{body}");
        assert_eq!(body["history"][0]["title"], "Год без лета", "the journal reads as titles");
        assert_eq!(body["history"][0]["times"], 1);
        assert_eq!(body["months"].as_array().map(Vec::len), Some(0), "an opening is not a finished piece");

        // Ten hours east, the same opening was in the evening of the same
        // day; ten hours west, it was the evening before.
        let (_, east) = get_json(app.clone(), "/api/journal?offset=600").await;
        assert_eq!(east["history"][0]["day"], "2026-05-03");
        let (_, west) = get_json(app.clone(), "/api/journal?offset=-600").await;
        assert_eq!(west["history"][0]["day"], "2026-05-02", "the day did not follow the device's clock");
        let (status, _) = get_json(app.clone(), "/api/journal?offset=100000").await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "an offset off the calendar was accepted");

        let (_, export) = get_json(app.clone(), "/api/export").await;
        assert_eq!(export["openings"][0]["opened_at"], "2026-05-03T07:15:00.000Z", "{}", export["openings"]);

        // An incremental export after the opening does not carry it.
        let (_, later) = get_json(app, "/api/export?since=2026-05-04T00:00:00.000Z").await;
        assert_eq!(later["openings"].as_array().map(Vec::len), Some(0), "{}", later["openings"]);
    }

    #[tokio::test]
    async fn a_finished_piece_lands_in_the_journals_month() {
        let (web, content) = (web_root(), content_root());
        let app = app(&web, &content, pool().await);
        post(app.clone(), "/api/progress/02-istoriya/god-bez-leta", r#"{"read":true}"#).await;

        let (_, body) = get_json(app, "/api/journal").await;
        assert_eq!(body["months"].as_array().map(Vec::len), Some(1), "{body}");
        assert_eq!(body["months"][0]["read"], 1);
        assert_eq!(body["months"][0]["words"], 3, "the words did not come from the library");
        assert_eq!(body["scheduled"], 1, "finishing did not put the piece in the schedule");
    }

    #[tokio::test]
    async fn a_piece_is_reacted_to_and_the_reaction_reaches_the_export() {
        let (web, content) = (web_root(), content_root());
        let app = app(&web, &content, pool().await);

        let (status, _) = post(app.clone(), "/api/reactions/02-istoriya/god-bez-leta", r#"{"kind":"struck"}"#).await;
        assert_eq!(status, StatusCode::NO_CONTENT);

        let (_, felt) = get_json(app.clone(), "/api/reactions").await;
        assert_eq!(felt[0]["kind"], "struck");

        // The author reads this from the vault, so it has to be in the export.
        let (_, body) = get_json(app, "/api/export").await;
        assert_eq!(body["reactions"][0]["piece_id"], "02-istoriya/god-bez-leta");
    }

    #[tokio::test]
    async fn a_reaction_to_a_piece_that_is_not_there_is_refused() {
        // A reaction the library cannot place would sit in the export looking
        // exactly like one the author could act on.
        let (web, content) = (web_root(), content_root());
        let app = app(&web, &content, pool().await);

        let (status, body) = post(app, "/api/reactions/02-istoriya/nothing-like-this", r#"{"kind":"good"}"#).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["error"], "no such piece");
    }

    #[tokio::test]
    async fn a_time_that_is_not_a_moment_is_refused_before_it_is_stored() {
        // A moment goes into the date functions, which answer text they cannot
        // read with NULL - and a NULL due date reads as a finished schedule.
        let (web, content) = (web_root(), content_root());
        let app = app(&web, &content, pool().await);
        let piece = "/api/reactions/02-istoriya/god-bez-leta";

        let (status, _) = post(app.clone(), piece, r#"{"kind":"good","felt_at":"yesterday"}"#).await;
        assert!(status.is_client_error(), "a time that is not a moment was taken: {status}");
        let (_, body) = get_json(app.clone(), "/api/reactions").await;
        assert_eq!(body, json!([]), "the refused reaction was stored anyway");

        let (status, _) = post(app, piece, r#"{"kind":"good","felt_at":"2026-09-07T07:15:00.000Z"}"#).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }

    #[tokio::test]
    async fn a_kind_no_screen_can_draw_is_a_client_error() {
        let (web, content) = (web_root(), content_root());
        let app = app(&web, &content, pool().await);

        let (status, _) = post(app, "/api/reactions/02-istoriya/god-bez-leta", r#"{"kind":"meh"}"#).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "an unknown kind read as a server failure");
    }

    #[tokio::test]
    async fn a_typo_is_reported_with_its_words_and_reaches_the_export() {
        let (web, content) = (web_root(), content_root());
        let app = app(&web, &content, pool().await);

        let (status, reported) = post(
            app.clone(),
            "/api/typos",
            r#"{"client_id":"spotted-1","piece_id":"02-istoriya/god-bez-leta","paragraph":2,"quoted":"вулкан Томбора"}"#,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(reported["quoted"], "вулкан Томбора");

        // The words are the whole report: a paragraph number alone points at
        // text that may have moved by the time the author reads it.
        let (_, body) = get_json(app.clone(), "/api/export").await;
        assert_eq!(body["typos"][0]["quoted"], "вулкан Томбора");

        let response = app.oneshot(Request::delete("/api/typos/spotted-1").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
    }

    #[tokio::test]
    async fn a_typo_says_which_paragraph_holds_its_words_as_written() {
        let web = web_root();
        let content = tempfile::tempdir().unwrap();
        write_piece(
            content.path(),
            "02 — История",
            "Год без лета",
            "Июнь 1816 года.\n\nВ апреле 1815-го взорвался **вулкан Тамбора**, и небо потемнело.",
        );
        let app = app(&web, &content, pool().await);

        // Selected on the screen, where the bold word has no asterisks.
        post(
            app.clone(),
            "/api/typos",
            r#"{"client_id":"spotted-1","piece_id":"02-istoriya/god-bez-leta","paragraph":1,"quoted":"1815-го взорвался вулкан"}"#,
        )
        .await;
        post(
            app.clone(),
            "/api/typos",
            r#"{"client_id":"spotted-2","piece_id":"02-istoriya/god-bez-leta","paragraph":0,"quoted":"Июль 1816"}"#,
        )
        .await;

        let (status, body) = get_json(app, "/api/typos").await;
        assert_eq!(status, StatusCode::OK);
        let by_id = |id: &str| body.as_array().unwrap().iter().find(|typo| typo["id"] == id).unwrap().clone();
        let found = by_id("spotted-1");
        assert_eq!(found["quoted"], "1815-го взорвался вулкан");
        assert_eq!(found["found"][0]["paragraph"], 1);
        assert_eq!(
            found["found"][0]["source"], "В апреле 1815-го взорвался **вулкан Тамбора**, и небо потемнело.",
            "the paragraph came back without the markers the author has to find"
        );
        assert_eq!(by_id("spotted-2")["found"], json!([]), "words that are not in the text were found");
    }

    #[tokio::test]
    async fn a_typo_with_no_words_is_a_client_error() {
        let (web, content) = (web_root(), content_root());
        let app = app(&web, &content, pool().await);

        let (status, _) = post(
            app,
            "/api/typos",
            r#"{"client_id":"spotted-1","piece_id":"02-istoriya/god-bez-leta","paragraph":2,"quoted":"  "}"#,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn the_report_counts_the_library_and_names_titles() {
        let (web, content) = (web_root(), content_root());
        let app = app(&web, &content, pool().await);

        post(app.clone(), "/api/progress/02-istoriya/god-bez-leta", r#"{"read":true}"#).await;
        post(app.clone(), "/api/reactions/02-istoriya/god-bez-leta", r#"{"kind":"good"}"#).await;

        let (status, body) = get_json(app, "/api/report").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["read"], 1);
        assert_eq!(body["good"], 1);
        // Nothing has been put down for a day, so the list the report exists
        // for is empty rather than absent.
        assert!(body["abandoned"].is_array(), "the report had no list of what was put down");
    }

    /// Sends a `DELETE` with a JSON body and returns the status.
    ///
    /// Mirrors `post` above: most of these endpoints ignore the body, but the
    /// gate has to refuse before that is ever noticed.
    async fn delete_json(app: Router, uri: &str, body: &str) -> (StatusCode, serde_json::Value) {
        let response = app
            .oneshot(
                Request::delete(uri)
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
    }

    #[tokio::test]
    async fn a_search_looks_through_what_was_read_and_what_was_written() {
        let (web, content) = (web_root(), content_root());
        std::fs::write(content.path().join("topics.md"), "## 08 - Physics\n- [ ] Июнь на Марсе\n").unwrap();
        let library = Library::load(content.path()).unwrap();
        let app = router(pool().await, web.path(), library, content.path().to_path_buf(), None);
        let (status, _) = post(app.clone(), "/api/notes/02-istoriya/god-bez-leta", r#"{"body": "О каком июне речь?"}"#).await;
        assert!(status.is_success(), "{status}");

        // "июнь", as a browser sends it.
        let asked = "/api/search?q=%D0%B8%D1%8E%D0%BD%D1%8C";
        let (status, answer) = get_json(app.clone(), asked).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(answer["found"], json!({"pieces": 1, "yours": 1, "topics": 1}), "{answer}");
        assert_eq!(answer["searched"], json!({"pieces": 1, "notes": 1, "quotes": 0}));
        assert_eq!(answer["pieces"][0]["id"], "02-istoriya/god-bez-leta");
        assert_eq!(answer["pieces"][0]["paragraph"], 0);
        assert_eq!(answer["pieces"][0]["excerpt"], json!([{"text": "Июнь", "hit": true}, {"text": " 1816 года."}]));
        assert_eq!(answer["yours"][0]["kind"], "note");
        assert_eq!(answer["topics"][0]["title"][0], json!({"text": "Июнь", "hit": true}));

        // What a publication brings is found from the moment it is served.
        write_piece(content.path(), "02 — История", "Тихая гавань", "В июне сюда не заходят.");
        post(app.clone(), "/api/reindex", "").await;
        let (_, answer) = get_json(app.clone(), asked).await;
        assert_eq!(answer["found"]["pieces"], 2);

        // Nothing asked for is not an error: the field on the screen is empty
        // more often than not.
        let (status, answer) = get_json(app, "/api/search").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(answer["words"], json!([]));
    }

    #[tokio::test]
    async fn a_locked_stand_keeps_the_marks_to_itself() {
        // Notes and quotes are the reader's own words about what they read;
        // if the text is behind the password, these are too. This list
        // mirrors every `.route(` in `router_with` whose handler takes a
        // `Reader`: a route missing here would be a gap the gate does not
        // actually cover.
        let (web, content) = (web_root(), content_root());
        let library = Library::load(content.path()).unwrap();
        let hash = crate::auth::hash("a good passphrase").unwrap();
        let app = router(pool().await, web.path(), library, content.path().to_path_buf(), Some(hash));

        // Every GET behind the gate.
        for path in [
            "/api/library",
            "/api/sections",
            "/api/sections/02-istoriya",
            "/api/pieces/02-istoriya/god-bez-leta",
            "/api/progress",
            "/api/next?after=x",
            "/api/search?q=x",
            "/api/notes",
            "/api/quotes",
            "/api/topics",
            "/api/requests",
            "/api/bookmarks",
            "/api/reactions",
            "/api/typos",
            "/api/report",
            "/api/journal",
            "/api/reviews",
            "/api/export",
            "/api/sessions",
        ] {
            let (status, _) = get_json(app.clone(), path).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{path} was readable without signing in");
        }

        // Every write behind the gate, each with an empty JSON body: the gate
        // runs before the body is ever looked at, so `{}` must still get 401
        // rather than a 400 or 422 about a missing field.
        for (method, path) in [
            ("POST", "/api/progress/02-istoriya/god-bez-leta"),
            ("POST", "/api/notes/02-istoriya/god-bez-leta"),
            ("POST", "/api/quotes"),
            ("POST", "/api/quotes/some-id"),
            ("DELETE", "/api/quotes/some-id"),
            ("POST", "/api/requests/01-shelf/topic"),
            ("DELETE", "/api/requests/01-shelf/topic"),
            ("POST", "/api/requests/01-shelf/topic/heard"),
            ("POST", "/api/bookmarks/02-istoriya/god-bez-leta"),
            ("DELETE", "/api/bookmarks/02-istoriya/god-bez-leta"),
            ("POST", "/api/reactions/02-istoriya/god-bez-leta"),
            ("DELETE", "/api/reactions/02-istoriya/god-bez-leta"),
            ("POST", "/api/typos"),
            ("DELETE", "/api/typos/some-id"),
            ("POST", "/api/reviews/02-istoriya/god-bez-leta"),
            ("DELETE", "/api/sessions"),
        ] {
            let (status, _) = match method {
                "POST" => post(app.clone(), path, "{}").await,
                "DELETE" => delete_json(app.clone(), path, "{}").await,
                _ => unreachable!(),
            };
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path} was writable without signing in");
        }
    }

    #[tokio::test]
    async fn the_stand_lists_the_devices_signed_in_to_it() {
        let (web, content) = (web_root(), content_root());
        let library = Library::load(content.path()).unwrap();
        let hash = crate::auth::hash("a good passphrase").unwrap();
        let app = router(pool().await, web.path(), library, content.path().to_path_buf(), Some(hash));

        // Two devices sign in, each saying what it is.
        let sign_in = |agent: &'static str| {
            let app = app.clone();
            async move {
                let response = app
                    .oneshot(
                        Request::post("/api/session")
                            .header("content-type", "application/json")
                            .header("user-agent", agent)
                            .body(Body::from(r#"{"password":"a good passphrase"}"#))
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(response.status(), StatusCode::OK);
                response
                    .headers()
                    .get(axum::http::header::SET_COOKIE)
                    .expect("signing in should set a cookie")
                    .to_str()
                    .unwrap()
                    .split(';')
                    .next()
                    .unwrap()
                    .to_string()
            }
        };

        let phone = sign_in("Mozilla/5.0 (Linux; Android 14; SM-G991B) AppleWebKit/537.36 Chrome/120 Mobile Safari/537.36").await;
        let _laptop = sign_in("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/120 Safari/537.36").await;

        // The phone asks, and sees itself marked.
        let response = app
            .clone()
            .oneshot(Request::get("/api/sessions").header("cookie", &phone).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body: serde_json::Value = serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
        let devices = body["devices"].as_array().expect("a list of devices");
        assert_eq!(devices.len(), 2, "{body}");

        let here = devices.iter().find(|row| row["current"] == true).expect("the asking device should be marked");
        assert_eq!(here["device"], "Android phone", "{body}");
        assert_eq!(
            devices.iter().filter(|row| row["current"] == true).count(),
            1,
            "more than one device claimed to be the one asking"
        );
        assert!(
            devices.iter().any(|row| row["device"] == "Windows desktop"),
            "the other device is missing: {body}"
        );
    }

    #[tokio::test]
    async fn signing_out_everywhere_locks_every_device_out_including_this_one() {
        // The case this exists for is a phone left on a train. A version that
        // spared "this one" would spare exactly the session that has to die
        // when the reader is signing out from somebody else's machine.
        let (web, content) = (web_root(), content_root());
        let library = Library::load(content.path()).unwrap();
        let hash = crate::auth::hash("a good passphrase").unwrap();
        let app = router(pool().await, web.path(), library, content.path().to_path_buf(), Some(hash));

        let mut cookies = Vec::new();
        for agent in ["curl/8.4.0", "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) Safari/604.1"] {
            let response = app
                .clone()
                .oneshot(
                    Request::post("/api/session")
                        .header("content-type", "application/json")
                        .header("user-agent", agent)
                        .body(Body::from(r#"{"password":"a good passphrase"}"#))
                        .unwrap(),
                )
                .await
                .unwrap();
            let cookie = response.headers().get(axum::http::header::SET_COOKIE).unwrap().to_str().unwrap();
            cookies.push(cookie.split(';').next().unwrap().to_string());
        }

        // Both are live before.
        for cookie in &cookies {
            let response = app
                .clone()
                .oneshot(Request::get("/api/progress").header("cookie", cookie).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
        }

        let response = app
            .clone()
            .oneshot(Request::delete("/api/sessions").header("cookie", &cookies[0]).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        // The cookie is cleared in the same answer, so the app holding it does
        // not go on believing it is signed in.
        let cleared = response.headers().get(axum::http::header::SET_COOKIE).expect("the cookie should be cleared");
        assert!(cleared.to_str().unwrap().contains("Max-Age=0"));
        let body: serde_json::Value = serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(body["ended"], 2, "{body}");

        // Neither is live after - including the one that asked.
        for cookie in &cookies {
            let response = app
                .clone()
                .oneshot(Request::get("/api/progress").header("cookie", cookie).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "a device was left signed in");
        }
    }

    #[tokio::test]
    async fn an_open_stand_has_no_devices_to_list() {
        // No password means nothing to sign in to, so the list is empty
        // rather than a special case saying so.
        let (web, content) = (web_root(), content_root());
        let library = Library::load(content.path()).unwrap();
        let app = router(pool().await, web.path(), library, content.path().to_path_buf(), None);

        let (status, body) = get_json(app, "/api/sessions").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["devices"].as_array().expect("a list").len(), 0);
    }

    #[tokio::test]
    async fn an_existing_file_is_served_as_it_is() {
        let (web, content) = (web_root(), content_root());
        let response = app(&web, &content, pool().await)
            .oneshot(Request::get("/assets/app.js").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&body[..], b"console.log('rhapsod')", "the file came back altered");
    }

    #[tokio::test]
    async fn an_unknown_path_falls_back_to_the_spa() {
        // A deep link into a novella is a client route, not a file: it has to
        // load the app, and with a 200 rather than the 404 the miss produced.
        let (web, content) = (web_root(), content_root());
        let response = app(&web, &content, pool().await)
            .oneshot(Request::get("/read/some-novella").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert!(body.starts_with(b"<!doctype"), "a client route did not get the SPA");
    }

    async fn get_raw(app: Router, request: Request<Body>) -> Response {
        app.oneshot(request).await.unwrap()
    }

    fn cache_control(response: &Response) -> &str {
        response.headers().get(header::CACHE_CONTROL).map_or("", |value| value.to_str().unwrap())
    }

    #[tokio::test]
    async fn the_builds_own_files_are_kept_for_a_year() {
        // Their names are their contents, so a phone that asks for them again
        // asks the Pi for bytes it already holds.
        let (web, content) = (web_root(), content_root());
        let response = get_raw(app(&web, &content, pool().await), Request::get("/assets/app.js").body(Body::empty()).unwrap()).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(cache_control(&response), "public, max-age=31536000, immutable");
    }

    #[tokio::test]
    async fn a_confirmed_copy_of_a_build_file_keeps_its_year() {
        // A 304's headers replace those of the copy it confirms: telling it
        // anything else would turn a year into "ask every time".
        let (web, content) = (web_root(), content_root());
        let app = app(&web, &content, pool().await);
        let first = get_raw(app.clone(), Request::get("/assets/app.js").body(Body::empty()).unwrap()).await;
        let modified = first.headers().get(header::LAST_MODIFIED).expect("the file says when it changed").clone();

        let again = Request::get("/assets/app.js")
            .header(header::IF_MODIFIED_SINCE, modified)
            .body(Body::empty())
            .unwrap();
        let response = get_raw(app, again).await;
        assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(cache_control(&response), "public, max-age=31536000, immutable");
    }

    #[tokio::test]
    async fn what_keeps_its_name_across_builds_is_asked_about_every_time() {
        // The entry names the scripts of its build. Kept on a guess past a
        // deploy, it names scripts the stand no longer has.
        let (web, content) = (web_root(), content_root());
        let app = app(&web, &content, pool().await);
        for path in ["/", "/index.html", "/read/some-novella", "/sw.js", "/manifest.webmanifest"] {
            let response = get_raw(app.clone(), Request::get(path).body(Body::empty()).unwrap()).await;
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            assert_eq!(cache_control(&response), "no-cache", "{path}");
        }
    }

    #[tokio::test]
    async fn a_build_file_that_is_gone_is_not_the_app() {
        // A script from the build before the last one is a miss, not a client
        // route: the app in its place would be a document handed to a script
        // tag, and one marked to be kept for a year.
        let (web, content) = (web_root(), content_root());
        let response = get_raw(
            app(&web, &content, pool().await),
            Request::get("/assets/index-old.js").body(Body::empty()).unwrap(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert_eq!(cache_control(&response), "no-cache");
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert!(!body.starts_with(b"<!doctype"), "a missing script was answered with the app");
    }

    #[tokio::test]
    async fn an_unknown_api_path_never_gets_the_spa() {
        // A misspelled endpoint has to look like a mistake. Serving the app
        // here would tell a client that a wrong URL worked.
        let (web, content) = (web_root(), content_root());
        let (status, body) = get_json(app(&web, &content, pool().await), "/api/no-such-endpoint").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["error"], "no such endpoint");
    }

    #[tokio::test]
    async fn an_unbuilt_spa_says_so() {
        // The directory exists but holds no build: the answer names the fix
        // instead of a blank page or a stack trace.
        let dir = tempfile::tempdir().unwrap();
        let content = content_root();
        let library = Library::load(content.path()).unwrap();
        let response = router(pool().await, dir.path(), library, content.path().to_path_buf(), None)
            .oneshot(Request::get("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);

        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert!(
            String::from_utf8_lossy(&body).contains("pnpm build"),
            "the message should say how to build the app"
        );
    }
}
