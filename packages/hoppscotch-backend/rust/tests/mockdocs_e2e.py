"""Exercise the UI's mock and publication documents, then their public HTTP routes.

Run against a disposable migrated database and a running backend, as in common.py.
"""
from concurrent.futures import ThreadPoolExecutor
import json
from urllib.request import Request
from uuid import uuid4

from common import ROOT, client, db, gql, http, user
from workflow_e2e import run, used


def token(jwt):
    return http("POST", "/v1/access-tokens/create", jwt,
                {"label": "Mock client", "expiryInDays": 7}, status=201)["token"]


def new_example(jwt, collection, name, examples):
    request = dict(name=name, method="POST", endpoint="<<mock>>/graphql", responses=examples)
    return run(jwt, "CreateRESTUserRequest", collectionID=collection, title=name,
               request=json.dumps(request))["createRESTUserRequest"]


def personal():
    uid, owner = user()
    _, stranger = user()
    settings = dict(name="Pet mock", workspaceType="USER", autoCreateCollection=True,
                    autoCreateRequestExample=True)
    server = run(owner, "CreateMockServer", input=settings)["createMockServer"]
    sid = server["id"]
    folder = server["collection"]["id"]
    assert server["creator"]["uid"] == uid and not server["isPublic"]
    assert server["workspaceID"] == uid and server["isActive"]
    path = "/mock/" + server["subdomain"]
    assert server["serverUrlPathBased"].endswith(path)
    assert run(owner, "GetMyMockServers")["myMockServers"][0]["id"] == sid
    run(stranger, "GetMockServer", id=sid, denied=True)
    run(stranger, "DeleteMockServer", id=sid, denied=True)
    run(stranger, "CreateMockServer", input=dict(name="My server", workspaceType="USER",
                                                collectionID=folder), denied=True)
    run(owner, "CreateMockServer", input={**settings, "collectionID": folder}, denied=True)
    run(owner, "UpdateMockServer", id=sid, input={"delayInMs": -1}, denied=True)
    http("GET", path+"/v2/pet/7", status=400)
    http("GET", path+"/v2/pet/7", headers={"x-api-key": token(stranger)}, status=401)
    pat = token(owner)
    http("GET", path+"/v2/pet/7", headers={"x-api-key": pat})
    db(f"""UPDATE "PersonalAccessToken" SET "expiresOn"=now()-interval '1 day'
           WHERE token='{pat.removeprefix("pat-")}'""")
    denied = http("GET", path+"/v2/pet/7", headers={"x-api-key": pat}, status=401)
    assert "expired" in denied["message"]
    logs = run(owner, "GetMockServerLogs", mockServerID=sid)["mockServerLogs"]
    assert len(logs) == 1 and logs[0]["responseStatus"] == 200
    assert "x-api-key" not in json.loads(logs[0]["requestHeaders"])
    run(stranger, "GetMockServerLogs", mockServerID=sid, denied=True)
    run(stranger, "DeleteMockServerLog", logID=logs[0]["id"], denied=True)
    assert run(owner, "DeleteMockServerLog", logID=logs[0]["id"])["deleteMockServerLog"]
    assert not run(owner, "GetMockServerLogs", mockServerID=sid)["mockServerLogs"]

    run(owner, "UpdateMockServer", id=sid, input=dict(isPublic=True, delayInMs=1))
    http("GET", path+"/v2/pet/7", headers={"x-mock-response-code": "404"}, status=404)
    http("POST", path+"/v2/pet", status=405)
    http("GET", path+"/not-an-endpoint", status=404)
    http("GET", "/mock/v2/pet/7", headers={"Host": server["subdomain"]+".mock.localhost"})

    examples = {
        "q": dict(name="Get status", code=200, operationName="Check", operationType="query",
                  body='{"data":{"check":1}}'),
        "other": dict(name="Wildcard", code=207, operationType="query", body="wildcard"),
        "fallback": dict(name="REST", code=201, body="REST",
                         originalRequest={"method": "POST", "endpoint": "/graphql"}),
        "html": dict(name="Page", code=200, body="<h1>test</h1>", headers=[
            dict(key="Content-Type", value="Text/Html; charset=utf-8"),
            dict(key="Set-Cookie", value="bad=ok")],
            originalRequest={"method": "GET", "endpoint": "<<mock>>/page/<<id>>?q=hello+world"}),
    }
    new_example(owner, folder, "Examples", examples)
    multi = "query Check {check} query Other {other}"
    assert http("POST", path+"/graphql", body={"query": multi}, status=400)["errors"]
    result = http("POST", path+"/graphql", body={"query": multi, "operationName": "Check"})
    assert result == {"data": {"check": 1}}
    assert http("POST", path+"/graphql", body={"query": "{x}"}, status=207) == "wildcard"
    assert http("POST", path+"/graphql", body={"query": "query Check {check}"},
                headers={"x-mock-response-id": "other"}, status=207) == "wildcard"
    assert http("POST", path+"/graphql", body={"query": "mutation Check {save}"},
                headers={"x-mock-response-id": "q"}, status=201) == "REST"
    assert http("POST", path+"/graphql", body={"query": "not a query"}, status=201) == "REST"
    with client.open(Request(ROOT+path+"/page/1?q=hello%20world"), timeout=10) as response:
        assert response.headers.get_content_type() == "text/plain"
        assert response.headers["X-Content-Type-Options"] == "nosniff"
        assert not response.headers.get("Set-Cookie")
    http("GET", path+"/page/1?q=no-match", status=404)

    publish(owner, stranger, uid, folder)
    for active in (False, True):
        run(owner, "UpdateMockServer", id=sid, input={"isActive": active})
        http("GET", path+"/v2/pet/7", status=200 if active else 400)
    assert run(owner, "DeleteMockServer", id=sid)["deleteMockServer"]
    http("GET", path+"/v2/pet/7", status=404)
    assert not run(owner, "GetMyMockServers")["myMockServers"]
    assert db(f'''SELECT count(*) FROM "MockServerActivity" WHERE "mockServerID"='{sid}' ''') == "4"


