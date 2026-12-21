//! Team membership, invitations and user-owned data.
//! GraphQL represents several JSONB columns as serialized strings. Convert
//! them once on the way out, including for subscription payloads.
use crate::{App, Ctx, Error, Result, id};
use serde_json::{Value, json};
use sqlx::{PgConnection, query, query_scalar};
use uuid::Uuid;

mod membership;
mod personal;
mod sharing;

pub use membership::delete_user;
pub use personal::history_enabled;

pub fn routes() -> axum::Router<App> {
    axum::Router::new()
}

fn arg<'a>(a: &'a Value, key: &str) -> Result<&'a str> {
    a[key]
        .as_str()
        .ok_or_else(|| Error::bad(format!("missing argument {key}")))
}

fn parse(a: &Value, key: &str) -> Result<Value> {
    serde_json::from_str(arg(a, key)?).map_err(|_| Error::bad("json_invalid"))
}

fn take(a: &Value) -> Result<i64> {
    match a["take"].as_i64().unwrap_or(10) {
        n if n > 0 => Ok(n),
        _ => Err(Error::bad("take must be positive")),
    }
}

fn encode(mut row: Value, fields: &[&str]) -> Value {
    for field in fields {
        row[*field] = Value::String(row[*field].to_string());
    }
    row
}

fn encode_list(rows: Vec<Value>, fields: &[&str]) -> Value {
    Value::Array(rows.into_iter().map(|r| encode(r, fields)).collect())
}

fn profile(mut row: Value, private: bool) -> Value {
    if let Some(o) = row.as_object_mut() {
        o.remove("refreshToken");
    }
    for key in ["currentRESTSession", "currentGQLSession"] {
        row[key] = if private && !row[key].is_null() {
            Value::String(row[key].to_string())
        } else {
            Value::Null
        };
    }
    row
}

pub async fn resolve(
    c: &Ctx,
    parent: &str,
    field: &str,
    obj: &Value,
    a: &Value,
) -> Result<Option<Value>> {
    let value = match (parent, field) {
        ("Query", "me") => profile(c.user.clone().ok_or_else(Error::unauthorized)?, true),
        ("Query", "team" | "myTeams" | "teamsOfUserByAdmin") => {
            membership::list(c, field, a).await?
        }
        ("Query", "teamInvitation") => membership::view_invitation(c, a).await?,
        ("Query", "myShortcodes" | "shortcode") => sharing::read(c, field, a).await?,
        (
            "Mutation",
            "createTeam"
            | "createTeamByAdmin"
            | "deleteTeam"
            | "deleteTeamByAdmin"
            | "renameTeam"
            | "renameTeamByAdmin"
            | "leaveTeam"
            | "removeTeamMember"
            | "removeUserFromTeamByAdmin"
            | "updateTeamAccessRole"
            | "changeUserRoleInTeamByAdmin"
            | "addUserToTeamByAdmin"
            | "createTeamInvitation"
            | "acceptTeamInvitation"
            | "revokeTeamInvitation"
            | "revokeTeamInviteByAdmin",
        ) => membership::mutate(c, field, a).await?,
        (
            "Mutation",
            "createTeamEnvironment"
            | "updateTeamEnvironment"
            | "deleteTeamEnvironment"
            | "deleteAllVariablesFromTeamEnvironment"
            | "createDuplicateEnvironment",
        ) => membership::environment(c, field, a).await?,
        (
            "Mutation",
            "createUserEnvironment"
            | "createUserGlobalEnvironment"
            | "updateUserEnvironment"
            | "deleteUserEnvironment"
            | "deleteUserEnvironments"
            | "clearGlobalEnvironments",
        ) => personal::environment(c, field, a).await?,
        ("Mutation", "createUserSettings" | "updateUserSettings") => {
            personal::settings(c, field, a).await?
        }
        (
            "Mutation",
            "createUserHistory"
            | "toggleHistoryStarStatus"
            | "removeRequestFromHistory"
            | "deleteAllUserHistory"
            | "revokeAllUserHistoryByAdmin",
        ) => personal::history(c, field, a).await?,
        ("Mutation", "updateUserSessions" | "updateDisplayName") => {
            personal::update(c, field, a).await?
        }
        ("Mutation", "deleteUser") => {
            membership::delete_self(c).await?;
            json!(true)
        }
        (
            "Mutation",
            "createShortcode"
            | "revokeShortcode"
            | "updateEmbedProperties"
            | "revokeShortcodeByAdmin",
        ) => sharing::write(c, field, a).await?,
        (
            "Team",
            "members" | "teamMembers" | "myRole" | "ownersCount" | "editorsCount" | "viewersCount"
            | "teamInvitations" | "teamEnvironments",
        ) => membership::relation(c, arg(obj, "id")?, field, a).await?,
        // Lists batch-load public profiles in the membership query. Single
        // membership mutations and subscription events only carry a user ID.
        ("TeamMember", "user") if obj["user"].is_object() => obj["user"].clone(),
        ("TeamMember", "user") | ("TeamInvitation", "creator") => {
            let uid = arg(
                obj,
                if parent == "TeamMember" {
                    "userUid"
                } else {
                    "creatorUid"
                },
            )?;
            let row = query_scalar::<_, Value>(
                r#"SELECT to_jsonb(u) - 'refreshToken'
                    - 'currentRESTSession' - 'currentGQLSession'
                FROM "User" u WHERE uid=$1"#,
            )
            .bind(uid)
            .fetch_optional(&c.app.db)
            .await?
            .ok_or_else(|| Error::missing("user/not_found"))?;
            profile(row, false)
        }
        ("TeamInvitation", "team") => {
            query_scalar(r#"SELECT to_jsonb(t) FROM "Team" t WHERE t.id=$1"#)
                .bind(arg(obj, "teamID")?)
                .fetch_optional(&c.app.db)
                .await?
                .ok_or_else(|| Error::missing("team/invalid_id"))?
        }
        (
            "User",
            "settings" | "globalEnvironments" | "environments" | "RESTHistory" | "GQLHistory",
        ) => personal::relation(c, arg(obj, "uid")?, field, a).await?,
        // Ignore sessions supplied by other resolvers for users other than the caller.
        ("User", "currentRESTSession" | "currentGQLSession")
            if !c.uid().is_ok_and(|uid| obj["uid"] == uid) =>
        {
            Value::Null
        }
        _ => return Ok(None),
    };
    Ok(Some(value))
}
