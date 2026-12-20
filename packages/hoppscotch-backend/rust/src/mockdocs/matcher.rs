//! Match the projections maintained by Postgres' sync_mock_examples trigger.
//! Stamped GraphQL examples can coexist with legacy POST /graphql REST examples.
use super::text;
use async_graphql_parser::parse_query;
use axum::http::HeaderMap;
use percent_encoding::percent_decode_str;
use serde_json::Value;
use std::collections::HashMap;
use url::Url;

pub(super) type Params = HashMap<String, String>;

pub(super) enum Selection<'a> {
    Example(&'a Value),
    Ambiguous,
    Missing(String),
}

struct Overrides<'a> {
    id: Option<&'a str>,
    name: Option<&'a str>,
    code: Option<u16>,
}

impl<'a> Overrides<'a> {
    fn from_headers(headers: &'a HeaderMap) -> Self {
        let get = |key: &str| {
            headers
                .get(key)
                .and_then(|v| v.to_str().ok())
                .filter(|s| !s.is_empty())
        };
        Self {
            id: get("x-mock-response-id"),
            name: get("x-mock-response-name"),
            code: get("x-mock-response-code").and_then(|s| s.parse().ok()),
        }
    }
    fn matches(&self, ex: &Value) -> bool {
        self.id.is_some_and(|v| ex["key"] == v) || self.name.is_some_and(|v| ex["name"] == v)
    }

    fn filter_code(&self, values: &mut Vec<(&Value, f64)>) {
        if let Some(code) = self.code
            && values.iter().any(|(ex, _)| status(ex) == code)
        {
            values.retain(|(ex, _)| status(ex) == code);
        }
    }
}

pub(super) fn status(ex: &Value) -> u16 {
    ex["statusCode"]
        .as_u64()
        .filter(|n| (200..600).contains(n))
        .unwrap_or(200) as u16
}

fn rest_score(endpoint: &str, path: &str, query: &Params) -> Option<f64> {
    let mut endpoint = endpoint.trim();
    if endpoint.starts_with("<<")
        && let Some((_, suffix)) = endpoint.split_once(">>")
    {
        endpoint = suffix;
    }
    // Bare hostnames in imported examples don't include a protocol.
    let host = endpoint.split(['/', '?', '#']).next()?;
    if !endpoint.contains("://")
        && host.contains('.')
        && !host.starts_with('.')
        && host
            .split(':')
            .next()?
            .rsplit('.')
            .next()?
            .chars()
            .all(|c| c.is_ascii_alphabetic())
    {
        endpoint = &endpoint[host.len()..];
    }
    let url = Url::parse("http://mock.invalid/")
        .ok()?
        .join(endpoint)
        .ok()?;
    let expected = percent_decode_str(url.path()).decode_utf8().ok()?;
    let score = if path == expected {
        100.0
    } else if expected.contains("<<") {
        let mut actual = path.split('/').filter(|s| !s.is_empty());
        for segment in expected.split('/').filter(|s| !s.is_empty()) {
            let part = actual.next()?;
            if !segment.contains("<<") && segment != part {
                return Some(0.0);
            }
        }
        if actual.next().is_some() {
            return None;
        }
        95.0
    } else {
        return None;
    };

    let expected: Params = url.query_pairs().into_owned().collect();
    let mut total = query.len();
    let mut matched = 0usize;
    for (key, value) in expected {
        match query.get(&key) {
            None => total += 1,
            Some(actual) if actual == &value => matched += 1,
            _ => {}
        }
    }
    Some(if total == 0 {
        score
    } else {
        score * matched as f64 / total as f64
    })
}

