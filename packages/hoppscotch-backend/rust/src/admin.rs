//! Administrator GraphQL operations and the infrastructure management API.
//! Access tokens for the latter are distinct from user access tokens and JWTs.
use crate::{App, Ctx, Error, Result, id};
use serde_json::{Value, json};
use sqlx::{query, query_scalar};
use std::sync::LazyLock;
use uuid::Uuid;

mod config;
mod rest;
pub use config::{config, init};
pub use rest::routes;

fn arg<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args[key]
        .as_str()
        .ok_or_else(|| Error::bad(format!("missing {key}")))
}
fn strings(args: &Value, key: &str) -> Result<Vec<String>> {
    Ok(serde_json::from_value(args[key].clone())?)
}
fn valid_email(value: &str) -> bool {
    static EMAIL: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
        r#"^(([^<>()\[\]\\.,;:\s@"]+(\.[^<>()\[\]\\.,;:\s@"]+)*)|(".+"))@((\[[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3}\])|(([a-zA-Z\-0-9]+\.)+[a-zA-Z]{2,}))$"#
    ).unwrap()
    });
    EMAIL.is_match(value)
}

fn page(args: &Value) -> Result<(i64, i64)> {
    let skip = args["skip"].as_i64().unwrap_or(0);
    let take = args["take"].as_i64().unwrap_or(10);
    if skip < 0 || take < 1 {
        return Err(Error::bad("invalid pagination"));
    }
    Ok((skip, take))
}

// Admin queries return user profiles. Stored sessions and refresh tokens are
// private to their owners and must not be returned through nested resolvers.
async fn get_user(app: &App, uid: &str) -> Result<Value> {
    query_scalar(
        r#"SELECT to_jsonb(u)-'refreshToken'-'currentRESTSession'-'currentGQLSession'
        FROM "User" u WHERE uid=$1"#,
    )
    .bind(uid)
    .fetch_optional(&app.db)
    .await?
    .ok_or_else(|| Error::missing("user/not_found"))
}

