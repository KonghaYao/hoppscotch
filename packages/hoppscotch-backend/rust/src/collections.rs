//! User and team trees share storage rules. Resolve the workspace from the
//! authenticated session or the object itself, then scope every SQL operation
//! (including reads of parents and next siblings) to that workspace.
use crate::{App, Ctx, Error, Result, id};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::HeaderMap,
    routing::get,
};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use std::collections::HashMap;
mod ordering;
mod transfer;
pub use transfer::export;

#[derive(Clone, Copy, PartialEq)]
enum Item {
    Collection,
    Request,
}
use Item::*;
impl Item {
    fn parent(self) -> &'static str {
        match self {
            Collection => "parentID",
            Request => "collectionID",
        }
    }
    fn payload(self) -> &'static str {
        match self {
            Collection => "data",
            Request => "request",
        }
    }
}

struct Workspace {
    team: bool,
    owner: String,
}
type Events = Vec<(String, Value)>;

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

fn as_model(mut row: Value) -> Value {
    if let Some(data) = row.get_mut("data")
        && !data.is_null()
        && !data.is_string()
    {
        *data = Value::String(data.to_string());
    }
    // mockExamples duplicates potentially large parts of the request and is
    // used by mock matching only, never by collection responses or events.
    if let Some(object) = row.as_object_mut() {
        object.remove("mockExamples");
    }
    if let Some(request) = row.get_mut("request") {
        *request = Value::String(request.to_string());
    }
    if row.get("userUid").is_some() {
        row["userID"] = row["userUid"].clone();
    }
    row
}

