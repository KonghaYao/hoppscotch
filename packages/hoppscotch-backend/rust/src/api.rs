//! Nest's production OpenAPI view only listed the infrastructure-token endpoints.
//! Keep both snapshots and the offline Swagger UI used by self-hosted installs.
use axum::{Router, http::header, response::Html, routing::get};

pub fn routes() -> Router<crate::App> {
    let spec = if std::env::var("PRODUCTION").as_deref() == Ok("true") {
        include_str!("../api/infra-api.json")
    } else {
        include_str!("../api/openapi.json")
    };
    let ui = Html(
        r#"<!doctype html><html><head><meta charset="utf-8">
      <title>Hoppscotch API Documentation</title>
      <link rel="stylesheet" href="/api-docs/swagger-ui.css"></head>
      <body><div id="swagger-ui"></div><script src="/api-docs/swagger-ui-bundle.js"></script>
      <script>SwaggerUIBundle({dom_id:'#swagger-ui',url:'/api-docs-json',persistAuthorization:true,validatorUrl:null})</script></body></html>"#,
    );
    Router::new()
        .route("/api-docs", get(move || async move { ui }))
        .route("/api-docs/", get(move || async move { ui }))
        .route(
            "/api-docs-json",
            get(move || async move { ([(header::CONTENT_TYPE, "application/json")], spec) }),
        )
        // JSON is a valid YAML 1.2 document.
        .route(
            "/api-docs-yaml",
            get(move || async move { ([(header::CONTENT_TYPE, "application/yaml")], spec) }),
        )
        .route(
            "/api-docs/swagger-ui.css",
            get(|| async {
                (
                    [
                        (header::CONTENT_TYPE, "text/css"),
                        (header::CONTENT_ENCODING, "gzip"),
                    ],
                    &include_bytes!("../api/swagger-ui.css.gz")[..],
                )
            }),
        )
        .route(
            "/api-docs/swagger-ui-bundle.js",
            get(|| async {
                (
                    [
                        (header::CONTENT_TYPE, "application/javascript"),
                        (header::CONTENT_ENCODING, "gzip"),
                    ],
                    &include_bytes!("../api/swagger-ui-bundle.js.gz")[..],
                )
            }),
        )
}
