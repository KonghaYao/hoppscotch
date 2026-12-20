//! Assemble the executable schema from the same SDL used by frontend codegen.
use crate::{App, Ctx, Error, admin, collections, mockdocs, subscriptions, teams};
use async_graphql::{
    Data, ErrorExtensions, Positioned, Value as GqlValue,
    dynamic::*,
    parser::{
        parse_schema,
        types::{self as ast, BaseType, TypeKind, TypeSystemDefinition},
    },
};
use async_graphql_axum::{GraphQLProtocol, GraphQLRequest, GraphQLResponse, GraphQLWebSocket};
use axum::{
    Extension, Router,
    extract::{State, WebSocketUpgrade},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use serde_json::Value;

struct InvalidCredential;
struct SocketHeaders(HeaderMap);

pub const SDL: &str = include_str!("../schema.gql");

pub fn gql_error(e: Error) -> async_graphql::Error {
    let code = match e.status {
        StatusCode::UNAUTHORIZED => "UNAUTHENTICATED",
        StatusCode::FORBIDDEN => "FORBIDDEN",
        StatusCode::INTERNAL_SERVER_ERROR => "INTERNAL_SERVER_ERROR",
        _ => "BAD_USER_INPUT",
    };
    async_graphql::Error::new(e.message).extend_with(|_, ext| ext.set("code", code))
}

fn type_ref(t: &ast::Type) -> TypeRef {
    let base = match &t.base {
        BaseType::Named(n) => TypeRef::named(n.to_string()),
        BaseType::List(inner) => TypeRef::List(Box::new(type_ref(inner))),
    };
    if t.nullable {
        base
    } else {
        TypeRef::NonNull(Box::new(base))
    }
}

fn input(v: Positioned<ast::InputValueDefinition>) -> InputValue {
    let v = v.node;
    let mut arg = InputValue::new(v.name.node.to_string(), type_ref(&v.ty.node));
    if let Some(desc) = v.description {
        arg = arg.description(desc.node);
    }
    if let Some(d) = v.default_value {
        arg = arg.default_value(d.node);
    }
    arg
}

pub fn output<'a>(v: Value) -> FieldValue<'a> {
    match v {
        Value::Object(_) => FieldValue::owned_any(v),
        Value::Array(items) => FieldValue::list(items.into_iter().map(output)),
        scalar => FieldValue::value(GqlValue::from_json(scalar).expect("JSON scalar")),
    }
}

async fn resolve(
    c: &Ctx,
    parent: &str,
    name: &str,
    obj: &Value,
    args: &Value,
) -> crate::Result<Value> {
    // Relations can impose more restrictive rules than ordinary object members.
    if let Some(v) = teams::resolve(c, parent, name, obj, args).await? {
        return Ok(v);
    }
    if let Some(v) = collections::resolve(c, parent, name, obj, args).await? {
        return Ok(v);
    }
    if let Some(v) = mockdocs::resolve(c, parent, name, obj, args).await? {
        return Ok(v);
    }
    if let Some(v) = admin::resolve(c, parent, name, obj, args).await? {
        return Ok(v);
    }
    if matches!(parent, "Query" | "Mutation") {
        return Err(Error::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Unknown resolver {parent}.{name}"),
        ));
    }
    Ok(obj[name].clone())
}

fn field(parent: &str, def: ast::FieldDefinition) -> Field {
    let parent = parent.to_owned();
    let name = def.name.node.to_string();
    let mut field = Field::new(name.clone(), type_ref(&def.ty.node), move |ctx| {
        let parent = parent.clone();
        let name = name.clone();
        FieldFuture::new(async move {
            let c = ctx.data::<Ctx>()?;
            let root = matches!(parent.as_str(), "Query" | "Mutation");
            let public = matches!(
                (parent.as_str(), name.as_str()),
                ("Query", "shortcode" | "proxyAppUrl")
            );
            // A browser with no session must stay on its login page. Only a
            // rejected credential asks the web app to run its refresh flow.
            if root && !public && c.user.is_none() {
                let err = if ctx.data_opt::<InvalidCredential>().is_some() {
                    Error::unauthorized()
                } else {
                    Error::new(StatusCode::FORBIDDEN, "auth/cookies_not_found")
                };
                return Err(gql_error(err));
            }
            let refreshed;
            let c = if root && let Some(socket) = ctx.data_opt::<SocketHeaders>() {
                refreshed = c.app.context(&socket.0).await.map_err(gql_error)?;
                &refreshed
            } else {
                c
            };
            let obj = ctx
                .parent_value
                .downcast_ref::<Value>()
                .unwrap_or(&Value::Null);
            let args = serde_json::to_value(ctx.args.as_index_map())?;
            let v = resolve(c, &parent, &name, obj, &args)
                .await
                .map_err(gql_error)?;
            Ok((!v.is_null()).then(|| output(v)))
        })
    });
    if let Some(desc) = def.description {
        field = field.description(desc.node);
    }
    for arg in def.arguments {
        field = field.argument(input(arg));
    }
    for directive in def.directives {
        if directive.node.name.node == "deprecated" {
            let reason = directive
                .node
                .arguments
                .iter()
                .find_map(|(k, v)| match &v.node {
                    GqlValue::String(s) if k.node == "reason" => Some(s.as_str()),
                    _ => None,
                });
            field = field.deprecation(reason);
        }
    }
    field
}

