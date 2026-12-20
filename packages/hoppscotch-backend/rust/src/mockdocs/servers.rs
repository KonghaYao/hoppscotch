use super::{Workspace, page, text};
use crate::{App, Ctx, Error, Result, admin::config, id};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

const MISSING: &str = "mock_server/not_found";
const LOG_MISSING: &str = "mock_server/log_not_found";

struct Urls {
    path: String,
    domain: Option<String>,
    scheme: &'static str,
    suffix: &'static str,
}
impl Urls {
    async fn load(app: &App) -> Result<Self> {
        let api = std::env::var("VITE_BACKEND_API_URL")
            .unwrap_or_else(|_| "http://localhost:3170/v1".to_owned());
        let path = api
            .trim_end_matches('/')
            .rsplit_once('/')
            .map(|(base, _)| base)
            .unwrap_or(&api)
            .to_owned();
        let domain = config(app, "MOCK_SERVER_WILDCARD_DOMAIN")
            .await?
            .filter(|s| !s.is_empty());
        let scheme = if domain.is_some()
            && config(app, "ALLOW_SECURE_COOKIES").await?.as_deref() == Some("true")
        {
            "https"
        } else {
            "http"
        };
        let suffix = if std::env::var("ENABLE_SUBPATH_BASED_ACCESS").as_deref() == Ok("true") {
            "/backend"
        } else {
            ""
        };
        Ok(Self {
            path,
            domain,
            scheme,
            suffix,
        })
    }
    fn cast(&self, mut row: Value) -> Value {
        let slug = text(&row, "subdomain").to_owned();
        row["serverUrlPathBased"] = json!(format!("{}/mock/{slug}", self.path));
        row["serverUrlDomainBased"] = json!(self.domain.as_ref().map(|domain| format!(
            "{}://{slug}.{}{}",
            self.scheme,
            domain.trim_start_matches("*.").trim_end_matches('/'),
            self.suffix
        )));
        row
    }
}

fn validate(input: &Value) -> Result<()> {
    if input["name"].as_str().is_some_and(|s| {
        s.is_empty()
            || s.len() > 255
            || !s
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || " .()[]{}<>_-".contains(c))
    }) || input["delayInMs"]
        .as_i64()
        .is_some_and(|ms| !(0..=60000).contains(&ms))
    {
        return Err(Error::bad("invalid_parameters"));
    }
    Ok(())
}

pub(super) async fn list(c: &Ctx, args: &Value, team: bool) -> Result<Value> {
    let ws = Workspace::list(c, args, team).await?;
    let (skip, take) = page(args)?;
    let rows = sqlx::query_scalar::<_, Value>(
        r#"
        SELECT to_jsonb(m) FROM "MockServer" m
        WHERE "workspaceType"=$1::text::"WorkspaceType" AND "workspaceID"=$2
        AND ("workspaceType"='TEAM' OR "creatorUid"=$2) AND "deletedAt" IS NULL
        ORDER BY "createdOn" DESC, id DESC LIMIT $3 OFFSET $4"#,
    )
    .bind(ws.kind())
    .bind(ws.key)
    .bind(take)
    .bind(skip)
    .fetch_all(&c.app.db)
    .await?;
    let urls = Urls::load(&c.app).await?;
    Ok(rows
        .into_iter()
        .map(|row| urls.cast(row))
        .collect::<Vec<_>>()
        .into())
}

async fn get(c: &Ctx, server_id: &str, write: bool) -> Result<Value> {
    c.uid()?;
    let row = sqlx::query_scalar::<_, Value>(
        r#"
        SELECT to_jsonb(m) FROM "MockServer" m WHERE id=$1 AND "deletedAt" IS NULL"#,
    )
    .bind(server_id)
    .fetch_optional(&c.app.db)
    .await?
    .ok_or_else(|| Error::bad(MISSING))?;
    Workspace::from_row(&row)
        .check(c, &row, write, MISSING)
        .await?;
    Ok(row)
}

pub(super) async fn find(c: &Ctx, server_id: &str) -> Result<Value> {
    let row = get(c, server_id, false).await?;
    Ok(Urls::load(&c.app).await?.cast(row))
}