def publish(owner, stranger, uid, folder):
    env = run(owner, "CreateUserEnvironment", name="Staging", variables="[]")["createUserEnvironment"]
    foreign = run(stranger, "CreateUserEnvironment", name="Private", variables="[]")["createUserEnvironment"]
    args = dict(title="Pet API", workspaceType="USER", workspaceID=uid, collectionID=folder,
                version="1.0", autoSync=False, metadata='{"description":"Pets"}', environmentID=env["id"])
    run(stranger, "CreatePublishedDoc", args=args, denied=True)
    run(owner, "CreatePublishedDoc", args={**args, "version": "1/2"}, denied=True)
    run(owner, "CreatePublishedDoc", args={**args, "environmentID": foreign["id"]}, denied=True)

    def create(item):
        return run(owner, "CreatePublishedDoc", args=item)["createPublishedDoc"]

    with ThreadPoolExecutor(max_workers=2) as pool:
        snapshot, live = pool.map(create, (args, {**args, "version": "current", "autoSync": True}))
    slug = snapshot["url"].split("/")[-2]
    assert live["url"].endswith(f"/{slug}/current")
    path = "/v1/published-docs/" + slug
    run(owner, "CreatePublishedDoc", args=args, denied=True)
    run(stranger, "PublishedDoc", id=snapshot["id"], denied=True)
    run(stranger, "UpdatePublishedDoc", id=snapshot["id"], args={"title": "No"}, denied=True)
    run(stranger, "DeletePublishedDoc", id=snapshot["id"], denied=True)
    read = run(owner, "PublishedDoc", id=live["id"])["publishedDoc"]
    assert read["creator"]["uid"] == uid and read["collection"]["id"] == folder
    assert json.loads(read["metadata"]) == {"description": "Pets"}
    assert len(run(owner, "UserPublishedDocsList", skip=0, take=5)["userPublishedDocsList"]) == 2
    run(owner, "UpdateUserEnvironment", id=env["id"], name="Production",
        variables=json.dumps([{"secret": True, "key": "password", "value": "hidden"}]))
    new_example(owner, folder, "Later", {})
    latest = http("GET", path)
    assert latest["version"] == "current" and len(latest["versions"]) == 2
    version_list = gql(owner, """
        query Versions($id: ID!) {
          publishedDoc(id: $id) { slug versions { id slug title autoSync version url } }
        }""", {"id": live["id"]})["publishedDoc"]
    assert version_list["slug"] == slug and version_list["versions"] == latest["versions"]
    assert latest["environmentName"] == "Production" and "hidden" not in latest["environmentVariables"]
    assert not set(latest) & {"workspaceID", "creatorUid", "environmentID", "collectionID"}
    frozen = http("GET", path+"/1.0")
    assert frozen["environmentName"] == "Staging"
    assert len(json.loads(frozen["documentTree"])["requests"]) == 7
    assert len(json.loads(latest["documentTree"])["requests"]) == 8
    run(owner, "UpdatePublishedDoc", id=live["id"], args={"environmentID": None, "autoSync": False})
    new_example(owner, folder, "Even later", {})
    changed = http("GET", path+"/current")
    assert changed["environmentName"] is None and changed["environmentVariables"] is None
    assert len(json.loads(changed["documentTree"])["requests"]) == 8
    assert run(owner, "DeletePublishedDoc", id=live["id"])["deletePublishedDoc"]
    assert http("GET", path)["id"] == snapshot["id"]
    http("GET", path+"/current", status=404)
    assert run(owner, "DeletePublishedDoc", id=snapshot["id"])["deletePublishedDoc"]
    http("GET", path, status=404)


