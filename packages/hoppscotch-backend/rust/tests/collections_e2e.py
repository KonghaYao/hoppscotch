"""Exercise both tree stores through the published GraphQL and search APIs."""
import json
from concurrent.futures import ThreadPoolExecutor

from common import db, gql, http, user
from workflow_e2e import run, used


def personal():
    uid, jwt = user()
    _, outsider = user()
    root = run(jwt, "CreateGQLRootUserCollection", title="Queries")["createGQLRootUserCollection"]["id"]
    child = run(jwt, "CreateGQLChildUserCollection", parentUserCollectionID=root,
                title="Nested")["createGQLChildUserCollection"]["id"]
    rest = run(jwt, "CreateRESTRootUserCollection", title="Calls")["createRESTRootUserCollection"]["id"]
    run(jwt, "CreateRESTChildUserCollection", parentUserCollectionID=root, title="Wrong type", denied=True)
    run(jwt, "MoveUserCollection", userCollectionID=root, destCollectionID=child, denied=True)
    run(jwt, "MoveUserCollection", userCollectionID=child, destCollectionID=rest, denied=True)
    run(outsider, "RenameUserCollection", userCollectionID=root, newTitle="Other", denied=True)
    run(jwt, "RenameUserCollection", userCollectionID=root, newTitle="New queries")
    run(jwt, "UpdateUserCollection", userCollectionID=root, data="bad JSON", denied=True)
    updated = run(jwt, "UpdateUserCollection", userCollectionID=root, data='{"v":2}')["updateUserCollection"]
    assert updated["title"] == "New queries" and json.loads(updated["data"]) == {"v": 2}

    request = run(jwt, "CreateGQLUserRequest", collectionID=child, title="Before",
                  request="{}")["createGQLUserRequest"]["id"]
    run(jwt, "UpdateGQLUserRequest", id=request, title="After", request='{"query":"{ me { uid } }"}')
    run(jwt, "UpdateRESTUserRequest", id=request, title="Wrong", request="{}", denied=True)
    nested = run(jwt, "GetGQLRootUserCollections")["rootGQLUserCollections"][0]["childrenGQL"][0]
    assert nested["parent"]["id"] == root and nested["requests"][0]["title"] == "After"
    run(jwt, "MoveUserRequest", sourceCollectionID=child, requestID=request,
        destinationCollectionID=rest, denied=True)
    run(jwt, "MoveUserRequest", sourceCollectionID=child, requestID=request, destinationCollectionID=root)
    view = gql(jwt, """query($root: ID!, $request: ID!) {
        userCollection(userCollectionID:$root) { id user { uid } requests { id } }
        userRequest(id:$request) { collectionID createdOn user { uid } }
        userGQLRequests(collectionID:$root) { id }
        userRESTRequests { id }
    }""", {"root": root, "request": request})
    assert view["userRequest"]["collectionID"] == root and view["userRequest"]["createdOn"]
    assert view["userRequest"]["user"]["uid"] == view["userCollection"]["user"]["uid"] == uid
    assert view["userGQLRequests"] == view["userCollection"]["requests"] == [{"id": request}]
    assert not view["userRESTRequests"]
    run(jwt, "DeleteUserRequest", requestID=request)
    run(jwt, "MoveUserCollection", userCollectionID=child)
    run(jwt, "UpdateUserCollectionOrder", collectionID=child, nextCollectionID=root)
    assert run(jwt, "GetGQLRootUserCollections", take=1)["rootGQLUserCollections"][0]["id"] == child
    assert run(jwt, "GetGQLRootUserCollections", cursor=child)["rootGQLUserCollections"][0]["id"] == root
    run(jwt, "DeleteUserCollection", userCollectionID=child)

    package = [{"name": "Imported", "data": '{"v":3}', "requests": [],
                "folders": [{"name": "Sub", "folders": [], "requests": [
                    {"name": "Zulu", "method": "POST"}, {"name": "Alpha", "method": "GET"}]}]}]
    run(jwt, "ImportUserCollectionsFromJSON", reqType="REST", parentCollectionID=rest,
        jsonString=json.dumps(package + [{"name": "Broken"}]), denied=True)
    assert not run(jwt, "GetUserRootCollections")["rootRESTUserCollections"][0]["childrenREST"]
    result = run(jwt, "ImportUserCollectionsFromJSON", reqType="REST", parentCollectionID=rest,
                 jsonString=json.dumps(package))["importUserCollectionsFromJSON"]
    original = json.loads(result["exportedCollection"])[0]
    assert result["collectionType"] == "REST" and json.loads(original["data"]) == {"v": 3}
    sub = original["folders"][0]
    created = run(jwt, "CreateRESTUserRequest", collectionID=rest, title="New",
                  request='{"method":"POST"}')["createRESTUserRequest"]["id"]
    changed = run(jwt, "UpdateRESTUserRequest", id=created, title="Middle",
                  request='{"method":"DELETE"}')["updateRESTUserRequest"]
    assert json.loads(changed["request"]) == {"method": "DELETE"}
    run(jwt, "MoveUserRequest", requestID=created, sourceCollectionID=rest,
        destinationCollectionID=sub["id"], nextRequestID=sub["requests"][1]["id"])
    moved = gql(jwt, "query($id: ID!) { userRESTRequests(collectionID:$id) {title} }", {"id": sub["id"]})
    assert [r["title"] for r in moved["userRESTRequests"]] == ["Zulu", "Middle", "Alpha"]
    run(jwt, "DeleteUserRequest", requestID=created)
    run(jwt, "SortUserCollections", parentCollectionID=sub["id"], sortOption="TITLE_ASC")
    copied = run(jwt, "DuplicateUserCollection", reqType="REST",
                 collectionID=original["id"])["duplicateUserCollection"]
    clone = json.loads(copied["exportedCollection"])[0]
    assert clone["name"] == "Imported - Duplicate" and clone["id"] != original["id"]
    assert [r["name"] for r in clone["folders"][0]["requests"]] == ["Alpha", "Zulu"]
    assert clone["folders"][0]["requests"][0]["id"] != sub["requests"][1]["id"]
    query = "query($id: ID!) {exportUserCollectionToJSON(collectionID:$id)}"
    exported = json.loads(gql(jwt, query, {"id": rest})["exportUserCollectionToJSON"])
    assert exported["folders"][1] == clone
    gql(outsider, query, {"id": rest}, error=True)
    run(jwt, "DeleteUserCollection", userCollectionID=rest)
    assert db(f"""SELECT count(*) FROM "UserRequest" WHERE "userUid"='{uid}'""") == "0"

    run(jwt, "DeleteUserCollection", userCollectionID=root)
    # Empty-parent concurrency cannot be protected by a lock on existing siblings.
    def insert(index):
        return run(jwt, "CreateRESTRootUserCollection", title=f"Parallel {index}")["createRESTRootUserCollection"]["id"]

    with ThreadPoolExecutor(max_workers=4) as pool:
        ids = list(pool.map(insert, range(8)))
    assert len(set(ids)) == 8
    assert db(f"""SELECT count(DISTINCT "orderIndex") FROM "UserCollection"
                  WHERE "userUid"='{uid}' AND "parentID" IS NULL""") == "8"


