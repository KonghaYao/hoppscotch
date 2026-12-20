//! OAuth authorization-code flows. Bind every callback to its initiating
//! browser and provider without keeping process-local sessions.
use super::*;
use axum::extract::Path;
use reqwest::Client;
use std::time::Duration;

struct Provider {
    name: String,
    client_id: String,
    client_secret: String,
    callback: String,
    scope: String,
    authorize: String,
    token: String,
    profile: String,
    cookie_name: String,
    secure: bool,
    secret: String,
}

impl Provider {
    async fn load(app: &App, name: &str) -> Result<Self> {
        require_provider(app, name).await?;
        let (authorize, token, profile, scope) = match name {
            "google" => (
                "https://accounts.google.com/o/oauth2/v2/auth".into(),
                "https://oauth2.googleapis.com/token".into(),
                "https://www.googleapis.com/oauth2/v3/userinfo",
                "email profile",
            ),
            "github" => (
                "https://github.com/login/oauth/authorize".into(),
                "https://github.com/login/oauth/access_token".into(),
                "https://api.github.com/user",
                "user:email",
            ),
            "microsoft" => {
                let tenant = setting(app, "MICROSOFT_TENANT", "common").await?;
                if !tenant
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
                {
                    return Err(internal());
                }
                let root = format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0");
                (
                    format!("{root}/authorize"),
                    format!("{root}/token"),
                    "https://graph.microsoft.com/v1.0/me",
                    "user.read",
                )
            }
            _ => return Err(Error::missing("auth/provider_not_specified")),
        };
        let key = name.to_ascii_uppercase();
        let prefix = setting(app, "SESSION_COOKIE_NAME", "__oauth_nonce").await?;
        if !prefix
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        {
            return Err(internal());
        }
        Ok(Self {
            name: name.into(),
            client_id: required(app, &format!("{key}_CLIENT_ID")).await?,
            client_secret: required(app, &format!("{key}_CLIENT_SECRET")).await?,
            callback: required(app, &format!("{key}_CALLBACK_URL")).await?,
            scope: setting(app, &format!("{key}_SCOPE"), scope)
                .await?
                .replace(',', " "),
            authorize,
            token,
            profile: profile.into(),
            cookie_name: format!("{prefix}_{name}"),
            secure: secure_cookies(app).await?,
            secret: required(app, "SESSION_SECRET").await?,
        })
    }

    fn state_key(&self, nonce: &str) -> String {
        format!("{}:{}:{nonce}", self.secret, self.name)
    }

    fn redirect(&self, state: &str, nonce: &str) -> Result<String> {
        let mut check = Validation::new(Algorithm::HS256);
        check.leeway = 0;
        let claims = decode::<Value>(
            state,
            &DecodingKey::from_secret(self.state_key(nonce).as_bytes()),
            &check,
        )
        .map_err(|_| Error::unauthorized())?
        .claims;
        Ok(allow_redirect(claims["redirect_uri"].as_str()))
    }
}

fn allow_redirect(target: Option<&str>) -> String {
    target
        .filter(|uri| {
            !uri.is_empty()
                && uri.len() <= 2048
                && env::var("WHITELISTED_ORIGINS")
                    .unwrap_or_default()
                    .split(',')
                    .any(|v| v.trim() == *uri)
        })
        .map(str::to_owned)
        .unwrap_or_else(base_url)
}

fn redirect(location: &str) -> Result<Response> {
    let mut response = StatusCode::FOUND.into_response();
    response
        .headers_mut()
        .insert(header::LOCATION, location.parse().map_err(|_| internal())?);
    Ok(response)
}

pub(super) async fn start(
    State(app): State<App>,
    Path(name): Path<String>,
    Query(params): Query<Params>,
) -> Result<Response> {
    let provider = Provider::load(&app, &name).await?;
    let nonce = Uuid::new_v4().simple().to_string();
    let dest = allow_redirect(params.get("redirect_uri").map(String::as_str));
    let state = encode(
        &Header::default(),
        &json!({"exp":timestamp()+600,"redirect_uri":dest}),
        &EncodingKey::from_secret(provider.state_key(&nonce).as_bytes()),
    )
    .map_err(|_| internal())?;
    let mut address = Url::parse(&provider.authorize).map_err(|_| internal())?;
    address
        .query_pairs_mut()
        .append_pair("client_id", &provider.client_id)
        .append_pair("redirect_uri", &provider.callback)
        .append_pair("response_type", "code")
        .append_pair("scope", &provider.scope)
        .append_pair("state", &state);
    let mut response = redirect(address.as_str())?;
    set_cookie(
        &mut response,
        &provider.cookie_name,
        &nonce,
        600,
        provider.secure,
    )?;
    Ok(response)
}

