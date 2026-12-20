use super::*;

/// Caller validates the published document's visibility. The tree query
/// independently scopes the root, every descendant and every request.
pub async fn export(db: &PgPool, team: bool, workspace: &str, collection: &str) -> Result<Value> {
    let ws = Workspace {
        team,
        owner: workspace.to_owned(),
    };
    let mut conn = db.acquire().await?;
    ws.trees(&mut conn, Some(collection), None)
        .await?
        .pop()
        .ok_or_else(|| ws.missing(Collection))
}

#[derive(Default)]
struct ImportBatch {
    roots: Vec<String>,
    collections: Vec<Value>,
    requests: Vec<Value>,
}

impl Workspace {
    pub(super) async fn trees(
        &self,
        db: &mut PgConnection,
        cid: Option<&str>,
        ty: Option<&str>,
    ) -> Result<Vec<Value>> {
        if let Some(key) = cid {
            let coll = self.get(db, Collection, key).await?;
            self.check_type(Collection, &coll, ty)?;
        }
        let keys = cid.map(|key| vec![key.to_owned()]);
        self.forest(db, keys.as_deref(), ty, false).await
    }

    // Fetch the complete subtree in one consistent PostgreSQL snapshot. Order
    // deepest rows first so each folder can take ownership of its children.
    async fn forest(
        &self,
        db: &mut PgConnection,
        roots: Option<&[String]>,
        ty: Option<&str>,
        duplicate_event: bool,
    ) -> Result<Vec<Value>> {
        let type_filter = if self.team {
            "$3::text IS NULL"
        } else {
            r#"($3::text IS NULL OR "type"::text=$3)"#
        };
        let sql = format!(
            r#"
            WITH RECURSIVE tree AS (
                SELECT c.*,0 AS depth FROM "{coll}" c
                WHERE "{key}"=$1 AND {type_filter} AND (
                  ($2::text[] IS NULL AND "parentID" IS NULL) OR id=ANY($2)
                )
                UNION ALL
                SELECT c.*,t.depth+1 FROM "{coll}" c JOIN tree t ON c."parentID"=t.id
                WHERE c."{key}"=$1 AND t.depth<128
            )
            SELECT to_jsonb(t), (
                SELECT jsonb_agg(to_jsonb(r)-'mockExamples' ORDER BY r."orderIndex",r.id)
                FROM "{req}" r WHERE r."{key}"=$1 AND r."collectionID"=t.id
            ) FROM tree t ORDER BY t.depth DESC,t."orderIndex",t.id"#,
            key = self.column(),
            coll = self.table(Collection),
            req = self.table(Request)
        );
        let rows = sqlx::query_as::<_, (Value, Option<Value>)>(&sql)
            .bind(&self.owner)
            .bind(roots)
            .bind(ty)
            .fetch_all(db)
            .await?;
        let mut folders: HashMap<String, Vec<Value>> = HashMap::new();
        let mut result = Vec::new();
        for (raw, raw_requests) in rows {
            let depth = raw["depth"].as_i64().unwrap_or(0);
            if depth >= 128 {
                return Err(Error::bad("collection/depth_exceeded"));
            }
            let row = as_model(raw);
            let children = folders.remove(s(&row, "id")).unwrap_or_default();
            let requests = match raw_requests {
                Some(Value::Array(v)) => v,
                _ => Vec::new(),
            };
            let mut node = if duplicate_event {
                let children = serde_json::to_string(&children)?;
                // This legacy event nests a JSON string at each level. Refuse
                // exponential string growth before committing the duplicate.
                if children.len() > 16 * 1024 * 1024 {
                    return Err(Error::bad("collection/event_too_large"));
                }
                let mut event = json!({"id":row["id"],"title":row["title"],"type":row["type"],"userID":row["userID"],"parentID":row["parentID"],"data":row["data"]});
                event["childCollections"] = Value::String(children);
                event["requests"] = Value::Array(requests.into_iter().map(as_model).collect());
                event
            } else {
                let mut node = json!({"id":row["id"],"name":row["title"],"data":row["data"]});
                node["folders"] = Value::Array(children);
                node["requests"] = Value::Array(
                    requests
                        .into_iter()
                        .map(|mut req| {
                            let mut data = req["request"].take();
                            if let Some(encoded) = data.as_str() {
                                data = serde_json::from_str(encoded).unwrap_or_default();
                            }
                            if !data.is_object() {
                                data = json!({});
                            }
                            data["id"] = req["id"].take();
                            if !self.team || data["name"].is_null() {
                                data["name"] = req["title"].take();
                            }
                            data
                        })
                        .collect(),
                );
                node
            };
            if depth == 0 {
                result.push(node);
            } else {
                folders
                    .entry(s(&row, "parentID").to_owned())
                    .or_default()
                    .push(node.take());
            }
        }
        Ok(result)
    }

    fn invalid_json(&self) -> Error {
        Error::bad(if self.team {
            "team_coll/invalid_json"
        } else {
            "user_coll/invalid_json"
        })
    }

