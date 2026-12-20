//! Database-backed infrastructure settings. Keep the legacy iv:ciphertext
//! representation so existing installations do not need a key rotation.
use super::{App, Error, Result, Value, id, json};
use aes::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
use sqlx::{PgConnection, Postgres, Transaction};
use std::{collections::BTreeMap, env};
use uuid::Uuid;

const PROVIDERS: &str = "VITE_ALLOWED_AUTH_PROVIDERS";
const HISTORY: &str = "USER_HISTORY_STORE_ENABLED";
const SMTP: &str = "MAILER_SMTP_ENABLE";
const SETUP: &str = "IS_FIRST_TIME_INFRA_SETUP";
const ANALYTICS: &str = "ALLOW_ANALYTICS_COLLECTION";
const INVALID: &str = "infra_config/invalid_input";
const DISALLOWED: &str = "infra_config/operation_not_allowed";
const NOT_CONFIGURED: &str = "infra_config/service_not_configured";
const BAD_KEY: &str = "Invalid DATA_ENCRYPTION_KEY or encrypted setting";
const ALL: &[&str] = &[
    "ONBOARDING_COMPLETED",
    "ONBOARDING_RECOVERY_TOKEN",
    "JWT_SECRET",
    "SESSION_SECRET",
    "SESSION_COOKIE_NAME",
    "TOKEN_SALT_COMPLEXITY",
    "MAGIC_LINK_TOKEN_VALIDITY",
    "REFRESH_TOKEN_VALIDITY",
    "ACCESS_TOKEN_VALIDITY",
    "ALLOW_SECURE_COOKIES",
    "RATE_LIMIT_TTL",
    "RATE_LIMIT_MAX",
    "MAILER_SMTP_ENABLE",
    "MAILER_USE_CUSTOM_CONFIGS",
    "MAILER_SMTP_URL",
    "MAILER_ADDRESS_FROM",
    "MAILER_SMTP_HOST",
    "MAILER_SMTP_PORT",
    "MAILER_SMTP_SECURE",
    "MAILER_SMTP_USER",
    "MAILER_SMTP_PASSWORD",
    "MAILER_TLS_REJECT_UNAUTHORIZED",
    "MAILER_SMTP_IGNORE_TLS",
    "MAILER_SMTP_AUTH_TYPE",
    "MAILER_SMTP_OAUTH2_USER",
    "MAILER_SMTP_OAUTH2_CLIENT_ID",
    "MAILER_SMTP_OAUTH2_CLIENT_SECRET",
    "MAILER_SMTP_OAUTH2_REFRESH_TOKEN",
    "MAILER_SMTP_OAUTH2_ACCESS_URL",
    "GOOGLE_CLIENT_ID",
    "GOOGLE_CLIENT_SECRET",
    "GOOGLE_CALLBACK_URL",
    "GOOGLE_SCOPE",
    "GITHUB_CLIENT_ID",
    "GITHUB_CLIENT_SECRET",
    "GITHUB_CALLBACK_URL",
    "GITHUB_SCOPE",
    "MICROSOFT_CLIENT_ID",
    "MICROSOFT_CLIENT_SECRET",
    "MICROSOFT_CALLBACK_URL",
    "MICROSOFT_SCOPE",
    "MICROSOFT_TENANT",
    "VITE_ALLOWED_AUTH_PROVIDERS",
    "PROXY_APP_URL",
    "ALLOW_ANALYTICS_COLLECTION",
    "ANALYTICS_USER_ID",
    "IS_FIRST_TIME_INFRA_SETUP",
    "USER_HISTORY_STORE_ENABLED",
    "MOCK_SERVER_WILDCARD_DOMAIN",
];

fn sensitive(name: &str) -> bool {
    matches!(
        name,
        "JWT_SECRET"
            | "SESSION_SECRET"
            | "MAILER_SMTP_URL"
            | "MAILER_SMTP_PASSWORD"
            | "MAILER_SMTP_OAUTH2_REFRESH_TOKEN"
    ) || name.ends_with("_CLIENT_ID")
        || name.ends_with("_CLIENT_SECRET")
}

