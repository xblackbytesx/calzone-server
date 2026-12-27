//! CalZone server library: the router and stores, split from `main` so
//! integration tests drive the real app.

pub mod audit;
pub mod cli;
pub mod client;
pub mod config;
pub mod dav;
pub mod domain;
pub mod export;
pub mod feeds;
pub mod import;
pub mod push;
pub mod sync;
pub mod throttle;
pub mod web;
pub mod webpush;

use std::sync::Arc;

use axum::Router;
use axum::extract::{MatchedPath, Request, State};
use axum::http::StatusCode;
use axum::routing::get;
use sqlx::PgPool;
use tower_http::catch_panic::CatchPanicLayer;
use tower_http::compression::CompressionLayer;
use tower_http::trace::TraceLayer;

/// The crypto behind every outgoing TLS connection, installed once, before
/// any client exists: reqwest is built without one. ring, not aws-lc (cmake
/// in every build image). Deprecated upstream for its lack of post-quantum
/// key exchange only (decision 61).
pub fn install_tls() {
    #[allow(deprecated)]
    let ring = rustls::crypto::ring::default_provider();
    let _ = ring.install_default();
}

pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    /// `CALZONE_DAV`: whether the CalDAV/CardDAV door is mounted.
    pub dav: bool,
    /// `Secure` flag on the web session cookie (and https in links).
    pub cookie_secure: bool,
    /// `CALZONE_PUBLIC_URL`.
    pub public_url: Option<String>,
    /// `CALZONE_BEHIND_PROXY`: trust the right-most `X-Forwarded-For` entry.
    pub behind_proxy: bool,
    /// Login failures per client address and per account (DAV and web).
    pub throttle: Arc<throttle::Throttle>,
    /// `CALZONE_SECRET_KEY`: two-factor secrets at rest. None only in tests
    /// and CLI runs; `serve` refuses to start without it.
    pub secret_key: Option<domain::two_factor::SecretKey>,
    /// `CALZONE_TWO_FACTOR`.
    pub two_factor: config::TwoFactorPolicy,
    /// `CALZONE_DEFAULT_TIMEZONE`.
    pub default_timezone: chrono_tz::Tz,
    /// `CALZONE_FEEDS_ALLOW_PRIVATE`.
    pub feeds_allow_private: bool,
    /// `CALZONE_PUSH_HOSTS` and the client that sends pushes (decision 16).
    pub push: Arc<push::Settings>,
}

impl AppState {
    pub fn new(pool: PgPool) -> Self {
        Self {
            pool,
            dav: true,
            cookie_secure: true,
            public_url: None,
            behind_proxy: false,
            throttle: Arc::default(),
            secret_key: None,
            two_factor: config::TwoFactorPolicy::Admins,
            default_timezone: chrono_tz::UTC,
            feeds_allow_private: false,
            push: Arc::new(push::Settings::off()),
        }
    }
}

pub fn router(state: AppState) -> Router {
    // The sync API is mounted whatever CALZONE_DAV says (decision 3).
    let mut app = Router::new().route("/healthz", get(healthz)).merge(web::routes(&state)).merge(sync::routes());
    if state.dav {
        app = app.merge(dav::routes());
    }
    app.layer(CatchPanicLayer::new())
        .layer(CompressionLayer::new())
        .layer(TraceLayer::new_for_http().make_span_with(request_span))
        .with_state(state)
}

/// Run one piece of background work in a task of its own, so a panic ends
/// that piece and not the loop around it. `None`: it panicked.
pub(crate) async fn guarded<T: Send + 'static>(work: impl Future<Output = T> + Send + 'static) -> Option<T> {
    tokio::spawn(work).await.ok()
}

/// What a request is called in the log: its route, never its address. Feed
/// links and phone sign-in codes are in the address, and the default span
/// would write them out at `RUST_LOG=debug`.
fn request_span(req: &Request) -> tracing::Span {
    let route = req.extensions().get::<MatchedPath>().map_or("", MatchedPath::as_str);
    tracing::debug_span!("request", method = %req.method(), route)
}

/// `ok` when the database answers; `503` otherwise, so the container
/// healthcheck and Traefik see a real outage. The error itself goes to the
/// log, never to the client.
async fn healthz(State(st): State<AppState>) -> Result<&'static str, StatusCode> {
    match sqlx::query("SELECT 1").execute(&st.pool).await {
        Ok(_) => Ok("ok"),
        Err(e) => {
            tracing::warn!(error = %e, "healthz: database unreachable");
            Err(StatusCode::SERVICE_UNAVAILABLE)
        }
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn a_panic_ends_only_its_own_work() {
        assert_eq!(super::guarded(async { 1 }).await, Some(1));
        assert_eq!(super::guarded(async { panic!("expected in this test") }).await, None::<()>);
    }
}
