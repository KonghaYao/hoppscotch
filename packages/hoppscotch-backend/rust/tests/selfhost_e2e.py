"""Remaining self-hosted web operations using the actual frontend files."""

import json

from common import user
from workflow_e2e import DOCUMENT_DIRS, run, selfhost_flow, used


def environments(token):
    first = run(token, "web/mutations/CreateUserEnvironment", name="London", variables="[]")
    second = run(token, "web/queries/CreateUserEnvironment", name="Berlin", variables="[]")
    first_id = first["createUserEnvironment"]["id"]
    second_id = second["createUserEnvironment"]["id"]
    assert first_id != second_id
    values = [{"key": "x", "value": "ä"}]
    run(token, "web/UpdateUserEnvironment", id=first_id, name="Paris", variables=json.dumps(values))
    listed = run(token, "web/GetUserEnvironments")["me"]["environments"]
    assert {item["id"] for item in listed} == {first_id, second_id}
    changed, = [item for item in listed if item["id"] == first_id]
    assert changed["name"] == "Paris" and json.loads(changed["variables"]) == values
    for eid in (first_id, second_id):
        assert run(token, "web/DeleteUserEnvironments", id=eid)["deleteUserEnvironment"]
    assert not run(token, "web/GetUserEnvironments")["me"]["environments"]


def settings_and_history(token):
    saved = run(token, "web/CreateUserSettings", properties="{}")["createUserSettings"]["id"]
    run(token, "web/UpdateUserSettings", properties='{"wrap":true}')
    current = run(token, "web/GetUserSettings")["me"]["settings"]
    assert current["id"] == saved and json.loads(current["properties"]) == {"wrap": True}

    for kind in ("REST", "GQL"):
        run(token, "web/CreateUserHistory", reqData="{}", resMetadata="{}", reqType=kind)
    both = run(token, "web/GetRestUserHistory")["me"]
    rid = both["RESTHistory"][0]["id"]
    gid = both["GQLHistory"][0]["id"]
    run(token, "web/ToggleHistoryStarStatus", id=rid)
    run(token, "web/RemoveRequestFromHistory", id=gid)
    history = run(token, "web/GetRestUserHistory")["me"]
    assert not history["GQLHistory"] and history["RESTHistory"][0]["isStarred"]
    assert run(token, "web/DeleteAllUserHistory", reqType="REST")["deleteAllUserHistory"] == {
        "count": 1, "reqType": "REST",
    }


def tree(token):
    root = run(token, "web/CreateRESTRootUserCollection", title="Root")["createRESTRootUserCollection"]
    rid = root["id"]
    child = run(token, "web/CreateRESTChildUserCollection", title="Child", parentUserCollectionID=rid)
    cid = child["createRESTChildUserCollection"]["id"]
    run(token, "web/RenameUserCollection", userCollectionID=cid, newTitle="Renamed")
    saved = run(token, "web/UpdateUserCollection", userCollectionID=cid, data='{"v":3}')
    assert saved["updateUserCollection"]["title"] == "Renamed"
    request = run(token, "web/CreateRESTUserRequest", title="Status", collectionID=rid, request="{}")
    req_id = request["createRESTUserRequest"]["id"]
    run(token, "web/MoveUserRequest", requestID=req_id, sourceCollectionID=rid, destinationCollectionID=cid)
    changed = run(
        token, "web/UpdateRESTUserRequest", id=req_id, title="List", request='{"method":"GET"}',
    )["updateRESTUserRequest"]
    assert changed["collectionID"] == cid and json.loads(changed["request"]) == {"method": "GET"}
    assert run(token, "web/DeleteUserRequest", requestID=req_id)["deleteUserRequest"]
    run(token, "web/MoveUserCollection", userCollectionID=cid)
    run(token, "web/UpdateUserCollectionOrder", collectionID=cid, nextCollectionID=rid)
    roots = run(token, "web/GetUserRootCollections")["rootRESTUserCollections"]
    assert [row["id"] for row in roots] == [cid, rid]
    package = [{"name": "Another", "folders": [], "requests": []}]
    run(token, "web/ImportUserCollectionsFromJSON", reqType="REST", jsonString=json.dumps(package))
    run(token, "web/SortUserCollections", sortOption="TITLE_ASC")
    roots = run(token, "web/GetUserRootCollections")["rootRESTUserCollections"]
    assert [row["title"] for row in roots] == ["Another", "Renamed", "Root"]


def additional_flows():
    _, token = user()
    environments(token)
    settings_and_history(token)
    tree(token)


if __name__ == "__main__":
    selfhost_flow()
    additional_flows()
    docs = set(DOCUMENT_DIRS["web"].glob("*/*.graphql"))
    operations = {path for path in docs if not path.read_text().lstrip().startswith("subscription")}
    assert not operations - used, operations - used
    print(f"Self-hosted web passed all {len(operations)} query and mutation documents")