fn onboarding_field(name: &str) -> bool {
    name == PROVIDERS
        || ["MAILER_", "GOOGLE_", "GITHUB_", "MICROSOFT_"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
            && ALL.contains(&name)
}

fn key() -> Result<[u8; 32]> {
    env::var("DATA_ENCRYPTION_KEY")
        .unwrap_or_default()
        .as_bytes()
        .try_into()
        .map_err(|_| Error::bad("DATA_ENCRYPTION_KEY must be 32 bytes"))
}

fn encode(value: &str, key: &[u8; 32]) -> String {
    if value.is_empty() {
        return String::new();
    }
    let iv = rand::random::<[u8; 16]>();
    let encrypted = cbc::Encryptor::<aes::Aes256>::new(key.into(), (&iv).into())
        .encrypt_padded_vec_mut::<Pkcs7>(value.as_bytes());
    format!("{}:{}", hex::encode(iv), hex::encode(encrypted))
}

fn decode(value: &str, key: &[u8; 32]) -> Result<String> {
    if value.is_empty() {
        return Ok(String::new());
    }
    let invalid = || Error::bad(BAD_KEY);
    let (iv, cipher) = value.split_once(':').ok_or_else(invalid)?;
    let iv = hex::decode(iv).map_err(|_| invalid())?;
    let cipher = hex::decode(cipher).map_err(|_| invalid())?;
    let plain = cbc::Decryptor::<aes::Aes256>::new_from_slices(key, &iv)
        .map_err(|_| invalid())?
        .decrypt_padded_vec_mut::<Pkcs7>(&cipher)
        .map_err(|_| invalid())?;
    String::from_utf8(plain).map_err(|_| invalid())
}

fn stored(name: &str, value: Option<&str>) -> Result<Option<String>> {
    match value {
        Some(v) if sensitive(name) => Ok(Some(encode(v, &key()?))),
        _ => Ok(value.map(str::to_owned)),
    }
}

fn initial(name: &str, first: bool, completed: bool) -> Option<String> {
    if name != "ONBOARDING_RECOVERY_TOKEN"
        && let Ok(value) = env::var(name)
        && !value.is_empty()
    {
        return Some(value);
    }
    let value = match name {
        "JWT_SECRET" | "SESSION_SECRET" => return Some(hex::encode(rand::random::<[u8; 32]>())),
        "ANALYTICS_USER_ID" => return Some(hex::encode(rand::random::<[u8; 20]>())),
        "ONBOARDING_COMPLETED" => return Some(completed.to_string()),
        SETUP => return Some(first.to_string()),
        "ALLOW_SECURE_COOKIES" => {
            return Some(
                env::var("VITE_BASE_URL")
                    .unwrap_or_default()
                    .starts_with("https://")
                    .to_string(),
            );
        }
        "TOKEN_SALT_COMPLEXITY" => "10",
        "MAGIC_LINK_TOKEN_VALIDITY" => "24",
        "REFRESH_TOKEN_VALIDITY" => "604800000",
        "ACCESS_TOKEN_VALIDITY" => "86400000",
        "RATE_LIMIT_TTL" => "10000",
        "RATE_LIMIT_MAX" => "100",
        SMTP | ANALYTICS | "MAILER_SMTP_IGNORE_TLS" => "false",
        "MAILER_SMTP_AUTH_TYPE" => "login",
        "PROXY_APP_URL" => "https://proxy.hoppscotch.io",
        HISTORY => "true",
        _ => return None,
    };
    Some(value.into())
}

async fn lock(app: &App) -> Result<Transaction<'_, Postgres>> {
    let mut tx = app.db.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('hoppscotch/infra-config'))")
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

