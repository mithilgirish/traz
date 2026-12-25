use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
    routing::{delete, get, post},
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::sync::Arc;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::trace::TraceLayer;
use traz_core::Event;
use traz_db::{Db, SearchFilters};

/// Maximum request body size: 10 MB.
const MAX_BODY_SIZE: usize = 10 * 1024 * 1024;

#[derive(Clone)]
struct AppState {
    db: Arc<Db>,
}

#[derive(Deserialize)]
struct EventPayload {
    tool: String,
    #[serde(rename = "type")]
    event_type: String,
    title: String,
    summary: Option<String>,
    files: Option<Vec<String>>,
    metadata: Option<serde_json::Value>,
    tags: Option<Vec<String>>,
    session_id: Option<String>,
    diff: Option<String>,
    branch_name: Option<String>,
    parent_event_id: Option<i64>,
    /// The ID of the event that this one replaces.
    supersedes: Option<i64>,
    is_checkpoint: Option<bool>,
    agent_id: Option<String>,
}

#[derive(Deserialize)]
struct FilterQuery {
    limit: Option<u32>,
    tool: Option<String>,
    agent_id: Option<String>,
    event_type: Option<String>,
    search: Option<String>,
    since: Option<DateTime<Utc>>,
    until: Option<DateTime<Utc>>,
}

impl FilterQuery {
    fn filters(&self) -> SearchFilters<'_> {
        let event_type = self.event_type.as_deref();
        SearchFilters {
            event_types: event_type
                .into_iter()
                .filter(|name| !name.trim().is_empty())
                .collect(),
            since: self.since,
            until: self.until,
            ..SearchFilters::written_by(self.tool.as_deref(), self.agent_id.as_deref())
        }
    }
}

async fn validate_host(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Result<axum::response::Response, axum::http::StatusCode> {
    if let Some(host) = req.headers().get(axum::http::header::HOST)
        && is_loopback_authority(host.to_str().unwrap_or_default())
    {
        return Ok(next.run(req).await);
    }
    Err(axum::http::StatusCode::BAD_REQUEST)
}

/// Returns true only if `authority` is exactly a loopback host, optionally with a
/// numeric port. Prefix matching is NOT safe: `127.0.0.1.evil.com` or
/// `localhost.evil.com` would pass, enabling DNS-rebinding attacks.
fn is_loopback_authority(authority: &str) -> bool {
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        // IPv6 literal: [::1] or [::1]:port
        match rest.split_once(']') {
            Some((h, "")) => (h, None),
            Some((h, tail)) => match tail.strip_prefix(':') {
                Some(p) => (h, Some(p)),
                None => return false,
            },
            None => return false,
        }
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        }
    };
    if let Some(p) = port
        && (p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return false;
    }
    matches!(host, "localhost" | "127.0.0.1" | "::1")
}

/// Requests must carry the API token (`Authorization: Bearer <token>`).
/// Binding to 127.0.0.1 keeps other machines out, but not other programs
/// or other users on this one; the token, kept in a file only its owner can
/// read, does. `/health` is open so a client can check the server is up; it
/// shows nothing from memory.
async fn require_token(
    token: Arc<str>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Result<axum::response::Response, StatusCode> {
    if req.uri().path() == "/health" {
        return Ok(next.run(req).await);
    }
    let presented = req
        .headers()
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim);
    match presented {
        Some(p) if constant_time_eq(p.as_bytes(), token.as_bytes()) => Ok(next.run(req).await),
        _ => Err(StatusCode::UNAUTHORIZED),
    }
}

/// Compare without stopping at the first differing byte, so the time taken
/// does not reveal how much of a guess was right.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Returns true only for `http://<loopback>[:port]` origins.
fn is_loopback_origin(origin: &[u8]) -> bool {
    std::str::from_utf8(origin)
        .ok()
        .and_then(|o| o.strip_prefix("http://"))
        .is_some_and(is_loopback_authority)
}

