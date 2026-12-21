//! Published documentation and mock servers share the workspace of a source collection.
mod docs;
mod endpoint;
mod matcher;
mod servers;

use crate::{App, Ctx, Error, Result};
use axum::{
    Router,
    routing::{any, get},
};
use serde_json::Value;
use sqlx::PgPool;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/v1/published-docs/{slug}", get(docs::latest))
        .route("/v1/published-docs/{slug}/{version}", get(docs::version))
        .route("/mock/", any(endpoint::serve))
        .route("/mock/{*path}", any(endpoint::serve))
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

#[derive(Clone, Copy)]
struct Workspace<'a> {
    team: bool,
    key: &'a str,
}

impl<'a> Workspace<'a> {
    fn from_row(row: &'a Value) -> Self {
        Self {
            team: row["workspaceType"] == "TEAM",
            key: text(row, "workspaceID"),
        }
    }
    fn kind(self) -> &'static str {
        if self.team { "TEAM" } else { "USER" }
    }
    async fn create(c: &'a Ctx, input: &'a Value) -> Result<Self> {
        let uid = c.uid()?;
        match text(input, "workspaceType") {
            "TEAM" => {
                let key = text(input, "workspaceID");
                c.role(key, "EDITOR")
                    .await
                    .map_err(|_| Error::bad("team/invalid_id"))?;
                Ok(Self { team: true, key })
            }
            "USER" => Ok(Self {
                team: false,
                key: uid,
            }),
            _ => Err(Error::bad("invalid_parameters")),
        }
    }

    async fn list(c: &'a Ctx, args: &'a Value, team: bool) -> Result<Self> {
        let uid = c.uid()?;
        let key = if team {
            let id = text(args, "teamID");
            c.role(id, "VIEWER").await?;
            id
        } else {
            uid
        };
        Ok(Self { team, key })
    }

    async fn check(self, c: &Ctx, row: &Value, write: bool, denied: &str) -> Result<()> {
        let uid = c.uid()?;
        if self.team {
            c.role(self.key, if write { "EDITOR" } else { "VIEWER" })
                .await
                .map_err(|_| Error::bad(denied))?;
        } else if self.key != uid || row["creatorUid"] != uid {
            return Err(Error::bad(denied));
        }
        Ok(())
    }

    async fn collection(self, db: &PgPool, collection: &str) -> Result<Option<Value>> {
        let sql = if self.team {
            r#"SELECT jsonb_build_object('id',id,'title',title) FROM "TeamCollection" WHERE id=$1 AND "teamID"=$2"#
        } else {
            r#"SELECT jsonb_build_object('id',id,'title',title) FROM "UserCollection" WHERE id=$1 AND "userUid"=$2"#
        };
        Ok(sqlx::query_scalar(sql)
            .bind(collection)
            .bind(self.key)
            .fetch_optional(db)
            .await?)
    }
}

fn page(args: &Value) -> Result<(i64, i64)> {
    let skip = args["skip"].as_i64().unwrap_or_default();
    let take = args["take"].as_i64().unwrap_or(10);
    if skip < 0 || take < 1 {
        return Err(Error::bad("invalid_parameters"));
    }
    Ok((skip, take))
}

pub async fn resolve(
    c: &Ctx,
    parent: &str,
    field: &str,
    obj: &Value,
    args: &Value,
) -> Result<Option<Value>> {
    let db = &c.app.db;
    let value = match (parent, field) {
        ("MockServer" | "PublishedDocs", "creator") => sqlx::query_scalar::<_, Value>(
            r#"SELECT to_jsonb(u) - 'refreshToken' - 'currentGQLSession' - 'currentRESTSession'
                     FROM "User" u WHERE uid=$1"#,
        )
        .bind(text(obj, "creatorUid"))
        .fetch_optional(db)
        .await?
        .unwrap_or_default(),
        ("MockServer" | "PublishedDocs", "collection") => {
            let collection = Workspace::from_row(obj)
                .collection(db, text(obj, "collectionID"))
                .await?;
            if parent == "PublishedDocs" && collection.is_none() {
                return Err(Error::bad("published_docs/invalid_collection"));
            }
            collection.unwrap_or_default()
        }
        ("PublishedDocs", "versions") => docs::versions(db, text(obj, "slug")).await?.into(),
        ("Query", "publishedDoc") => docs::find(c, text(args, "id")).await?,
        ("Query", "userPublishedDocsList" | "teamPublishedDocsList") => {
            docs::list(c, args, field == "teamPublishedDocsList").await?
        }
        ("Mutation", "createPublishedDoc") => docs::create(c, &args["args"]).await?,
        ("Mutation", "updatePublishedDoc") => {
            docs::update(c, text(args, "id"), &args["args"]).await?
        }
        ("Mutation", "deletePublishedDoc") => docs::delete(c, text(args, "id")).await?,
        ("Query", "myMockServers" | "teamMockServers") => {
            servers::list(c, args, field == "teamMockServers").await?
        }
        ("Query", "mockServer") => servers::find(c, text(args, "id")).await?,
        ("Query", "mockServerLogs") => servers::logs(c, args).await?,
        ("Mutation", "createMockServer") => servers::create(c, &args["input"]).await?,
        ("Mutation", "updateMockServer") => {
            servers::update(c, text(args, "id"), &args["input"]).await?
        }
        ("Mutation", "deleteMockServer") => servers::delete(c, text(args, "id")).await?,
        ("Mutation", "deleteMockServerLog") => servers::delete_log(c, text(args, "logID")).await?,
        _ => return Ok(None),
    };
    Ok(Some(value))
}
