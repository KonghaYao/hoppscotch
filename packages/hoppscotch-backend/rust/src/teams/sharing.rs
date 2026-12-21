use super::*;
use rand::distributions::{Alphanumeric, DistString};

const NOT_FOUND: &str = "shortcode/not_found";
const BAD_PROPERTIES: &str = "shortcode/properties_invalid_format";
const BAD_REQUEST: &str = "shortcode/request_invalid_format";

fn public(row: Value) -> Value {
    let properties = if row["embedProperties"].is_null() {
        None
    } else {
        Some(row["embedProperties"].to_string())
    };
    json!({"id":row["id"], "createdOn":row["createdOn"],
        "request":row["request"].to_string(), "properties":properties})
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null | Value::Bool(false) => false,
        Value::String(s) => !s.is_empty(),
        Value::Number(n) => n.as_f64() != Some(0.0),
        _ => true,
    }
}

pub(super) async fn read(c: &Ctx, field: &str, a: &Value) -> Result<Value> {
    if field == "shortcode" {
        let row = query_scalar(r#"SELECT to_jsonb(s) FROM "Shortcode" s WHERE id=$1"#)
            .bind(arg(a, "code")?)
            .fetch_optional(&c.app.db)
            .await?
            .ok_or_else(|| Error::missing(NOT_FOUND))?;
        return Ok(public(row));
    }
    let rows = query_scalar(
        r#"SELECT to_jsonb(s) FROM "Shortcode" s
        WHERE "creatorUid"=$1 AND ($2::text IS NULL OR ("createdOn",id) <
            (SELECT "createdOn",id FROM "Shortcode" WHERE "creatorUid"=$1 AND id=$2))
        ORDER BY "createdOn" DESC,id DESC LIMIT $3"#,
    )
    .bind(c.uid()?)
    .bind(a["cursor"].as_str())
    .bind(take(a)?)
    .fetch_all(&c.app.db)
    .await?;
    Ok(Value::Array(rows.into_iter().map(public).collect()))
}

pub(super) async fn write(c: &Ctx, field: &str, a: &Value) -> Result<Value> {
    let uid = c.uid()?;
    let db = &c.app.db;
    let (row, op) = match field {
        "createShortcode" => {
            let request = parse(a, "request").map_err(|_| Error::bad(BAD_REQUEST))?;
            if !truthy(&request) {
                return Err(Error::bad(BAD_REQUEST));
            }
            let properties = if a["properties"].is_null() {
                None
            } else {
                Some(parse(a, "properties").map_err(|_| Error::bad(BAD_PROPERTIES))?)
                    .filter(|v| !v.is_null())
            };
            // Conflict check and insert are one statement. A collision must never overwrite a share.
            let row = loop {
                let code = Alphanumeric.sample_string(&mut rand::rngs::OsRng, 12);
                let new=query_scalar(r#"INSERT INTO "Shortcode" AS s (id,"creatorUid",request,"embedProperties","updatedOn")
                    VALUES ($1,$2,$3,$4,now()) ON CONFLICT (id) DO NOTHING RETURNING to_jsonb(s)"#)
                    .bind(code).bind(uid).bind(&request).bind(&properties).fetch_optional(db).await?;
                if let Some(row) = new {
                    break row;
                }
            };
            (row, "created")
        }
        "updateEmbedProperties" => {
            if arg(a, "properties")?.is_empty() {
                return Err(Error::bad("shortcode/properties_not_found"));
            }
            let properties = parse(a, "properties").map_err(|_| Error::bad(BAD_PROPERTIES))?;
            if !truthy(&properties) {
                return Err(Error::bad(BAD_PROPERTIES));
            }
            let row = query_scalar(
                r#"UPDATE "Shortcode" AS s SET "embedProperties"=$3,"updatedOn"=now()
                WHERE "creatorUid"=$1 AND id=$2 RETURNING to_jsonb(s)"#,
            )
            .bind(uid)
            .bind(arg(a, "code")?)
            .bind(properties)
            .fetch_optional(db)
            .await?
            .ok_or_else(|| Error::missing(NOT_FOUND))?;
            (row, "updated")
        }
        "revokeShortcode" | "revokeShortcodeByAdmin" => {
            let admin = field == "revokeShortcodeByAdmin";
            if admin {
                c.admin()?;
            }
            let row=query_scalar(r#"DELETE FROM "Shortcode" AS s WHERE ("creatorUid"=$1 OR $3) AND id=$2 RETURNING to_jsonb(s)"#)
                .bind(uid).bind(arg(a,"code")?).bind(admin).fetch_optional(db).await?
                .ok_or_else(||Error::missing(NOT_FOUND))?;
            if admin {
                return Ok(json!(true));
            }
            (row, "revoked")
        }
        _ => unreachable!(),
    };
    let result = public(row);
    c.app.emit(&format!("shortcode/{uid}/{op}"), result.clone());
    Ok(if op == "revoked" { json!(true) } else { result })
}