fn upstream() -> Error {
    Error::new(StatusCode::BAD_GATEWAY, "auth/fail")
}
fn missing_email() -> Error {
    Error::new(StatusCode::UNAUTHORIZED, "auth/email_not_provided_by_oauth")
}

async fn fetch(builder: reqwest::RequestBuilder) -> Result<Value> {
    builder
        .header(header::ACCEPT, "application/json")
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|_| upstream())?
        .json()
        .await
        .map_err(|_| upstream())
}

struct Identity {
    id: String,
    email: String,
    name: Option<String>,
    picture: Option<String>,
    access: String,
    refresh: Option<String>,
}

async fn exchange(p: &Provider, code: &str) -> Result<Identity> {
    let client = Client::builder()
        .user_agent("Hoppscotch")
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|_| upstream())?;
    exchange_with(&client, p, code).await
}

async fn exchange_with(client: &Client, p: &Provider, code: &str) -> Result<Identity> {
    let tokens = fetch(client.post(&p.token).form(&[
        ("grant_type", "authorization_code"),
        ("code", code),
        ("client_id", &p.client_id),
        ("client_secret", &p.client_secret),
        ("redirect_uri", &p.callback),
    ]))
    .await?;
    let access = tokens["access_token"]
        .as_str()
        .ok_or_else(Error::unauthorized)?;
    let profile = fetch(client.get(&p.profile).bearer_auth(access)).await?;
    let field = |k: &str| profile[k].as_str().map(str::to_owned);
    let (id, email, name, picture) = match p.name.as_str() {
        "google" => {
            if profile["email_verified"] != true {
                return Err(missing_email());
            }
            (
                field("sub"),
                field("email"),
                field("name"),
                field("picture"),
            )
        }
        "github" => {
            let entries = fetch(
                client
                    .get(format!("{}/emails", p.profile))
                    .bearer_auth(access),
            )
            .await?;
            let primary = entries
                .as_array()
                .ok_or_else(missing_email)?
                .iter()
                .find(|e| e["primary"] == true && e["verified"] == true)
                .ok_or_else(missing_email)?;
            (
                profile["id"].as_u64().map(|i| i.to_string()),
                primary["email"].as_str().map(str::to_owned),
                field("name").or_else(|| field("login")),
                field("avatar_url"),
            )
        }
        "microsoft" => (
            field("id"),
            field("mail").or_else(|| field("userPrincipalName")),
            field("displayName"),
            None,
        ),
        _ => return Err(Error::unauthorized()),
    };
    let email = email.ok_or_else(missing_email)?;
    check_email(&email).map_err(|_| missing_email())?;
    Ok(Identity {
        id: id.ok_or_else(Error::unauthorized)?,
        email,
        name,
        picture,
        access: access.into(),
        refresh: tokens["refresh_token"].as_str().map(str::to_owned),
    })
}

