//! Session tokens, email sign-in and REST entry points shared by web and desktop.
mod mailer;
mod oauth;
mod pat;

use crate::{App, Error, Result, admin::config, id};
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
use axum::{
    Json, Router,
    extract::{Query, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, encode};
pub use mailer::{team_invitation, user_invitation};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::{collections::HashMap, env, time::SystemTime};
use url::Url;
use uuid::Uuid;

type Params = HashMap<String, String>;
type Body<T> = std::result::Result<Json<T>, JsonRejection>;

fn checked<T>(payload: Body<T>) -> Result<T> {
    payload
        .map(|Json(data)| data)
        .map_err(|_| Error::bad("Bad Request"))
}

pub fn routes() -> Router<App> {
    Router::new()
        .route("/v1/auth/providers", get(providers))
        .route("/v1/auth/signin", post(signin))
        .route("/v1/auth/verify", post(verify))
        .route("/v1/auth/refresh", get(refresh))
        .route("/v1/auth/logout", get(logout))
        .route("/v1/auth/verify/admin", get(verify_admin))
        .route("/v1/auth/verify-token", get(verify_token))
        .route("/v1/auth/desktop", get(desktop))
        .route("/v1/auth/{provider}", get(oauth::start))
        .route("/v1/auth/{provider}/callback", get(oauth::callback))
        .route("/v1/access-tokens/create", post(pat::create))
        .route("/v1/access-tokens/revoke", delete(pat::revoke))
        .route("/v1/access-tokens/list", get(pat::list))
        .route("/v1/access-tokens/collection/{id}", get(pat::collection))
        .route("/v1/access-tokens/environment/{id}", get(pat::environment))
}

fn internal() -> Error {
    Error::new(StatusCode::INTERNAL_SERVER_ERROR, "auth/fail")
}

async fn setting(app: &App, key: &str, default: &str) -> Result<String> {
    Ok(config(app, key)
        .await?
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.into()))
}

async fn required(app: &App, key: &str) -> Result<String> {
    config(app, key)
        .await?
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(internal)
}

fn base_url() -> String {
    env::var("VITE_BASE_URL").unwrap_or_else(|_| "http://localhost:3000".into())
}

fn timestamp() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|h| h.to_str().ok())
        .flat_map(|line| line.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find_map(|(k, v)| (k == name && !v.trim().is_empty()).then(|| v.trim()))
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
}

fn set_cookie(
    response: &mut Response,
    name: &str,
    value: &str,
    seconds: u64,
    secure: bool,
) -> Result<()> {
    let tls = if secure { "; Secure" } else { "" };
    let raw = format!("{name}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={seconds}{tls}");
    response
        .headers_mut()
        .append(header::SET_COOKIE, raw.parse().map_err(|_| internal())?);
    Ok(())
}

async fn secure_cookies(app: &App) -> Result<bool> {
    Ok(setting(app, "ALLOW_SECURE_COOKIES", "false").await? == "true")
}

async fn valid_for(app: &App, kind: &str) -> Result<u64> {
    let (key, default) = if kind == "access" {
        ("ACCESS_TOKEN_VALIDITY", "86400000")
    } else {
        ("REFRESH_TOKEN_VALIDITY", "604800000")
    };
    let ms = setting(app, key, default)
        .await?
        .parse::<u64>()
        .map_err(|_| internal())?;
    Ok((ms / 1000).max(1))
}