async fn auto_collection(tx: &mut PgConnection, ws: Workspace<'_>, input: &Value) -> Result<Value> {
    // Share the advisory lock used by all collection mutations, even when the
    // workspace does not yet have a root row to lock.
    let column = if ws.team { "teamID" } else { "userUid" };
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("{column}:{}", ws.key))
        .execute(&mut *tx)
        .await?;
    let collection_id = id();
    let examples = input["autoCreateRequestExample"] == true;
    let data = examples.then(||json!({"auth":{"authType":"inherit","authActive":true},"headers":[],"_ref_id":format!("coll_{}",Uuid::new_v4())}));
    let sql = if ws.team {
        r#"INSERT INTO "TeamCollection" AS c (id,"teamID",title,"data","orderIndex","updatedOn")
            SELECT $1,$2,$3,$4,coalesce(max("orderIndex"),0)+1,now()
            FROM "TeamCollection" WHERE "teamID"=$2 AND "parentID" IS NULL RETURNING to_jsonb(c)"#
    } else {
        r#"INSERT INTO "UserCollection" AS c (id,"userUid",title,"data","orderIndex","updatedOn",type)
            SELECT $1,$2,$3,$4,coalesce(max("orderIndex"),0)+1,now(),'REST'
            FROM "UserCollection" WHERE "userUid"=$2 AND "parentID" IS NULL RETURNING to_jsonb(c)"#
    };
    let mut row: Value = sqlx::query_scalar(sql)
        .bind(&collection_id)
        .bind(ws.key)
        .bind(text(input, "name"))
        .bind(&data)
        .fetch_one(&mut *tx)
        .await?;
    if examples {
        // The original Petstore example, with fresh ref IDs on every import.
        let requests: Vec<Value> = serde_json::from_str(include_str!("petstore.json"))?;
        let sql = if ws.team {
            r#"INSERT INTO "TeamRequest" (id,"teamID","collectionID",title,request,"orderIndex","updatedOn")
                VALUES($1,$2,$3,$4,$5,$6,now())"#
        } else {
            r#"INSERT INTO "UserRequest" (id,"userUid","collectionID",title,request,"orderIndex","updatedOn",type)
                VALUES($1,$2,$3,$4,$5,$6,now(),'REST')"#
        };
        for (index, mut request) in requests.into_iter().enumerate() {
            request["_ref_id"] = json!(format!("req_{}", Uuid::new_v4()));
            sqlx::query(sql)
                .bind(id())
                .bind(ws.key)
                .bind(&collection_id)
                .bind(text(&request, "name"))
                .bind(&request)
                .bind(index as i32 + 1)
                .execute(&mut *tx)
                .await?;
        }
    }
    row["data"] = json!(data.map(|v| v.to_string()));
    if !ws.team {
        row["userID"] = json!(ws.key);
    }
    Ok(row)
}

async fn activity(tx: &mut PgConnection, server_id: &str, action: &str, uid: &str) -> Result<()> {
    sqlx::query(
        r#"
        INSERT INTO "MockServerActivity"(id,"mockServerID",action,"performedBy")
        VALUES ($1,$2,$3::text::"MockServerAction",$4)"#,
    )
    .bind(id())
    .bind(server_id)
    .bind(action)
    .bind(uid)
    .execute(tx)
    .await?;
    Ok(())
}