fn schema(metadata_only: bool) -> anyhow::Result<Schema> {
    let mut s = Schema::build("Query", Some("Mutation"), Some("Subscription")).limit_depth(32);
    // Introspection has a high field count. Its dedicated executor can't run data resolvers.
    s = if metadata_only {
        s.introspection_only().limit_complexity(2000)
    } else {
        s.limit_complexity(50)
    };
    for def in parse_schema(SDL)?.definitions {
        let TypeSystemDefinition::Type(t) = def else {
            continue;
        };
        let name = t.node.name.node.to_string();
        let desc = t.node.description.map(|s| s.node);
        s = match t.node.kind {
            TypeKind::Object(obj) if name == "Subscription" => {
                let mut sub = Subscription::new(name);
                for f in obj.fields {
                    let f = f.node;
                    let key = f.name.node.to_string();
                    let mut sub_field =
                        SubscriptionField::new(key.clone(), type_ref(&f.ty.node), move |ctx| {
                            let key = key.clone();
                            SubscriptionFieldFuture::new(async move {
                                let c = ctx.data::<Ctx>()?.clone();
                                let args = serde_json::to_value(ctx.args.as_index_map())?;
                                subscriptions::listen(c, key, args).await.map_err(gql_error)
                            })
                        });
                    if let Some(d) = f.description {
                        sub_field = sub_field.description(d.node);
                    }
                    for arg in f.arguments {
                        sub_field = sub_field.argument(input(arg));
                    }
                    sub = sub.field(sub_field);
                }
                s.register(sub)
            }
            TypeKind::Object(obj) => {
                let mut o = Object::new(&name);
                if let Some(d) = desc {
                    o = o.description(d);
                }
                for f in obj.fields {
                    o = o.field(field(&name, f.node));
                }
                s.register(o)
            }
            TypeKind::Enum(e) => {
                let mut en = Enum::new(name);
                if let Some(d) = desc {
                    en = en.description(d);
                }
                for v in e.values {
                    let mut item = EnumItem::new(v.node.value.node.to_string());
                    if let Some(d) = v.node.description {
                        item = item.description(d.node);
                    }
                    en = en.item(item);
                }
                s.register(en)
            }
            TypeKind::InputObject(obj) => {
                let mut o = InputObject::new(name);
                if let Some(d) = desc {
                    o = o.description(d);
                }
                for f in obj.fields {
                    o = o.field(input(f));
                }
                s.register(o)
            }
            TypeKind::Scalar => {
                let mut scalar = Scalar::new(name);
                if let Some(d) = desc {
                    scalar = scalar.description(d);
                }
                s.register(scalar)
            }
            _ => anyhow::bail!("Unsupported type {name}"),
        };
    }
    Ok(s.finish()?)
}

#[derive(Clone)]
struct Schemas {
    run: Schema,
    metadata: Schema,
}

async fn execute(
    State(app): State<App>,
    Extension(s): Extension<Schemas>,
    headers: HeaderMap,
    req: GraphQLRequest,
) -> GraphQLResponse {
    dispatch(app, s, headers, req.into_inner()).await
}

