//! Public and private mock endpoint dispatch. Caddy rewrites subdomain paths
//! to /mock/… and forwards the original Host header.
use super::{
    Workspace,
    matcher::{self, Params, Selection},
    text,
};
use crate::{App, Error, Result, id};
use axum::{
    Json,
    body::{Body, Bytes},
    extract::{ConnectInfo, FromRequest, Request, State},
    http::{
        HeaderMap, HeaderValue, StatusCode,
        header::{self, HeaderName},
    },
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{
    net::SocketAddr,
    time::{Duration, Instant},
};

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

fn target<'a>(host: &'a str, full_path: &'a str) -> Result<(&'a str, &'a str, bool)> {
    let hostname = host.split(':').next().unwrap_or_default();
    let mut parts = hostname.split('.');
    let label = parts.next().unwrap_or_default();
    let rest = full_path.strip_prefix("/mock").unwrap_or(full_path);
    if !label.is_empty()
        && matches!(
            (parts.next(), parts.next()),
            (Some("mock"), Some(_)) | (Some("localhost"), None)
        )
    {
        return Ok((label, rest, true));
    }
    let input = rest.trim_start_matches('/');
    let server = input.split('/').next().unwrap_or_default();
    if server.is_empty() || server == "mock" {
        return Err(Error::bad(
            "Invalid mock server request. Mock server ID not found in subdomain or path.",
        ));
    }
    let path = &input[server.len()..];
    Ok((server, if path.is_empty() { "/" } else { path }, false))
}

