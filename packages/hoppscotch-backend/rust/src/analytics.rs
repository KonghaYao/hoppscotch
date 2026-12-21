//! The original self-hosted instance counter, opt-in only. Never collect request data.
use crate::{App, admin::config};
use chrono::{Datelike, Utc};
use serde_json::json;
use std::time::Duration;

async fn capture(app: &App) -> anyhow::Result<()> {
    if config(app, "ALLOW_ANALYTICS_COLLECTION").await?.as_deref() != Some("true") {
        return Ok(());
    }
    let Some(id) = config(app, "ANALYTICS_USER_ID").await? else {
        return Ok(());
    };
    let (users, teams): (i64, i64) =
        sqlx::query_as(r#"SELECT (SELECT count(*) FROM "User"), (SELECT count(*) FROM "Team")"#)
            .fetch_one(&app.db)
            .await?;
    let event = json!({
        "api_key":"phc_9CipPajQC22mSkk2wxe2TXsUA0Ysyupe8dt5KQQELqx",
        "distinct_id":id,"event":"sh_instance",
        "properties":{"type":"COMMUNITY","total_user_count":users,"total_workspace_count":teams,"version":env!("CARGO_PKG_VERSION")}
    });
    reqwest::Client::new()
        .post("https://eu.posthog.com/capture/")
        .json(&event)
        .timeout(Duration::from_secs(10))
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}

pub async fn weekly(app: App) {
    loop {
        let now = Utc::now();
        let next = now.date_naive().and_hms_opt(0, 0, 0).unwrap().and_utc()
            + chrono::Duration::days(7 - i64::from(now.weekday().num_days_from_sunday()));
        tokio::time::sleep((next - now).to_std().unwrap()).await;
        if let Err(e) = capture(&app).await {
            eprintln!("Instance analytics failed: {e}");
        }
    }
}