def team():
    _, owner = user()
    uid, viewer = user()
    tid = run(owner, "CreateTeam", name="Docs team")["createTeam"]["id"]
    params = dict(name="Team mock", workspaceType="TEAM", workspaceID=tid, autoCreateCollection=True,
                  autoCreateRequestExample=True)
    server = run(owner, "CreateMockServer", input=params)["createMockServer"]
    sid, cid = server["id"], server["collection"]["id"]
    path = "/mock/"+server["subdomain"]+"/v2/pet/7"
    credentials = {"x-api-key": token(viewer)}
    http("GET", path, headers=credentials, status=401)
    run(viewer, "GetTeamMockServers", teamID=tid, denied=True)
    db(f"""INSERT INTO "TeamMember" (id,"userUid","teamID",role)
           VALUES ('{uuid4()}','{uid}','{tid}','VIEWER')""")
    http("GET", path, headers=credentials)
    assert run(viewer, "GetTeamMockServers", teamID=tid)["teamMockServers"][0]["id"] == sid
    run(viewer, "CreateMockServer", input=params, denied=True)
    run(viewer, "UpdateMockServer", id=sid, input={"name": "Forbidden"}, denied=True)
    run(viewer, "DeleteMockServer", id=sid, denied=True)
    args = dict(title="Team API", version="v1", workspaceType="TEAM", workspaceID=tid,
                collectionID=cid, autoSync=True, metadata="{}")
    run(viewer, "CreatePublishedDoc", args=args, denied=True)
    doc = run(owner, "CreatePublishedDoc", args=args)["createPublishedDoc"]
    docs = run(viewer, "TeamPublishedDocsList", teamID=tid, collectionID=cid, skip=0, take=10)
    assert docs["teamPublishedDocsList"][0]["id"] == doc["id"]
    run(viewer, "DeletePublishedDoc", id=doc["id"], denied=True)
    run(owner, "DeleteCollection", collectionID=cid)
    http("GET", "/v1/published-docs/"+doc["url"].split("/view/")[1], status=404)
    http("GET", path, headers=credentials, status=404)
    assert run(owner, "DeleteMockServer", id=sid)["deleteMockServer"]


def existing_collection():
    uid, owner = user()
    root = run(owner, "CreateRESTRootUserCollection", title="Root")["createRESTRootUserCollection"]["id"]
    child = run(owner, "CreateRESTChildUserCollection", parentUserCollectionID=root,
                title="Nested")["createRESTChildUserCollection"]["id"]
    new_example(owner, child, "Nested example", {
        "demo": dict(name="Example", code=201, body="Nested",
                     originalRequest={"method": "GET", "endpoint": "https://example.org/inside"}),
    })
    params = dict(name="Existing", collectionID=root, workspaceType="USER", isPublic=True)
    server = run(owner, "CreateMockServer", input=params)["createMockServer"]
    path = "/mock/" + server["subdomain"]
    assert http("GET", path+"/inside", status=201) == "Nested"
    assert http("GET", path+"/other", headers={"x-mock-response-name": "Example"}, status=201) == "Nested"
    logs = run(owner, "GetMockServerLogs", mockServerID=server["id"], take=1, skip=1)["mockServerLogs"]
    assert len(logs) == 1 and logs[0]["responseStatus"] == 201
    args = dict(title="Nested", version="v1", workspaceType="USER", workspaceID=uid,
                collectionID=root, autoSync=False, metadata="{}")
    doc = run(owner, "CreatePublishedDoc", args=args)["createPublishedDoc"]
    public = "/v1/published-docs/"+doc["url"].split("/view/")[1]
    tree = json.loads(http("GET", public)["documentTree"])
    assert tree["folders"][0]["requests"][0]["name"] == "Nested example"
    assert run(owner, "DeleteUserCollection", userCollectionID=root)["deleteUserCollection"]
    http("GET", path+"/inside", status=404)
    assert not run(owner, "UserPublishedDocsList", skip=0, take=5)["userPublishedDocsList"]
    http("GET", public, status=404)
    assert run(owner, "DeleteMockServer", id=server["id"])["deleteMockServer"]


if __name__ == "__main__":
    personal()
    team()
    existing_collection()
    print(f"Mock servers and published docs passed using {len(used)} distinct frontend documents")