async fn authorize(db: &PgPool, subdomain: &str, headers: &HeaderMap) -> Result<Value> {
    let row = sqlx::query_scalar::<_,Value>(r#"
        SELECT to_jsonb(m) FROM "MockServer" m WHERE lower(subdomain)=lower($1) AND "deletedAt" IS NULL"#)
        .bind(subdomain).fetch_optional(db).await?.ok_or_else(||Error::missing(format!("Mock server '{subdomain}' not found")))?;
    if row["isActive"] != true {
        return Err(Error::bad(format!(
            "Mock server '{subdomain}' is currently inactive"
        )));
    }
    if row["isPublic"] != true {
        let invalid = || {
            Error::new(
                StatusCode::UNAUTHORIZED,
                "Invalid or expired API key. Please provide a valid Personal Access Token.",
            )
        };
        let api_key = header(headers, "x-api-key")
            .filter(|s| !s.is_empty())
            .ok_or_else(|| Error::bad("API key is required. Please provide x-api-key header."))?;
        let token = api_key.strip_prefix("pat-").ok_or_else(invalid)?;
        let ws = Workspace::from_row(&row);
        // Only update the token's last-use time if all permission checks succeed.
        let permission = sqlx::query_scalar::<_, String>(
            r#"
            WITH token_info AS (
                SELECT id,
                       CASE
                           WHEN "expiresOn" <= now() THEN 'expired'
                           WHEN $2 AND NOT EXISTS (
                               SELECT 1 FROM "TeamMember"
                               WHERE "teamID"=$3 AND "userUid"=pat."userUid"
                           ) THEN 'not_member'
                           WHEN NOT $2 AND pat."userUid"<>$3 THEN 'not_owner'
                           ELSE 'allowed'
                       END AS permission
                FROM "PersonalAccessToken" pat WHERE token=$1 FOR UPDATE
            ), touch AS (
                UPDATE "PersonalAccessToken" SET "updatedOn"=now()
                WHERE id IN (SELECT id FROM token_info WHERE permission='allowed')
            )
            SELECT permission FROM token_info"#,
        )
        .bind(token)
        .bind(ws.team)
        .bind(ws.key)
        .fetch_optional(db)
        .await?;
        let message = match permission.as_deref() {
            Some("allowed") => return Ok(row),
            Some("expired") => "API key has expired. Please generate a new Personal Access Token.",
            Some("not_member") => {
                "Access denied. You must be a member of the team to access this mock server."
            }
            Some("not_owner") => {
                "Access denied. This Personal Access Token does not have permission to access this mock server."
            }
            _ => return Err(invalid()),
        };
        return Err(Error::new(StatusCode::UNAUTHORIZED, message));
    }
    Ok(row)
}

async fn examples(db: &PgPool, server: &Value) -> Result<Option<Vec<Value>>> {
    let ws = Workspace::from_row(server);
    let (prefix, key) = if ws.team {
        ("Team", "teamID")
    } else {
        ("User", "userUid")
    };
    // Traverse all children in a single query, anchoring both CTE and request
    // to the precise workspace. UNION stops even corrupted cyclic imports.
    let query = format!(
        r#"
        WITH RECURSIVE tree(id) AS (
           SELECT id FROM "{prefix}Collection" WHERE id=$1 AND "{key}"=$2
           UNION SELECT c.id FROM "{prefix}Collection" c
             JOIN tree ON c."parentID"=tree.id WHERE c."{key}"=$2
        )
        SELECT e.val, r.id FROM tree
          LEFT JOIN "{prefix}Request" r ON r."collectionID"=tree.id AND r."{key}"=$2
          LEFT JOIN LATERAL jsonb_array_elements(r."mockExamples"->'examples') AS e(val) ON true
        ORDER BY r."orderIndex",r.id"#
    );
    let rows: Vec<(Option<Value>, Option<String>)> = sqlx::query_as(&query)
        .bind(text(server, "collectionID"))
        .bind(ws.key)
        .fetch_all(db)
        .await?;
    if rows.is_empty() {
        return Ok(None);
    }
    let mut out = Vec::new();
    for (row, request_id) in rows {
        if let (Some(mut ex), Some(rid)) = (row, request_id)
            && ex.is_object()
        {
            if text(&ex, "key").is_empty() {
                ex["key"] = json!(format!("{rid}-{}", text(&ex, "name")));
            }
            out.push(ex);
        }
    }
    Ok(Some(out))
}

fn response_headers(ex: &Value, subdomain: bool, body: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for pair in ex["responseHeaders"].as_array().into_iter().flatten() {
        let Ok(key) = HeaderName::try_from(text(pair, "key")) else {
            continue;
        };
        // Never let a saved response alter cookies, browser protections or HTTP framing.
        if matches!(
            key.as_str(),
            "set-cookie"
                | "content-disposition"
                | "content-security-policy"
                | "x-frame-options"
                | "x-content-type-options"
                | "content-length"
                | "transfer-encoding"
                | "connection"
                | "upgrade"
                | "trailer"
                | "clear-site-data"
                | "service-worker-allowed"
        ) || key.as_str().starts_with("access-control-")
        {
            continue;
        }
        let value = match &pair["value"] {
            Value::String(s) if !s.is_empty() => s.to_owned(),
            Value::Number(n) => n.to_string(),
            _ => continue,
        };
        if let Ok(v) = HeaderValue::try_from(value) {
            headers.insert(key, v);
        }
    }
    if !headers.contains_key(header::CONTENT_TYPE) {
        let mime = if serde_json::from_str::<Value>(body).is_ok() {
            "application/json"
        } else {
            "text/plain"
        };
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    }
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    if !subdomain {
        let mime = header(&headers, "content-type")
            .unwrap_or_default()
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        if matches!(
            mime.as_str(),
            "application/javascript"
                | "application/xhtml+xml"
                | "application/xml"
                | "image/svg+xml"
                | "text/html"
                | "text/javascript"
                | "text/xml"
                | "text/xsl"
        ) || mime.ends_with("+xml")
        {
            headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"));
        }
        headers.insert(
            "content-security-policy",
            HeaderValue::from_static("default-src 'none'; sandbox"),
        );
        headers.insert("x-frame-options", HeaderValue::from_static("DENY"));
    }
    headers
}

fn reply(pick: Selection<'_>, subdomain: bool) -> Response {
    match pick {
        Selection::Missing(message) => (
            StatusCode::NOT_FOUND,
            Json(json!({"error":"Endpoint not found","message":message})),
        )
            .into_response(),
        Selection::Ambiguous => (
            StatusCode::BAD_REQUEST,
            Json(json!({"errors":[{
                "message":"Must provide operationName if query contains multiple operations."
            }]})),
        )
            .into_response(),
        Selection::Example(ex) => {
            let status = StatusCode::from_u16(matcher::status(ex)).unwrap_or(StatusCode::OK);
            let body = text(ex, "responseBody");
            let headers = response_headers(ex, subdomain, body);
            let body = if matches!(status, StatusCode::NO_CONTENT | StatusCode::NOT_MODIFIED) {
                Body::empty()
            } else {
                Body::from(body.to_owned())
            };
            (status, headers, body).into_response()
        }
    }
}

pub(super) fn sensitive(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "authorization" | "proxy-authorization" | "cookie" | "set-cookie" | "x-api-key"
    )
}

fn logged_headers(headers: &HeaderMap) -> Value {
    let mut out = json!({});
    for (key, value) in headers {
        // Reusable credentials may otherwise become readable to every viewer.
        if !sensitive(key.as_str())
            && let Ok(s) = value.to_str()
        {
            out[key.as_str()] = json!(s);
        }
    }
    out
}

