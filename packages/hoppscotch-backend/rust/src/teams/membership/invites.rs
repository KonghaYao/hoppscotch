use super::*;
use regex::Regex;
use std::sync::LazyLock;

const NO_INVITE: &str = "team_invite/no_invite_found";
static EMAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"^(([^<>()\[\]\\.,;:\s@"]+(\.[^<>()\[\]\\.,;:\s@"]+)*)|("[^"\r\n]+"))@((\[[0-9]{1,3}(\.[0-9]{1,3}){3}])|(([a-zA-Z\-0-9]+\.)+[a-zA-Z]{2,}))$"#).unwrap()
});

fn email(s: &str) -> Result<&str> {
    if !EMAIL.is_match(s) {
        return Err(Error::bad("invalid/email"));
    }
    Ok(s)
}

pub(super) async fn view(c: &Ctx, invite: &str) -> Result<Value> {
    c.uid()?;
    let row = query_scalar::<_, Value>(r#"SELECT to_jsonb(i) FROM "TeamInvitation" i WHERE id=$1"#)
        .bind(invite)
        .fetch_optional(&c.app.db)
        .await?
        .ok_or_else(|| Error::missing(NO_INVITE))?;
    let address = c
        .user
        .as_ref()
        .and_then(|u| u["email"].as_str())
        .unwrap_or_default();
    if !address.eq_ignore_ascii_case(arg(&row, "inviteeEmail")?) {
        c.role(arg(&row, "teamID")?, "VIEWER").await?;
    }
    Ok(row)
}

pub(super) async fn create(c: &Ctx, a: &Value) -> Result<Value> {
    let uid = c.uid()?;
    let team = arg(a, "teamID")?;
    let address = email(arg(a, "inviteeEmail")?)?;
    let mut tx = c.app.db.begin().await?;
    let name = lock_team(&mut tx, team).await?;
    require_owner(&mut tx, team, uid).await?;
    if query_scalar::<_, bool>(
        r#"SELECT EXISTS(SELECT 1 FROM "TeamMember" m JOIN "User" u ON m."userUid"=u.uid
        WHERE m."teamID"=$1 AND lower(u.email)=lower($2))"#,
    )
    .bind(team)
    .bind(address)
    .fetch_one(&mut *tx)
    .await?
    {
        return Err(Error::bad("team_invite/already_member"));
    }
    if query_scalar::<_, bool>(
        r#"SELECT EXISTS(SELECT 1 FROM "TeamInvitation"
        WHERE "teamID"=$1 AND lower("inviteeEmail")=lower($2))"#,
    )
    .bind(team)
    .bind(address)
    .fetch_one(&mut *tx)
    .await?
    {
        return Err(Error::bad("team_invite/member_has_invite"));
    }
    let invite = id();
    let row = query_scalar::<_, Value>(
        r#"INSERT INTO "TeamInvitation" AS i (id,"teamID","creatorUid","inviteeEmail","inviteeRole")
        VALUES ($1,$2,$3,$4,$5::text::"TeamAccessRole") RETURNING to_jsonb(i)"#,
    )
    .bind(&invite)
    .bind(team)
    .bind(uid)
    .bind(address)
    .bind(arg(a, "inviteeRole")?)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    c.app
        .emit(&format!("team/{team}/invite_added"), row.clone());
    let by = c
        .user
        .as_ref()
        .and_then(|u| u["displayName"].as_str())
        .unwrap_or("A Hoppscotch User");
    crate::auth::team_invitation(&c.app, address, by, &name, &invite).await?;
    Ok(row)
}

async fn invitation_team(db: &mut PgConnection, invite: &str) -> Result<String> {
    query_scalar(r#"SELECT "teamID" FROM "TeamInvitation" WHERE id=$1"#)
        .bind(invite)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| Error::missing(NO_INVITE))
}

pub(super) async fn revoke(c: &Ctx, invite: &str, admin: bool) -> Result<Value> {
    let mut tx = c.app.db.begin().await?;
    let team = invitation_team(&mut tx, invite).await?;
    lock_team(&mut tx, &team).await?;
    if !admin {
        require_owner(&mut tx, &team, c.uid()?).await?;
    }
    let removed = query(r#"DELETE FROM "TeamInvitation" WHERE id=$1 AND "teamID"=$2"#)
        .bind(invite)
        .bind(&team)
        .execute(&mut *tx)
        .await?;
    if removed.rows_affected() == 0 {
        return Err(Error::missing(NO_INVITE));
    }
    tx.commit().await?;
    c.app
        .emit(&format!("team/{team}/invite_removed"), json!(invite));
    Ok(json!(true))
}

pub(super) async fn join(c: &Ctx, a: &Value, admin: bool) -> Result<Value> {
    let mut tx = c.app.db.begin().await?;
    let (team, member, revoked) = if admin {
        let address = email(arg(a, "userEmail")?)?;
        let uid = query_scalar::<_, String>(
            r#"SELECT uid FROM "User" WHERE lower(email)=lower($1) FOR SHARE"#,
        )
        .bind(address)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| Error::missing(MISSING_USER))?;
        let team = arg(a, "teamID")?.to_owned();
        lock_team(&mut tx, &team).await?;
        let member = add_member(&mut tx, &team, &uid, arg(a, "role")?).await?;
        let revoked=query_scalar::<_,String>(r#"DELETE FROM "TeamInvitation" WHERE "teamID"=$1 AND lower("inviteeEmail")=lower($2) RETURNING id"#)
            .bind(&team).bind(address).fetch_all(&mut *tx).await?;
        (team, member, revoked)
    } else {
        let uid = c.uid()?;
        let invite = arg(a, "inviteID")?;
        let address =
            query_scalar::<_, Option<String>>(r#"SELECT email FROM "User" WHERE uid=$1 FOR SHARE"#)
                .bind(uid)
                .fetch_optional(&mut *tx)
                .await?
                .flatten()
                .ok_or_else(|| Error::missing(MISSING_USER))?;
        let team = invitation_team(&mut tx, invite).await?;
        lock_team(&mut tx, &team).await?;
        // Consume in the same transaction as membership creation. A concurrent
        // acceptance, revocation or mismatched mailbox can never reuse the link.
        let row=query_scalar::<_,Value>(r#"DELETE FROM "TeamInvitation" AS i WHERE id=$1 AND "teamID"=$2 RETURNING to_jsonb(i)"#)
            .bind(invite).bind(&team).fetch_optional(&mut *tx).await?.ok_or_else(||Error::missing(NO_INVITE))?;
        if !address.eq_ignore_ascii_case(arg(&row, "inviteeEmail")?) {
            return Err(Error::bad("team_invite/email_do_not_match"));
        }
        let member = add_member(&mut tx, &team, uid, arg(&row, "inviteeRole")?).await?;
        (team, member, vec![invite.to_owned()])
    };
    tx.commit().await?;
    c.app
        .emit(&format!("team/{team}/member_added"), member.clone());
    for invite in revoked {
        c.app
            .emit(&format!("team/{team}/invite_removed"), json!(invite));
    }
    Ok(member)
}