async fn decode_user(app: &App, token: &str, kind: &str) -> Result<String> {
    let secret = required(app, "JWT_SECRET").await?;
    let mut validation = Validation::new(Algorithm::HS256);
    validation.leeway = 0;
    validation.set_audience(&[base_url()]);
    validation.set_issuer(&[base_url()]);
    validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
    let claims = decode::<Value>(
        token,
        &DecodingKey::from_secret(secret.as_bytes()),
        &validation,
    )
    .map_err(|_| Error::unauthorized())?
    .claims;
    if let Some(actual) = claims.get("kind") {
        if actual != kind {
            return Err(Error::unauthorized());
        }
    } else if kind == "access" {
        // Legacy Passport JWTs did not label their purpose. Reject long-lived
        // refresh credentials presented to an access-token endpoint.
        let exp = claims["exp"].as_u64().ok_or_else(Error::unauthorized)?;
        let iat = claims["iat"].as_u64().ok_or_else(Error::unauthorized)?;
        if exp < iat || exp - iat > valid_for(app, "access").await? {
            return Err(Error::unauthorized());
        }
    }
    claims["sub"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(Error::unauthorized)
}

pub async fn authenticate(app: &App, headers: &HeaderMap) -> Result<Option<Value>> {
    let Some(token) = cookie(headers, "access_token").or_else(|| bearer(headers)) else {
        return Ok(None);
    };
    let uid = decode_user(app, token, "access").await?;
    let user: Value =
        sqlx::query_scalar(r#"SELECT to_jsonb(u) - 'refreshToken' FROM "User" u WHERE uid=$1"#)
            .bind(uid)
            .fetch_optional(&app.db)
            .await?
            .ok_or_else(Error::unauthorized)?;
    Ok(Some(user))
}

async fn authenticated(app: &App, headers: &HeaderMap) -> Result<String> {
    authenticate(app, headers)
        .await?
        .and_then(|user| user["uid"].as_str().map(str::to_owned))
        .ok_or_else(|| Error::new(StatusCode::FORBIDDEN, "auth/cookies_not_found"))
}

#[derive(Serialize)]
struct Tokens {
    access_token: String,
    refresh_token: String,
    #[serde(skip)]
    access_ttl: u64,
    #[serde(skip)]
    refresh_ttl: u64,
    #[serde(skip)]
    secure: bool,
}

impl Tokens {
    fn cookies(self, mut response: Response) -> Result<Response> {
        set_cookie(
            &mut response,
            "access_token",
            &self.access_token,
            self.access_ttl,
            self.secure,
        )?;
        set_cookie(
            &mut response,
            "refresh_token",
            &self.refresh_token,
            self.refresh_ttl,
            self.secure,
        )?;
        Ok(response)
    }
}

// Bound CPU and memory usage independently of the database pool. Verify the
// stored PHC hash with its embedded parameters (including hashes from Node).
static HASH_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
async fn rotate_hash(token: String, previous: Option<(String, String)>) -> Result<String> {
    let permit = HASH_SLOTS.acquire().await.map_err(|_| internal())?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        if let Some((old, hash)) = previous {
            let encoded = PasswordHash::new(&hash).map_err(|_| internal())?;
            Argon2::default()
                .verify_password(old.as_bytes(), &encoded)
                .map_err(|_| Error::missing("auth/invalid_refresh_token"))?;
        }
        let salt = SaltString::encode_b64(Uuid::new_v4().as_bytes()).map_err(|_| internal())?;
        Argon2::default()
            .hash_password(token.as_bytes(), &salt)
            .map(|hash| hash.to_string())
            .map_err(|_| internal())
    })
    .await
    .map_err(|_| internal())?
}

struct Policy {
    secret: String,
    access_ttl: u64,
    refresh_ttl: u64,
    secure: bool,
}

// Load settings before checking out a transaction. Otherwise concurrent logins
// can all hold one connection and wait indefinitely for a second one.
async fn policy(app: &App) -> Result<Policy> {
    Ok(Policy {
        secret: required(app, "JWT_SECRET").await?,
        access_ttl: valid_for(app, "access").await?,
        refresh_ttl: valid_for(app, "refresh").await?,
        secure: secure_cookies(app).await?,
    })
}

async fn issue(
    policy: Policy,
    conn: &mut PgConnection,
    uid: &str,
    previous: Option<(String, String)>,
) -> Result<Tokens> {
    let Policy {
        secret,
        access_ttl,
        refresh_ttl,
        secure,
    } = policy;
    let now = timestamp();
    let sign = |kind: &str, ttl: u64| {
        let claims = json!({"sub":uid, "iss":base_url(), "aud":[base_url()], "iat":now,
            "exp":now+ttl, "kind":kind, "jti":Uuid::new_v4().to_string()});
        encode(
            &Header::default(),
            &claims,
            &EncodingKey::from_secret(secret.as_bytes()),
        )
        .map_err(|_| internal())
    };
    let tokens = Tokens {
        access_token: sign("access", access_ttl)?,
        refresh_token: sign("refresh", refresh_ttl)?,
        access_ttl,
        refresh_ttl,
        secure,
    };
    let old_hash = previous.as_ref().map(|(_, h)| h.clone());
    let hash = rotate_hash(tokens.refresh_token.clone(), previous).await?;
    // Only one contender may replace a given refresh credential.
    let changed = sqlx::query(
        r#"UPDATE "User" SET "refreshToken"=$2,
        "lastLoggedOn"=CASE WHEN $3::text IS NULL THEN now() ELSE "lastLoggedOn" END
        WHERE uid=$1 AND ($3::text IS NULL OR "refreshToken"=$3)"#,
    )
    .bind(uid)
    .bind(hash)
    .bind(old_hash)
    .execute(conn)
    .await?
    .rows_affected();
    if changed != 1 {
        return Err(Error::missing("auth/invalid_refresh_token"));
    }
    Ok(tokens)
}

