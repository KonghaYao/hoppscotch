use super::*;

const NO_SETTINGS: &str = "user_settings/not_found";
const NO_ENV: &str = "user_environment/user_env_does_not_exist";
const NO_GLOBAL: &str = "user_environment/global_env_does_not_exist";
const HISTORY_FIELDS: &[&str] = &["request", "responseMetadata"];

pub(super) async fn relation(c: &Ctx, uid: &str, field: &str, a: &Value) -> Result<Value> {
    // A User reached through a TeamMember or invitation is not necessarily the caller.
    if c.uid()? != uid {
        return match field {
            "settings" => Err(Error::missing(NO_SETTINGS)),
            "globalEnvironments" => Err(Error::missing(NO_ENV)),
            _ => Ok(json!([])),
        };
    }
    let db = &c.app.db;
    match field {
        "settings" => {
            let row =
                query_scalar(r#"SELECT to_jsonb(s) FROM "UserSettings" s WHERE "userUid"=$1"#)
                    .bind(uid)
                    .fetch_optional(db)
                    .await?
                    .ok_or_else(|| Error::missing(NO_SETTINGS))?;
            Ok(encode(row, &["properties"]))
        }
        "globalEnvironments" => {
            let row=query_scalar(r#"SELECT to_jsonb(e) FROM "UserEnvironment" e WHERE "userUid"=$1 AND "isGlobal" ORDER BY id LIMIT 1"#)
                .bind(uid).fetch_optional(db).await?.ok_or_else(|| Error::missing(NO_GLOBAL))?;
            Ok(encode(row, &["variables"]))
        }
        "environments" => {
            let rows=query_scalar(r#"SELECT to_jsonb(e) FROM "UserEnvironment" e WHERE "userUid"=$1 AND NOT "isGlobal" ORDER BY id"#)
                .bind(uid).fetch_all(db).await?;
            Ok(encode_list(rows, &["variables"]))
        }
        "RESTHistory" | "GQLHistory" => {
            let rows = query_scalar(
                r#"SELECT to_jsonb(h) FROM "UserHistory" h
                WHERE "userUid"=$1 AND "reqType"=$2::text::"ReqType"
                AND ($3::text IS NULL OR ("executedOn",id) <
                    (SELECT "executedOn",id FROM "UserHistory" WHERE "userUid"=$1 AND id=$3))
                ORDER BY "executedOn" DESC,id DESC LIMIT $4"#,
            )
            .bind(uid)
            .bind(if field == "RESTHistory" {
                "REST"
            } else {
                "GQL"
            })
            .bind(a["cursor"].as_str())
            .bind(take(a)?)
            .fetch_all(db)
            .await?;
            Ok(encode_list(rows, HISTORY_FIELDS))
        }
        _ => unreachable!(),
    }
}

pub(super) async fn update(c: &Ctx, field: &str, a: &Value) -> Result<Value> {
    let uid = c.uid()?;
    let row=if field=="updateDisplayName" {
        let name=arg(a,"updatedDisplayName")?;
        if name.is_empty() { return Err(Error::bad("user/short_display_name")); }
        query_scalar(r#"UPDATE "User" AS u SET "displayName"=$2 WHERE uid=$1 RETURNING to_jsonb(u)"#)
            .bind(uid).bind(name).fetch_optional(&c.app.db).await?
    } else {
        let sql=match arg(a,"sessionType")? {
            "REST"=>r#"UPDATE "User" AS u SET "currentRESTSession"=$2 WHERE uid=$1 RETURNING to_jsonb(u)"#,
            "GQL"=>r#"UPDATE "User" AS u SET "currentGQLSession"=$2 WHERE uid=$1 RETURNING to_jsonb(u)"#,
            _=> return Err(Error::bad("user/update_failed"))
        };
        query_scalar(sql).bind(uid).bind(parse(a,"currentSession")?).fetch_optional(&c.app.db).await?
    }.ok_or_else(|| Error::missing("user/not_found"))?;
    let result = profile(row, true);
    c.app.emit(&format!("user/{uid}/updated"), result.clone());
    Ok(result)
}

pub(super) async fn settings(c: &Ctx, field: &str, a: &Value) -> Result<Value> {
    let uid = c.uid()?;
    if arg(a, "properties")?.is_empty() {
        return Err(Error::bad("user_settings/null_settings"));
    }
    let properties = parse(a, "properties")?;
    let (row, op) = if field == "createUserSettings" {
        let row = query_scalar(
            r#"INSERT INTO "UserSettings" AS s (id, "userUid", properties, "updatedOn")
            VALUES ($1,$2,$3,now()) ON CONFLICT ("userUid") DO NOTHING RETURNING to_jsonb(s)"#,
        )
        .bind(id())
        .bind(uid)
        .bind(properties)
        .fetch_optional(&c.app.db)
        .await?
        .ok_or_else(|| Error::bad("user_settings/settings_already_exists"))?;
        (row, "created")
    } else {
        let row = query_scalar(
            r#"UPDATE "UserSettings" AS s SET properties=$2, "updatedOn"=now()
            WHERE "userUid"=$1 RETURNING to_jsonb(s)"#,
        )
        .bind(uid)
        .bind(properties)
        .fetch_optional(&c.app.db)
        .await?
        .ok_or_else(|| Error::missing(NO_SETTINGS))?;
        (row, "updated")
    };
    let result = encode(row, &["properties"]);
    c.app
        .emit(&format!("user_settings/{uid}/{op}"), result.clone());
    Ok(result)
}

pub(super) async fn environment(c: &Ctx, field: &str, a: &Value) -> Result<Value> {
    let uid = c.uid()?;
    let db = &c.app.db;
    let (row, op) = match field {
        "createUserEnvironment" | "createUserGlobalEnvironment" => {
            let global = field == "createUserGlobalEnvironment";
            let name = if global { None } else { Some(arg(a, "name")?) };
            let mut tx = db.begin().await?;
            if global {
                // There is no partial unique index on isGlobal in the legacy schema.
                // Lock the user before checking, so two tabs cannot both insert one.
                query(r#"SELECT uid FROM "User" WHERE uid=$1 FOR UPDATE"#)
                    .bind(uid)
                    .execute(&mut *tx)
                    .await?;
                if query_scalar::<_,bool>(r#"SELECT EXISTS(SELECT 1 FROM "UserEnvironment" WHERE "userUid"=$1 AND "isGlobal")"#)
                    .bind(uid).fetch_one(&mut *tx).await? {
                    return Err(Error::bad("user_environment/global_env_already_exists"));
                }
            }
            let row = query_scalar(
                r#"INSERT INTO "UserEnvironment" AS e (id,"userUid",name,variables,"isGlobal")
                VALUES ($1,$2,$3,$4,$5) RETURNING to_jsonb(e)"#,
            )
            .bind(id())
            .bind(uid)
            .bind(name)
            .bind(parse(a, "variables")?)
            .bind(global)
            .fetch_one(&mut *tx)
            .await?;
            tx.commit().await?;
            (row, "created")
        }
        "updateUserEnvironment" => {
            let row = query_scalar(
                r#"UPDATE "UserEnvironment" AS e SET name=$3,variables=$4
                WHERE "userUid"=$1 AND id=$2 RETURNING to_jsonb(e)"#,
            )
            .bind(uid)
            .bind(arg(a, "id")?)
            .bind(arg(a, "name")?)
            .bind(parse(a, "variables")?)
            .fetch_optional(db)
            .await?
            .ok_or_else(|| Error::missing(NO_ENV))?;
            (row, "updated")
        }
        "clearGlobalEnvironments" => {
            let row = query_scalar(
                r#"UPDATE "UserEnvironment" AS e SET variables='[]'::jsonb
                WHERE "userUid"=$1 AND id=$2 AND "isGlobal" RETURNING to_jsonb(e)"#,
            )
            .bind(uid)
            .bind(arg(a, "id")?)
            .fetch_optional(db)
            .await?;
            let Some(row) = row else {
                let exists=query_scalar::<_,bool>(r#"SELECT EXISTS(SELECT 1 FROM "UserEnvironment" WHERE "userUid"=$1 AND "isGlobal")"#)
                    .bind(uid).fetch_one(db).await?;
                return Err(Error::bad(if exists {
                    "user_environment/user_env_is_not_global"
                } else {
                    NO_GLOBAL
                }));
            };
            (row, "updated")
        }
        "deleteUserEnvironment" => {
            let env = arg(a, "id")?;
            let row=query_scalar(r#"DELETE FROM "UserEnvironment" AS e WHERE "userUid"=$1 AND id=$2 AND NOT "isGlobal" RETURNING to_jsonb(e)"#)
                .bind(uid).bind(env).fetch_optional(db).await?;
            let Some(row) = row else {
                let is_global=query_scalar::<_,bool>(r#"SELECT EXISTS(SELECT 1 FROM "UserEnvironment" WHERE "userUid"=$1 AND id=$2 AND "isGlobal")"#)
                    .bind(uid).bind(env).fetch_one(db).await?;
                return Err(Error::bad(if is_global {
                    "user_environment/user_env_global_env_deletion_failed"
                } else {
                    NO_ENV
                }));
            };
            (row, "deleted")
        }
        "deleteUserEnvironments" => {
            let count =
                query(r#"DELETE FROM "UserEnvironment" WHERE "userUid"=$1 AND NOT "isGlobal""#)
                    .bind(uid)
                    .execute(db)
                    .await?
                    .rows_affected();
            c.app.emit(
                &format!("user_environment/{uid}/deleted_many"),
                json!(count),
            );
            return Ok(json!(count));
        }
        _ => unreachable!(),
    };
    let result = encode(row, &["variables"]);
    c.app
        .emit(&format!("user_environment/{uid}/{op}"), result.clone());
    Ok(if op == "deleted" { json!(true) } else { result })
}

pub async fn history_enabled(c: &Ctx) -> Result<bool> {
    let setting = crate::admin::config(&c.app, "USER_HISTORY_STORE_ENABLED").await?;
    Ok(matches!(setting.as_deref(), None | Some("true" | "ENABLE")))
}

pub(super) async fn history(c: &Ctx, field: &str, a: &Value) -> Result<Value> {
    if field == "revokeAllUserHistoryByAdmin" {
        c.admin()?;
        query(r#"DELETE FROM "UserHistory""#)
            .execute(&c.app.db)
            .await?;
        c.app.emit("user_history/all/deleted", json!(true));
        return Ok(json!(true));
    }
    let uid = c.uid()?;
    if !history_enabled(c).await? {
        return Err(Error::bad("user_history/feature_flag_disabled"));
    }
    let db = &c.app.db;
    let (row, op) = match field {
        "createUserHistory" => {
            let row=query_scalar(r#"INSERT INTO "UserHistory" AS h (id,"userUid","reqType",request,"responseMetadata","isStarred")
                VALUES ($1,$2,$3::text::"ReqType",$4,$5,false) RETURNING to_jsonb(h)"#)
                .bind(id()).bind(uid).bind(arg(a,"reqType")?).bind(parse(a,"reqData")?).bind(parse(a,"resMetadata")?)
                .fetch_one(db).await?;
            (row, "created")
        }
        "toggleHistoryStarStatus" | "removeRequestFromHistory" => {
            let (sql, op) = if field == "toggleHistoryStarStatus" {
                (
                    r#"UPDATE "UserHistory" AS h SET "isStarred"=NOT "isStarred" WHERE id=$1 AND "userUid"=$2 RETURNING to_jsonb(h)"#,
                    "updated",
                )
            } else {
                (
                    r#"DELETE FROM "UserHistory" AS h WHERE id=$1 AND "userUid"=$2 RETURNING to_jsonb(h)"#,
                    "deleted",
                )
            };
            let row = query_scalar(sql)
                .bind(arg(a, "id")?)
                .bind(uid)
                .fetch_optional(db)
                .await?
                .ok_or_else(|| Error::missing("user_history/history_not_found"))?;
            (row, op)
        }
        "deleteAllUserHistory" => {
            let kind = arg(a, "reqType")?;
            let count = query(
                r#"DELETE FROM "UserHistory" WHERE "userUid"=$1 AND "reqType"=$2::text::"ReqType""#,
            )
            .bind(uid)
            .bind(kind)
            .execute(db)
            .await?
            .rows_affected();
            let result = json!({"reqType":kind,"count":count});
            c.app
                .emit(&format!("user_history/{uid}/deleted_many"), result.clone());
            return Ok(result);
        }
        _ => unreachable!(),
    };
    let result = encode(row, HISTORY_FIELDS);
    c.app
        .emit(&format!("user_history/{uid}/{op}"), result.clone());
    Ok(result)
}