fn operation<'a>(
    examples: &[&'a Value],
    body: &Value,
    over: &Overrides<'_>,
) -> Option<Selection<'a>> {
    let query = body["query"].as_str()?;
    let doc = match parse_query(query) {
        Ok(doc) => doc,
        Err(async_graphql_parser::Error::MultipleOperations { .. }) => {
            return Some(Selection::Ambiguous);
        }
        Err(_) => return None,
    };
    let requested = text(body, "operationName");
    let mut ops = doc.operations.iter();
    let selected = if requested.is_empty() {
        if ops.len() != 1 {
            return Some(Selection::Ambiguous);
        }
        ops.next()
    } else {
        ops.find(|(name, _)| name.is_some_and(|n| n.as_str() == requested))
    };
    let Some((name, operation)) = selected else {
        return Some(Selection::Ambiguous);
    };
    let name = name.map(|n| n.as_str()).unwrap_or_default();
    let kind = operation.node.ty.to_string();
    let mut ranked = Vec::new();
    for &ex in examples {
        let stored = text(ex, "operationName");
        let score = if ex["operationType"] != kind {
            0.0
        } else if over.matches(ex) {
            return Some(Selection::Example(ex));
        } else if stored == name {
            100.0
        } else if stored.is_empty() {
            95.0
        } else {
            0.0
        };
        ranked.push((ex, score));
    }
    over.filter_code(&mut ranked);
    ranked
        .into_iter()
        .filter(|(_, score)| *score > 0.0)
        .max_by(|(a, x), (b, y)| {
            x.total_cmp(y)
                .then((status(a) == 200).cmp(&(status(b) == 200)))
                .then_with(|| text(b, "key").cmp(text(a, "key")))
        })
        .map(|(ex, _)| Selection::Example(ex))
}

pub(super) fn select<'a>(
    examples: &'a [Value],
    method: &str,
    path: &str,
    query: &Params,
    headers: &HeaderMap,
    body: &Value,
) -> Selection<'a> {
    let over = Overrides::from_headers(headers);
    let gql: Vec<_> = examples
        .iter()
        .filter(|ex| ex["operationType"].is_string())
        .collect();
    if !gql.is_empty()
        && let Some(result) = operation(&gql, body, &over)
    {
        return result;
    }

    let mut candidates = Vec::new();
    for ex in examples {
        if !text(ex, "method").eq_ignore_ascii_case(method) {
            continue;
        }
        if over.matches(ex) {
            return Selection::Example(ex);
        }
        if let Some(score) = rest_score(text(ex, "endpoint"), path, query) {
            candidates.push((ex, score));
        }
    }
    if candidates.is_empty() {
        return Selection::Missing(format!("No examples found for {method} {path}"));
    }
    over.filter_code(&mut candidates);
    // Reverse before max_by to retain the first candidate in a full tie.
    candidates
        .into_iter()
        .rev()
        .filter(|(_, score)| *score > 0.0)
        .max_by(|(a, x), (b, y)| {
            x.total_cmp(y)
                .then((status(a) == 200).cmp(&(status(b) == 200)))
        })
        .map(|(ex, _)| Selection::Example(ex))
        .unwrap_or_else(|| {
            Selection::Missing(format!("No matching examples found for {method} {path}"))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn variable_segments_and_query_weight() {
        let params = Params::from([("q".into(), "a b".into()), ("two".into(), "2".into())]);
        assert_eq!(
            rest_score("<<mockUrl>>/a/<<id>>?q=a+b", "/a/3", &params),
            Some(47.5)
        );
        assert_eq!(
            rest_score("petstore.swagger.io/a/3?q=a%20b&two=2", "/a/3", &params),
            Some(100.0)
        );
        assert_eq!(
            rest_score("https://foo:83/a/3?q=x", "/a/3", &params),
            Some(0.0)
        );
        assert_eq!(rest_score("/a", "/ab", &params), None);
    }

    #[test]
    fn mixed_rest_and_graphql_examples() {
        let examples = [
            json!({"key":"rest","method":"POST","endpoint":"/graphql"}),
            json!({"key":"wildcard","operationType":"query"}),
            json!({"key":"foo","operationType":"query","operationName":"Foo","statusCode":404}),
            json!({"key":"z","operationType":"query","operationName":"Foo","statusCode":200}),
            json!({"key":"a","operationType":"query","operationName":"Foo","statusCode":200}),
        ];
        for (query, name, expected) in [
            ("not graphql", "", "rest"),
            ("mutation Foo { save }", "", "rest"),
            ("query Foo { x }", "", "a"),
            ("{ x }", "", "wildcard"),
            ("query Foo { x } query Bar { y }", "Bar", "wildcard"),
            ("query Foo { x } query Bar { y }", "", "ambiguous"),
        ] {
            let body = json!({"query":query,"operationName":name});
            let pick = select(
                &examples,
                "POST",
                "/graphql",
                &Params::new(),
                &HeaderMap::new(),
                &body,
            );
            let key = match pick {
                Selection::Example(x) => text(x, "key"),
                Selection::Ambiguous => "ambiguous",
                Selection::Missing(_) => "missing",
            };
            assert_eq!(key, expected);
        }
    }
}
