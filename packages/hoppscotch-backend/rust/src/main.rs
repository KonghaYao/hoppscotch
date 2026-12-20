mod admin;
mod analytics;
mod api;
mod auth;
mod collections;
mod graphql;
mod migrate;
mod mockdocs;
mod subscriptions;
mod teams;

use axum::{
    Json, Router,
    extract::{ConnectInfo, DefaultBodyLimit, MatchedPath, Request, State},
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use std::{
    collections::HashMap,
    env,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::broadcast;
use tower_http::cors::{AllowHeaders, AllowMethods, AllowOrigin, CorsLayer};

type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub struct Error {
    pub status: StatusCode,
    pub message: String,
}
impl Error {
    pub fn new(status: StatusCode, msg: impl Into<String>) -> Self {
        Self {
            status,
            message: msg.into(),
        }
    }
    pub fn bad(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, msg)
    }
    pub fn missing(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, msg)
    }
    pub fn unauthorized() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "Unauthorized")
    }
    pub fn forbidden() -> Self {
        Self::new(StatusCode::FORBIDDEN, "Forbidden resource")
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.message.fmt(f)
    }
}
impl std::error::Error for Error {}
impl From<serde_json::Error> for Error {
    fn from(_: serde_json::Error) -> Self {
        Self::bad("json_invalid")
    }
}
impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self {
        match e {
            sqlx::Error::RowNotFound => Self::missing("Not Found"),
            sqlx::Error::Database(d) if d.is_unique_violation() => {
                Self::new(StatusCode::CONFLICT, "Conflict")
            }
            sqlx::Error::Database(d) if d.is_foreign_key_violation() => {
                Self::bad("Invalid reference")
            }
            other => {
                // Never include query parameters or database detail in HTTP errors.
                if let Some(d) = other.as_database_error() {
                    eprintln!("Postgres {:?}: {}", d.code(), d.message())
                } else {
                    eprintln!("Database request failed: {other}")
                }
                Self::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
            }
        }
    }
}
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (self.status,Json(json!({"statusCode":self.status.as_u16(),"message":self.message,"error":self.status.canonical_reason()}))).into_response()
    }
}
pub fn id() -> String {
    // Preserve the 25-character lower-case identifier format of existing clients.
    format!("c{}", &uuid::Uuid::new_v4().simple().to_string()[..24])
}

