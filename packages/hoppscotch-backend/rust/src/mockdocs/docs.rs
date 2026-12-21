//! Versions share a slug per source collection. A non-syncing version freezes the
//! collection and environment. Only public reads materialize live documents.
use super::{Workspace, page, text};
use crate::{App, Ctx, Error, Result, collections, id};
use axum::{
    Json,
    extract::{Path, State},
};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const MISSING: &str = "published_docs/not_found";
const INVALID_COLLECTION: &str = "published_docs/invalid_collection";
const UPDATE_FAILED: &str = "published_docs/update_failed";
const DELETION_FAILED: &str = "published_docs/deletion_failed";

fn add_url(row: &mut Value) {
    let base = std::env::var("VITE_BASE_URL").unwrap_or_else(|_| "http://localhost:3000".into());
    row["url"] = json!(format!(
        "{}/view/{}/{}",
        base.trim_end_matches('/'),
        text(row, "slug"),
        text(row, "version")
    ));
}

fn cast(mut row: Value) -> Value {
    add_url(&mut row);
    for key in ["metadata", "documentTree", "environmentVariables"] {
        if key != "environmentVariables" || !row[key].is_null() {
            row[key] = Value::String(row[key].to_string());
        }
    }
    row
}

pub(super) async fn versions(db: &PgPool, slug: &str) -> Result<Vec<Value>> {
    let mut rows = sqlx::query_scalar::<_, Value>(
        r#"
        SELECT to_jsonb(v) FROM (
          SELECT id,slug,title,version,"autoSync" FROM "PublishedDocs"
          WHERE slug=$1 ORDER BY "autoSync" DESC, "createdOn" DESC, id DESC
        ) v"#,
    )
    .bind(slug)
    .fetch_all(db)
    .await?;
    for row in &mut rows {
        add_url(row);
    }
    Ok(rows)
}

