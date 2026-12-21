use super::*;

mod invites;

const MISSING_TEAM: &str = "team/invalid_id";
const MISSING_MEMBER: &str = "team/member_not_found";
const MISSING_USER: &str = "user/not_found";
const LAST_OWNER: &str = "team/only_one_owner";
const ENV_NOT_FOUND: &str = "team_environment/not_found";

pub(super) async fn list(c: &Ctx, field: &str, a: &Value) -> Result<Value> {
    let db = &c.app.db;
    let uid = match field {
        "team" => {
            let team = arg(a, "teamID")?;
            c.role(team, "VIEWER").await?;
            return Ok(
                query_scalar(r#"SELECT to_jsonb(t) FROM "Team" t WHERE id=$1"#)
                    .bind(team)
                    .fetch_optional(db)
                    .await?
                    .unwrap_or(Value::Null),
            );
        }
        "teamsOfUserByAdmin" => {
            c.admin()?;
            let uid = arg(a, "userUid")?;
            if !query_scalar::<_, bool>(r#"SELECT EXISTS(SELECT 1 FROM "User" WHERE uid=$1)"#)
                .bind(uid)
                .fetch_one(db)
                .await?
            {
                return Err(Error::missing(MISSING_USER));
            }
            uid
        }
        _ => c.uid()?,
    };
    let rows = query_scalar(
        r#"SELECT to_jsonb(t) FROM "Team" t JOIN "TeamMember" m ON m."teamID"=t.id
        WHERE m."userUid"=$1 AND ($2::text IS NULL OR t.id > (SELECT id FROM "Team" WHERE id=$2))
        ORDER BY t.id LIMIT $3"#,
    )
    .bind(uid)
    .bind(a["cursor"].as_str())
    .bind(take(a)?)
    .fetch_all(db)
    .await?;
    Ok(Value::Array(rows))
}

pub(super) async fn relation(c: &Ctx, team: &str, field: &str, a: &Value) -> Result<Value> {
    let uid = c.uid()?;
    let db = &c.app.db;
    if field == "myRole" {
        let role = query_scalar::<_, String>(
            r#"SELECT role::text FROM "TeamMember" WHERE "teamID"=$1 AND "userUid"=$2"#,
        )
        .bind(team)
        .bind(uid)
        .fetch_optional(db)
        .await?;
        return Ok(json!(role));
    }
    // Invitation previews may expose the team name to a non-member, but must
    // not grant access to users, outstanding invitations or environment secrets.
    if c.admin().is_err() {
        c.role(team, "VIEWER").await?;
    }
    match field {
        "members" | "teamMembers" => {
            let rows = query_scalar(
                r#"SELECT jsonb_build_object(
                       'membershipID', m.id, 'role', m.role, 'userUid', m."userUid",
                       'user', jsonb_build_object(
                           'uid', u.uid, 'email', u.email, 'displayName', u."displayName",
                           'photoURL', u."photoURL", 'isAdmin', u."isAdmin",
                           'createdOn', u."createdOn", 'lastActiveOn', u."lastActiveOn",
                           'lastLoggedOn', u."lastLoggedOn"))
                   FROM "TeamMember" m JOIN "User" u ON u.uid=m."userUid"
                   WHERE m."teamID"=$1 AND ($2::text IS NULL OR m.id >
                       (SELECT id FROM "TeamMember" WHERE id=$2 AND "teamID"=$1))
                   ORDER BY m.id LIMIT $3"#,
            )
            .bind(team)
            .bind(a["cursor"].as_str())
            .bind((field == "members").then_some(10_i64))
            .fetch_all(db)
            .await?;
            Ok(Value::Array(rows))
        }
        "ownersCount" | "editorsCount" | "viewersCount" => {
            let role = match field {
                "ownersCount" => "OWNER",
                "editorsCount" => "EDITOR",
                _ => "VIEWER",
            };
            let count=query_scalar::<_,i64>(r#"SELECT count(*) FROM "TeamMember" WHERE "teamID"=$1 AND role=$2::text::"TeamAccessRole""#)
                .bind(team).bind(role).fetch_one(db).await?;
            Ok(json!(count))
        }
        "teamInvitations" => Ok(Value::Array(
            query_scalar(
                r#"SELECT to_jsonb(i) FROM "TeamInvitation" i WHERE "teamID"=$1 ORDER BY id"#,
            )
            .bind(team)
            .fetch_all(db)
            .await?,
        )),
        "teamEnvironments" => Ok(encode_list(
            query_scalar(
                r#"SELECT to_jsonb(e) FROM "TeamEnvironment" e WHERE "teamID"=$1 ORDER BY id"#,
            )
            .bind(team)
            .fetch_all(db)
            .await?,
            &["variables"],
        )),
        _ => unreachable!(),
    }
}

// Serialize membership changes with the same team lock before counting
// owners. This also covers admin operations and account deletion.
async fn lock_team(db: &mut PgConnection, team: &str) -> Result<String> {
    query_scalar(r#"SELECT name FROM "Team" WHERE id=$1 FOR UPDATE"#)
        .bind(team)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| Error::missing(MISSING_TEAM))
}

async fn role(db: &mut PgConnection, team: &str, uid: &str) -> Result<Option<String>> {
    Ok(
        query_scalar(r#"SELECT role::text FROM "TeamMember" WHERE "teamID"=$1 AND "userUid"=$2"#)
            .bind(team)
            .bind(uid)
            .fetch_optional(db)
            .await?,
    )
}

async fn require_owner(db: &mut PgConnection, team: &str, uid: &str) -> Result<()> {
    match role(db, team, uid).await?.as_deref() {
        Some("OWNER") => Ok(()),
        Some(_) => Err(Error::bad("team/not_required_role")),
        None => Err(Error::missing(MISSING_MEMBER)),
    }
}

async fn add_member(db: &mut PgConnection, team: &str, uid: &str, new_role: &str) -> Result<Value> {
    query_scalar(
        r#"INSERT INTO "TeamMember" (id,"teamID","userUid",role)
        VALUES ($1,$2,$3,$4::text::"TeamAccessRole") ON CONFLICT ("teamID","userUid") DO NOTHING
        RETURNING jsonb_build_object('membershipID',id,'userUid',"userUid",'role',role)"#,
    )
    .bind(Uuid::new_v4().to_string())
    .bind(team)
    .bind(uid)
    .bind(new_role)
    .fetch_optional(db)
    .await?
    .ok_or_else(|| Error::bad("team_invite/already_member"))
}

async fn create(c: &Ctx, uid: &str, name: &str) -> Result<Value> {
    if name.trim().is_empty() {
        return Err(Error::bad("team/name_invalid"));
    }
    let mut tx = c.app.db.begin().await?;
    // TeamMember.userUid has no foreign key in the original schema.
    query_scalar::<_, String>(r#"SELECT uid FROM "User" WHERE uid=$1 FOR KEY SHARE"#)
        .bind(uid)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| Error::missing(MISSING_USER))?;
    let team = id();
    query(r#"INSERT INTO "Team" (id,name) VALUES ($1,$2)"#)
        .bind(&team)
        .bind(name)
        .execute(&mut *tx)
        .await?;
    add_member(&mut tx, &team, uid, "OWNER").await?;
    tx.commit().await?;
    Ok(json!({"id":team,"name":name}))
}

pub(super) async fn view_invitation(c: &Ctx, a: &Value) -> Result<Value> {
    invites::view(c, arg(a, "inviteID")?).await
}

pub(super) async fn mutate(c: &Ctx, field: &str, a: &Value) -> Result<Value> {
    let admin = field.ends_with("ByAdmin");
    let user = if admin { c.admin()? } else { c.uid()? };
    match field {
        "createTeam" | "createTeamByAdmin" => {
            return create(
                c,
                if admin { arg(a, "userUid")? } else { user },
                arg(a, "name")?,
            )
            .await;
        }
        "createTeamInvitation" => return invites::create(c, a).await,
        "acceptTeamInvitation" | "addUserToTeamByAdmin" => return invites::join(c, a, admin).await,
        "revokeTeamInvitation" | "revokeTeamInviteByAdmin" => {
            return invites::revoke(c, arg(a, "inviteID")?, admin).await;
        }
        _ => {}
    }
    let team = arg(a, "teamID")?;
    let mut tx = c.app.db.begin().await?;
    lock_team(&mut tx, team).await?;
    if !admin && field != "leaveTeam" {
        require_owner(&mut tx, team, user).await?;
    }
    match field {
        "renameTeam" | "renameTeamByAdmin" => {
            let name = arg(a, "newName")?;
            if name.trim().is_empty() {
                return Err(Error::bad("team/name_invalid"));
            }
            query(r#"UPDATE "Team" SET name=$2 WHERE id=$1"#)
                .bind(team)
                .bind(name)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            Ok(json!({"id":team,"name":name}))
        }
        "deleteTeam" | "deleteTeamByAdmin" => {
            query(r#"DELETE FROM "Team" WHERE id=$1"#)
                .bind(team)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            Ok(json!(true))
        }
        _ => {
            let uid = match field {
                "leaveTeam" => user,
                "changeUserRoleInTeamByAdmin" => arg(a, "userUID")?,
                _ => arg(a, "userUid")?,
            };
            let next = match field {
                "updateTeamAccessRole" | "changeUserRoleInTeamByAdmin" => Some(arg(a, "newRole")?),
                "leaveTeam" | "removeTeamMember" | "removeUserFromTeamByAdmin" => None,
                _ => unreachable!(),
            };
            let current = role(&mut tx, team, uid).await?.ok_or_else(|| {
                Error::missing(if next.is_some() {
                    MISSING_MEMBER
                } else {
                    "team/invalid_id_or_user"
                })
            })?;
            if current == "OWNER" && next != Some("OWNER") {
                let other=query_scalar::<_,bool>(r#"SELECT EXISTS(SELECT 1 FROM "TeamMember" WHERE "teamID"=$1 AND role='OWNER' AND "userUid"<>$2)"#)
                    .bind(team).bind(uid).fetch_one(&mut *tx).await?;
                if !other {
                    return Err(Error::bad(LAST_OWNER));
                }
            }
            if let Some(new_role) = next {
                let member=query_scalar::<_,Value>(r#"UPDATE "TeamMember" SET role=$3::text::"TeamAccessRole"
                    WHERE "teamID"=$1 AND "userUid"=$2 RETURNING jsonb_build_object('membershipID',id,'userUid',"userUid",'role',role)"#)
                    .bind(team).bind(uid).bind(new_role).fetch_one(&mut *tx).await?;
                tx.commit().await?;
                c.app
                    .emit(&format!("team/{team}/member_updated"), member.clone());
                Ok(member)
            } else {
                query(r#"DELETE FROM "TeamMember" WHERE "teamID"=$1 AND "userUid"=$2"#)
                    .bind(team)
                    .bind(uid)
                    .execute(&mut *tx)
                    .await?;
                tx.commit().await?;
                c.app
                    .emit(&format!("team/{team}/member_removed"), json!(uid));
                Ok(json!(true))
            }
        }
    }
}

pub(super) async fn environment(c: &Ctx, field: &str, a: &Value) -> Result<Value> {
    let uid = c.uid()?;
    let mut tx = c.app.db.begin().await?;
    let new = field == "createTeamEnvironment";
    let team = if new {
        arg(a, "teamID")?.to_owned()
    } else {
        query_scalar::<_, String>(r#"SELECT "teamID" FROM "TeamEnvironment" WHERE id=$1"#)
            .bind(arg(a, "id")?)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| Error::missing(ENV_NOT_FOUND))?
    };
    lock_team(&mut tx, &team).await?;
    match role(&mut tx, &team, uid).await?.as_deref() {
        Some("OWNER" | "EDITOR") => {}
        Some(_) => return Err(Error::bad("team/not_required_role")),
        None => {
            return Err(Error::missing(if new {
                MISSING_MEMBER
            } else {
                "team_environment/not_team_member"
            }));
        }
    }
    let (row, op) = match field {
        "createTeamEnvironment" | "updateTeamEnvironment" => {
            let name = arg(a, "name")?;
            if name.trim().is_empty() {
                return Err(Error::bad("team_environment/short_name"));
            }
            let (sql, env, op) = if new {
                (
                    r#"INSERT INTO "TeamEnvironment" AS e (id,"teamID",name,variables) VALUES ($1,$2,$3,$4) RETURNING to_jsonb(e)"#,
                    id(),
                    "created",
                )
            } else {
                (
                    r#"UPDATE "TeamEnvironment" AS e SET name=$3,variables=$4 WHERE id=$1 AND "teamID"=$2 RETURNING to_jsonb(e)"#,
                    arg(a, "id")?.to_owned(),
                    "updated",
                )
            };
            let row = query_scalar(sql)
                .bind(env)
                .bind(&team)
                .bind(name)
                .bind(parse(a, "variables")?)
                .fetch_optional(&mut *tx)
                .await?;
            (row, op)
        }
        "createDuplicateEnvironment" => {
            let row = query_scalar(
                r#"INSERT INTO "TeamEnvironment" AS e (id,"teamID",name,variables)
                SELECT $3,"teamID",name || ' - Duplicate',variables FROM "TeamEnvironment"
                WHERE id=$1 AND "teamID"=$2 RETURNING to_jsonb(e)"#,
            )
            .bind(arg(a, "id")?)
            .bind(&team)
            .bind(id())
            .fetch_optional(&mut *tx)
            .await?;
            (row, "created")
        }
        "deleteTeamEnvironment" | "deleteAllVariablesFromTeamEnvironment" => {
            let (sql, op) = if field == "deleteTeamEnvironment" {
                (
                    r#"DELETE FROM "TeamEnvironment" AS e WHERE id=$1 AND "teamID"=$2 RETURNING to_jsonb(e)"#,
                    "deleted",
                )
            } else {
                (
                    r#"UPDATE "TeamEnvironment" AS e SET variables='[]'::jsonb WHERE id=$1 AND "teamID"=$2 RETURNING to_jsonb(e)"#,
                    "updated",
                )
            };
            let row = query_scalar(sql)
                .bind(arg(a, "id")?)
                .bind(&team)
                .fetch_optional(&mut *tx)
                .await?;
            (row, op)
        }
        _ => unreachable!(),
    };
    let result = encode(
        row.ok_or_else(|| Error::missing(ENV_NOT_FOUND))?,
        &["variables"],
    );
    tx.commit().await?;
    c.app
        .emit(&format!("team_environment/{team}/{op}"), result.clone());
    Ok(if op == "deleted" { json!(true) } else { result })
}

pub async fn delete_user(c: &Ctx, uid: &str) -> Result<()> {
    c.admin()?;
    delete_account(c, uid, true).await
}

pub(super) async fn delete_self(c: &Ctx) -> Result<()> {
    delete_account(c, c.uid()?, false).await
}

async fn delete_account(c: &Ctx, uid: &str, by_admin: bool) -> Result<()> {
    let mut tx = c.app.db.begin().await?;
    let row =
        query_scalar::<_, Value>(r#"SELECT to_jsonb(u) FROM "User" u WHERE uid=$1 FOR UPDATE"#)
            .bind(uid)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| Error::missing(MISSING_USER))?;
    if by_admin && row["isAdmin"] == true {
        return Err(Error::bad("user/is_admin"));
    }
    // Lock in a stable order for concurrent deletes across shared teams.
    query(
        r#"SELECT t.id FROM "Team" t JOIN "TeamMember" m ON m."teamID"=t.id
        WHERE m."userUid"=$1 ORDER BY t.id FOR UPDATE OF t"#,
    )
    .bind(uid)
    .execute(&mut *tx)
    .await?;
    let sole=query_scalar::<_,bool>(r#"SELECT EXISTS(SELECT 1 FROM "TeamMember" m WHERE m."userUid"=$1 AND m.role='OWNER'
        AND NOT EXISTS(SELECT 1 FROM "TeamMember" o WHERE o."teamID"=m."teamID" AND o.role='OWNER' AND o."userUid"<>$1))"#)
        .bind(uid).fetch_one(&mut *tx).await?;
    if sole {
        return Err(Error::bad("user/is_owner"));
    }
    let teams = query_scalar::<_, String>(
        r#"DELETE FROM "TeamMember" WHERE "userUid"=$1 RETURNING "teamID""#,
    )
    .bind(uid)
    .fetch_all(&mut *tx)
    .await?;
    query(r#"DELETE FROM "Shortcode" WHERE "creatorUid"=$1"#)
        .bind(uid)
        .execute(&mut *tx)
        .await?;
    query(r#"DELETE FROM "User" WHERE uid=$1"#)
        .bind(uid)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    for team in teams {
        c.app
            .emit(&format!("team/{team}/member_removed"), json!(uid));
    }
    c.app
        .emit(&format!("user/{uid}/deleted"), profile(row, true));
    Ok(())
}