def shared():
    _, jwt = user()
    _, outsider = user()
    tid = run(jwt, "CreateTeam", name="Source")["createTeam"]["id"]
    second = run(jwt, "CreateTeam", name="Other")["createTeam"]["id"]
    package = [{"name": "API", "requests": [], "folders": [
        {"name": "Find folder", "folders": [], "requests": [
            {"name": "Find jobs", "method": "POST"}, {"name": "Find accounts", "method": "GET"}]},
        {"name": "Backup", "requests": [], "folders": []}]}]
    assert run(jwt, "ImportFromJSON", teamID=tid, jsonString=json.dumps(package))["importCollectionsFromJSON"]
    root = run(jwt, "RootCollectionsOfTeam", teamID=tid)["rootCollectionsOfTeam"][0]["id"]
    backup = run(jwt, "CreateNewRootCollection", title="Other", teamID=second)["createRootCollection"]["id"]
    run(jwt, "ExportCollectionToJSON", teamID=second, collectionID=root, denied=True)
    tree = json.loads(run(jwt, "ExportCollectionToJSON", teamID=tid, collectionID=root)["exportCollectionToJSON"])
    folder, target = [item["id"] for item in tree["folders"]]
    jobs, accounts = [item["id"] for item in tree["folders"][0]["requests"]]
    for operation, args in (
        ("GetSingleRequest", {"requestID": jobs}),
        ("GetCollectionRequests", {"collectionID": folder}),
        ("DeleteCollection", {"collectionID": folder}),
    ):
        assert run(outsider, operation, denied=True, **args)[0]["message"] == "team_req/not_member"
    run(jwt, "MoveRESTTeamCollection", collectionID=root, parentCollectionID=folder, denied=True)
    run(jwt, "MoveRESTTeamCollection", collectionID=target, parentCollectionID=backup, denied=True)
    run(jwt, "MoveRESTTeamRequest", requestID=jobs, collectionID=backup, denied=True)
    run(jwt, "UpdateLookUpRequestOrder", collectionID=folder, requestID=accounts, nextRequestID=jobs)
    assert run(jwt, "GetCollectionRequests", collectionID=folder)["requestsInCollection"][0]["id"] == accounts
    run(jwt, "SortTeamCollections", teamID=tid, parentCollectionID=folder, sortOption="TITLE_DESC")
    assert run(jwt, "GetCollectionRequests", collectionID=folder)["requestsInCollection"][0]["id"] == jobs
    run(jwt, "UpdateCollectionOrder", collectionID=target, destCollID=folder)
    assert run(jwt, "GetCollectionChildrenIDs", collectionID=root)["collection"]["children"][0]["id"] == target
    run(jwt, "RenameCollection", collectionID=target, newTitle="Temporary")
    changed = run(jwt, "UpdateTeamCollection", collectionID=target, newTitle="Destination",
                  data='{"test":true}')["updateTeamCollection"]
    assert json.loads(changed["data"]) == {"test": True}
    summary = run(jwt, "GetCollectionTitleAndData", collectionID=target)["collection"]
    assert summary == {"title": changed["title"], "data": changed["data"]}
    path = f"/v1/team-collection/search/{tid}?searchQuery=find&skip=0&take=5"
    http("GET", path, outsider, status=403)
    results = http("GET", path, jwt)["data"]
    assert len(results) == 3
    found = next(item for item in results if item["id"] == jobs)
    assert found["method"] == "POST" and found["path"][0]["id"] == folder
    assert found["path"][0]["path"][0]["id"] == root
    requests = gql(jwt, """query($t:ID!) { searchForRequest(teamID:$t, searchTerm:"jobs") {
        id team { id } collection { id } } }""", {"t": tid})["searchForRequest"]
    assert requests == [{"id": jobs, "team": {"id": tid}, "collection": {"id": folder}}]
    run(jwt, "MoveRESTTeamRequest", requestID=jobs, collectionID=target)
    run(jwt, "MoveRESTTeamCollection", collectionID=target)
    run(jwt, "DuplicateTeamCollection", collectionID=target)
    roots = run(jwt, "RootCollectionsOfTeam", teamID=tid)["rootCollectionsOfTeam"]
    assert [item["title"] for item in roots] == ["API", "Destination", "Destination - Duplicate"]
    assert run(jwt, "DeleteRequest", requestID=jobs)["deleteRequest"]


if __name__ == "__main__":
    personal()
    shared()
    print(f"Collection ordering, isolation, search and transfers passed using {len(used)} UI documents")
