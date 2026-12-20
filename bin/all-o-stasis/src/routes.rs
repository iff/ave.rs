use axum::{
    Router,
    extract::{Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use tower_http::cors::CorsLayer;

use crate::{AppError, AppState, passport};

mod api;
mod collection;
mod stats;

pub use api::PatchObjectResponse;

mod built_info {
    include!(concat!(env!("OUT_DIR"), "/built.rs"));
}

async fn revision(
    State(_state): State<AppState>,
) -> Result<&'static str, AppError> {
    Ok(option_env!("GIT_HASH")
        .or(built_info::GIT_COMMIT_HASH)
        .unwrap_or("no git revision found"))
}

async fn healthz(
    State(state): State<AppState>,
) -> Result<&'static str, AppError> {
    let _db_is_alive = state
        .db
        .fluent()
        .list()
        .collections()
        .stream_all_with_errors()
        .await?;

    Ok("alive and kickin")
}

/// Separate Sentry requests made by the frontend from direct API calls and
/// annotate as Sentry tag.
async fn tag_client(request: Request, next: Next) -> Response {
    let headers = request.headers();
    let client = if headers.contains_key("sentry-trace") {
        // all-o-stasis-oxy
        "frontend"
    } else if headers.contains_key(header::ORIGIN) {
        // websocket upgrade or other site
        "browser"
    } else {
        // api direct
        "direct"
    };
    sentry::configure_scope(|scope| scope.set_tag("client", client));
    next.run(request).await
}

async fn require_user_agent(request: Request, next: Next) -> Response {
    let has_user_agent = request
        .headers()
        .get(header::USER_AGENT)
        .is_some_and(|value| !value.is_empty());
    if !has_user_agent {
        return (StatusCode::BAD_REQUEST, "missing user agent").into_response();
    }
    next.run(request).await
}

pub fn app(state: AppState) -> Router {
    // TODO simplify gym capture?
    // TODO allow any? see examples here: https://docs.rs/tower-http/latest/tower_http/cors/struct.CorsLayer.html#method.allow_origin
    let cors = CorsLayer::very_permissive();
    // let cors = CorsLayer::new().allow_origin(Any)..allow_credentials(true);

    Router::new()
        .route("/revision", get(revision))
        .route("/healthz", get(healthz))
        // app routes
        .merge(collection::routes())
        .merge(stats::routes())
        .merge(api::routes())
        .merge(passport::routes())
        //
        .with_state(state)
        .layer(middleware::from_fn(require_user_agent))
        .layer(middleware::from_fn(tag_client))
        .layer(cors)
        // lets try to batch by route (grouping by endpoint)
        // TODO maybe per gym/object id
        .layer(
            sentry::integrations::tower::SentryHttpLayer::new()
                .enable_transaction(),
        )
        // must be last
        .layer(sentry::integrations::tower::NewSentryLayer::new_from_top())
}
