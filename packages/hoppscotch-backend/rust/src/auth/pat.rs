//! Personal access tokens are restricted to the two CLI read endpoints.
//! Never accept a PAT as an ordinary browser session.
use super::*;
use axum::extract::Path;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Create {
    label: String,
    expiry_in_days: Value,
}

pub(super) async fn create(
    State(app): State<App>,
    headers: HeaderMap,
    payload: Body<Create>,
) -> Result<impl IntoResponse> {
    let uid = authenticated(&app, &headers).await?;
    let input = checked(payload)?;
    if input.label.trim().is_empty() || input.label.encode_utf16().count() < 3 {
        return Err(Error::bad("access_token/label_too_short"));
    }
    let days: Option<i32> = match input.expiry_in_days.as_i64() {
        Some(n @ (7 | 30 | 60 | 90)) => Some(n as i32),
        None if input.expiry_in_days.is_null() => None,
        _ => return Err(Error::bad("access_token/expiry_days_invalid")),
    };
    let secret = Uuid::new_v4().to_string();
    let info: Value = sqlx::query_scalar(
        r#"INSERT INTO "PersonalAccessToken"
        (id,"userUid",label,token,"expiresOn","updatedOn") VALUES
        ($1,$2,$3,$4,now()+make_interval(days => $5),now())
        RETURNING jsonb_build_object('id',id,'label',label,'createdOn',"createdOn",
            'expiresOn',"expiresOn",'lastUsedOn',"updatedOn")"#,
    )
    .bind(id())
    .bind(uid)
    .bind(input.label)
    .bind(&secret)
    .bind(days)
    .fetch_one(&app.db)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"token":format!("pat-{secret}"),"info":info})),
    ))
}

pub(super) async fn revoke(
    State(app): State<App>,
    headers: HeaderMap,
    Query(params): Query<Params>,
) -> Result<Response> {
    let uid = authenticated(&app, &headers).await?;
    let Some(id) = params.get("id").filter(|s| !s.is_empty()) else {
        return Ok(reason("INVALID_ID"));
    };
    let deleted = sqlx::query(r#"DELETE FROM "PersonalAccessToken" WHERE id=$1 AND "userUid"=$2"#)
        .bind(id)
        .bind(uid)
        .execute(&app.db)
        .await?
        .rows_affected();
    if deleted == 0 {
        return Err(Error::missing("access_token/access_token_not_found"));
    }
    Ok(Json(true).into_response())
}

pub(super) async fn list(
    State(app): State<App>,
    headers: HeaderMap,
    Query(params): Query<Params>,
) -> Result<Json<Vec<Value>>> {
    let uid = authenticated(&app, &headers).await?;
    let page = |key: &str| {
        params
            .get(key)
            .and_then(|s| s.parse::<i64>().ok())
            .filter(|n| *n >= 0)
            .ok_or_else(|| Error::bad("Validation failed (numeric string is expected)"))
    };
    let rows = sqlx::query_scalar(
        r#"SELECT jsonb_build_object('id',id,'label',label,'createdOn',"createdOn",
        'expiresOn',"expiresOn",'lastUsedOn',"updatedOn") FROM "PersonalAccessToken"
        WHERE "userUid"=$1 ORDER BY "createdOn" DESC,id LIMIT $2 OFFSET $3"#,
    )
    .bind(uid)
    .bind(page("limit")?)
    .bind(page("offset")?)
    .fetch_all(&app.db)
    .await?;
    Ok(Json(rows))
}

fn reason(code: &str) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({"reason":code}))).into_response()
}

async fn fetch(app: &App, headers: &HeaderMap, id: &str, tree: bool) -> Result<Response> {
    let Some(token) = bearer(headers).and_then(|t| t.strip_prefix("pat-")) else {
        return Ok(reason("TOKEN_INVALID"));
    };
    let mut tx = app.db.begin().await?;
    let data:Option<(String,bool)> = sqlx::query_as(r#"SELECT "userUid",
        ("expiresOn" IS NULL OR "expiresOn">now()) FROM "PersonalAccessToken" WHERE token=$1 FOR UPDATE"#)
        .bind(token).fetch_optional(&mut *tx).await?;
    let Some((uid, valid)) = data else {
        return Ok(reason("TOKEN_INVALID"));
    };
    if !valid {
        return Ok(reason("TOKEN_EXPIRED"));
    }
    let item = if tree {
        load_tree(&mut tx, &uid, id).await?
    } else {
        sqlx::query_scalar(
            r#"SELECT to_jsonb(e) FROM "TeamEnvironment" e
            JOIN "TeamMember" m ON e."teamID"=m."teamID" WHERE e.id=$1 AND m."userUid"=$2"#,
        )
        .bind(id)
        .bind(uid)
        .fetch_optional(&mut *tx)
        .await?
    };
    let Some(item) = item else {
        return Ok(reason("INVALID_ID"));
    };
    sqlx::query(r#"UPDATE "PersonalAccessToken" SET "updatedOn"=now() WHERE token=$1"#)
        .bind(token)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(item).into_response())
}

// One query for the whole tree. Fold the deepest rows into their parents first.
// Keep the CLI's nested 'folders' and stringified 'request' / 'data' fields.
async fn load_tree(conn: &mut PgConnection, uid: &str, root: &str) -> Result<Option<Value>> {
    let rows:Vec<Value> = sqlx::query_scalar(r#"WITH RECURSIVE tree AS (
        SELECT c.*, ARRAY[c.id] AS path FROM "TeamCollection" c JOIN "TeamMember" m
        ON c."teamID"=m."teamID" WHERE c.id=$1 AND m."userUid"=$2
        UNION ALL SELECT c.*,t.path || c.id FROM "TeamCollection" c JOIN tree t
        ON c."parentID"=t.id AND c."teamID"=t."teamID" WHERE NOT c.id=ANY(t.path)
    )
    SELECT jsonb_build_object('id',t.id,'title',t.title,'data',t.data,'parentID',t."parentID",
        'requests',coalesce((SELECT jsonb_agg(jsonb_build_object('id',r.id,'collectionID',r."collectionID",
        'teamID',r."teamID",'title',r.title,'request',r.request) ORDER BY r."orderIndex")
        FROM "TeamRequest" r WHERE r."collectionID"=t.id AND r."teamID"=t."teamID"), '[]'::jsonb))
    FROM tree t ORDER BY cardinality(t.path) DESC,t."orderIndex" ASC"#)
        .bind(root).bind(uid).fetch_all(conn).await?;
    let mut children: HashMap<String, Vec<Value>> = HashMap::new();
    for mut row in rows {
        if !row["data"].is_null() {
            row["data"] = Value::String(row["data"].to_string());
        }
        if let Some(reqs) = row["requests"].as_array_mut() {
            for req in reqs {
                req["request"] = Value::String(req["request"].to_string());
            }
        }
        let key = row["id"].as_str().ok_or_else(internal)?;
        row["folders"] = Value::Array(children.remove(key).unwrap_or_default());
        if row["id"] == root {
            return Ok(Some(row));
        }
        let parent = row["parentID"].as_str().ok_or_else(internal)?.to_owned();
        children.entry(parent).or_default().push(row);
    }
    Ok(None)
}

pub(super) async fn collection(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response> {
    fetch(&app, &headers, &id, true).await
}

pub(super) async fn environment(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response> {
    fetch(&app, &headers, &id, false).await
}
