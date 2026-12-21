use crate::{
    Ctx, Error, Result,
    graphql::{gql_error, output},
    teams,
};
use async_graphql::dynamic::FieldValue;
use futures_util::Stream;
use serde_json::Value;

fn topic(key: &str, uid: &str, args: &Value) -> Result<String> {
    let team = args["teamID"].as_str().unwrap_or("");
    let config = args["configName"].as_str().unwrap_or("");
    let (scope, owner, action) = match key {
        "userInvited" => ("admin", uid, "invited"),
        "myShortcodesCreated" => ("shortcode", uid, "created"),
        "myShortcodesUpdated" => ("shortcode", uid, "updated"),
        "myShortcodesRevoked" => ("shortcode", uid, "revoked"),
        "teamMemberAdded" => ("team", team, "member_added"),
        "teamMemberUpdated" => ("team", team, "member_updated"),
        "teamMemberRemoved" => ("team", team, "member_removed"),
        "teamCollectionAdded" => ("team_coll", team, "coll_added"),
        "teamCollectionUpdated" => ("team_coll", team, "coll_updated"),
        "teamCollectionRemoved" => ("team_coll", team, "coll_removed"),
        "teamCollectionMoved" => ("team_coll", team, "coll_moved"),
        "collectionOrderUpdated" => ("team_coll", team, "coll_order_updated"),
        "teamEnvironmentUpdated" => ("team_environment", team, "updated"),
        "teamEnvironmentCreated" => ("team_environment", team, "created"),
        "teamEnvironmentDeleted" => ("team_environment", team, "deleted"),
        "teamInvitationAdded" => ("team", team, "invite_added"),
        "teamInvitationRemoved" => ("team", team, "invite_removed"),
        "teamRequestAdded" => ("team_req", team, "req_created"),
        "teamRequestUpdated" => ("team_req", team, "req_updated"),
        "teamRequestDeleted" => ("team_req", team, "req_deleted"),
        "requestOrderUpdated" => ("team_req", team, "req_order_updated"),
        "requestMoved" => ("team_req", team, "req_moved"),
        "userUpdated" => ("user", uid, "updated"),
        "userDeleted" => ("user", uid, "deleted"),
        "userEnvironmentCreated" => ("user_environment", uid, "created"),
        "userEnvironmentUpdated" => ("user_environment", uid, "updated"),
        "userEnvironmentDeleted" => ("user_environment", uid, "deleted"),
        "userEnvironmentDeleteMany" => ("user_environment", uid, "deleted_many"),
        "userHistoryCreated" => ("user_history", uid, "created"),
        "userHistoryUpdated" => ("user_history", uid, "updated"),
        "userHistoryDeleted" => ("user_history", uid, "deleted"),
        "userHistoryDeletedMany" => ("user_history", uid, "deleted_many"),
        "userHistoryAllDeleted" => ("user_history", "all", "deleted"),
        "userCollectionCreated" => ("user_coll", uid, "created"),
        "userCollectionUpdated" => ("user_coll", uid, "updated"),
        "userCollectionRemoved" => ("user_coll", uid, "deleted"),
        "userCollectionMoved" => ("user_coll", uid, "moved"),
        "userCollectionOrderUpdated" => ("user_coll", uid, "order_updated"),
        "userCollectionDuplicated" => ("user_coll", uid, "duplicated"),
        "userRequestCreated" => ("user_request", uid, "created"),
        "userRequestUpdated" => ("user_request", uid, "updated"),
        "userRequestDeleted" => ("user_request", uid, "deleted"),
        "userRequestMoved" => ("user_request", uid, "moved"),
        "userSettingsCreated" => ("user_settings", uid, "created"),
        "userSettingsUpdated" => ("user_settings", uid, "updated"),
        "infraConfigUpdate" => ("infra_config", config, "updated"),
        "userRootCollectionsSorted" => ("user_coll_root", uid, "sorted"),
        "userChildCollectionsSorted" => ("user_coll_child", uid, "sorted"),
        "teamRootCollectionsSorted" => ("team_coll_root", team, "sorted"),
        "teamChildCollectionsSorted" => ("team_coll_child", team, "sorted"),
        _ => return Err(Error::bad("Unknown subscription")),
    };
    if owner.is_empty() {
        return Err(Error::bad("Missing subscription scope"));
    }
    Ok(format!("{scope}/{owner}/{action}"))
}

pub async fn listen<'a>(
    c: Ctx,
    key: String,
    args: Value,
) -> Result<impl Stream<Item = async_graphql::Result<FieldValue<'a>>> + Send> {
    let target = topic(&key, c.uid()?, &args)?;
    let mut events = c.app.events.subscribe();
    if key == "userInvited" {
        c.admin()?;
    }
    if let Some(team) = args["teamID"].as_str() {
        c.role(team, "VIEWER").await?;
    }
    if key.starts_with("userHistory") && !teams::history_enabled(&c).await? {
        return Err(Error::bad("user_history/feature_flag_disabled"));
    }
    Ok(async_stream::try_stream! {
        loop {
            let event=events.recv().await.map_err(|_|async_graphql::Error::new("Subscription interrupted. Resubscribe and refetch."))?;
            if event.0!=target {continue;}
            // Existing sockets must stop receiving updates when a role is revoked.
            if let Some(team)=args["teamID"].as_str(){
                if key!="teamMemberRemoved" || event.1!=c.uid().map_err(gql_error)?{
                    c.role(team,"VIEWER").await.map_err(gql_error)?;
                }
            }
            if key=="userInvited" {
                let admin:Option<bool>=sqlx::query_scalar(r#"SELECT "isAdmin" FROM "User" WHERE uid=$1"#)
                    .bind(c.uid().map_err(gql_error)?).fetch_optional(&c.app.db).await.map_err(Error::from).map_err(gql_error)?;
                if admin!=Some(true){Err(gql_error(Error::forbidden()))?;}
            }
            yield output(event.1.clone());
        }
    })
}

#[test]
fn every_subscription_has_a_topic() {
    use async_graphql::parser::{
        parse_schema,
        types::{TypeKind, TypeSystemDefinition},
    };
    let args = serde_json::json!({"teamID":"team","configName":"config"});
    let mut seen = std::collections::HashSet::new();
    for def in parse_schema(crate::graphql::SDL).unwrap().definitions {
        if let TypeSystemDefinition::Type(t) = def
            && t.node.name.node == "Subscription"
            && let TypeKind::Object(obj) = t.node.kind
        {
            for f in obj.fields {
                assert!(seen.insert(topic(f.node.name.node.as_str(), "user", &args).unwrap()));
            }
        }
    }
    assert_eq!(seen.len(), 50);
}