pub(super) async fn create(c: &Ctx, input: &Value) -> Result<Value> {
    validate(input)?;
    let ws = Workspace::create(c, input).await?;
    let auto = input["autoCreateCollection"] == true;
    let collection = text(input, "collectionID");
    if auto != collection.is_empty() {
        return Err(Error::bad("invalid_parameters"));
    }
    let db = &c.app.db;
    if !auto && ws.collection(db, collection).await?.is_none() {
        return Err(Error::bad("mock_server/invalid_collection"));
    }
    let urls = Urls::load(&c.app).await?;
    let mut tx = db.begin().await?;
    let created = if auto {
        Some(
            auto_collection(&mut tx, ws, input)
                .await
                .map_err(|_| Error::bad("mock_server/collection_creation_failed"))?,
        )
    } else {
        None
    };
    let collection = created
        .as_ref()
        .map(|row| text(row, "id"))
        .unwrap_or(collection);
    let server_id = id();
    let mut result = None;
    for _ in 0..3 {
        // Lowercase DNS-safe label, unique even under case-insensitive lookup.
        let subdomain: String =
            rand::Rng::sample_iter(rand::thread_rng(), rand::distributions::Alphanumeric)
                .take(13)
                .map(|b| char::from(b).to_ascii_lowercase())
                .collect();
        result = sqlx::query_scalar::<_,Value>(r#"
            INSERT INTO "MockServer" AS m (id,name,subdomain,"creatorUid","collectionID","workspaceType","workspaceID","delayInMs","isPublic","updatedOn")
            VALUES ($1,$2,$3,$4,$5,$6::text::"WorkspaceType",$7,$8,$9,now())
            ON CONFLICT (subdomain) DO NOTHING RETURNING to_jsonb(m)"#)
            .bind(&server_id).bind(text(input,"name")).bind(subdomain).bind(c.uid()?)
            .bind(collection).bind(ws.kind()).bind(ws.key)
            .bind(input["delayInMs"].as_i64().unwrap_or_default() as i32)
            .bind(input["isPublic"]==true)
            .fetch_optional(&mut *tx).await?;
        if result.is_some() {
            break;
        }
    }
    let row = result.ok_or_else(|| Error::bad("mock_server/creation_failed"))?;
    activity(&mut tx, &server_id, "CREATED", c.uid()?).await?;
    tx.commit().await?;
    if let Some(collection) = created {
        let topic = if ws.team {
            format!("team_coll/{}/coll_added", ws.key)
        } else {
            format!("user_coll/{}/created", ws.key)
        };
        c.app.emit(&topic, collection);
    }
    Ok(urls.cast(row))
}

pub(super) async fn update(c: &Ctx, server_id: &str, input: &Value) -> Result<Value> {
    validate(input)?;
    get(c, server_id, true).await?;
    let urls = Urls::load(&c.app).await?;
    let mut tx = c.app.db.begin().await?;
    let active: bool = sqlx::query_scalar(
        r#"SELECT "isActive" FROM "MockServer" WHERE id=$1 AND "deletedAt" IS NULL FOR UPDATE"#,
    )
    .bind(server_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| Error::bad(MISSING))?;
    let row: Value = sqlx::query_scalar(
        r#"
        UPDATE "MockServer" AS m SET name=COALESCE($2,name),"delayInMs"=COALESCE($3,"delayInMs"),
        "isActive"=COALESCE($4,"isActive"),"isPublic"=COALESCE($5,"isPublic"),"updatedOn"=now()
        WHERE id=$1 RETURNING to_jsonb(m)"#,
    )
    .bind(server_id)
    .bind(input["name"].as_str())
    .bind(input["delayInMs"].as_i64().map(|v| v as i32))
    .bind(input["isActive"].as_bool())
    .bind(input["isPublic"].as_bool())
    .fetch_one(&mut *tx)
    .await
    .map_err(|_| Error::bad("mock_server/update_failed"))?;
    if row["isActive"] != active {
        activity(
            &mut tx,
            server_id,
            if active { "DEACTIVATED" } else { "ACTIVATED" },
            c.uid()?,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(urls.cast(row))
}

pub(super) async fn delete(c: &Ctx, server_id: &str) -> Result<Value> {
    get(c, server_id, true).await?;
    let mut tx = c.app.db.begin().await?;
    let deleted = sqlx::query(
        r#"
        UPDATE "MockServer" SET "isActive"=false,"deletedAt"=now(),"updatedOn"=now()
        WHERE id=$1 AND "deletedAt" IS NULL"#,
    )
    .bind(server_id)
    .execute(&mut *tx)
    .await?;
    if deleted.rows_affected() != 1 {
        return Err(Error::bad(MISSING));
    }
    activity(&mut tx, server_id, "DELETED", c.uid()?).await?;
    tx.commit().await?;
    Ok(true.into())
}

pub(super) async fn logs(c: &Ctx, args: &Value) -> Result<Value> {
    let server_id = text(args, "mockServerID");
    get(c, server_id, false).await?;
    let (skip, take) = page(args)?;
    let mut rows = sqlx::query_scalar::<_, Value>(
        r#"
        SELECT to_jsonb(l) FROM "MockServerLog" l WHERE "mockServerID"=$1
        ORDER BY "executedAt" DESC, id DESC LIMIT $2 OFFSET $3"#,
    )
    .bind(server_id)
    .bind(take)
    .bind(skip)
    .fetch_all(&c.app.db)
    .await?;
    for row in &mut rows {
        // Rows written before the Rust migration may include private headers.
        if let Some(headers) = row["requestHeaders"].as_object_mut() {
            headers.retain(|key, _| !super::endpoint::sensitive(key));
        }
        for key in [
            "requestHeaders",
            "requestBody",
            "requestQuery",
            "responseHeaders",
            "responseBody",
        ] {
            if !row[key].is_null() {
                row[key] = Value::String(row[key].to_string());
            }
        }
    }
    Ok(rows.into())
}

pub(super) async fn delete_log(c: &Ctx, log_id: &str) -> Result<Value> {
    c.uid()?;
    let db = &c.app.db;
    let row=sqlx::query_scalar::<_,Value>(r#"
        SELECT to_jsonb(m) FROM "MockServerLog" l JOIN "MockServer" m ON m.id=l."mockServerID" WHERE l.id=$1"#)
        .bind(log_id).fetch_optional(db).await?.ok_or_else(||Error::bad(LOG_MISSING))?;
    Workspace::from_row(&row)
        .check(c, &row, true, LOG_MISSING)
        .await?;
    sqlx::query(r#"DELETE FROM "MockServerLog" WHERE id=$1"#)
        .bind(log_id)
        .execute(db)
        .await?;
    Ok(true.into())
}