impl Workspace {
    fn column(&self) -> &'static str {
        if self.team { "teamID" } else { "userUid" }
    }
    fn table(&self, item: Item) -> &'static str {
        match (self.team, item) {
            (true, Collection) => "TeamCollection",
            (true, Request) => "TeamRequest",
            (false, Collection) => "UserCollection",
            (false, Request) => "UserRequest",
        }
    }
    fn missing(&self, item: Item) -> Error {
        Error::missing(match (self.team, item) {
            (true, Collection) => "team_coll/collection_not_found",
            (true, Request) => "team_req/not_found",
            (false, Collection) => "user_coll/not_found",
            (false, Request) => "user_request/not_found",
        })
    }
    fn check_type(&self, item: Item, row: &Value, ty: Option<&str>) -> Result<()> {
        if !self.team && ty.is_some_and(|t| row["type"] != t) {
            return Err(Error::bad(if item == Request {
                "user_request/type_mismatch"
            } else {
                "user_coll/type_mismatch"
            }));
        }
        Ok(())
    }
    fn topic(&self, item: Item, action: &str) -> String {
        let channel = match (self.team, item) {
            (true, Collection) => "team_coll",
            (true, Request) => "team_req",
            (false, Collection) => "user_coll",
            (false, Request) => "user_request",
        };
        let prefix = if !self.team {
            ""
        } else if item == Request {
            "req_"
        } else {
            "coll_"
        };
        let suffix = match (self.team, item, action) {
            (true, Collection, "created") => "added",
            (true, Collection, "deleted") => "removed",
            _ => action,
        };
        format!("{channel}/{}/{prefix}{suffix}", self.owner)
    }

    async fn authorize(c: &Ctx, team: bool, write: bool, a: &Value) -> Result<Self> {
        let uid = c.uid()?;
        if !team {
            return Ok(Self {
                team,
                owner: uid.to_owned(),
            });
        }
        let owner = if let Some(tid) = a["teamID"].as_str() {
            tid.to_owned()
        } else if let Some(rid) = a["requestID"].as_str() {
            sqlx::query_scalar::<_, String>(r#"SELECT "teamID" FROM "TeamRequest" WHERE id=$1"#)
                .bind(rid)
                .fetch_optional(&c.app.db)
                .await?
                .ok_or_else(|| Error::missing("team_req/not_found"))?
        } else {
            sqlx::query_scalar::<_, String>(r#"SELECT "teamID" FROM "TeamCollection" WHERE id=$1"#)
                .bind(s(a, "collectionID"))
                .fetch_optional(&c.app.db)
                .await?
                .ok_or_else(|| Error::missing("team/invalid_coll_id"))?
        };
        c.role(&owner, if write { "EDITOR" } else { "VIEWER" })
            .await
            .map_err(|error| {
                // Object-specific guards have distinct public error codes.
                if a["teamID"].is_string() {
                    return error;
                }
                match error.message.as_str() {
                    "team/member_not_found" => Error::new(error.status, "team_req/not_member"),
                    "team/not_required_role" if a["requestID"].is_string() => {
                        Error::new(error.status, "team_req/not_required_role")
                    }
                    "team/not_required_role" => Error::forbidden(),
                    _ => error,
                }
            })?;
        Ok(Self { team, owner })
    }

    async fn lock(&self, db: &mut PgConnection, uid: &str) -> Result<()> {
        // A row lock on siblings would miss the first insert into an empty
        // folder. A workspace transaction lock also serializes cycle checks.
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(format!("{}:{}", self.column(), self.owner))
            .execute(&mut *db)
            .await?;
        if self.team {
            let member = sqlx::query(r#"SELECT id FROM "TeamMember" WHERE "teamID"=$1 AND "userUid"=$2 AND role IN ('EDITOR','OWNER') FOR SHARE"#)
                .bind(&self.owner).bind(uid).fetch_optional(db).await?;
            if member.is_none() {
                return Err(Error::forbidden());
            }
        }
        Ok(())
    }

    async fn get(&self, db: &mut PgConnection, item: Item, key: &str) -> Result<Value> {
        let sql = format!(
            r#"SELECT to_jsonb(t)-'mockExamples' FROM "{}" t WHERE "{}"=$1 AND id=$2"#,
            self.table(item),
            self.column()
        );
        let row = sqlx::query_scalar::<_, Value>(&sql)
            .bind(&self.owner)
            .bind(key)
            .fetch_optional(db)
            .await?;
        row.map(as_model).ok_or_else(|| self.missing(item))
    }

    async fn list(
        &self,
        db: &mut PgConnection,
        item: Item,
        parent: Option<&str>,
        ty: Option<&str>,
        args: &Value,
    ) -> Result<Value> {
        let take = args["take"].as_i64().unwrap_or(10);
        if take < 1 {
            return Err(Error::bad("invalid_parameters"));
        }
        let filter = if self.team {
            "$3::text IS NULL"
        } else {
            r#"($3::text IS NULL OR "type"::text=$3)"#
        };
        let p = item.parent();
        // Cursor must be in the same result set. Tie-break with id for
        // requests listed across several collections sharing orderIndex.
        let sql = format!(
            r#"
          WITH visible AS NOT MATERIALIZED (
            SELECT id, "orderIndex" AS pos FROM "{}"
            WHERE "{}"=$1 AND ("{p}" IS NOT DISTINCT FROM $2::text OR ($2 IS NULL AND $4))
              AND {filter} AND ($5::text IS NULL OR strpos(title,$5)>0)
          )
          SELECT to_jsonb(t)-'mockExamples' FROM visible v JOIN "{}" t ON t.id=v.id
          WHERE $6::text IS NULL OR (v.pos,v.id) > (SELECT pos,id FROM visible WHERE id=$6)
          ORDER BY v.pos,v.id LIMIT $7"#,
            self.table(item),
            self.column(),
            self.table(item)
        );
        let rows = sqlx::query_scalar::<_, Value>(&sql)
            .bind(&self.owner)
            .bind(parent)
            .bind(ty)
            .bind(item == Request)
            .bind(args["searchTerm"].as_str())
            .bind(args["cursor"].as_str())
            .bind(take)
            .fetch_all(db)
            .await?;
        Ok(Value::Array(rows.into_iter().map(as_model).collect()))
    }

    fn title(&self, title: &str) -> Result<()> {
        if title.trim().is_empty() {
            return Err(Error::bad(if self.team {
                "team_coll/short_title"
            } else {
                "user_coll/short_title"
            }));
        }
        Ok(())
    }

    fn decode(&self, item: Item, raw: Option<&str>) -> Result<Option<Value>> {
        let msg = if item == Request {
            "json_invalid"
        } else if self.team {
            "team_coll/team_coll_data_invalid"
        } else {
            "user_coll/user_coll_data_invalid"
        };
        raw.map(|v| serde_json::from_str(v).map_err(|_| Error::bad(msg)))
            .transpose()
    }

    async fn insert(
        &self,
        db: &mut PgConnection,
        item: Item,
        parent: Option<&str>,
        ty: Option<&str>,
        title: &str,
        payload: Option<Value>,
    ) -> Result<Value> {
        self.title(title)?;
        let table = self.table(item);
        let column = self.column();
        let (type_column, type_value) = if self.team {
            ("", "")
        } else {
            (r#", "type""#, r#", $6::text::"ReqType""#)
        };
        let sql = format!(
            r#"
           INSERT INTO "{table}" AS t (id,"{column}","{p}",title,"{payload_key}","updatedOn","orderIndex"{type_column})
           SELECT $1,$2::text,$3::text,$4,$5::jsonb,now(),coalesce(max("orderIndex"),0)+1{type_value}
           FROM "{table}" WHERE "{column}"=$2 AND "{p}" IS NOT DISTINCT FROM $3
           RETURNING to_jsonb(t)"#,
            p = item.parent(),
            payload_key = item.payload()
        );
        let mut query = sqlx::query_scalar::<_, Value>(&sql)
            .bind(id())
            .bind(&self.owner)
            .bind(parent)
            .bind(title)
            .bind(payload);
        if !self.team {
            query = query.bind(ty);
        }
        Ok(as_model(query.fetch_one(db).await?))
    }

    async fn update(
        &self,
        db: &mut PgConnection,
        item: Item,
        key: &str,
        title: Option<&str>,
        payload: Option<Value>,
    ) -> Result<Value> {
        if let Some(t) = title {
            self.title(t)?;
        }
        let sql = format!(
            r#"
            UPDATE "{}" t SET title=coalesce($3,title), "{p}"=coalesce($4::jsonb,"{p}"),"updatedOn"=now()
            WHERE "{}"=$1 AND id=$2 RETURNING to_jsonb(t)"#,
            self.table(item),
            self.column(),
            p = item.payload()
        );
        let row = sqlx::query_scalar::<_, Value>(&sql)
            .bind(&self.owner)
            .bind(key)
            .bind(title)
            .bind(payload)
            .fetch_optional(db)
            .await?;
        row.map(as_model).ok_or_else(|| self.missing(item))
    }

    async fn remove(&self, db: &mut PgConnection, item: Item, key: &str) -> Result<Value> {
        let sql = format!(
            r#"DELETE FROM "{}" t WHERE "{}"=$1 AND id=$2 RETURNING to_jsonb(t)"#,
            self.table(item),
            self.column()
        );
        let old = sqlx::query_scalar::<_, Value>(&sql)
            .bind(&self.owner)
            .bind(key)
            .fetch_optional(&mut *db)
            .await?
            .ok_or_else(|| self.missing(item))?;
        self.close_gap(db, item, &old).await?;
        Ok(if self.team {
            old["id"].clone()
        } else {
            as_model(old)
        })
    }
}

/// Only root operation names declared by the collection and request resolvers.
fn is_team(field: &str) -> Option<bool> {
    Some(match field {
        "rootCollectionsOfTeam"
        | "collection"
        | "exportCollectionToJSON"
        | "exportCollectionsToJSON"
        | "request"
        | "searchForRequest"
        | "requestsInCollection"
        | "createRootCollection"
        | "createChildCollection"
        | "updateTeamCollection"
        | "renameCollection"
        | "deleteCollection"
        | "moveCollection"
        | "updateCollectionOrder"
        | "duplicateTeamCollection"
        | "importCollectionsFromJSON"
        | "sortTeamCollections"
        | "createRequestInCollection"
        | "updateRequest"
        | "deleteRequest"
        | "updateLookUpRequestOrder"
        | "moveRequest" => true,

        "rootRESTUserCollections"
        | "rootGQLUserCollections"
        | "userCollection"
        | "exportUserCollectionsToJSON"
        | "exportUserCollectionToJSON"
        | "userRequest"
        | "userRESTRequests"
        | "userGQLRequests"
        | "createRESTRootUserCollection"
        | "createGQLRootUserCollection"
        | "createRESTChildUserCollection"
        | "createGQLChildUserCollection"
        | "renameUserCollection"
        | "updateUserCollection"
        | "deleteUserCollection"
        | "moveUserCollection"
        | "updateUserCollectionOrder"
        | "importUserCollectionsFromJSON"
        | "duplicateUserCollection"
        | "sortUserCollections"
        | "createRESTUserRequest"
        | "createGQLUserRequest"
        | "updateRESTUserRequest"
        | "updateGQLUserRequest"
        | "deleteUserRequest"
        | "moveUserRequest" => false,
        _ => return None,
    })
}

fn req_type(field: &str) -> Option<&'static str> {
    if field.contains("REST") {
        Some("REST")
    } else if field.contains("GQL") {
        Some("GQL")
    } else {
        None
    }
}

pub async fn resolve(
    c: &Ctx,
    parent: &str,
    field: &str,
    obj: &Value,
    a: &Value,
) -> Result<Option<Value>> {
    if !matches!(parent, "Query" | "Mutation") {
        return relation(c, parent, field, obj, a).await;
    }
    let Some(team) = is_team(field) else {
        return Ok(None);
    };
    let write = parent == "Mutation";
    let ws = Workspace::authorize(c, team, write, a).await?;
    if !write {
        let mut db = c.app.db.acquire().await?;
        return Ok(Some(ws.read(&mut db, field, a).await?));
    }
    let mut tx = c.app.db.begin().await?;
    ws.lock(&mut tx, c.uid()?).await?;
    let mut events = Vec::new();
    let value = ws.write(&mut tx, field, a, &mut events).await?;
    tx.commit().await?;
    for (topic, payload) in events {
        c.app.emit(&topic, payload);
    }
    Ok(Some(value))
}

async fn relation(
    c: &Ctx,
    parent: &str,
    field: &str,
    obj: &Value,
    a: &Value,
) -> Result<Option<Value>> {
    let team = match (parent, field) {
        ("UserCollection" | "UserRequest", "user") => {
            c.uid()?;
            return Ok(c.user.clone());
        }
        ("UserCollection", "childrenREST" | "childrenGQL" | "parent" | "requests") => false,
        ("TeamCollection", "parent" | "team" | "children")
        | ("TeamRequest", "collection" | "team") => true,
        _ => return Ok(None),
    };
    let ws = Workspace::authorize(c, team, false, obj).await?;
    let mut db = c.app.db.acquire().await?;
    Ok(Some(match field {
        "team" => {
            sqlx::query_scalar::<_, Value>(r#"SELECT to_jsonb(t) FROM "Team" t WHERE id=$1"#)
                .bind(&ws.owner)
                .fetch_one(&mut *db)
                .await?
        }
        "parent" => match obj["parentID"].as_str() {
            None => Value::Null,
            Some(key) => ws.get(&mut db, Collection, key).await?,
        },
        "collection" => ws.get(&mut db, Collection, s(obj, "collectionID")).await?,
        "requests" => {
            ws.list(
                &mut db,
                Request,
                obj["id"].as_str(),
                obj["type"].as_str(),
                a,
            )
            .await?
        }
        _ => {
            ws.list(&mut db, Collection, obj["id"].as_str(), req_type(field), a)
                .await?
        }
    }))
}

impl Workspace {
    async fn read(&self, db: &mut PgConnection, field: &str, a: &Value) -> Result<Value> {
        let ty = req_type(field);
        let cid = a["collectionID"].as_str();
        match field {
            "rootCollectionsOfTeam" | "rootRESTUserCollections" | "rootGQLUserCollections" => {
                self.list(db, Collection, None, ty, a).await
            }
            "userCollection" | "collection" => {
                self.get(
                    db,
                    Collection,
                    s(
                        a,
                        if self.team {
                            "collectionID"
                        } else {
                            "userCollectionID"
                        },
                    ),
                )
                .await
            }
            "request" | "userRequest" => {
                self.get(
                    db,
                    Request,
                    s(a, if self.team { "requestID" } else { "id" }),
                )
                .await
            }
            "searchForRequest"
            | "requestsInCollection"
            | "userRESTRequests"
            | "userGQLRequests" => self.list(db, Request, cid, ty, a).await,
            "exportCollectionToJSON"
            | "exportCollectionsToJSON"
            | "exportUserCollectionsToJSON"
            | "exportUserCollectionToJSON" => {
                let ty = a["collectionType"].as_str();
                let mut tree = self.trees(db, cid, ty).await?;
                let mut payload = if cid.is_some() {
                    tree.pop().ok_or_else(|| self.missing(Collection))?
                } else {
                    Value::Array(tree)
                };
                if field == "exportUserCollectionsToJSON" {
                    if cid.is_some() && payload["data"].is_null() {
                        payload["data"] = json!("null");
                    }
                    Ok(json!({"exportedCollection":payload.to_string(),"collectionType":ty}))
                } else {
                    Ok(Value::String(payload.to_string()))
                }
            }
            _ => Err(Error::bad("invalid_parameters")),
        }
    }

    async fn write(
        &self,
        db: &mut PgConnection,
        field: &str,
        a: &Value,
        events: &mut Events,
    ) -> Result<Value> {
        let ty = req_type(field);
        let cid = s(
            a,
            if self.team {
                "collectionID"
            } else {
                "userCollectionID"
            },
        );
        let rid = s(a, if self.team { "requestID" } else { "id" });
        let input = if self.team { &a["data"] } else { a };
        let (item, action, row) = match field {
            "createRootCollection"
            | "createChildCollection"
            | "createRESTRootUserCollection"
            | "createGQLRootUserCollection"
            | "createRESTChildUserCollection"
            | "createGQLChildUserCollection" => {
                let parent = if field.contains("Child") {
                    a[if self.team {
                        "collectionID"
                    } else {
                        "parentUserCollectionID"
                    }]
                    .as_str()
                } else {
                    None
                };
                if let Some(key) = parent {
                    let row = self.get(db, Collection, key).await?;
                    self.check_type(Collection, &row, ty)?;
                }
                let title = s(
                    a,
                    if field == "createChildCollection" {
                        "childTitle"
                    } else {
                        "title"
                    },
                );
                let data = self.decode(Collection, a["data"].as_str())?;
                (
                    Collection,
                    "created",
                    self.insert(db, Collection, parent, ty, title, data).await?,
                )
            }
            "renameUserCollection"
            | "updateUserCollection"
            | "renameCollection"
            | "updateTeamCollection" => {
                let data = self.decode(Collection, a["data"].as_str())?;
                (
                    Collection,
                    "updated",
                    self.update(db, Collection, cid, a["newTitle"].as_str(), data)
                        .await?,
                )
            }
            "deleteCollection" | "deleteUserCollection" => (
                Collection,
                "deleted",
                self.remove(db, Collection, cid).await?,
            ),
            "deleteRequest" | "deleteUserRequest" => {
                (Request, "deleted", self.remove(db, Request, rid).await?)
            }
            "createRequestInCollection" | "createRESTUserRequest" | "createGQLUserRequest" => {
                if self.team && input["teamID"] != self.owner {
                    return Err(Error::bad("team/invalid_id"));
                }
                let key = s(a, "collectionID");
                let coll = self.get(db, Collection, key).await?;
                self.check_type(Request, &coll, ty)?;
                let body = self
                    .decode(Request, input["request"].as_str())?
                    .ok_or_else(|| Error::bad("json_invalid"))?;
                (
                    Request,
                    "created",
                    self.insert(db, Request, Some(key), ty, s(input, "title"), Some(body))
                        .await?,
                )
            }
            "updateRequest" | "updateRESTUserRequest" | "updateGQLUserRequest" => {
                let req = self.get(db, Request, rid).await?;
                self.check_type(Request, &req, ty)?;
                let body = self.decode(Request, input["request"].as_str())?;
                (
                    Request,
                    "updated",
                    self.update(db, Request, rid, input["title"].as_str(), body)
                        .await?,
                )
            }
            "sortTeamCollections" | "sortUserCollections" => return self.sort(db, a, events).await,
            "moveCollection"
            | "moveUserCollection"
            | "updateUserCollectionOrder"
            | "updateCollectionOrder" => return self.move_collection(db, field, a, events).await,
            "moveUserRequest" | "updateLookUpRequestOrder" | "moveRequest" => {
                return self.move_request(db, field, a, events).await;
            }
            "importCollectionsFromJSON"
            | "importUserCollectionsFromJSON"
            | "duplicateUserCollection"
            | "duplicateTeamCollection" => {
                return self
                    .import(db, field.starts_with("duplicate"), a, events)
                    .await;
            }
            _ => return Err(Error::bad("invalid_parameters")),
        };
        events.push((self.topic(item, action), row.clone()));
        Ok(if action == "deleted" {
            json!(true)
        } else {
            row
        })
    }
}

pub fn routes() -> Router<App> {
    Router::new().route("/v1/team-collection/search/{team_id}", get(search))
}

async fn search(
    State(app): State<App>,
    headers: HeaderMap,
    Path(team_id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Json<Value>> {
    let ctx = app.context(&headers).await?;
    ctx.role(&team_id, "VIEWER").await?;
    let text = q
        .get("searchQuery")
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| Error::bad("invalid_parameters"))?;
    let number = |key: &str, default: i64| {
        q.get(key)
            .map(|v| v.parse::<i64>())
            .transpose()
            .map(|n| n.unwrap_or(default))
            .map_err(|_| Error::bad("invalid_parameters"))
    };
    let take = number("take", 10)?;
    let skip = number("skip", 0)?;
    if take < 1 || skip < 0 {
        return Err(Error::bad("invalid_parameters"));
    }
    let offset = (skip - 1)
        .max(0)
        .checked_mul(take)
        .ok_or_else(|| Error::bad("invalid_parameters"))?;
    // Pagination is per type. The client walks a linked list of ancestors
    // starting at the nearest parent rather than a flat breadcrumb list.
    let mut results = Vec::new();
    let trgm = sqlx::query_scalar::<_, bool>(
        "SELECT to_regprocedure('similarity(text,text)') IS NOT NULL",
    )
    .fetch_one(&app.db)
    .await?;
    let rank = if trgm {
        "similarity(title,$2)"
    } else {
        "length(title)"
    };
    for (table, p, kind, method) in [
        ("TeamCollection", "parentID", "collection", "NULL::text"),
        (
            "TeamRequest",
            "collectionID",
            "request",
            "request->>'method'",
        ),
    ] {
        let sql = format!(
            r#"
        WITH RECURSIVE matches AS (
            SELECT id,title,"{p}" AS parent,{method} AS method,{rank} AS rank FROM "{table}"
            WHERE "teamID"=$1 AND strpos(lower(title),lower($2))>0
            ORDER BY rank,id LIMIT $3 OFFSET $4
        ), ancestors(root,id,parent,title,depth) AS (
            SELECT m.id,c.id,c."parentID",c.title,1 FROM matches m JOIN "TeamCollection" c ON c.id=m.parent WHERE c."teamID"=$1
            UNION ALL
            SELECT a.root,c.id,c."parentID",c.title,a.depth+1 FROM ancestors a JOIN "TeamCollection" c ON c.id=a.parent
            WHERE c."teamID"=$1 AND a.depth < 128
        )
        SELECT m.id,m.title,m.method,
               (SELECT jsonb_agg(jsonb_build_object('id',a.id,'title',a.title) ORDER BY depth DESC) FROM ancestors a WHERE a.root=m.id)
        FROM matches m ORDER BY m.rank,m.id"#
        );
        let rows = sqlx::query_as::<_, (String, String, Option<String>, Option<Value>)>(&sql)
            .bind(&team_id)
            .bind(text)
            .bind(take)
            .bind(offset)
            .fetch_all(&app.db)
            .await?;
        for (key, title, method, parents) in rows {
            let mut path = json!([]);
            if let Some(Value::Array(items)) = parents {
                for mut node in items {
                    node["type"] = json!("collection");
                    node["path"] = path;
                    path = Value::Array(vec![node]);
                }
            }
            let mut node = json!({"id":key,"title":title,"type":kind});
            node["path"] = path;
            if kind == "request" {
                node["method"] = json!(method);
            }
            results.push(node);
        }
    }
    Ok(Json(json!({"data":results})))
}