async fn bootstrap(app: &App, reset: bool) -> Result<()> {
    let key = key()?;
    let mut tx = lock(app).await?;
    let old = sqlx::query_as::<_, (String, Option<String>, bool)>(
        r#"SELECT name, value, "isEncrypted" FROM "InfraConfig" FOR UPDATE"#,
    )
    .fetch_all(&mut *tx)
    .await?;
    let completed = old.iter().any(|(name, value, _)| {
        name == PROVIDERS && value.as_deref().is_some_and(|v| !v.is_empty())
    }) || env::var(PROVIDERS).is_ok_and(|v| !v.is_empty());
    for &name in ALL {
        let mut value = initial(name, old.is_empty(), completed);
        if reset && name == "ONBOARDING_COMPLETED" {
            value = Some("false".into());
        }
        if let Some((_, v, encrypted)) = old.iter().find(|(n, _, _)| n == name) {
            if *encrypted && let Some(text) = v {
                decode(text, &key)?;
            }
            if !reset && *encrypted == sensitive(name) {
                continue;
            }
            if !reset {
                value = if *encrypted {
                    v.as_deref().map(|s| decode(s, &key)).transpose()?
                } else {
                    v.clone()
                };
            } else if matches!(name, SETUP | "ANALYTICS_USER_ID" | ANALYTICS) {
                continue;
            }
        }
        sqlx::query(
            r#"INSERT INTO "InfraConfig"(id,name,value,"isEncrypted","updatedOn")
             VALUES ($1,$2,$3,$4,now()) ON CONFLICT(name) DO UPDATE SET
             value=excluded.value,"isEncrypted"=excluded."isEncrypted","updatedOn"=now()"#,
        )
        .bind(id())
        .bind(name)
        .bind(stored(name, value.as_deref())?)
        .bind(sensitive(name))
        .execute(&mut *tx)
        .await?;
    }
    if let Ok(proxy) = env::var("PROXY_APP_URL") {
        sqlx::query(
            r#"UPDATE "InfraConfig" SET value = CASE WHEN "lastSyncedEnvFileValue" IS NULL
            THEN COALESCE(value,$1) ELSE $1 END, "lastSyncedEnvFileValue"=$1,"updatedOn"=now()
            WHERE name='PROXY_APP_URL' AND "lastSyncedEnvFileValue" IS DISTINCT FROM $1"#,
        )
        .bind(proxy)
        .execute(&mut *tx)
        .await?;
    }
    if let Ok(base) = env::var("VITE_BASE_URL") {
        sqlx::query(
            r#"UPDATE "InfraConfig" SET value=$1,"updatedOn"=now()
            WHERE name='ALLOW_SECURE_COOKIES' AND value IS DISTINCT FROM $1"#,
        )
        .bind(base.starts_with("https://").to_string())
        .execute(&mut *tx)
        .await?;
    }
    if let Ok(base) = env::var("VITE_BACKEND_API_URL")
        && !base.is_empty()
    {
        for provider in ["google", "github", "microsoft"] {
            let callback = format!("{}/auth/{}/callback", base.trim_end_matches('/'), provider);
            sqlx::query(
                r#"UPDATE "InfraConfig" SET value=$1,"updatedOn"=now()
                WHERE name=$2 AND value IS NOT NULL AND value<>'' AND value<>$1"#,
            )
            .bind(callback)
            .bind(format!("{}_CALLBACK_URL", provider.to_uppercase()))
            .execute(&mut *tx)
            .await?;
        }
    }
    // Keep the boot-time strategy list in sync with the configured providers.
    // An incomplete OAuth setup must not leave an unusable sign-in button.
    let map = settings(&mut tx).await?;
    let requested = providers(&map);
    let usable = requested
        .iter()
        .copied()
        .filter(|provider| credentials_present(provider, &map))
        .collect::<Vec<_>>();
    if usable.len() != requested.len() {
        let saved = (!usable.is_empty()).then(|| usable.join(","));
        sqlx::query(r#"UPDATE "InfraConfig" SET value=$1,"updatedOn"=now() WHERE name=$2"#)
            .bind(saved)
            .bind(PROVIDERS)
            .execute(&mut *tx)
            .await?;
        if old.is_empty() && usable.is_empty() {
            sqlx::query(r#"UPDATE "InfraConfig" SET value='false',"updatedOn"=now() WHERE name='ONBOARDING_COMPLETED'"#)
                .execute(&mut *tx).await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

pub async fn init(app: &App) -> Result<()> {
    bootstrap(app, false).await
}

pub async fn config(app: &App, name: &str) -> Result<Option<String>> {
    let row = sqlx::query_as::<_, (Option<String>, bool)>(
        r#"SELECT value,"isEncrypted" FROM "InfraConfig" WHERE name=$1"#,
    )
    .bind(name)
    .fetch_optional(&app.db)
    .await?;
    match row {
        Some((Some(value), true)) => Ok(Some(decode(&value, &key()?)?)),
        Some((value, _)) => Ok(value),
        None => Ok(env::var(name).ok()),
    }
}

type Settings = BTreeMap<String, String>;

async fn settings(db: &mut PgConnection) -> Result<Settings> {
    let mut map = Settings::new();
    let rows = sqlx::query_as::<_, (String, Option<String>, bool)>(
        r#"SELECT name,value,"isEncrypted" FROM "InfraConfig""#,
    )
    .fetch_all(&mut *db)
    .await?;
    for (name, value, encrypted) in rows {
        let value = value.unwrap_or_default();
        map.insert(
            name,
            if encrypted {
                decode(&value, &key()?)?
            } else {
                value
            },
        );
    }
    Ok(map)
}

fn cast(name: &str, value: &str) -> Value {
    let value = if name == HISTORY {
        if value == "true" { "ENABLE" } else { "DISABLE" }
    } else {
        value
    };
    json!({"name":name,"value":value})
}

pub(super) async fn entry(app: &App, name: &str) -> Result<Value> {
    Ok(cast(name, &config(app, name).await?.unwrap_or_default()))
}

fn configured(provider: &str, map: &Settings) -> bool {
    (provider != "EMAIL" || map.get(SMTP).is_some_and(|s| s == "true"))
        && credentials_present(provider, map)
}

fn credentials_present(provider: &str, map: &Settings) -> bool {
    let set = |name: &str| map.get(name).is_some_and(|s| !s.is_empty());
    let enabled = |name: &str| map.get(name).is_some_and(|s| s == "true");
    match provider {
        "GOOGLE" | "GITHUB" | "MICROSOFT" => {
            ["CLIENT_ID", "CLIENT_SECRET", "CALLBACK_URL", "SCOPE"]
                .iter()
                .all(|key| set(&format!("{provider}_{key}")))
                && (provider != "MICROSOFT" || set("MICROSOFT_TENANT"))
        }
        "EMAIL" => {
            set("MAILER_ADDRESS_FROM")
                && if enabled("MAILER_USE_CUSTOM_CONFIGS") {
                    [
                        "MAILER_SMTP_HOST",
                        "MAILER_SMTP_PORT",
                        "MAILER_SMTP_SECURE",
                        "MAILER_TLS_REJECT_UNAUTHORIZED",
                    ]
                    .iter()
                    .all(|key| set(key))
                } else {
                    set("MAILER_SMTP_URL")
                }
        }
        _ => false,
    }
}

fn validate(name: &str, v: &str) -> Result<()> {
    let url = || {
        !v.contains([' ', '"', '\r', '\n', '\t'])
            && url::Url::parse(v)
                .is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
    };
    let valid = match name {
        SMTP
        | "MAILER_USE_CUSTOM_CONFIGS"
        | "MAILER_SMTP_SECURE"
        | "MAILER_TLS_REJECT_UNAUTHORIZED"
        | "MAILER_SMTP_IGNORE_TLS"
        | "ALLOW_SECURE_COOKIES"
        | "ONBOARDING_COMPLETED" => matches!(v, "true" | "false"),
        "MAILER_SMTP_AUTH_TYPE" => matches!(v, "" | "login" | "oauth2"),
        "MAILER_SMTP_OAUTH2_ACCESS_URL" => v.is_empty() || url(),
        "MAILER_SMTP_URL" => {
            !v.chars().any(|c| c.is_control() || c.is_whitespace())
                && !v.contains(['?', '#', '\\'])
                && !v.ends_with(':')
                && url::Url::parse(v).is_ok_and(|u| {
                    matches!(u.scheme(), "smtp" | "smtps")
                        && matches!(u.path(), "" | "/")
                        && u.host_str().is_some_and(|h| !h.starts_with('.'))
                })
        }
        "MAILER_ADDRESS_FROM" => {
            !v.contains(['\r', '\n'])
                && super::valid_email(
                    v.strip_suffix('>')
                        .and_then(|s| s.rsplit_once(" <"))
                        .map(|(_, s)| s)
                        .unwrap_or(v),
                )
        }
        "MOCK_SERVER_WILDCARD_DOMAIN" => {
            v.is_empty()
                || v.strip_prefix("*.mock.").is_some_and(|s| {
                    s.split('.').all(|label| {
                        (1..=63).contains(&label.len())
                            && !label.starts_with('-')
                            && !label.ends_with('-')
                            && label
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    })
                })
        }
        "MAILER_SMTP_PORT" => v.parse::<u16>().is_ok_and(|n| n > 0),
        "MAILER_SMTP_HOST"
        | "GOOGLE_CLIENT_ID"
        | "GOOGLE_CLIENT_SECRET"
        | "GOOGLE_SCOPE"
        | "GITHUB_CLIENT_ID"
        | "GITHUB_CLIENT_SECRET"
        | "GITHUB_SCOPE"
        | "MICROSOFT_CLIENT_ID"
        | "MICROSOFT_CLIENT_SECRET"
        | "MICROSOFT_SCOPE"
        | "MICROSOFT_TENANT"
        | "JWT_SECRET"
        | "SESSION_SECRET" => !v.is_empty(),
        "GOOGLE_CALLBACK_URL"
        | "MICROSOFT_CALLBACK_URL"
        | "GITHUB_CALLBACK_URL"
        | "PROXY_APP_URL" => url(),
        PROVIDERS => v
            .split(',')
            .all(|p| matches!(p, "GOOGLE" | "GITHUB" | "MICROSOFT" | "EMAIL")),
        "TOKEN_SALT_COMPLEXITY"
        | "MAGIC_LINK_TOKEN_VALIDITY"
        | "ACCESS_TOKEN_VALIDITY"
        | "REFRESH_TOKEN_VALIDITY"
        | "RATE_LIMIT_TTL"
        | "RATE_LIMIT_MAX" => v.parse::<i64>().is_ok_and(|n| n > 0),
        "SESSION_COOKIE_NAME" => v
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
        _ => ALL.contains(&name),
    };
    if valid {
        Ok(())
    } else {
        Err(Error::bad(INVALID))
    }
}

async fn apply(db: &mut PgConnection, before: &Settings, changes: &Settings) -> Result<()> {
    if changes.contains_key("MAILER_SMTP_USER") || changes.contains_key("MAILER_SMTP_PASSWORD") {
        let set = |key: &str| {
            changes
                .get(key)
                .or_else(|| before.get(key))
                .is_some_and(|v| !v.trim().is_empty())
        };
        if set("MAILER_SMTP_USER") != set("MAILER_SMTP_PASSWORD") {
            return Err(Error::bad(INVALID));
        }
    }
    for (name, value) in changes {
        validate(name, value)?;
        let n = sqlx::query(
            r#"UPDATE "InfraConfig" SET value=$1,"isEncrypted"=$2,"updatedOn"=now() WHERE name=$3"#,
        )
        .bind(stored(name, Some(value))?)
        .bind(sensitive(name))
        .bind(name)
        .execute(&mut *db)
        .await?
        .rows_affected();
        if n != 1 {
            return Err(Error::bad("infra_config/not_found"));
        }
    }
    Ok(())
}

pub(super) async fn status(app: &App) -> Result<Value> {
    Ok(sqlx::query_scalar::<_,Value>(r#"SELECT jsonb_build_object(
        'onboardingCompleted',EXISTS(SELECT 1 FROM "InfraConfig" WHERE name='ONBOARDING_COMPLETED' AND value='true'),
        'canReRunOnboarding',NOT EXISTS(SELECT 1 FROM "User"))"#).fetch_one(&app.db).await?)
}

pub(super) async fn onboard(app: &App, token: Option<&str>, dto: Option<Value>) -> Result<Value> {
    let mut tx = lock(app).await?;
    let current = settings(&mut tx).await?;
    if current
        .get("ONBOARDING_COMPLETED")
        .is_some_and(|s| s == "true")
        && sqlx::query_scalar::<_, bool>(r#"SELECT EXISTS(SELECT 1 FROM "User")"#)
            .fetch_one(&mut *tx)
            .await?
    {
        return Err(Error::bad("onboarding/cannot_be_rerun"));
    }
    let Some(dto) = dto else {
        let valid = token.is_some_and(|s| {
            !s.trim().is_empty()
                && current
                    .get("ONBOARDING_RECOVERY_TOKEN")
                    .is_some_and(|v| v == s)
        });
        let mut result = json!({});
        for (name, value) in current {
            if onboarding_field(&name) {
                result[&name] = if valid { json!(value) } else { Value::Null };
            }
        }
        tx.commit().await?;
        return Ok(result);
    };
    let mut changes = Settings::new();
    for (name, value) in dto.as_object().ok_or_else(|| Error::bad(INVALID))? {
        if !onboarding_field(name) || value.is_null() {
            continue;
        }
        let v = value.as_str().ok_or_else(|| Error::bad(INVALID))?;
        validate(name, v)?;
        changes.insert(name.clone(), v.into());
    }
    let providers = changes.get(PROVIDERS).ok_or_else(|| Error::bad(INVALID))?;
    if changes.get(SMTP).is_some_and(|v| v == "true") && !configured("EMAIL", &changes)
        || !providers.split(',').all(|p| configured(p, &changes))
    {
        return Err(Error::bad(NOT_CONFIGURED));
    }
    let token = Uuid::new_v4().to_string();
    changes.insert("ONBOARDING_RECOVERY_TOKEN".into(), token.clone());
    changes.insert("ONBOARDING_COMPLETED".into(), "true".into());
    apply(&mut tx, &current, &changes).await?;
    tx.commit().await?;
    Ok(json!({"token":token}))
}

fn providers(map: &Settings) -> Vec<&str> {
    map.get(PROVIDERS)
        .into_iter()
        .flat_map(|v| v.split(','))
        .filter(|s| !s.is_empty())
        .collect()
}

pub(super) async fn mutate(app: &App, field: &str, args: &Value) -> Result<Value> {
    if field == "resetInfraConfigs" {
        bootstrap(app, true).await?;
        return Ok(json!(true));
    }
    let mut tx = lock(app).await?;
    let before = settings(&mut tx).await?;
    let mut changes = Settings::new();
    let mut response = json!(true);
    let mut notify = None;
    match field {
        "setup" => {
            changes.insert(SETUP.into(), "false".into());
            response = cast(SETUP, "false");
        }
        "updateInfraConfigs" => {
            for item in args["infraConfigs"]
                .as_array()
                .ok_or_else(|| Error::bad(INVALID))?
            {
                let name = super::arg(item, "name")?;
                if matches!(
                    name,
                    PROVIDERS | ANALYTICS | "ANALYTICS_USER_ID" | SETUP | SMTP | HISTORY
                ) {
                    return Err(Error::bad(DISALLOWED));
                }
                let value = super::arg(item, "value")?;
                validate(name, value)?;
                changes.insert(name.into(), value.into());
            }
            response = args["infraConfigs"].clone();
        }
        "enableAndDisableSSO" => {
            let mut enabled = providers(&before);
            for item in args["providerInfo"]
                .as_array()
                .ok_or_else(|| Error::bad(INVALID))?
            {
                let name = super::arg(item, "provider")?;
                if item["status"] == "ENABLE" {
                    if !configured(name, &before) {
                        return Err(Error::bad(NOT_CONFIGURED));
                    }
                    if !enabled.contains(&name) {
                        enabled.push(name);
                    }
                } else {
                    enabled.retain(|v| *v != name);
                }
            }
            if enabled.is_empty() {
                return Err(Error::bad("auth/provider_not_specified"));
            }
            changes.insert(PROVIDERS.into(), enabled.join(","));
        }
        "toggleUserHistoryStore" | "toggleSMTP" | "toggleAnalyticsCollection" => {
            let enabled = args["status"] == "ENABLE";
            let name = match field {
                "toggleUserHistoryStore" => HISTORY,
                "toggleSMTP" => SMTP,
                _ => ANALYTICS,
            };
            if name == SMTP && !enabled {
                let mut allowed = providers(&before);
                if allowed.contains(&"EMAIL") {
                    allowed.retain(|v| *v != "EMAIL");
                    if allowed.is_empty() {
                        return Err(Error::bad("auth/provider_not_specified"));
                    }
                    changes.insert(PROVIDERS.into(), allowed.join(","));
                }
            }
            let value = enabled.to_string();
            if name == ANALYTICS {
                response = json!(enabled);
            } else {
                notify = Some((name, cast(name, &value)["value"].clone()));
            }
            changes.insert(name.into(), value);
        }
        _ => return Err(Error::bad(INVALID)),
    }
    apply(&mut tx, &before, &changes).await?;
    tx.commit().await?;
    if let Some((name, value)) = notify {
        app.emit(&format!("infra_config/{name}/updated"), value);
    }
    Ok(response)
}

pub(super) async fn read(app: &App, field: &str, args: &Value) -> Result<Value> {
    let mut conn = app.db.acquire().await?;
    let map = settings(&mut conn).await?;
    if field == "allowedAuthProviders" {
        return Ok(json!(providers(&map)));
    }
    let mut all = vec![];
    for item in args["configNames"]
        .as_array()
        .ok_or_else(|| Error::bad(INVALID))?
    {
        let name = item.as_str().ok_or_else(|| Error::bad(INVALID))?;
        if matches!(name, PROVIDERS | "ANALYTICS_USER_ID" | SETUP) {
            return Err(Error::bad(DISALLOWED));
        }
        if let Some(value) = map.get(name) {
            all.push(cast(name, value));
        }
    }
    Ok(Value::Array(all))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_database_values() {
        // Node crypto.createCipheriv('aes-256-cbc', ...) fixture.
        let key = b"0123456789abcdef0123456789abcdef";
        let old = "00112233445566778899aabbccddeeff:0e75d2827052a14716a67a30252f364c02c59ff08bc43c7c6124ac34eb9387c9";
        assert_eq!(decode(old, key).unwrap(), "hoppscotch • 兼容");
        let one = encode("secret", key);
        assert_ne!(one, encode("secret", key));
        assert_eq!(decode(&one, key).unwrap(), "secret");
        assert!(decode("001122:88", key).is_err());
        assert!(decode("invalid", key).is_err());
    }

    #[test]
    fn validate_provider_settings() {
        for smtp in ["smtp://host", "smtps://user:pass@mail.example.com:587"] {
            validate("MAILER_SMTP_URL", smtp).unwrap();
        }
        for smtp in [
            "smtp://",
            "smtp://host/path",
            "https://host",
            "smtp://.example",
            "smtp://host?tls=no",
        ] {
            assert!(validate("MAILER_SMTP_URL", smtp).is_err());
        }
        assert!(validate(PROVIDERS, "GITHUB,EMAIL").is_ok());
        assert!(validate(PROVIDERS, "FOO").is_err());
        assert!(validate("MAILER_ADDRESS_FROM", "Hoppscotch <sender@example.org>").is_ok());
        assert!(validate("MAILER_ADDRESS_FROM", "a@example.org\nBcc: b@evil.example").is_err());
        assert!(validate("MOCK_SERVER_WILDCARD_DOMAIN", "*.mock.example.net").is_ok());
        assert!(validate("MOCK_SERVER_WILDCARD_DOMAIN", "*.example.net").is_err());
    }
}
