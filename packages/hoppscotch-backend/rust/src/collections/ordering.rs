use super::*;

impl Workspace {
    pub(super) async fn close_gap(
        &self,
        db: &mut PgConnection,
        item: Item,
        old: &Value,
    ) -> Result<()> {
        let p = item.parent();
        let sql = format!(
            r#"UPDATE "{}" SET "orderIndex"="orderIndex"-1,"updatedOn"=now()
           WHERE "{}"=$1 AND "{p}" IS NOT DISTINCT FROM $2::text AND "orderIndex">$3"#,
            self.table(item),
            self.column()
        );
        let index = old["orderIndex"]
            .as_i64()
            .ok_or_else(|| Error::bad("invalid/params"))?;
        sqlx::query(&sql)
            .bind(&self.owner)
            .bind(old[p].as_str())
            .bind(index)
            .execute(db)
            .await?;
        Ok(())
    }

    // The migration makes all four (workspace, parent, orderIndex) unique
    // constraints DEFERRABLE INITIALLY DEFERRED. A single window update can
    // therefore permute siblings even if their positions temporarily overlap.
    async fn reposition(
        &self,
        db: &mut PgConnection,
        item: Item,
        old: &Value,
        destination: Option<&str>,
        next: Option<&str>,
    ) -> Result<(Value, Value)> {
        let key = s(old, "id");
        let p = item.parent();
        if next == Some(key) {
            return Err(Error::bad(match (self.team, item) {
                (false, Collection) => {
                    "user_coll/user_collection_and_next_user_collection_are_same"
                }
                (true, Collection) => "team_coll/collection_and_next_collection_are_same",
                (false, Request) => "user_request/reordering_failed",
                (true, Request) => "team_req/reordering_failed",
            }));
        }
        let sibling = if let Some(next_key) = next {
            let row = self.get(db, item, next_key).await?;
            if row[p].as_str() != destination {
                return Err(Error::bad(match (self.team, item) {
                    (true, Collection) => "team_coll/not_same_parent",
                    (false, Collection) => "user_coll/reordering_failed",
                    (true, Request) => "team_req/invalid_target_id",
                    (false, Request) => "user_request/not_found",
                }));
            }
            self.check_type(item, &row, old["type"].as_str())?;
            row
        } else {
            Value::Null
        };
        let table = self.table(item);
        let sql = format!(
            r#"
           WITH positions AS (
              SELECT id, row_number() OVER (
                 ORDER BY CASE WHEN id=$3 THEN $4::bigint ELSE "orderIndex" END NULLS LAST,
                          (id=$3) DESC,id
              ) AS pos
              FROM "{table}"
              WHERE "{}"=$1 AND ("{p}" IS NOT DISTINCT FROM $2::text OR id=$3)
           ) UPDATE "{table}" t SET "orderIndex"=positions.pos,"{p}"=$2,"updatedOn"=now()
             FROM positions WHERE t.id=positions.id AND (t.id=$3 OR t."orderIndex"<>positions.pos)"#,
            self.column()
        );
        sqlx::query(&sql)
            .bind(&self.owner)
            .bind(destination)
            .bind(key)
            .bind(sibling["orderIndex"].as_i64())
            .execute(&mut *db)
            .await?;
        if old[p].as_str() != destination {
            self.close_gap(db, item, old).await?;
        }
        Ok((self.get(db, item, key).await?, sibling))
    }

    async fn ensure_parent(&self, db: &mut PgConnection, old: &Value, parent: &str) -> Result<()> {
        if old["id"] == parent {
            return Err(Error::bad(if self.team {
                "team_coll/target_and_destination_collection_are_same"
            } else {
                "user_coll/target_and_destination_user_collection_are_same"
            }));
        }
        let dest = self.get(db, Collection, parent).await?;
        self.check_type(Collection, &dest, old["type"].as_str())?;
        let sql = format!(
            r#"
          WITH RECURSIVE ancestors AS (
              SELECT id, "parentID" FROM "{table}" WHERE "{owner}"=$1 AND id=$2
              UNION
              SELECT c.id,c."parentID" FROM "{table}" c JOIN ancestors a ON c.id=a."parentID" WHERE c."{owner}"=$1
          ) SELECT EXISTS(SELECT 1 FROM ancestors WHERE id=$3)"#,
            owner = self.column(),
            table = self.table(Collection)
        );
        let cycle = sqlx::query_scalar::<_, bool>(&sql)
            .bind(&self.owner)
            .bind(parent)
            .bind(s(old, "id"))
            .fetch_one(db)
            .await?;
        if cycle {
            return Err(Error::bad(if self.team {
                "team_coll/collection_is_parent_coll"
            } else {
                "user_coll/user_collection_is_parent_coll"
            }));
        }
        Ok(())
    }