async fn complete(
    app: &App,
    provider: &Provider,
    headers: &HeaderMap,
    params: &Params,
) -> Result<Response> {
    let nonce = cookie(headers, &provider.cookie_name).ok_or_else(Error::unauthorized)?;
    let dest = provider.redirect(params.get("state").ok_or_else(Error::unauthorized)?, nonce)?;
    let code = params
        .get("code")
        .filter(|c| !c.is_empty())
        .ok_or_else(Error::unauthorized)?;
    let identity = exchange(provider, code).await?;
    let policy = policy(app).await?;
    let mut tx = app.db.begin().await?;
    let uid = user_for(
        &mut tx,
        &identity.email,
        identity.name.as_deref(),
        identity.picture.as_deref(),
    )
    .await?;
    // An account that is already bound to a different user must never be
    // reassigned based on a change of email address at the provider.
    let linked = sqlx::query(r#"INSERT INTO "Account"(id,"userId",provider,"providerAccountId","providerAccessToken","providerRefreshToken")
        VALUES ($1,$2,$3,$4,$5,$6) ON CONFLICT (provider,"providerAccountId") DO UPDATE
        SET "loggedIn"=now(), "providerAccessToken"=EXCLUDED."providerAccessToken",
            "providerRefreshToken"=coalesce(EXCLUDED."providerRefreshToken","Account"."providerRefreshToken")
        WHERE "Account"."userId"=EXCLUDED."userId""#)
        .bind(id()).bind(&uid).bind(&provider.name).bind(identity.id).bind(identity.access).bind(identity.refresh)
        .execute(&mut *tx).await?.rows_affected();
    if linked != 1 {
        return Err(Error::unauthorized());
    }
    let tokens = issue(policy, &mut tx, &uid, None).await?;
    let response = tokens.cookies(redirect(&dest)?)?;
    tx.commit().await?;
    Ok(response)
}

pub(super) async fn callback(
    State(app): State<App>,
    Path(name): Path<String>,
    headers: HeaderMap,
    Query(params): Query<Params>,
) -> Result<Response> {
    let provider = Provider::load(&app, &name).await?;
    let mut response = complete(&app, &provider, &headers, &params)
        .await
        .unwrap_or_else(IntoResponse::into_response);
    set_cookie(&mut response, &provider.cookie_name, "", 0, provider.secure)?;
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Form;

    // Simulate the three upstream response formats on loopback. The production
    // client uses HTTPS only and has no runtime override for provider hosts.
    #[tokio::test]
    async fn exchange_and_verified_email_selection() {
        let api = Router::new()
            .route("/token",post(|Form(body):Form<Params>| async move {
                assert_eq!(body["code"], "callback code");
                assert_eq!(body["client_id"], "app");
                assert_eq!(body["client_secret"], "secret");
                assert_eq!(body["grant_type"], "authorization_code");
                assert_eq!(body["redirect_uri"], "http://localhost/callback");
                Json(json!({"access_token":"sample","refresh_token":"refresh"}))
            }))
            .route("/{provider}",get(|Path(provider):Path<String>,headers:HeaderMap| async move {
                assert_eq!(bearer(&headers), Some("sample"));
                Json(match provider.as_str(){
                    "github"=>json!({"id":42,"login":"octo","email":"ignored@example.org"}),
                    "microsoft"=>json!({"id":"42","userPrincipalName":"test@example.org","displayName":"User"}),
                    "google"=>json!({"sub":"42","email":"test@example.org","email_verified":true}),
                    _=>json!({"sub":"42","email":"test@example.org","email_verified":false})
                })
            }))
            .route("/github/emails",get(||async {
                Json(json!([
                    {"primary":true,"verified":false,"email":"ignored@example.org"},
                    {"primary":false,"verified":true,"email":"alt@example.org"},
                    {"primary":true,"verified":true,"email":"test@example.org"}
                ]))
            }));

        let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", tcp.local_addr().unwrap());
        let handle = tokio::spawn(async move { axum::serve(tcp, api).await.unwrap() });
        let client = Client::builder().no_proxy().build().unwrap();
        for name in ["github", "microsoft", "google"] {
            let mut p = Provider {
                name: name.into(),
                client_id: "app".into(),
                client_secret: "secret".into(),
                callback: "http://localhost/callback".into(),
                scope: String::new(),
                authorize: String::new(),
                token: format!("{origin}/token"),
                profile: format!("{origin}/{name}"),
                cookie_name: "anon".into(),
                secure: false,
                secret: "example-only".into(),
            };
            let reply = exchange_with(&client, &p, "callback code").await.unwrap();
            assert_eq!(reply.email, "test@example.org");
            assert_eq!(reply.id, "42");
            assert_eq!(reply.access, "sample");
            assert_eq!(reply.refresh.as_deref(), Some("refresh"));
            let key = EncodingKey::from_secret(p.state_key("browser").as_bytes());
            let state = encode(&Header::default(), &json!({"exp":timestamp()+90}), &key).unwrap();
            assert_eq!(p.redirect(&state, "browser").unwrap(), base_url());
            assert!(p.redirect(&state, "another").is_err());
            let expired = encode(&Header::default(), &json!({"exp":timestamp()-5}), &key).unwrap();
            assert!(p.redirect(&expired, "browser").is_err());
            if name == "google" {
                p.profile = format!("{origin}/unverified");
                assert!(exchange_with(&client, &p, "callback code").await.is_err());
            }
        }
        handle.abort();
    }
}
