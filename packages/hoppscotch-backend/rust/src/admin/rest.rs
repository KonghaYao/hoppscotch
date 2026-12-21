use super::{App, Ctx, Error, Result, Value, config, json, query_scalar};
use axum::{
    Json, Router,
    extract::{FromRequestParts, Path, Query, State},
    http::{HeaderMap, StatusCode, header, request::Parts},
    routing::{get, patch},
};
use serde::Deserialize;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/v1/site/setup", get(setup).put(complete_setup))
        .route("/v1/onboarding/status", get(status))
        .route(
            "/v1/onboarding/config",
            get(onboard_read).post(onboard_save),
        )
        .route(
            "/v1/infra/user-invitations",
            get(pending).post(invite).delete(revoke),
        )
        .route("/v1/infra/users", get(users))
        .route(
            "/v1/infra/users/{uid}",
            get(user).patch(rename).delete(remove),
        )
        .route("/v1/infra/users/{uid}/admin-status", patch(admin_status))
        .route("/v1/infra/users/{uid}/workspaces", get(workspaces))
}

async fn setup(State(app): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    app.context(&headers).await?.admin()?;
    Ok(Json(
        config::entry(&app, "IS_FIRST_TIME_INFRA_SETUP").await?,
    ))
}
async fn complete_setup(State(app): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    app.context(&headers).await?.admin()?;
    Ok(Json(config::mutate(&app, "setup", &Value::Null).await?))
}
async fn status(State(app): State<App>) -> Result<Json<Value>> {
    Ok(Json(config::status(&app).await.map_err(|_| {
        Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "infra_config/fetch_failed",
        )
    })?))
}
#[derive(Deserialize)]
struct Recovery {
    token: Option<String>,
}
async fn onboard_read(
    State(app): State<App>,
    Query(query): Query<Recovery>,
) -> Result<Json<Value>> {
    Ok(Json(
        config::onboard(&app, query.token.as_deref(), None).await?,
    ))
}
async fn onboard_save(
    State(app): State<App>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>)> {
    Ok((
        StatusCode::CREATED,
        Json(config::onboard(&app, None, Some(body)).await?),
    ))
}

// Keep the privileged API independent from browser sessions. Only a valid,
// unexpired infrastructure token from a current admin can authorize these routes.
struct Infra(Ctx);
impl FromRequestParts<App> for Infra {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        let denied = |msg| Error::new(StatusCode::UNAUTHORIZED, msg);
        let invalid = || denied("infra_token/invalid_token");
        let token = parts
            .headers
            .get(header::AUTHORIZATION)
            .ok_or_else(|| denied("infra_token/authorization_token_missing"))?
            .to_str()
            .ok()
            .and_then(|s| s.strip_prefix("Bearer "))
            .filter(|s| !s.is_empty())
            .ok_or_else(invalid)?;
        let data=sqlx::query_as::<_,(bool,Value)>(r#"WITH accepted AS (
            UPDATE "InfraToken" i SET "updatedOn"=now() FROM "User" u WHERE i.token=$1 AND u.uid=i."creatorUid"
            AND u."isAdmin" AND (i."expiresOn" IS NULL OR i."expiresOn">now()) RETURNING u.uid)
            SELECT false,jsonb_build_object('uid',uid,'isAdmin',true) FROM accepted
            UNION ALL SELECT true,'{}'::jsonb FROM "InfraToken" WHERE token=$1 AND "expiresOn"<=now()"#)
            .bind(token).fetch_optional(&app.db).await?.ok_or_else(invalid)?;
        if data.0 {
            return Err(denied("infra_token/expired"));
        }
        Ok(Infra(Ctx {
            app: app.clone(),
            user: Some(data.1),
        }))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    skip: Option<i64>,
    take: Option<i64>,
    search_string: Option<String>,
}
impl Page {
    fn args(&self) -> Value {
        json!({"skip":self.skip,"take":self.take,"searchString":self.search_string})
    }
}

fn success() -> Json<Value> {
    Json(json!({"message":"true"}))
}

async fn pending(Infra(c): Infra, Query(page): Query<Page>) -> Result<Json<Value>> {
    let rows = super::pending(&c.app, &page.args()).await?;
    Ok(Json(Value::Array(
        rows.into_iter()
            .map(|row| json!({"inviteeEmail":row["inviteeEmail"],"invitedOn":row["invitedOn"]}))
            .collect(),
    )))
}

async fn invite(Infra(c): Infra, Json(body): Json<Value>) -> Result<(StatusCode, Json<Value>)> {
    super::invite(&c.app, c.admin()?, super::arg(&body, "inviteeEmail")?).await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"invitationLink":super::link()})),
    ))
}

async fn revoke(Infra(c): Infra, Json(body): Json<Value>) -> Result<Json<Value>> {
    if body["inviteeEmails"].as_array().is_none_or(Vec::is_empty) {
        return Err(Error::bad("invalid/email"));
    }
    super::revoke_invites(&c.app, &body).await?;
    Ok(success())
}

// Whitelist the REST DTO rather than serializing session-related fields.
fn profile(row: Value) -> Value {
    let mut out = json!({});
    for name in [
        "uid",
        "email",
        "displayName",
        "photoURL",
        "isAdmin",
        "lastLoggedOn",
        "lastActiveOn",
    ] {
        out[name] = row[name].clone();
    }
    out
}

async fn users(Infra(c): Infra, Query(page): Query<Page>) -> Result<Json<Value>> {
    if page.search_string.as_deref() == Some("") {
        return Err(Error::bad("invalid searchString"));
    }
    let users = super::users(&c.app, &page.args()).await?;
    Ok(Json(Value::Array(users.into_iter().map(profile).collect())))
}
async fn user(Infra(c): Infra, Path(uid): Path<String>) -> Result<Json<Value>> {
    Ok(Json(profile(super::get_user(&c.app, &uid).await?)))
}
async fn rename(
    Infra(c): Infra,
    Path(uid): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>> {
    Ok(Json(profile(
        super::rename(&c.app, &uid, super::arg(&body, "displayName")?).await?,
    )))
}
async fn remove(Infra(c): Infra, Path(uid): Path<String>) -> Result<Json<Value>> {
    crate::teams::delete_user(&c, &uid).await?;
    Ok(success())
}
async fn admin_status(
    Infra(c): Infra,
    Path(uid): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>> {
    let admin = body["isAdmin"]
        .as_bool()
        .ok_or_else(|| Error::bad("isAdmin must be a boolean"))?;
    super::set_admin(&c.app, &[uid], admin, false).await?;
    Ok(success())
}
async fn workspaces(Infra(c): Infra, Path(uid): Path<String>) -> Result<Json<Value>> {
    super::get_user(&c.app, &uid).await?;
    Ok(Json(Value::Array(query_scalar(r#"SELECT jsonb_build_object('id',t.id,'name',t.name,'role',m.role,
        'member_count',count(*),'owner_count',count(*) FILTER (WHERE other.role='OWNER'),
        'editor_count',count(*) FILTER (WHERE other.role='EDITOR'),'viewer_count',count(*) FILTER (WHERE other.role='VIEWER'))
        FROM "Team" t JOIN "TeamMember" m ON t.id=m."teamID" AND m."userUid"=$1
        JOIN "TeamMember" other ON t.id=other."teamID"
        GROUP BY t.id,t.name,m.role ORDER BY t.id"#)
        .bind(uid).fetch_all(&c.app.db).await?)))
}