async fn users(app: &App, args: &Value) -> Result<Vec<Value>> {
    let (skip, take) = page(args)?;
    Ok(query_scalar(r#"SELECT to_jsonb(u)-'refreshToken'-'currentRESTSession'-'currentGQLSession' FROM "User" u
        WHERE $1='' OR position(lower($1) in lower(email))>0 OR position(lower($1) in lower("displayName"))>0
        ORDER BY "isAdmin" DESC,"displayName",uid OFFSET $2 LIMIT $3"#)
        .bind(args["searchString"].as_str().unwrap_or_default()).bind(skip).bind(take).fetch_all(&app.db).await?)
}

async fn pending(app: &App, args: &Value) -> Result<Vec<Value>> {
    let (skip, take) = page(args)?;
    Ok(query_scalar(
        r#"SELECT to_jsonb(i) FROM "InvitedUsers" i
        WHERE NOT EXISTS (SELECT 1 FROM "User" u WHERE lower(u.email)=lower(i."inviteeEmail"))
        ORDER BY "invitedOn" DESC,"inviteeEmail" OFFSET $1 LIMIT $2"#,
    )
    .bind(skip)
    .bind(take)
    .fetch_all(&app.db)
    .await?)
}

async fn infra(app: &App, field: &str, args: &Value) -> Result<Option<Value>> {
    let (skip, take) = page(args)?;
    let cursor = args["cursor"].as_str();
    let db = &app.db;
    let value=match field {
        "admins" => Value::Array(query_scalar(r#"SELECT to_jsonb(u)-'refreshToken'-'currentRESTSession'-'currentGQLSession'
            FROM "User" u WHERE "isAdmin" ORDER BY uid"#).fetch_all(db).await?),
        "userInfo" => get_user(app,arg(args,"userUid")?).await?,
        "allUsers" => Value::Array(query_scalar(r#"SELECT to_jsonb(u)-'refreshToken'-'currentRESTSession'-'currentGQLSession' FROM "User" u
            WHERE ($1::text IS NULL OR uid>$1) ORDER BY uid LIMIT $2"#).bind(cursor).bind(take).fetch_all(db).await?),
        "allUsersV2" => Value::Array(users(app,args).await?),
        "invitedUsers" => Value::Array(pending(app,args).await?),
        "allTeams" => Value::Array(query_scalar(r#"SELECT to_jsonb(t) FROM "Team" t WHERE ($1::text IS NULL OR id>$1) ORDER BY id LIMIT $2"#)
            .bind(cursor).bind(take).fetch_all(db).await?),
        "allTeamsV2" => Value::Array(query_scalar(r#"SELECT to_jsonb(t) FROM "Team" t
            WHERE position(lower($1) in lower(name))>0 OR position(lower($1) in lower(id))>0
            ORDER BY name,id OFFSET $2 LIMIT $3"#)
            .bind(args["searchString"].as_str().unwrap_or_default()).bind(skip).bind(take).fetch_all(db).await?),
        "teamInfo" => query_scalar(r#"SELECT to_jsonb(t) FROM "Team" t WHERE id=$1"#).bind(arg(args,"teamID")?)
            .fetch_optional(db).await?.ok_or_else(||Error::missing("team/invalid_id"))?,
        "pendingInvitationCountInTeam" => Value::Array(query_scalar(r#"SELECT to_jsonb(i) FROM "TeamInvitation" i WHERE "teamID"=$1 ORDER BY id"#)
            .bind(arg(args,"teamID")?).fetch_all(db).await?),
        "membersCountInTeam"|"collectionCountInTeam"|"requestCountInTeam"|"environmentCountInTeam"|
        "usersCount"|"teamsCount"|"teamRequestsCount"|"teamCollectionsCount" => {
            let table=match field {
                "membersCountInTeam"=>"TeamMember",
                "requestCountInTeam"|"teamRequestsCount"=>"TeamRequest",
                "collectionCountInTeam"|"teamCollectionsCount"=>"TeamCollection",
                "environmentCountInTeam"=>"TeamEnvironment",
                "usersCount"=>"User",
                _=>"Team",
            };
            let mut sql=format!(r#"SELECT count(*) FROM "{table}""#);
            let count=if field.ends_with("InTeam") {
                sql.push_str(r#" WHERE "teamID"=$1"#);
                query_scalar::<_,i64>(&sql).bind(arg(args,"teamID")?).fetch_one(db).await?
            } else { query_scalar::<_,i64>(&sql).fetch_one(db).await? };
            json!(count)
        }
        "allShortcodes"=>Value::Array(query_scalar(r#"SELECT jsonb_build_object(
            'id',s.id,'request',s.request::text,'properties',s."embedProperties"::text,'createdOn',s."createdOn",
            'creator',CASE WHEN u.uid IS NOT NULL THEN jsonb_build_object('uid',u.uid,'email',u.email) END)
            FROM "Shortcode" s LEFT JOIN "User" u ON u.uid=s."creatorUid"
            WHERE ($1::text IS NULL OR lower(u.email)=lower($1))
            AND ($2::text IS NULL OR (s."createdOn",s.id)<(SELECT "createdOn",id FROM "Shortcode" WHERE id=$2))
            ORDER BY s."createdOn" DESC,s.id DESC LIMIT $3"#)
            .bind(args["userEmail"].as_str().filter(|s|!s.is_empty())).bind(cursor).bind(take).fetch_all(db).await?),
        _=>return Ok(None),
    };
    Ok(Some(value))
}

fn link() -> String {
    std::env::var("VITE_BASE_URL").unwrap_or_else(|_| "http://localhost:3000".into())
}

async fn invite(app: &App, uid: &str, invitee: &str) -> Result<Value> {
    let author = get_user(app, uid).await?;
    let email = arg(&author, "email")?;
    if email.eq_ignore_ascii_case(invitee) {
        return Err(Error::bad("email/both_emails_cannot_be_same"));
    }
    if !valid_email(invitee) {
        return Err(Error::bad("invalid/email"));
    }
    let mut tx = app.db.begin().await?;
    query("SELECT pg_advisory_xact_lock(hashtext('infra_invitation/'||lower($1)))")
        .bind(invitee)
        .execute(&mut *tx)
        .await?;
    let invitation:Value=query_scalar(r#"INSERT INTO "InvitedUsers" AS i ("adminUid","adminEmail","inviteeEmail")
        SELECT $1,$2,$3 WHERE NOT EXISTS(SELECT 1 FROM "InvitedUsers" WHERE lower("inviteeEmail")=lower($3))
        ON CONFLICT DO NOTHING RETURNING to_jsonb(i)"#).bind(uid).bind(email).bind(invitee)
        .fetch_optional(&mut *tx).await?.ok_or_else(||Error::bad("admin/user_already_invited"))?;
    // Reserve the address first and release the database connection before
    // waiting for SMTP. This also avoids a pool deadlock during bulk invites.
    tx.commit().await?;
    if crate::auth::user_invitation(app, invitee, &link())
        .await
        .is_err()
    {
        query(
            r#"DELETE FROM "InvitedUsers" WHERE "adminUid"=$1 AND "inviteeEmail"=$2
            AND "invitedOn"=$3::text::timestamptz"#,
        )
        .bind(uid)
        .bind(invitee)
        .bind(arg(&invitation, "invitedOn")?)
        .execute(&app.db)
        .await?;
        return Err(Error::bad("email/failed"));
    }
    app.emit(&format!("admin/{uid}/invited"), invitation.clone());
    Ok(invitation)
}

async fn revoke_invites(app: &App, args: &Value) -> Result<()> {
    let mut emails = strings(args, "inviteeEmails")?;
    if emails.iter().any(|s| !valid_email(s)) {
        return Err(Error::bad("invalid/email"));
    }
    for email in &mut emails {
        email.make_ascii_lowercase();
    }
    query(r#"DELETE FROM "InvitedUsers" WHERE lower("inviteeEmail")=ANY($1)"#)
        .bind(emails)
        .execute(&app.db)
        .await?;
    Ok(())
}

async fn rename(app: &App, uid: &str, name: &str) -> Result<Value> {
    if name.is_empty() {
        return Err(Error::bad("user/short_display_name"));
    }
    let row: Value = query_scalar(
        r#"UPDATE "User" AS u SET "displayName"=$2 WHERE uid=$1
        RETURNING to_jsonb(u)-'refreshToken'-'currentRESTSession'-'currentGQLSession'"#,
    )
    .bind(uid)
    .bind(name)
    .fetch_optional(&app.db)
    .await?
    .ok_or_else(|| Error::missing("user/not_found"))?;
    app.emit(&format!("user/{uid}/updated"), row.clone());
    Ok(row)
}

async fn set_admin(app: &App, uids: &[String], promote: bool, singular: bool) -> Result<()> {
    let mut tx = app.db.begin().await?;
    // Serialize role changes so two concurrent demotions cannot remove the last administrator.
    query("SELECT pg_advisory_xact_lock(hashtext('infra/admin-role'))")
        .execute(&mut *tx)
        .await?;
    if !promote
        && !query_scalar::<_, bool>(
            r#"SELECT EXISTS(SELECT 1 FROM "User" WHERE "isAdmin" AND NOT uid=ANY($1))"#,
        )
        .bind(uids)
        .fetch_one(&mut *tx)
        .await?
    {
        return Err(Error::bad("admin/only_one_admin_account_found"));
    }
    let affected = query(r#"UPDATE "User" SET "isAdmin"=$2 WHERE uid=ANY($1)"#)
        .bind(uids)
        .bind(promote)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if affected == 0 {
        return Err(Error::missing(if singular {
            "user/not_found"
        } else {
            "user/users_not_found"
        }));
    }
    tx.commit().await?;
    Ok(())
}

async fn remove_many(c: &Ctx, args: &Value) -> Result<Value> {
    let users = sqlx::query_as::<_, (String, bool, Option<String>)>(
        r#"SELECT uid,"isAdmin",email FROM "User" WHERE uid=ANY($1)
        ORDER BY "isAdmin" DESC, uid"#,
    )
    .bind(strings(args, "userUIDs")?)
    .fetch_all(&c.app.db)
    .await?;
    if users.is_empty() {
        return Err(Error::missing("user/users_not_found"));
    }
    let mut results = Vec::new();
    for (uid, admin, email) in users {
        let error = if admin {
            Some("admin/admin_can_not_be_deleted".to_owned())
        } else {
            crate::teams::delete_user(c, &uid)
                .await
                .err()
                .map(|e| e.to_string())
        };
        if error.is_none()
            && let Some(email) = email
        {
            query(r#"DELETE FROM "InvitedUsers" WHERE lower("inviteeEmail")=lower($1)"#)
                .bind(email)
                .execute(&c.app.db)
                .await?;
        }
        results.push(json!({"userUID":uid,"isDeleted":error.is_none(),"errorMessage":error}));
    }
    Ok(Value::Array(results))
}

async fn create_token(app: &App, uid: &str, args: &Value) -> Result<Value> {
    let label = arg(args, "label")?;
    if label.trim().is_empty() || label.encode_utf16().count() < 3 {
        return Err(Error::bad("infra_token/label_too_short"));
    }
    let days = args["expiryInDays"].as_i64();
    if !matches!(days, None | Some(7 | 30 | 60 | 90)) {
        return Err(Error::bad("infra_token/expiry_days_invalid"));
    }
    let token = Uuid::new_v4().to_string();
    let info:Value=query_scalar(r#"INSERT INTO "InfraToken" AS t (id,"creatorUid",label,token,"expiresOn","updatedOn")
        VALUES ($1,$2,$3,$4,now()+$5::bigint*interval '1 day',now()) RETURNING
        to_jsonb(t)-'token'-'creatorUid'-'updatedOn'||jsonb_build_object('lastUsedOn',"updatedOn")"#)
        .bind(id()).bind(uid).bind(label).bind(&token).bind(days).fetch_one(&app.db).await?;
    Ok(json!({"token":token,"info":info}))
}

pub async fn resolve(
    c: &Ctx,
    parent: &str,
    field: &str,
    _obj: &Value,
    args: &Value,
) -> Result<Option<Value>> {
    let app = &c.app;
    match (parent, field) {
        ("Query", "proxyAppUrl") => return Ok(Some(config::entry(app, "PROXY_APP_URL").await?)),
        ("Query", "isUserHistoryEnabled") => {
            c.uid()?;
            return Ok(Some(
                config::entry(app, "USER_HISTORY_STORE_ENABLED").await?,
            ));
        }
        ("Query", "isSMTPEnabled") => {
            c.uid()?;
            return Ok(Some(json!(
                config(app, "MAILER_SMTP_ENABLE").await?.as_deref() == Some("true")
            )));
        }
        ("Infra", _) => {
            c.admin()?;
            return infra(app, field, args).await;
        }
        ("Query", "admin" | "infra" | "infraTokens" | "allowedAuthProviders" | "infraConfigs") => {}
        (
            "Mutation",
            "createInfraToken"
            | "revokeInfraToken"
            | "inviteNewUser"
            | "revokeUserInvitationsByAdmin"
            | "removeUserByAdmin"
            | "removeUsersByAdmin"
            | "makeUserAdmin"
            | "makeUsersAdmin"
            | "removeUserAsAdmin"
            | "demoteUsersByAdmin"
            | "updateUserDisplayNameByAdmin"
            | "updateInfraConfigs"
            | "toggleAnalyticsCollection"
            | "resetInfraConfigs"
            | "enableAndDisableSSO"
            | "toggleSMTP"
            | "toggleUserHistoryStore",
        ) => {}
        _ => return Ok(None),
    }
    let uid = c.admin()?;
    let value = match field {
        "admin" => get_user(app, uid).await?,
        "infra" => json!({"executedBy":get_user(app,uid).await?}),
        "allowedAuthProviders" | "infraConfigs" => config::read(app, field, args).await?,
        "infraTokens" => {
            let (skip, take) = page(args)?;
            Value::Array(query_scalar(r#"SELECT to_jsonb(t)-'token'-'creatorUid'-'updatedOn'||
                jsonb_build_object('lastUsedOn',"updatedOn") FROM "InfraToken" t ORDER BY "createdOn" DESC,id OFFSET $1 LIMIT $2"#)
                .bind(skip).bind(take).fetch_all(&app.db).await?)
        }
        "createInfraToken" => create_token(app, uid, args).await?,
        "revokeInfraToken" => {
            let n = query(r#"DELETE FROM "InfraToken" WHERE id=$1"#)
                .bind(arg(args, "id")?)
                .execute(&app.db)
                .await?
                .rows_affected();
            if n == 0 {
                return Err(Error::missing("infra_token/infra_token_not_found"));
            }
            json!(true)
        }
        "inviteNewUser" => invite(app, uid, arg(args, "inviteeEmail")?).await?,
        "revokeUserInvitationsByAdmin" => {
            revoke_invites(app, args).await?;
            json!(true)
        }
        "updateUserDisplayNameByAdmin" => {
            rename(app, arg(args, "userUID")?, arg(args, "displayName")?).await?;
            json!(true)
        }
        "makeUserAdmin" | "removeUserAsAdmin" => {
            set_admin(
                app,
                &[arg(args, "userUID")?.to_owned()],
                field == "makeUserAdmin",
                true,
            )
            .await?;
            json!(true)
        }
        "makeUsersAdmin" | "demoteUsersByAdmin" => {
            set_admin(
                app,
                &strings(args, "userUIDs")?,
                field == "makeUsersAdmin",
                false,
            )
            .await?;
            json!(true)
        }
        "removeUserByAdmin" => {
            crate::teams::delete_user(c, arg(args, "userUID")?).await?;
            json!(true)
        }
        "removeUsersByAdmin" => remove_many(c, args).await?,
        _ => config::mutate(app, field, args).await?,
    };
    Ok(Some(value))
}