    // Never accept user-supplied primary keys, workspace IDs, or order indexes.
    // Flatten first, then insert folders and requests in two bulk statements.
    fn flatten(&self, folders: Vec<Value>, parent: Option<&str>, base: i64) -> Result<ImportBatch> {
        let mut batch = ImportBatch::default();
        let mut stack = vec![(folders, parent.map(str::to_owned), base, true)];
        while let Some((items, parent, offset, is_root)) = stack.pop() {
            for (idx, mut folder) in items.into_iter().enumerate() {
                let key = id();
                if is_root {
                    batch.roots.push(key.clone());
                }
                let name = folder["name"].as_str().ok_or_else(|| self.invalid_json())?;
                self.title(name)?;
                let data = match &folder["data"] {
                    Value::String(v) => serde_json::from_str(v).unwrap_or_default(),
                    value => value.clone(),
                };
                batch.collections.push(json!({"id":key,"title":name,"parentID":parent,"orderIndex":offset+idx as i64+1,"data":data}));
                let Value::Array(requests) = folder["requests"].take() else {
                    return Err(self.invalid_json());
                };
                for (i, req) in requests.into_iter().enumerate() {
                    let title = req["name"].as_str().ok_or_else(|| self.invalid_json())?;
                    self.title(title)?;
                    let mut request =
                        json!({"id":id(),"collectionID":key,"title":title,"orderIndex":i+1});
                    request["request"] = req;
                    batch.requests.push(request);
                }
                let Value::Array(children) = folder["folders"].take() else {
                    return Err(self.invalid_json());
                };
                if !children.is_empty() {
                    stack.push((children, Some(key), 0, false));
                }
            }
        }
        Ok(batch)
    }

    async fn bulk_insert(
        &self,
        db: &mut PgConnection,
        item: Item,
        rows: Vec<Value>,
        ty: Option<&str>,
    ) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let (column, param) = if self.team {
            ("", "")
        } else {
            (r#", "type""#, r#", $3::text::"ReqType""#)
        };
        let sql = format!(
            r#"
            INSERT INTO "{table}" (id,title,"{parent}","{body}","orderIndex","{owner}","updatedOn"{column})
            SELECT id,title,"{parent}","{body}","orderIndex",$2,now(){param}
            FROM jsonb_populate_recordset(NULL::"{table}",$1::jsonb)"#,
            parent = item.parent(),
            body = item.payload(),
            owner = self.column(),
            table = self.table(item)
        );
        let mut query = sqlx::query(&sql).bind(Value::Array(rows)).bind(&self.owner);
        if !self.team {
            query = query.bind(ty);
        }
        query.execute(db).await?;
        Ok(())
    }

    pub(super) async fn import(
        &self,
        db: &mut PgConnection,
        duplicate: bool,
        a: &Value,
        events: &mut Events,
    ) -> Result<Value> {
        let ty = a["reqType"].as_str();
        let (input, parent) = if duplicate {
            let key = s(a, "collectionID");
            let row = self.get(db, Collection, key).await?;
            self.check_type(Collection, &row, ty)?;
            let mut list = self.trees(db, Some(key), ty).await?;
            let folder = list.first_mut().ok_or_else(|| self.missing(Collection))?;
            folder["name"] = json!(format!("{} - Duplicate", s(&row, "title")));
            (list, row["parentID"].as_str().map(str::to_owned))
        } else {
            let parent = a["parentCollectionID"].as_str();
            if let Some(key) = parent {
                let row = self.get(db, Collection, key).await?;
                self.check_type(Collection, &row, ty)?;
            }
            let list: Vec<Value> =
                serde_json::from_str(s(a, "jsonString")).map_err(|_| self.invalid_json())?;
            (list, parent.map(str::to_owned))
        };
        let sql = format!(
            r#"SELECT coalesce(max("orderIndex"),0) FROM "{}" WHERE "{}"=$1 AND "parentID" IS NOT DISTINCT FROM $2::text"#,
            self.table(Collection),
            self.column()
        );
        let base = sqlx::query_scalar::<_, i32>(&sql)
            .bind(&self.owner)
            .bind(&parent)
            .fetch_one(&mut *db)
            .await?;
        let batch = self.flatten(input, parent.as_deref(), i64::from(base))?;
        self.bulk_insert(db, Collection, batch.collections, ty)
            .await?;
        self.bulk_insert(db, Request, batch.requests, ty).await?;
        if duplicate && !self.team {
            let node = self
                .forest(db, Some(&batch.roots), ty, true)
                .await?
                .pop()
                .ok_or_else(|| self.missing(Collection))?;
            events.push((self.topic(Collection, "duplicated"), node));
        } else {
            let sql = format!(
                r#"SELECT to_jsonb(c) FROM "{}" c WHERE "{}"=$1 AND id=ANY($2) ORDER BY "orderIndex""#,
                self.table(Collection),
                self.column()
            );
            let rows = sqlx::query_scalar::<_, Value>(&sql)
                .bind(&self.owner)
                .bind(&batch.roots)
                .fetch_all(&mut *db)
                .await?;
            for row in rows {
                events.push((self.topic(Collection, "created"), as_model(row)));
            }
        }
        if self.team {
            return Ok(json!(true));
        }
        let output = self.forest(db, Some(&batch.roots), ty, false).await?;
        Ok(json!({"exportedCollection":serde_json::to_string(&output)?,"collectionType":ty}))
    }
}