async fn dispatch(
    app: App,
    s: Schemas,
    headers: HeaderMap,
    req: async_graphql::Request,
) -> GraphQLResponse {
    if (req.query.contains("__schema")||req.query.contains("__type("))
        && async_graphql::parser::parse_query(&req.query).is_ok_and(|doc|doc.operations.iter().all(|(_,op)|{
           op.node.ty==ast::OperationType::Query && op.node.selection_set.node.items.iter().all(|item|
              matches!(&item.node,ast::Selection::Field(f) if f.node.name.node.starts_with("__")))
        })){
        return s.metadata.execute(req).await.into();
    }
    let mut req = req;
    let c = match crate::auth::authenticate(&app, &headers).await {
        Ok(user) => Ctx { app, user },
        // Public queries, e.g. proxyAppUrl, also work with an expired browser cookie.
        Err(e) if e.status == StatusCode::UNAUTHORIZED => {
            req = req.data(InvalidCredential);
            Ctx { app, user: None }
        }
        Err(e) => {
            return async_graphql::Response::from_errors(vec![
                gql_error(e).into_server_error(Default::default()),
            ])
            .into();
        }
    };
    let response = s.run.execute(req.data(c.clone())).await;
    if response.errors.is_empty() {
        if let Err(e) = c.touch().await {
            eprintln!("Failed to update last activity: {e}");
        }
    }
    response.into()
}

async fn websocket(
    State(app): State<App>,
    Extension(s): Extension<Schemas>,
    mut headers: HeaderMap,
    uri: axum::http::Uri,
    protocol: std::result::Result<GraphQLProtocol, StatusCode>,
    upgrade: std::result::Result<
        WebSocketUpgrade,
        axum::extract::ws::rejection::WebSocketUpgradeRejection,
    >,
) -> crate::Result<Response> {
    let Ok(upgrade) = upgrade else {
        if let Some(query) = uri.query() {
            let req = async_graphql::http::parse_query_string(query)
                .map_err(|_| Error::bad("Invalid GraphQL parameters"))?;
            let doc = async_graphql::parser::parse_query(&req.query)
                .map_err(|_| Error::bad("Invalid GraphQL request"))?;
            if doc
                .operations
                .iter()
                .any(|(_, op)| op.node.ty != ast::OperationType::Query)
            {
                return Err(Error::new(
                    StatusCode::METHOD_NOT_ALLOWED,
                    "Use POST for mutations",
                ));
            }
            return Ok(dispatch(app, s, headers, req).await.into_response());
        }
        if std::env::var("PRODUCTION").as_deref() == Ok("true") {
            return Err(Error::bad("Missing query"));
        }
        use async_graphql::http::{GraphQLPlaygroundConfig, playground_source};
        return Ok(axum::response::Html(playground_source(
            GraphQLPlaygroundConfig::new("/graphql").subscription_endpoint("/graphql"),
        ))
        .into_response());
    };
    let protocol = protocol.map_err(|_| Error::bad("Missing WebSocket protocol"))?;
    if std::env::var("PRODUCTION").as_deref() == Ok("true")
        && let Some(origin) = headers.get(header::ORIGIN)
        && !std::env::var("WHITELISTED_ORIGINS")
            .unwrap_or_default()
            .split(',')
            .any(|s| s.trim().as_bytes() == origin.as_bytes())
    {
        return Err(Error::forbidden());
    }
    Ok(upgrade
        .protocols(async_graphql::http::ALL_WEBSOCKET_PROTOCOLS)
        .on_upgrade(move |ws| async move {
            GraphQLWebSocket::new(ws, s.run, protocol)
                .on_connection_init(move |payload: Value| async move {
                    if let Some(token) = payload
                        .get("authorization")
                        .or_else(|| payload.get("Authorization"))
                        .and_then(Value::as_str)
                    {
                        headers.insert(header::AUTHORIZATION, token.parse()?);
                        headers.remove(header::COOKIE);
                    }
                    let c = app.context(&headers).await.map_err(gql_error)?;
                    c.uid().map_err(gql_error)?;
                    let mut data = Data::default();
                    data.insert(c);
                    data.insert(SocketHeaders(headers));
                    Ok(data)
                })
                .serve()
                .await;
        })
        .into_response())
}

pub fn routes() -> anyhow::Result<Router<App>> {
    let schemas = Schemas {
        run: schema(false)?,
        metadata: schema(true)?,
    };
    Ok(Router::new()
        .route("/graphql", post(execute).get(websocket))
        .layer(Extension(schemas)))
}

#[test]
fn schema_builds() {
    schema(false).unwrap();
    schema(true).unwrap();
}
