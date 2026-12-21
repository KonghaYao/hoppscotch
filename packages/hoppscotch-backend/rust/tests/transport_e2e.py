"""HTTP, guest status, GraphQL metadata, and the public API viewer."""
from urllib.parse import urlencode
from urllib.request import Request
import gzip
import json
from pathlib import Path

from common import ROOT, client, gql, http, user

assert http("GET", "/health") == {
    "status": "ok", "info": {"database": {"status": "up"}},
    "error": {}, "details": {"database": {"status": "up"}},
}
assert http("GET", "/ping") == "Success"
spec = http("GET", "/api-docs-json")
assert spec == json.loads(Path("api/openapi.json").read_text())
assert len(spec["paths"]) == 33
assert http("GET", "/api-docs-yaml") == spec
assert "SwaggerUIBundle" in http("GET", "/api-docs")
for asset in ("swagger-ui.css", "swagger-ui-bundle.js"):
    with client.open(ROOT + "/api-docs/" + asset, timeout=5) as reply:
        assert reply.headers["Content-Encoding"] == "gzip"
        assert len(gzip.decompress(reply.read())) > 100000
assert "GraphQL" in http("GET", "/graphql")
assert http("GET", "/graphql?" + urlencode({"query": "{__typename}"})) == {"data":{"__typename":"Query"}}
http("GET", "/graphql?" + urlencode({"query": "mutation {deleteUser}"}), status=405)
uid, jwt = user()
res = http("GET", "/graphql?" + urlencode({"query": "{me{uid}}"}), jwt)
assert res["data"]["me"]["uid"] == uid
for token, message, code in [
    (None, "auth/cookies_not_found", "FORBIDDEN"),
    ("invalid", "Unauthorized", "UNAUTHENTICATED"),
]:
    err, = gql(token, "{me{uid}}", error=True)
    assert err["message"] == message and err["extensions"]["code"] == code, err
    assert gql(token, "{proxyAppUrl{value}}")["proxyAppUrl"]["value"]
    http("GET", "/v1/site/setup", token, status=401 if token else 403)
assert gql(jwt, '{alias:me{...p}} fragment p on User {uid}')["alias"]["uid"] == uid
assert gql(jwt, "{" + " ".join(f"k{i}:me{{uid}}" for i in range(30)) + "}", error=True)
preflight = Request(ROOT + "/graphql", headers={
    "Origin": "http://localhost:3000", "Access-Control-Request-Method": "POST",
    "Access-Control-Request-Headers": "content-type, authorization",
}, method="OPTIONS")
with client.open(preflight, timeout=5) as reply:
    assert reply.headers["Access-Control-Allow-Origin"] == "http://localhost:3000"
    assert reply.headers["Access-Control-Allow-Credentials"] == "true"
print("PASS guest vs expired credentials, GraphQL transports, CORS, health, OpenAPI and Swagger assets")

# Existing clients can still use these three deprecated single-user mutations.
_, admin_token = user(admin=True)
for operation in ("makeUserAdmin", "removeUserAsAdmin", "removeUserByAdmin"):
    mutation = "mutation($id: ID!) { " + operation + "(userUID:$id) }"
    assert gql(admin_token, mutation, {"id": uid})[operation]
    if operation != "removeUserByAdmin":
        assert gql(jwt, "{me {isAdmin}}")["me"]["isAdmin"] == (operation == "makeUserAdmin")
gql(jwt, "{me{uid}}", error=True)
print("PASS single-user administrator mutations and deleted-account access denial")