/// Build the traz REST API router. Every route except `/health` requires
/// `Authorization: Bearer <api_token>` (see [`crate::token`]).
pub fn create_router(db: Arc<Db>, api_token: &str) -> Router {
    let state = AppState { db };
    let token: Arc<str> = Arc::from(api_token);

    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::predicate(|origin, _| {
            is_loopback_origin(origin.as_bytes())
        }))
        .allow_methods(tower_http::cors::Any)
        .allow_headers(tower_http::cors::Any);

    Router::new()
        .route("/events", post(create_event).get(list_events))
        .route("/events/:id", delete(delete_event))
        .route("/search", get(search_events))
        .route("/timeline", get(timeline))
        .route("/context", get(context_summary))
        .route("/health", get(health))
        .route("/stats", get(stats))
        .layer(DefaultBodyLimit::max(MAX_BODY_SIZE))
        .layer(TraceLayer::new_for_http())
        .layer(cors)
        .route_layer(axum::middleware::from_fn(move |req, next| {
            require_token(token.clone(), req, next)
        }))
        .route_layer(axum::middleware::from_fn(validate_host))
        .with_state(state)
}

// ── Handlers ────────────────────────────────────────────────────────

async fn health() -> impl IntoResponse {
    Json(serde_json::json!({
        "status": "ok",
        "version": env!("CARGO_PKG_VERSION"),
        "service": "traz"
    }))
}

async fn stats(State(state): State<AppState>) -> impl IntoResponse {
    let db_clone = state.db.clone();
    let count = match db_clone.count_events().await {
        Ok(c) => c,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": e.to_string() })),
            )
                .into_response();
        }
    };
    let by_tool = match db_clone.get_stats().await {
        Ok(s) => s,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": e.to_string() })),
            )
                .into_response();
        }
    };

    let tools: serde_json::Value = by_tool
        .into_iter()
        .map(|(tool, cnt)| serde_json::json!({ "tool": tool, "count": cnt }))
        .collect();

    (
        StatusCode::OK,
        Json(serde_json::json!({
            "total_events": count,
            "by_tool": tools,
        })),
    )
        .into_response()
}

async fn create_event(
    State(state): State<AppState>,
    Json(payload): Json<EventPayload>,
) -> impl IntoResponse {
    let mut event = Event::new(
        payload.tool,
        payload.event_type,
        payload.title,
        payload.summary,
        payload.files,
        None,
    );

    if let Some(metadata) = payload.metadata {
        event = event.with_metadata(metadata);
    }
    if let Some(tags) = payload.tags {
        event = event.with_tags(tags);
    }
    if let Some(session_id) = payload.session_id {
        event = event.with_session(session_id);
    }
    if let Some(diff) = payload.diff {
        event = event.with_diff(diff);
    }
    if let Some(branch_name) = payload.branch_name.filter(|s| !s.trim().is_empty()) {
        event = event.with_branch(Some(branch_name));
    }
    if let Some(parent_event_id) = payload.parent_event_id {
        event = event.with_parent(Some(parent_event_id));
    }
    if let Some(is_checkpoint) = payload.is_checkpoint {
        event = event.with_checkpoint(is_checkpoint);
    }
    if let Some(agent_id) = payload.agent_id.filter(|s| !s.trim().is_empty()) {
        event = event.with_agent(agent_id);
    }

    let db_clone = state.db.clone();
    let event_uuid = event.uuid.clone();
    let result = async {
        if let Some(id) = payload.supersedes {
            event = event.with_superseded(&db_clone.event_to_supersede(id).await?);
        }
        db_clone.insert_event(&event).await
    }
    .await;

    match result {
        Ok(id) => (
            StatusCode::CREATED,
            Json(serde_json::json!({ "id": id, "uuid": event_uuid, "status": "created" })),
        )
            .into_response(),
        Err(e) => {
            tracing::error!("Failed to insert event: {}", e);
            (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": e.to_string() })),
            )
                .into_response()
        }
    }
}