pub(super) async fn serve(
    State(app): State<App>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request,
) -> Result<Response> {
    let (parts, body) = request.into_parts();
    let (headers, uri, method) = (parts.headers, parts.uri, parts.method);
    let (subdomain, path, domain_access) =
        target(header(&headers, "host").unwrap_or_default(), uri.path())?;
    let server = authorize(&app.db, subdomain, &headers).await?;
    let start = Instant::now();
    // Read only after authorization, retaining the application's body limit.
    let mut request = Request::new(body);
    *request.extensions_mut() = parts.extensions;
    let raw = match Bytes::from_request(request, &app).await {
        Ok(raw) => raw,
        Err(rejection) => return Ok(rejection.into_response()),
    };
    let query: Params = url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
        .into_owned()
        .collect();
    let body = if !raw.is_empty()
        && header(&headers, "content-type").is_some_and(|s| {
            s.split(';')
                .next()
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"))
        }) {
        serde_json::from_slice::<Value>(&raw)?
    } else {
        json!({})
    };
    drop(raw);
    let path = percent_encoding::percent_decode_str(path).decode_utf8_lossy();
    let examples = examples(&app.db, &server).await?;
    let selected = match &examples {
        Some(values) => matcher::select(values, method.as_str(), &path, &query, &headers, &body),
        None => {
            Selection::Missing("The collection associated with this mock has been deleted.".into())
        }
    };
    let delay = server["delayInMs"].as_u64().unwrap_or_default().min(60000);
    let delay_response = delay > 0 && !matches!(selected, Selection::Missing(_));
    let response = reply(selected, domain_access);
    // A delayed response must not keep the entire collection resident.
    drop(examples);
    if delay_response {
        tokio::time::sleep(Duration::from_millis(delay)).await;
    }
    let elapsed = start.elapsed().as_millis() as i32;
    let mut ip = peer.ip();
    if std::env::var("TRUST_PROXY").as_deref() == Ok("true")
        && let Some(forwarded) = header(&headers, "x-forwarded-for")
            .and_then(|s| s.split(',').next())
            .and_then(|s| s.trim().parse().ok())
    {
        ip = forwarded;
    }
    // A single statement makes the log and aggregate consistent. Logging
    // failures must not replace a valid saved response.
    let log=sqlx::query(r#"
        WITH hit AS (
            UPDATE "MockServer" SET "hitCount"="hitCount"+1,"lastHitAt"=now(),"updatedOn"=now()
            WHERE id=$1 RETURNING id
        )
        INSERT INTO "MockServerLog"(id,"mockServerID","requestMethod","requestPath","requestHeaders","requestBody",
            "requestQuery","responseStatus","responseHeaders","responseTime","ipAddress","userAgent")
        SELECT $2, hit.id, $3,$4,$5,$6,$7,$8,$9,$10,$11,$12 FROM hit"#)
        .bind(text(&server,"id")).bind(id()).bind(method.as_str()).bind(uri.path())
        .bind(logged_headers(&headers)).bind(body).bind((!query.is_empty()).then(||json!(query)))
        .bind(i32::from(response.status().as_u16())).bind(logged_headers(response.headers())).bind(elapsed)
        .bind(ip.to_string()).bind(header(&headers,"user-agent")).execute(&app.db).await;
    if log.is_err() {
        eprintln!("Failed to store mock request log");
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resolve_domain_and_path() {
        assert_eq!(
            target("api.example.org", "/mock/name/foo").unwrap(),
            ("name", "/foo", false)
        );
        assert_eq!(
            target("name.mock.example.org:3170", "/mock/foo").unwrap(),
            ("name", "/foo", true)
        );
        assert_eq!(
            target("name.localhost", "/mock/").unwrap(),
            ("name", "/", true)
        );
        assert!(target("localhost", "/mock/").is_err());
    }

    #[test]
    fn prevent_header_and_mime_overrides() {
        let ex = json!({"responseHeaders":[
            {"key":"Content-Type","value":"TEXT/HTML; charset=utf-8"},
            {"key":"Set-Cookie","value":"bad=1"},
            {"key":"X-Frame-Options","value":"ALLOWALL"},
            {"key":"Content-Length","value":"999"},
            {"key":"X-Custom","value":"yes"}
        ]});
        let h = response_headers(&ex, false, "");
        assert_eq!(h["content-type"], "text/plain");
        assert_eq!(h["x-frame-options"], "DENY");
        assert_eq!(h["x-custom"], "yes");
        assert!(!h.contains_key("set-cookie"));
        assert!(!h.contains_key("content-length"));
        assert_eq!(
            response_headers(&ex, true, "")["content-type"],
            "TEXT/HTML; charset=utf-8"
        );
    }
}
