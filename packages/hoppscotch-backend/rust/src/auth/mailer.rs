//! SMTP transport for login links and team/admin invitations.
use super::*;
use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    message::{MultiPart, SinglePart},
    transport::smtp::{
        AsyncSmtpTransportBuilder,
        authentication::{Credentials, Mechanism},
        client::{Tls, TlsParameters},
    },
};
use std::time::Duration;

type Smtp = AsyncSmtpTransport<Tokio1Executor>;

fn failed() -> Error {
    Error::new(StatusCode::BAD_GATEWAY, "email/failed")
}

async fn simple(app: &App) -> Result<AsyncSmtpTransportBuilder> {
    let raw = required(app, "MAILER_SMTP_URL").await?;
    let mut url = Url::parse(&raw).map_err(|_| failed())?;
    if url.scheme() == "smtp" {
        let params: Params = url.query_pairs().into_owned().collect();
        let port = url.port().unwrap_or(587);
        url.set_port(Some(port)).map_err(|_| failed())?;
        url.set_query(None);
        if port == 465 || params.get("secure").is_some_and(|v| v == "true") {
            url.set_scheme("smtps").map_err(|_| failed())?;
        } else if !params.get("ignoreTLS").is_some_and(|v| v == "true") {
            let required =
                url.password().is_some() || params.get("requireTLS").is_some_and(|v| v == "true");
            url.set_query(Some(if required {
                "tls=required"
            } else {
                "tls=opportunistic"
            }));
        }
    }
    Smtp::from_url(url.as_str()).map_err(|_| failed())
}

async fn advanced(app: &App) -> Result<AsyncSmtpTransportBuilder> {
    let host = required(app, "MAILER_SMTP_HOST").await?;
    let port = required(app, "MAILER_SMTP_PORT")
        .await?
        .parse::<u16>()
        .map_err(|_| failed())?;
    let secure = setting(app, "MAILER_SMTP_SECURE", "false").await? == "true";
    let ignore = setting(app, "MAILER_SMTP_IGNORE_TLS", "false").await? == "true";
    let reject = setting(app, "MAILER_TLS_REJECT_UNAUTHORIZED", "true").await? != "false";
    let oauth = setting(app, "MAILER_SMTP_AUTH_TYPE", "login").await? == "oauth2";
    let user = setting(app, "MAILER_SMTP_USER", "").await?;
    let password = setting(app, "MAILER_SMTP_PASSWORD", "").await?;
    let mut builder = Smtp::builder_dangerous(&host).port(port);
    if secure || !ignore {
        let tls = TlsParameters::builder(host)
            .dangerous_accept_invalid_certs(!reject)
            .build()
            .map_err(|_| failed())?;
        builder = builder.tls(if secure {
            Tls::Wrapper(tls)
        } else if oauth || !user.is_empty() {
            Tls::Required(tls)
        } else {
            Tls::Opportunistic(tls)
        });
    }
    if oauth {
        let username = required(app, "MAILER_SMTP_OAUTH2_USER").await?;
        let endpoint = setting(
            app,
            "MAILER_SMTP_OAUTH2_ACCESS_URL",
            "https://oauth2.googleapis.com/token",
        )
        .await?;
        let form = [
            ("grant_type", "refresh_token".to_owned()),
            (
                "client_id",
                required(app, "MAILER_SMTP_OAUTH2_CLIENT_ID").await?,
            ),
            (
                "client_secret",
                required(app, "MAILER_SMTP_OAUTH2_CLIENT_SECRET").await?,
            ),
            (
                "refresh_token",
                required(app, "MAILER_SMTP_OAUTH2_REFRESH_TOKEN").await?,
            ),
        ];
        let client = reqwest::Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|_| failed())?;
        builder = xoauth2(builder, username, client.post(endpoint).form(&form)).await?;
    } else if !user.is_empty() && !password.is_empty() {
        builder = builder.credentials(Credentials::new(user, password));
    } else if !user.is_empty() || !password.is_empty() {
        return Err(failed());
    }
    Ok(builder)
}

async fn xoauth2(
    builder: AsyncSmtpTransportBuilder,
    username: String,
    request: reqwest::RequestBuilder,
) -> Result<AsyncSmtpTransportBuilder> {
    let token: Value = request
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|_| failed())?
        .json()
        .await
        .map_err(|_| failed())?;
    let password = token["access_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(failed)?
        .to_owned();
    Ok(builder
        .credentials(Credentials::new(username, password))
        .authentication(vec![Mechanism::Xoauth2]))
}