    pub(super) async fn move_collection(
        &self,
        db: &mut PgConnection,
        field: &str,
        a: &Value,
        events: &mut Events,
    ) -> Result<Value> {
        let order = field.ends_with("Order");
        let key = s(
            a,
            if order || self.team {
                "collectionID"
            } else {
                "userCollectionID"
            },
        );
        let old = self.get(db, Collection, key).await?;
        let (destination, next) = if order {
            (
                old["parentID"].as_str(),
                a[if self.team {
                    "destCollID"
                } else {
                    "nextCollectionID"
                }]
                .as_str(),
            )
        } else {
            let dest = a[if self.team {
                "parentCollectionID"
            } else {
                "destCollectionID"
            }]
            .as_str();
            if let Some(parent) = dest {
                self.ensure_parent(db, &old, parent).await?;
            } else if old["parentID"].is_null() {
                return Err(Error::bad(if self.team {
                    "team_coll/target_collection_is_already_root_collection"
                } else {
                    "user_coll/target_user_collection_is_already_root_user_collection"
                }));
            }
            (dest, None)
        };
        let (row, sibling) = self
            .reposition(db, Collection, &old, destination, next)
            .await?;
        if order {
            let payload = if self.team {
                json!({"collection":row,"nextCollection":sibling})
            } else {
                json!({"userCollection":row,"nextUserCollection":sibling})
            };
            events.push((self.topic(Collection, "order_updated"), payload));
            Ok(json!(true))
        } else {
            events.push((self.topic(Collection, "moved"), row.clone()));
            Ok(row)
        }
    }

    pub(super) async fn move_request(
        &self,
        db: &mut PgConnection,
        field: &str,
        a: &Value,
        events: &mut Events,
    ) -> Result<Value> {
        let old = self.get(db, Request, s(a, "requestID")).await?;
        let (source, dest) = match field {
            "moveRequest" => (a["srcCollID"].as_str(), s(a, "destCollID")),
            "moveUserRequest" => (
                a["sourceCollectionID"].as_str(),
                s(a, "destinationCollectionID"),
            ),
            _ => (a["collectionID"].as_str(), s(a, "collectionID")),
        };
        if source.is_some_and(|src| old["collectionID"] != src) {
            return Err(self.missing(Request));
        }
        let parent = self.get(db, Collection, dest).await?;
        self.check_type(Request, &parent, old["type"].as_str())?;
        let (row, sibling) = self
            .reposition(db, Request, &old, Some(dest), a["nextRequestID"].as_str())
            .await?;
        let order = field == "updateLookUpRequestOrder";
        let payload = if field == "moveRequest" {
            row.clone()
        } else {
            json!({"request":row,"nextRequest":sibling})
        };
        events.push((
            self.topic(Request, if order { "order_updated" } else { "moved" }),
            payload,
        ));
        Ok(if order { json!(true) } else { row })
    }

    pub(super) async fn sort(
        &self,
        db: &mut PgConnection,
        a: &Value,
        events: &mut Events,
    ) -> Result<Value> {
        let parent = a["parentCollectionID"].as_str();
        if let Some(key) = parent {
            self.get(db, Collection, key).await?;
        }
        let direction = if a["sortOption"] == "TITLE_DESC" {
            "DESC"
        } else {
            "ASC"
        };
        for item in [Collection, Request] {
            if item == Request && parent.is_none() {
                continue;
            }
            let sql = format!(
                r#"
                WITH positions AS (
                    SELECT id, row_number() OVER (ORDER BY title {direction},"orderIndex",id) AS pos
                    FROM "{table}" WHERE "{}"=$1 AND "{}" IS NOT DISTINCT FROM $2::text
                ) UPDATE "{table}" t SET "orderIndex"=positions.pos,"updatedOn"=now()
                  FROM positions WHERE t.id=positions.id AND t."orderIndex"<>positions.pos"#,
                self.column(),
                item.parent(),
                table = self.table(item)
            );
            sqlx::query(&sql)
                .bind(&self.owner)
                .bind(parent)
                .execute(&mut *db)
                .await?;
        }
        let scope = if self.team { "team" } else { "user" };
        let level = if parent.is_some() { "child" } else { "root" };
        let payload = if self.team {
            parent.map_or(json!(true), |key| json!(key))
        } else {
            json!({"parentCollectionID":parent,"sortOption":a["sortOption"]})
        };
        events.push((
            format!("{scope}_coll_{level}/{}/sorted", self.owner),
            payload,
        ));
        Ok(json!(true))
    }
}