async fn get(c: &Ctx, doc_id: &str, write_error: Option<&str>) -> Result<Value> {
    c.uid()?;
    let row =
        sqlx::query_scalar::<_, Value>(r#"SELECT to_jsonb(d) FROM "PublishedDocs" d WHERE id=$1"#)
            .bind(doc_id)
            .fetch_optional(&c.app.db)
            .await?
            .ok_or_else(|| Error::bad(MISSING))?;
    Workspace::from_row(&row)
        .check(
            c,
            &row,
            write_error.is_some(),
            write_error.unwrap_or(MISSING),
        )
        .await?;
    Ok(row)
}

pub(super) async fn find(c: &Ctx, doc_id: &str) -> Result<Value> {
    Ok(cast(get(c, doc_id, None).await?))
}

pub(super) async fn list(c: &Ctx, args: &Value, team: bool) -> Result<Value> {
    let ws = Workspace::list(c, args, team).await?;
    let (skip, take) = page(args)?;
    let db = &c.app.db;
    let rows = sqlx::query_scalar::<_, Value>(
        r#"
        SELECT to_jsonb(d) FROM "PublishedDocs" d
        WHERE "workspaceType"=$1::text::"WorkspaceType" AND "workspaceID"=$2
          AND ("workspaceType"='TEAM' OR "creatorUid"=$2)
          AND ($3::text IS NULL OR "collectionID"=$3)
        ORDER BY "createdOn" DESC, id DESC LIMIT $4 OFFSET $5"#,
    )
    .bind(ws.kind())
    .bind(ws.key)
    .bind(args["collectionID"].as_str())
    .bind(take)
    .bind(skip)
    .fetch_all(db)
    .await?;

    // One batched check per page, scoped to the owning workspace.
    let ids: Vec<&str> = rows.iter().map(|d| text(d, "collectionID")).collect();
    let sql = if team {
        r#"SELECT id FROM "TeamCollection" WHERE "teamID"=$1 AND id=ANY($2)"#
    } else {
        r#"SELECT id FROM "UserCollection" WHERE "userUid"=$1 AND id=ANY($2)"#
    };
    let existing: std::collections::HashSet<_> = sqlx::query_scalar::<_, String>(sql)
        .bind(ws.key)
        .bind(ids)
        .fetch_all(db)
        .await?
        .into_iter()
        .collect();
    let mut stale = Vec::new();
    let mut output = Vec::new();
    for row in rows {
        if existing.contains(text(&row, "collectionID")) {
            output.push(cast(row));
        } else {
            stale.push(text(&row, "id").to_owned());
        }
    }
    if !stale.is_empty() {
        sqlx::query(r#"DELETE FROM "PublishedDocs" WHERE id=ANY($1) AND "workspaceID"=$2"#)
            .bind(stale)
            .bind(ws.key)
            .execute(db)
            .await?;
    }
    Ok(output.into())
}

async fn environment(
    db: &PgPool,
    ws: Workspace<'_>,
    env_id: Option<&str>,
) -> Result<(Option<String>, Option<Value>)> {
    let Some(env_id) = env_id else {
        return Ok((None, None));
    };
    let (sql, missing) = if ws.team {
        (
            r#"SELECT name,variables,"teamID" FROM "TeamEnvironment" WHERE id=$1"#,
            "team_environment/not_found",
        )
    } else {
        (
            r#"SELECT COALESCE(name,''),variables,"userUid" FROM "UserEnvironment" WHERE id=$1"#,
            "user_environment/not_found",
        )
    };
    let (name, vars, owner): (String, Value, String) = sqlx::query_as(sql)
        .bind(env_id)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| Error::bad(missing))?;
    if owner != ws.key {
        return Err(Error::bad("published_docs/forbidden_environment_access"));
    }
    Ok((Some(name), Some(vars)))
}

fn validate(args: &Value) -> Result<Option<Value>> {
    if args["title"] == ""
        || args["version"].as_str().is_some_and(|s| {
            s.is_empty()
                || !s
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        })
    {
        return Err(Error::bad("invalid_parameters"));
    }
    args["metadata"]
        .as_str()
        .map(|s| serde_json::from_str(s).map_err(|_| Error::bad("json_invalid")))
        .transpose()
}

pub(super) async fn create(c: &Ctx, args: &Value) -> Result<Value> {
    let ws = Workspace::create(c, args).await?;
    let db = &c.app.db;
    let collection = text(args, "collectionID");
    if ws.collection(db, collection).await?.is_none() {
        return Err(Error::bad(INVALID_COLLECTION));
    }
    let metadata = validate(args)?;
    let live = args["autoSync"] == true;
    let tree = if live {
        None
    } else {
        Some(collections::export(db, ws.team, ws.key, collection).await?)
    };
    let env_id = args["environmentID"].as_str();
    let (env_name, env_vars) = environment(db, ws, env_id).await?;

    // Lock the source before looking up its first slug. Concurrent publishers
    // must not create two unrelated URLs for versions of the same collection.
    let mut tx = db.begin().await?;
    let lock = if ws.team {
        r#"SELECT id FROM "TeamCollection" WHERE id=$1 AND "teamID"=$2 FOR UPDATE"#
    } else {
        r#"SELECT id FROM "UserCollection" WHERE id=$1 AND "userUid"=$2 FOR UPDATE"#
    };
    sqlx::query(lock)
        .bind(collection)
        .bind(ws.key)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| Error::bad(INVALID_COLLECTION))?;
    let slug: String = sqlx::query_scalar(
        r#"
        SELECT slug FROM "PublishedDocs" WHERE "workspaceType"=$1::text::"WorkspaceType"
         AND "workspaceID"=$2 AND "collectionID"=$3 ORDER BY "createdOn", id LIMIT 1"#,
    )
    .bind(ws.kind())
    .bind(ws.key)
    .bind(collection)
    .fetch_optional(&mut *tx)
    .await?
    .unwrap_or_else(|| Uuid::new_v4().to_string());
    let row = sqlx::query_scalar::<_,Value>(r#"
        INSERT INTO "PublishedDocs" AS d (id,slug,title,"collectionID","creatorUid",version,"autoSync",
          "workspaceType","workspaceID","documentTree",metadata,"environmentID","environmentName","environmentVariables","updatedOn")
        VALUES ($1,$2,$3,$4,$5,$6,$7,$8::text::"WorkspaceType",$9,$10,$11,$12,$13,$14,now())
        RETURNING to_jsonb(d)"#)
        .bind(id()).bind(slug).bind(text(args,"title")).bind(collection).bind(c.uid()?)
        .bind(text(args,"version")).bind(live).bind(ws.kind()).bind(ws.key)
        .bind(tree).bind(metadata).bind(env_id).bind(env_name).bind(env_vars)
        .fetch_one(&mut *tx).await.map_err(|_|Error::bad("published_docs/creation_failed"))?;
    tx.commit().await?;
    Ok(cast(row))
}

pub(super) async fn update(c: &Ctx, doc_id: &str, args: &Value) -> Result<Value> {
    let row = get(c, doc_id, Some(UPDATE_FAILED)).await?;
    let db = &c.app.db;
    let ws = Workspace::from_row(&row);
    let metadata = validate(args)?;
    let live = args["autoSync"].as_bool();
    let tree = if live == Some(false) && row["autoSync"] == true {
        Some(collections::export(db, ws.team, ws.key, text(&row, "collectionID")).await?)
    } else {
        None
    };
    // Omitted environmentID preserves the snapshot. Explicit null removes it.
    let replace_env = args.get("environmentID").is_some();
    let env_id = args["environmentID"].as_str();
    let (env_name, env_vars) = environment(db, ws, env_id).await?;
    let result = sqlx::query_scalar::<_, Value>(
        r#"
        UPDATE "PublishedDocs" AS d SET
        title=COALESCE($2,title), version=COALESCE($3,version), metadata=COALESCE($4,metadata),
        "autoSync"=COALESCE($5,"autoSync"),
        "documentTree"=CASE WHEN $5 THEN NULL ELSE COALESCE($6,"documentTree") END,
        "environmentID"=CASE WHEN $7 THEN $8 ELSE "environmentID" END,
        "environmentName"=CASE WHEN $7 THEN $9 ELSE "environmentName" END,
        "environmentVariables"=CASE WHEN $7 THEN $10 ELSE "environmentVariables" END,
        "updatedOn"=now() WHERE id=$1 AND "autoSync"=$11 RETURNING to_jsonb(d)"#,
    )
    .bind(doc_id)
    .bind(args["title"].as_str())
    .bind(args["version"].as_str())
    .bind(metadata)
    .bind(live)
    .bind(tree)
    .bind(replace_env)
    .bind(env_id)
    .bind(env_name)
    .bind(env_vars)
    .bind(row["autoSync"] == true)
    .fetch_one(db)
    .await
    .map_err(|_| Error::bad(UPDATE_FAILED))?;
    Ok(cast(result))
}

pub(super) async fn delete(c: &Ctx, doc_id: &str) -> Result<Value> {
    get(c, doc_id, Some(DELETION_FAILED)).await?;
    sqlx::query(r#"DELETE FROM "PublishedDocs" WHERE id=$1"#)
        .bind(doc_id)
        .execute(&c.app.db)
        .await?;
    Ok(true.into())
}

pub(super) async fn latest(
    State(app): State<App>,
    Path(slug): Path<String>,
) -> Result<Json<Value>> {
    public(&app.db, &slug, None).await
}
pub(super) async fn version(
    State(app): State<App>,
    Path((slug, version)): Path<(String, String)>,
) -> Result<Json<Value>> {
    public(&app.db, &slug, Some(&version)).await
}

async fn public(db: &PgPool, slug: &str, version: Option<&str>) -> Result<Json<Value>> {
    let versions = versions(db, slug).await?;
    let selected = versions
        .iter()
        .find(|v| version.is_none_or(|name| v["version"] == name))
        .ok_or_else(|| Error::missing(MISSING))?;
    let mut row: Value = sqlx::query_scalar(
        r#"SELECT to_jsonb(d) FROM "PublishedDocs" d WHERE id=$1 AND slug=$2 AND version=$3"#,
    )
    .bind(text(selected, "id"))
    .bind(slug)
    .bind(text(selected, "version"))
    .fetch_optional(db)
    .await?
    .ok_or_else(|| Error::missing(MISSING))?;

    if row["autoSync"] == true {
        let ws = Workspace::from_row(&row);
        let collection = text(&row, "collectionID");
        if ws.collection(db, collection).await?.is_none() {
            sqlx::query(r#"DELETE FROM "PublishedDocs" WHERE id=$1 AND "autoSync""#)
                .bind(text(&row, "id"))
                .execute(db)
                .await?;
            return Err(Error::missing(if ws.team {
                "team/invalid_coll_id"
            } else {
                "user_coll/not_found"
            }));
        }
        let tree = collections::export(db, ws.team, ws.key, collection).await?;
        if let Some(env_id) = row["environmentID"].as_str() {
            let (name, vars) = environment(db, ws, Some(env_id))
                .await
                .map_err(|e| Error::missing(e.to_string()))?;
            row["environmentName"] = json!(name);
            row["environmentVariables"] = json!(vars);
        }
        row["documentTree"] = tree;
    }
    // Expose only the public DTO, never workspace, creator, or environment IDs.
    if let Some(vars) = row["environmentVariables"].as_array_mut() {
        for var in vars.iter_mut().filter(|var| var["secret"] == true) {
            for key in ["initialValue", "currentValue", "value"] {
                if var.get(key).is_some() {
                    var[key] = json!("");
                }
            }
        }
    }
    let mut output = cast(row);
    output["versions"] = versions.into();
    if let Some(obj) = output.as_object_mut() {
        obj.retain(|k, _| {
            matches!(
                k.as_str(),
                "id" | "slug"
                    | "title"
                    | "version"
                    | "autoSync"
                    | "url"
                    | "documentTree"
                    | "metadata"
                    | "environmentName"
                    | "environmentVariables"
                    | "createdOn"
                    | "updatedOn"
                    | "versions"
            )
        });
    }
    Ok(Json(output))
}