pub async fn user_invitation(app: &App, to: &str, link: &str) -> Result<()> {
    let text = format!(
        "Sign in to Hoppscotch using your {to} account.\n\n{link}\n\nIf you did not request this link, you can safely ignore this email."
    );
    mail(
        app,
        to,
        "Sign in to Hoppscotch",
        text,
        include_str!("templates/user-invitation.hbs"),
        json!({"inviteeEmail":to,"magicLink":link}),
    )
    .await
}

pub async fn team_invitation(app: &App, to: &str, by: &str, name: &str, id: &str) -> Result<()> {
    let link = format!("{}/join-team?id={id}", base_url().trim_end_matches('/'));
    let text = format!("{by} invited you to join {name} on Hoppscotch.\n\n{link}");
    mail(
        app,
        to,
        "A user has invited you to join a team workspace in Hoppscotch",
        text,
        include_str!("templates/team-invitation.hbs"),
        json!({"invitee":by,"invite_team_name":name,"action_url":link}),
    )
    .await
}

async fn mail(
    app: &App,
    to: &str,
    subject: &str,
    text: String,
    template: &str,
    data: Value,
) -> Result<()> {
    if setting(app, "MAILER_SMTP_ENABLE", "false").await? != "true" {
        return Ok(());
    }
    let builder = if setting(app, "MAILER_USE_CUSTOM_CONFIGS", "false").await? == "true" {
        advanced(app).await?
    } else {
        simple(app).await?
    };
    let from = required(app, "MAILER_ADDRESS_FROM").await?;
    let html = handlebars::Handlebars::new()
        .render_template(template, &data)
        .map_err(|_| failed())?;
    let message = Message::builder()
        .from(from.parse().map_err(|_| failed())?)
        .to(to.parse().map_err(|_| failed())?)
        .subject(subject)
        .multipart(
            MultiPart::alternative()
                .singlepart(SinglePart::plain(text))
                .singlepart(SinglePart::html(html)),
        )
        .map_err(|_| failed())?;
    let transport = builder.timeout(Some(Duration::from_secs(20))).build();
    transport.send(message).await.map_err(|_| failed())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    #[tokio::test]
    async fn smtp_xoauth2_uses_exchanged_access_token() {
        let auth = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/token", auth.local_addr().unwrap());
        let provider = tokio::spawn(async move {
            let router = Router::new().route(
                "/token",
                post(|| async { Json(json!({"access_token":"mail-only"})) }),
            );
            axum::serve(auth, router).await.unwrap();
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let (read, mut write) = socket.split();
            let mut lines = BufReader::new(read).lines();
            write.write_all(b"220 local\r\n").await.unwrap();
            let mut authenticated = false;
            while let Some(line) = lines.next_line().await.unwrap() {
                if line.starts_with("EHLO ") {
                    write
                        .write_all(b"250-localhost\r\n250 AUTH LOGIN PLAIN XOAUTH2\r\n")
                        .await
                        .unwrap();
                } else if let Some(encoded) = line.strip_prefix("AUTH XOAUTH2 ") {
                    let payload = STANDARD.decode(encoded).unwrap();
                    assert_eq!(
                        payload,
                        b"user=mail@example.org\x01auth=Bearer mail-only\x01\x01"
                    );
                    authenticated = true;
                    write.write_all(b"235 OK\r\n").await.unwrap();
                } else if line == "NOOP" {
                    assert!(authenticated);
                    write.write_all(b"250 OK\r\n").await.unwrap();
                } else if line == "QUIT" {
                    write.write_all(b"221 Bye\r\n").await.unwrap();
                    break;
                } else {
                    panic!("Unexpected SMTP command");
                }
            }
            assert!(authenticated);
        });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let smtp: Smtp = xoauth2(
            Smtp::builder_dangerous("127.0.0.1").port(port),
            "mail@example.org".into(),
            client
                .post(endpoint)
                .form(&[("grant_type", "refresh_token")]),
        )
        .await
        .unwrap()
        .timeout(Some(Duration::from_secs(3)))
        .build();
        assert!(smtp.test_connection().await.unwrap());
        server.await.unwrap();
        provider.abort();
    }
}