async fn list_events(
    State(state): State<AppState>,
    Query(filter): Query<FilterQuery>,
) -> impl IntoResponse {
    let limit = filter.limit.unwrap_or(50).min(500);

    let db_clone = state.db.clone();
    let result = db_clone.get_filtered_events(limit, &filter.filters()).await;

    match result {
        Ok(events) => (StatusCode::OK, Json(events)).into_response(),
        Err(e) => {
            tracing::error!("Failed to fetch events: {}", e);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": "Failed to query events" })),
            )
                .into_response()
        }
    }
}

async fn search_events(
    State(state): State<AppState>,
    Query(filter): Query<FilterQuery>,
) -> impl IntoResponse {
    let query = filter.search.as_deref().unwrap_or_default();
    if query.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Missing 'search' query parameter" })),
        )
            .into_response();
    }

    let limit = filter.limit.unwrap_or(50).min(500);
    let db_clone = state.db.clone();
    db_clone.catch_up(traz_db::ADDED_BY_A_SEARCH).await;
    let result = db_clone
        .hybrid_search(query, &filter.filters(), limit)
        .await
        .map(|events_with_scores| {
            events_with_scores
                .into_iter()
                .map(|(event, _)| event)
                .collect::<Vec<Event>>()
        });

    match result {
        Ok(events) => (StatusCode::OK, Json(events)).into_response(),
        Err(e) => {
            tracing::error!("Search failed: {}", e);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": "Search failed" })),
            )
                .into_response()
        }
    }
}

async fn timeline(
    State(state): State<AppState>,
    Query(filter): Query<FilterQuery>,
) -> impl IntoResponse {
    let limit = filter.limit.unwrap_or(200).min(500);
    let db_clone = state.db.clone();
    let result = db_clone.get_timeline(limit).await;

    match result {
        Ok(events) => (StatusCode::OK, Json(events)).into_response(),
        Err(e) => {
            tracing::error!("Timeline query failed: {}", e);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": "Timeline query failed" })),
            )
                .into_response()
        }
    }
}

async fn delete_event(State(state): State<AppState>, Path(id): Path<i64>) -> impl IntoResponse {
    let db_clone = state.db.clone();
    let result = db_clone.delete_event(id).await;

    match result {
        Ok(true) => (
            StatusCode::OK,
            Json(serde_json::json!({ "id": id, "status": "deleted" })),
        )
            .into_response(),
        Ok(false) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": format!("Event {} not found", id) })),
        )
            .into_response(),
        Err(e) => {
            tracing::error!("Failed to delete event {}: {}", id, e);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": "Failed to delete event" })),
            )
                .into_response()
        }
    }
}