#[derive(Clone)]
pub struct App {
    pub db: sqlx::PgPool,
    events: broadcast::Sender<Arc<(String, Value)>>,
}
#[derive(Clone)]
pub struct Ctx {
    pub app: App,
    pub user: Option<Value>,
}
impl App {
    pub fn emit(&self, topic: &str, data: Value) {
        let _ = self.events.send(Arc::new((topic.to_owned(), data)));
    }
    pub async fn context(&self, headers: &HeaderMap) -> Result<Ctx> {
        let user = auth::authenticate(self, headers).await?;
        let ctx = Ctx {
            app: self.clone(),
            user,
        };
        ctx.touch().await?;
        Ok(ctx)
    }
}
impl Ctx {
    async fn touch(&self) -> Result<()> {
        if let Ok(uid) = self.uid() {
            sqlx::query(r#"UPDATE "User" SET "lastActiveOn"=now() WHERE uid=$1"#)
                .bind(uid)
                .execute(&self.app.db)
                .await?;
        }
        Ok(())
    }
    pub fn uid(&self) -> Result<&str> {
        self.user
            .as_ref()
            .and_then(|u| u["uid"].as_str())
            .ok_or_else(|| Error::new(StatusCode::FORBIDDEN, "auth/cookies_not_found"))
    }
    pub fn admin(&self) -> Result<&str> {
        let uid = self.uid()?;
        if self.user.as_ref().is_some_and(|u| u["isAdmin"] == true) {
            Ok(uid)
        } else {
            Err(Error::forbidden())
        }
    }
    pub async fn role(&self, team_id: &str, minimum: &str) -> Result<String> {
        let role: String = sqlx::query_scalar(
            r#"SELECT role::text FROM "TeamMember" WHERE "teamID"=$1 AND "userUid"=$2"#,
        )
        .bind(team_id)
        .bind(self.uid()?)
        .fetch_optional(&self.app.db)
        .await?
        .ok_or_else(|| Error::new(StatusCode::FORBIDDEN, "team/member_not_found"))?;
        match (role.as_str(), minimum) {
            ("OWNER", "OWNER" | "EDITOR" | "VIEWER")
            | ("EDITOR", "EDITOR" | "VIEWER")
            | ("VIEWER", "VIEWER") => Ok(role),
            _ => Err(Error::new(StatusCode::FORBIDDEN, "team/not_required_role")),
        }
    }
}
async fn health(State(app): State<App>) -> Response {
    if matches!(
        tokio::time::timeout(
            Duration::from_secs(3),
            sqlx::query("SELECT 1").execute(&app.db)
        )
        .await,
        Ok(Ok(_))
    ) {
        Json(json!({"status":"ok","info":{"database":{"status":"up"}},"error":{},"details":{"database":{"status":"up"}}})).into_response()
    } else {
        (StatusCode::SERVICE_UNAVAILABLE,Json(json!({"status":"error","info":{},"error":{"database":{"status":"down"}},"details":{"database":{"status":"down"}}}))).into_response()
    }
}

struct RateLimit {
    trust_proxy: bool,
    max: u32,
    ttl: Duration,
    counters: Mutex<HashMap<(IpAddr, String), (Instant, u32)>>,
}
async fn limit(
    State(rate): State<Arc<RateLimit>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    req: Request,
    next: Next,
) -> Result<Response> {
    let mut ip = peer.ip();
    if rate.trust_proxy
        && let Some(real) = req
            .headers()
            .get("x-forwarded-for")
            .and_then(|s| s.to_str().ok())
            .and_then(|s| s.split(',').next())
            .and_then(|s| s.trim().parse().ok())
    {
        ip = real;
    }
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map(|p| p.as_str())
        .unwrap_or("");
    {
        let now = Instant::now();
        let mut entries = rate.counters.lock().unwrap();
        if entries.len() >= 10000 {
            entries.retain(|_, (t, _)| now.duration_since(*t) < rate.ttl);
        }
        let (since, count) = entries.entry((ip, route.to_owned())).or_insert((now, 0));
        if now.duration_since(*since) >= rate.ttl {
            *since = now;
            *count = 0;
        }
        if *count >= rate.max {
            return Err(Error::new(
                StatusCode::TOO_MANY_REQUESTS,
                "ThrottlerException: Too Many Requests",
            ));
        }
        *count += 1;
    }
    Ok(next.run(req).await)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    let command = env::args().nth(1).unwrap_or_else(|| "serve".into());
    if command == "schema" {
        print!("{}", graphql::SDL);
        return Ok(());
    }
    let db = connect(&env::var("DATABASE_URL")?).await?;
    match command.as_str() {
        "migrate" => return migrate::run(&db).await,
        "serve" => {}
        _ => anyhow::bail!("Usage: hoppscotch-backend [serve|schema|migrate]"),
    }
    let app = App {
        db,
        events: broadcast::channel(256).0,
    };
    admin::init(&app).await?;
    tokio::spawn(analytics::weekly(app.clone()));
    let rate = RateLimit {
        max: admin::config(&app, "RATE_LIMIT_MAX")
            .await?
            .and_then(|x| x.parse().ok())
            .unwrap_or(100),
        ttl: Duration::from_millis(
            admin::config(&app, "RATE_LIMIT_TTL")
                .await?
                .and_then(|x| x.parse().ok())
                .unwrap_or(10000),
        ),
        trust_proxy: env::var("TRUST_PROXY").as_deref() == Ok("true"),
        counters: Mutex::default(),
    };
    let allowed = if env::var("PRODUCTION").as_deref() == Ok("true") {
        AllowOrigin::list(
            env::var("WHITELISTED_ORIGINS")?
                .split(',')
                .map(|s| s.trim().parse())
                .collect::<std::result::Result<Vec<_>, _>>()?,
        )
    } else {
        AllowOrigin::mirror_request()
    };
    let cors = CorsLayer::new()
        .allow_origin(allowed)
        .allow_credentials(true)
        .allow_methods(AllowMethods::mirror_request())
        .allow_headers(AllowHeaders::mirror_request());
    let router = Router::new()
        .route("/ping", get(|| async { "Success" }))
        .route("/health", get(health))
        .merge(api::routes())
        .merge(graphql::routes()?)
        .merge(auth::routes())
        .merge(admin::routes())
        .merge(collections::routes())
        .merge(teams::routes())
        .merge(mockdocs::routes())
        .layer(DefaultBodyLimit::max(100 * 1024 * 1024))
        .layer(tower_http::limit::RequestBodyLimitLayer::new(
            100 * 1024 * 1024,
        ))
        .layer(middleware::from_fn_with_state(Arc::new(rate), limit))
        .layer(cors)
        .with_state(app);
    let host = env::var("HOST").unwrap_or_else(|_| "0.0.0.0".into());
    let port = env::var("PORT")
        .unwrap_or_else(|_| "3170".into())
        .parse::<u16>()?;
    let tcp = tokio::net::TcpListener::bind((host.as_str(), port)).await?;
    eprintln!("Listening on {}", tcp.local_addr()?);
    axum::serve(
        tcp,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown())
    .await?;
    Ok(())
}

async fn shutdown() {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("SIGTERM");
        tokio::select! {_=term.recv()=>(),_=tokio::signal::ctrl_c()=>()}
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}

// SQLx ignores Prisma's schema parameter. Never silently fall back to public.
async fn connect(url: &str) -> anyhow::Result<sqlx::PgPool> {
    let parsed = url::Url::parse(url)?;
    let mut options = PgPoolOptions::new().max_connections(20);
    for (k, v) in parsed.query_pairs() {
        match k.as_ref() {
            "schema" => {
                anyhow::ensure!(
                    !v.is_empty() && v.len() <= 63 && !v.contains('\0'),
                    "Invalid database schema"
                );
                let schema = v.into_owned();
                options = options.after_connect(move |db, _| {
                    let schema = schema.clone();
                    Box::pin(async move {
                        sqlx::query("SELECT set_config('search_path',quote_ident($1),false)")
                            .bind(&schema)
                            .execute(&mut *db)
                            .await?;
                        let exists: bool = sqlx::query_scalar(
                            "SELECT current_schema() IS NOT DISTINCT FROM $1::name",
                        )
                        .bind(&schema)
                        .fetch_one(db)
                        .await?;
                        if !exists {
                            return Err(sqlx::Error::Protocol(
                                "Requested schema is missing or inaccessible".into(),
                            ));
                        }
                        Ok(())
                    })
                });
            }
            "connection_limit" => {
                let limit = v.parse::<u32>()?;
                anyhow::ensure!(limit > 0, "Invalid connection_limit");
                options = options.max_connections(limit);
            }
            "connect_timeout" => {
                let secs = v.parse::<u64>()?;
                if secs > 0 {
                    options = options.acquire_timeout(Duration::from_secs(secs));
                }
            }
            _ => {}
        }
    }
    Ok(options.connect(url).await?)
}