async fn allowed(app: &App) -> Result<Vec<String>> {
    Ok(setting(app, "VITE_ALLOWED_AUTH_PROVIDERS", "")
        .await?
        .split(',')
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_ascii_uppercase)
        .collect())
}

async fn require_provider(app: &App, provider: &str) -> Result<()> {
    if !allowed(app).await?.contains(&provider.to_ascii_uppercase()) {
        return Err(Error::missing("auth/provider_not_specified"));
    }
    Ok(())
}

async fn providers(State(app): State<App>) -> Result<Json<Value>> {
    Ok(Json(json!({"providers":allowed(&app).await?})))
}

fn check_email(email: &str) -> Result<()> {
    let valid = email.parse::<lettre::Address>().is_ok()
        && email
            .rsplit_once('@')
            .is_some_and(|(_, domain)| domain.contains('.'));
    if !valid {
        return Err(Error::bad("invalid/email"));
    }
    Ok(())
}

// Keep the original case-insensitive lookup, and serialize concurrent first
// sign-ins for the same mailbox even on old schemas with a case-sensitive key.
async fn user_for(
    conn: &mut PgConnection,
    email: &str,
    name: Option<&str>,
    photo: Option<&str>,
) -> Result<String> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended(lower($1), 0))")
        .bind(email)
        .execute(&mut *conn)
        .await?;
    let existing: Option<String> =
        sqlx::query_scalar(r#"SELECT uid FROM "User" WHERE lower(email)=lower($1)"#)
            .bind(email)
            .fetch_optional(&mut *conn)
            .await?;
    if let Some(uid) = existing {
        if name.is_some() || photo.is_some() {
            sqlx::query(
                r#"UPDATE "User" SET "displayName"=coalesce("displayName",$2),
                          "photoURL"=coalesce("photoURL",$3) WHERE uid=$1"#,
            )
            .bind(&uid)
            .bind(name)
            .bind(photo)
            .execute(conn)
            .await?;
        }
        return Ok(uid);
    }
    Ok(sqlx::query_scalar(
        r#"INSERT INTO "User"(uid,email,"displayName","photoURL")
           VALUES ($1,$2,$3,$4) RETURNING uid"#,
    )
    .bind(id())
    .bind(email)
    .bind(name)
    .bind(photo)
    .fetch_one(conn)
    .await?)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SignIn {
    email: String,
}

async fn signin(
    State(app): State<App>,
    Query(params): Query<Params>,
    payload: Body<SignIn>,
) -> Result<impl IntoResponse> {
    require_provider(&app, "email").await?;
    let input = checked(payload)?;
    check_email(&input.email)?;
    let hours = setting(&app, "MAGIC_LINK_TOKEN_VALIDITY", "24")
        .await?
        .parse::<i32>()
        .map_err(|_| internal())?;
    let mut tx = app.db.begin().await?;
    let uid = user_for(&mut tx, &input.email, None, None).await?;
    let device = Uuid::new_v4().simple().to_string();
    let token = Uuid::new_v4().simple().to_string();
    sqlx::query(
        r#"INSERT INTO "VerificationToken" ("deviceIdentifier",token,"userUid","expiresOn")
            VALUES ($1,$2,$3,now()+make_interval(hours => $4))"#,
    )
    .bind(&device)
    .bind(&token)
    .bind(&uid)
    .bind(hours)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let url = if params.get("origin").is_some_and(|s| s == "admin") {
        env::var("VITE_ADMIN_URL").unwrap_or_else(|_| "http://localhost:3100".into())
    } else {
        base_url()
    };
    let link = format!("{}/enter?token={token}", url.trim_end_matches('/'));
    if let Err(err) = user_invitation(&app, &input.email, &link).await {
        sqlx::query(r#"DELETE FROM "VerificationToken" WHERE token=$1"#)
            .bind(token)
            .execute(&app.db)
            .await?;
        return Err(err);
    }
    Ok((
        StatusCode::CREATED,
        Json(json!({"deviceIdentifier":device})),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Magic {
    token: String,
    device_identifier: String,
}

async fn verify(State(app): State<App>, payload: Body<Magic>) -> Result<Response> {
    let data = checked(payload)?;
    if data.token.is_empty() || data.device_identifier.is_empty() {
        return Err(Error::bad("auth/magic_link_invalid_data"));
    }
    let policy = policy(&app).await?;
    let mut tx = app.db.begin().await?;
    // DELETE RETURNING makes consumption atomic. A failed token issue rolls back.
    let (uid, valid): (String, bool) = sqlx::query_as(
        r#"DELETE FROM "VerificationToken"
        WHERE token=$1 AND "deviceIdentifier"=$2 RETURNING "userUid","expiresOn">now()"#,
    )
    .bind(data.token)
    .bind(data.device_identifier)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| Error::missing("auth/magic_link_invalid_data"))?;
    if !valid {
        tx.commit().await?;
        return Err(Error::new(
            StatusCode::UNAUTHORIZED,
            "auth/magic_link_expired",
        ));
    }
    sqlx::query(
        r#"INSERT INTO "Account"(id,"userId",provider,"providerAccountId")
                SELECT $1,uid,'magic',email FROM "User" WHERE uid=$2
                ON CONFLICT (provider,"providerAccountId") DO NOTHING"#,
    )
    .bind(id())
    .bind(&uid)
    .execute(&mut *tx)
    .await?;
    let tokens = issue(policy, &mut tx, &uid, None).await?;
    tx.commit().await?;
    tokens.cookies(StatusCode::OK.into_response())
}

async fn refresh(State(app): State<App>, headers: HeaderMap) -> Result<Response> {
    // Desktop runs without a cookie jar and sends the refresh JWT as bearer.
    let old = cookie(&headers, "refresh_token")
        .or_else(|| bearer(&headers))
        .ok_or_else(|| Error::new(StatusCode::FORBIDDEN, "auth/cookies_not_found"))?;
    let uid = decode_user(&app, old, "refresh").await?;
    let hash = sqlx::query_scalar::<_, Option<String>>(
        r#"SELECT "refreshToken" FROM "User" WHERE uid=$1"#,
    )
    .bind(&uid)
    .fetch_optional(&app.db)
    .await?
    .flatten()
    .ok_or_else(|| Error::missing("auth/invalid_refresh_token"))?;
    let policy = policy(&app).await?;
    let mut conn = app.db.acquire().await?;
    let tokens = issue(policy, &mut conn, &uid, Some((old.into(), hash))).await?;
    tokens.cookies(StatusCode::OK.into_response())
}

async fn logout(State(app): State<App>) -> Result<Response> {
    let mut response = StatusCode::OK.into_response();
    let secure = secure_cookies(&app).await?;
    for name in ["access_token", "refresh_token"] {
        set_cookie(&mut response, name, "", 0, secure)?;
    }
    Ok(response)
}

async fn verify_admin(State(app): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    let uid = authenticated(&app, &headers).await?;
    let admin: bool = sqlx::query_scalar(
        r#"UPDATE "User" SET "isAdmin" = ("isAdmin" OR
            NOT EXISTS(SELECT 1 FROM "User" WHERE uid<>$1)) WHERE uid=$1 RETURNING "isAdmin""#,
    )
    .bind(uid)
    .fetch_one(&app.db)
    .await?;
    Ok(Json(json!({"isAdmin":admin})))
}

async fn verify_token(State(app): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    let uid = authenticated(&app, &headers).await?;
    Ok(Json(
        json!({"isValid":true,"uid":uid,"message":"Token is valid"}),
    ))
}

fn loopback(uri: &str) -> bool {
    Url::parse(uri).is_ok_and(|url| {
        url.scheme() == "http"
            && url.username().is_empty()
            && url.password().is_none()
            && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
    })
}

async fn desktop(
    State(app): State<App>,
    headers: HeaderMap,
    Query(params): Query<Params>,
) -> Result<Json<Tokens>> {
    let uid = authenticated(&app, &headers).await?;
    if !params.get("redirect_uri").is_some_and(|uri| loopback(uri)) {
        return Err(Error::bad("Invalid desktop callback URL"));
    }
    let policy = policy(&app).await?;
    let mut conn = app.db.acquire().await?;
    Ok(Json(issue(policy, &mut conn, &uid, None).await?))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn loopback_only() {
        for uri in [
            "http://localhost:3000/device-token",
            "http://localhost/callback",
            "http://127.0.0.1:8080/callback",
            "http://[::1]:9090/callback",
        ] {
            assert!(loopback(uri));
        }
        for uri in [
            "http://localhost.1.2.3.4.sslip.io:3000/steal",
            "http://localhost.evil.com/steal",
            "http://localhost./callback",
            "http://localhostevil.com",
            "https://localhost",
            "ftp://localhost",
            "http://user:pass@localhost:3000/callback",
            "http://0.0.0.0",
            "",
            "not-a-url",
            "/device-token",
        ] {
            assert!(!loopback(uri));
        }
    }
}