async fn context_summary(
    State(state): State<AppState>,
    Query(filter): Query<FilterQuery>,
) -> impl IntoResponse {
    let limit = filter.limit.unwrap_or(10).min(100);
    let db_clone = state.db.clone();
    if filter.search.is_some() {
        db_clone.catch_up(traz_db::ADDED_BY_A_SEARCH).await;
    }
    let result = db_clone
        .get_context_optimized(
            filter.search.as_deref(),
            limit,
            traz_core::OutputFormat::Markdown,
            None,
            false,
            &filter.filters(),
        )
        .await;

    match result {
        Ok(ctx) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "context": ctx,
                "format": "markdown",
                "version": env!("CARGO_PKG_VERSION")
            })),
        )
            .into_response(),
        Err(e) => {
            tracing::error!("Context summary failed: {}", e);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": "Failed to generate context summary" })),
            )
                .into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode, header};
    use std::time::SystemTime;
    use tower::ServiceExt;

    async fn setup_test_env(test_name: &str) -> (Arc<Db>, std::path::PathBuf) {
        let ts = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let unique_dir = std::env::temp_dir().join(format!("traz_api_test_{}_{}", test_name, ts));
        let _ = std::fs::create_dir_all(&unique_dir);
        let db_path = unique_dir.join("traz.db");
        let db = Db::open(&db_path).await.unwrap();
        (Arc::new(db), unique_dir)
    }

    const TEST_TOKEN: &str = "test-token-0123456789abcdef0123456789abcdef";
    const BEARER: &str = "Bearer test-token-0123456789abcdef0123456789abcdef";

    fn cleanup_test_env(unique_dir: std::path::PathBuf) {
        let _ = std::fs::remove_dir_all(unique_dir);
    }

    #[tokio::test]
    async fn test_api_health() {
        let (db, test_dir) = setup_test_env("health").await;
        let app = create_router(db, TEST_TOKEN);

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .header(header::HOST, "localhost:3000")
                    .header(header::AUTHORIZATION, BEARER)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);

        let body = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap();
        let body_json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body_json["status"], "ok");
        assert_eq!(body_json["service"], "traz");

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn the_memory_of_one_agent_can_be_read_alone() {
        let (db, test_dir) = setup_test_env("one_agent").await;
        for (tool, agent, title) in [
            ("claude-code", None, "Parser of the main agent"),
            ("claude-code", Some("planner"), "Parser of its planner"),
            ("cursor", Some("planner"), "Parser of another planner"),
        ] {
            let [tool, kind, title] = [tool, "feature", title].map(String::from);
            let mut event = Event::new(tool, kind, title, None, None, None);
            event.agent_id = agent.map(str::to_owned);
            db.insert_event(&event).await.unwrap();
        }
        let app = create_router(db.clone(), TEST_TOKEN);
        for route in ["/events?", "/search?search=parser&", "/context?"] {
            for (filter, wanted) in [
                ("", [true, true, true]),
                ("tool=&agent_id=&event_type=", [true, true, true]),
                ("agent_id=planner", [false, true, true]),
                ("tool=claude-code", [true, true, false]),
                ("tool=claude-code&agent_id=planner", [false, true, false]),
                ("agent_id=reviewer", [false, false, false]),
            ] {
                let request = Request::builder()
                    .uri(format!("{route}{filter}"))
                    .header(header::HOST, "localhost:3000")
                    .header(header::AUTHORIZATION, BEARER)
                    .body(Body::empty())
                    .unwrap();
                let response = app.clone().oneshot(request).await.unwrap();
                assert_eq!(response.status(), StatusCode::OK, "{route}{filter}");
                let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                    .await
                    .unwrap();
                let body = String::from_utf8_lossy(&body);
                let shown = ["the main agent", "its planner", "another planner"]
                    .map(|title| body.contains(&format!("Parser of {title}")));
                assert_eq!(shown, wanted, "{route}{filter}: {body}");
            }
        }

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn an_event_can_replace_another() {
        let (db, test_dir) = setup_test_env("supersedes").await;
        let app = create_router(db.clone(), TEST_TOKEN);
        for (title, supersedes, status) in [
            ("Use SQLite", None, StatusCode::CREATED),
            ("Use libSQL", Some(1), StatusCode::CREATED),
            ("Use Redis", Some(99), StatusCode::BAD_REQUEST),
        ] {
            let event = serde_json::json!({
                "tool": "cursor", "type": "decision", "title": title, "supersedes": supersedes
            });
            let request = Request::builder()
                .method("POST")
                .uri("/events")
                .header(header::HOST, "localhost:3000")
                .header(header::AUTHORIZATION, BEARER)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(event.to_string()))
                .unwrap();
            let response = app.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), status, "{title}");
        }
        let new = db.get_event(2).await.unwrap().unwrap();
        let (older, _) = db.superseded(&new).await.unwrap();
        assert_eq!(older.unwrap().title, "Use SQLite");
        assert_eq!(db.count_events().await.unwrap(), 2);
        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_api_create_and_list_events() {
        let (db, test_dir) = setup_test_env("events").await;
        let app = create_router(db, TEST_TOKEN);

        // 1. Create an event
        let payload = serde_json::json!({
            "tool": "cursor",
            "type": "feature",
            "title": "Add traz-api unit tests",
            "summary": "Implemented route testing using tower oneshot",
            "files": ["crates/traz-api/src/server.rs"],
            "tags": ["testing", "api"]
        });

        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/events")
                    .header(header::HOST, "localhost:3000")
                    .header(header::AUTHORIZATION, BEARER)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(serde_json::to_vec(&payload).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::CREATED);
        let body = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap();
        let body_json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body_json["status"], "created");
        assert!(body_json.get("id").is_some());

        // 2. List the events
        let response_list = app
            .oneshot(
                Request::builder()
                    .uri("/events")
                    .header(header::HOST, "localhost:3000")
                    .header(header::AUTHORIZATION, BEARER)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response_list.status(), StatusCode::OK);
        let body_list = axum::body::to_bytes(response_list.into_body(), 10240)
            .await
            .unwrap();
        let list_json: serde_json::Value = serde_json::from_slice(&body_list).unwrap();

        let events_arr = list_json.as_array().unwrap();
        assert_eq!(events_arr.len(), 1);
        assert_eq!(events_arr[0]["tool"], "cursor");
        assert_eq!(events_arr[0]["type"], "feature");
        assert_eq!(events_arr[0]["title"], "Add traz-api unit tests");

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_api_host_validation() {
        let (db, test_dir) = setup_test_env("host_val").await;
        let app = create_router(db, TEST_TOKEN);

        // Host validation should block external domains like google.com
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .header(header::HOST, "google.com")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);

        cleanup_test_env(test_dir);
    }

    #[test]
    fn test_loopback_authority_rejects_rebinding_hosts() {
        for ok in [
            "localhost",
            "localhost:4000",
            "127.0.0.1",
            "127.0.0.1:4000",
            "[::1]",
            "[::1]:4000",
        ] {
            assert!(is_loopback_authority(ok), "{ok} should be allowed");
        }
        for bad in [
            "127.0.0.1.evil.com",
            "127.0.0.1.evil.com:4000",
            "localhost.evil.com",
            "localhost:evil",
            "[::1].evil.com",
            "evil.com",
            "",
        ] {
            assert!(!is_loopback_authority(bad), "{bad} should be rejected");
        }
        assert!(is_loopback_origin(b"http://localhost:5173"));
        assert!(!is_loopback_origin(b"http://localhost.evil.com"));
        assert!(!is_loopback_origin(b"http://127.0.0.1.evil.com"));
    }

    #[tokio::test]
    async fn test_api_stats() {
        let (db, test_dir) = setup_test_env("stats").await;
        let app = create_router(db.clone(), TEST_TOKEN);

        // Insert mock event
        db.insert_event(&traz_core::Event::new(
            "aider".to_string(),
            "bug_fix".to_string(),
            "Title".to_string(),
            None,
            None,
            None,
        ))
        .await
        .unwrap();

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/stats")
                    .header(header::HOST, "localhost:3000")
                    .header(header::AUTHORIZATION, BEARER)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap();
        let body_json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body_json["total_events"], 1);
        let by_tool = body_json["by_tool"].as_array().unwrap();
        assert_eq!(by_tool[0]["tool"], "aider");
        assert_eq!(by_tool[0]["count"], 1);

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_api_delete_event() {
        let (db, test_dir) = setup_test_env("delete").await;
        let app = create_router(db.clone(), TEST_TOKEN);

        let id = db
            .insert_event(&traz_core::Event::new(
                "cursor".to_string(),
                "refactor".to_string(),
                "Title".to_string(),
                None,
                None,
                None,
            ))
            .await
            .unwrap();

        // 1. Delete existing
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri(format!("/events/{}", id))
                    .header(header::HOST, "localhost:3000")
                    .header(header::AUTHORIZATION, BEARER)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap();
        let body_json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body_json["status"], "deleted");
        assert_eq!(body_json["id"], id);

        // 2. Delete non-existent
        let response_missing = app
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri(format!("/events/{}", id))
                    .header(header::HOST, "localhost:3000")
                    .header(header::AUTHORIZATION, BEARER)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response_missing.status(), StatusCode::NOT_FOUND);

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_api_search_events() {
        let (db, test_dir) = setup_test_env("search").await;
        let app = create_router(db.clone(), TEST_TOKEN);

        db.insert_event(&traz_core::Event::new(
            "cursor".to_string(),
            "feature".to_string(),
            "Target search string".to_string(),
            None,
            None,
            None,
        ))
        .await
        .unwrap();

        // 1. Valid search
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/search?search=Target")
                    .header(header::HOST, "localhost:3000")
                    .header(header::AUTHORIZATION, BEARER)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 10240)
            .await
            .unwrap();
        let results: Vec<serde_json::Value> = serde_json::from_slice(&body).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0]["title"], "Target search string");

        // 2. Missing search query param -> 400 Bad Request
        let response_bad = app
            .oneshot(
                Request::builder()
                    .uri("/search")
                    .header(header::HOST, "localhost:3000")
                    .header(header::AUTHORIZATION, BEARER)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response_bad.status(), StatusCode::BAD_REQUEST);

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_api_create_invalid_payload() {
        let (db, test_dir) = setup_test_env("invalid_payload").await;
        let app = create_router(db, TEST_TOKEN);

        // Missing required fields (e.g. type/event_type, title, tool)
        let payload = serde_json::json!({
            "summary": "This payload misses 'tool', 'type', and 'title'"
        });

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/events")
                    .header(header::HOST, "localhost:3000")
                    .header(header::AUTHORIZATION, BEARER)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(serde_json::to_vec(&payload).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();

        // Axum's Json extractor returns 422 Unprocessable Entity for invalid structure
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);

        cleanup_test_env(test_dir);
    }

    #[tokio::test]
    async fn test_api_context_summary() {
        let (db, test_dir) = setup_test_env("context").await;
        let app = create_router(db.clone(), TEST_TOKEN);

        db.insert_event(&traz_core::Event::new(
            "cursor".to_string(),
            "feature".to_string(),
            "Testing context endpoint".to_string(),
            None,
            None,
            None,
        ))
        .await
        .unwrap();

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/context?limit=5")
                    .header(header::HOST, "localhost:3000")
                    .header(header::AUTHORIZATION, BEARER)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 10240)
            .await
            .unwrap();
        let body_json: serde_json::Value = serde_json::from_slice(&body).unwrap();

        assert!(
            body_json["context"]
                .as_str()
                .unwrap()
                .contains("Testing context endpoint")
        );
        assert_eq!(body_json["format"], "markdown");

        cleanup_test_env(test_dir);
    }

    async fn status_for(app: Router, uri: &str, auth: Option<&str>) -> StatusCode {
        let mut req = Request::builder()
            .uri(uri)
            .header(header::HOST, "127.0.0.1:4000");
        if let Some(auth) = auth {
            req = req.header(header::AUTHORIZATION, auth);
        }
        app.oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap()
            .status()
    }

    #[tokio::test]
    async fn test_api_requires_the_token_except_for_health() {
        let (db, test_dir) = setup_test_env("token").await;
        let app = create_router(db, TEST_TOKEN);
        for uri in ["/events", "/search?q=x", "/timeline", "/context", "/stats"] {
            assert_eq!(
                status_for(app.clone(), uri, None).await,
                StatusCode::UNAUTHORIZED,
                "{uri}"
            );
            assert_eq!(
                status_for(app.clone(), uri, Some("Bearer wrong-token")).await,
                StatusCode::UNAUTHORIZED,
                "{uri}"
            );
            // The token in another scheme, or a prefix of it, is refused.
            assert_eq!(
                status_for(app.clone(), uri, Some(&format!("Basic {TEST_TOKEN}"))).await,
                StatusCode::UNAUTHORIZED,
                "{uri}"
            );
            assert_eq!(
                status_for(app.clone(), uri, Some(&BEARER[..BEARER.len() - 1])).await,
                StatusCode::UNAUTHORIZED,
                "{uri}"
            );
        }
        assert_eq!(
            status_for(app.clone(), "/events", Some(BEARER)).await,
            StatusCode::OK
        );
        assert_eq!(
            status_for(app.clone(), "/health", None).await,
            StatusCode::OK
        );
        cleanup_test_env(test_dir);
    }

    #[test]
    fn constant_time_eq_compares_whole_values() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"abcd"));
        assert!(!constant_time_eq(b"", b"a"));
    }
}
