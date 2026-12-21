"""Exercise every collection subscription with real UI documents and mutations."""
import json

from common import user
from teams_ws_e2e import listen, one
from workflow_e2e import run

PERSONAL = (
    "UserCollectionCreated", "UserCollectionMoved", "UserCollectionOrderUpdated",
    "UserCollectionRemoved", "UserCollectionUpdated", "userCollectionDuplicated",
    "UserRootCollectionsSorted", "UserChildCollectionSorted", "UserRequestCreated",
    "UserRequestDeleted", "UserRequestMoved", "UserRequestUpdated",
)
SHARED = (
    "TeamCollectionAdded", "TeamCollectionMoved", "TeamCollectionOrderUpdated",
    "TeamCollectionRemoved", "TeamCollectionUpdated", "TeamRootCollectionsSorted",
    "TeamChildCollectionSorted", "TeamRequestAdded", "TeamRequestDeleted",
    "TeamRequestMoved", "TeamRequestOrderUpdated", "TeamRequestUpdated",
)


def exercise(ws, token, tid):
    observed = set()

    def change(document, mutation, **variables):
        run(token, mutation, **variables)
        payload = one(ws, document)
        observed.add(document)
        return payload

    _, other = user()
    # Events for an unrelated account must never arrive on this connection.
    run(other, "CreateRESTRootUserCollection", title="Invisible")
    root = change("UserCollectionCreated", "CreateRESTRootUserCollection", title="Root")
    assert root["title"] == "Root" and root["type"] == "REST" and root["parent"] is None
    parent = root["id"]
    item = change("UserCollectionCreated", "CreateRESTRootUserCollection", title="Child")["id"]
    order = change("UserCollectionOrderUpdated", "UpdateUserCollectionOrder",
                   collectionID=item, nextCollectionID=parent)
    assert order["userCollection"]["id"] == item and order["nextUserCollection"]["id"] == parent
    moved = change("UserCollectionMoved", "MoveUserCollection", userCollectionID=item,
                   destCollectionID=parent)
    assert moved["parent"]["id"] == parent
    renamed = change("UserCollectionUpdated", "UpdateUserCollection", userCollectionID=item,
                     newTitle="Renamed", data='{"v": 3}')
    assert renamed["title"] == "Renamed" and json.loads(renamed["data"]) == {"v": 3}
    req = change("UserRequestCreated", "CreateRESTUserRequest", collectionID=parent,
                 title="Test", request='{"method":"GET"}')
    assert json.loads(req["request"]) == {"method": "GET"}
    updated = change("UserRequestUpdated", "UpdateRESTUserRequest", id=req["id"],
                     title="Updated", request='{"method":"PUT"}')
    assert updated["id"] == req["id"] and updated["title"] == "Updated"
    moved = change("UserRequestMoved", "MoveUserRequest", sourceCollectionID=parent,
                   requestID=req["id"], destinationCollectionID=item)
    assert moved["request"]["collectionID"] == item and moved["nextRequest"] is None
    copied = change("userCollectionDuplicated", "DuplicateUserCollection",
                    reqType="REST", collectionID=parent)
    child, = json.loads(copied["childCollections"])
    assert copied["id"] != parent and child["title"] == "Renamed"
    assert child["requests"][0]["id"] != req["id"]
    assert json.loads(child["requests"][0]["request"])["method"] == "PUT"
    assert change("UserRootCollectionsSorted", "SortUserCollections",
                  sortOption="TITLE_ASC") == {"parentCollectionID": None, "sortOption": "TITLE_ASC"}
    assert change("UserChildCollectionSorted", "SortUserCollections", parentCollectionID=parent,
                  sortOption="TITLE_DESC") == {"parentCollectionID": parent, "sortOption": "TITLE_DESC"}
    assert change("UserRequestDeleted", "DeleteUserRequest", requestID=req["id"])["id"] == req["id"]
    assert change("UserCollectionRemoved", "DeleteUserCollection",
                  userCollectionID=item) == {"id": item, "type": "REST"}

    parent = change("TeamCollectionAdded", "CreateNewRootCollection", teamID=tid, title="API")["id"]
    item = change("TeamCollectionAdded", "CreateNewRootCollection", teamID=tid, title="Tests")["id"]
    order = change("TeamCollectionOrderUpdated", "UpdateCollectionOrder",
                   collectionID=item, destCollID=parent)
    assert order["collection"]["id"] == item and order["nextCollection"]["id"] == parent
    moved = change("TeamCollectionMoved", "MoveRESTTeamCollection", collectionID=item,
                   parentCollectionID=parent)
    assert moved["parent"]["id"] == parent
    renamed = change("TeamCollectionUpdated", "UpdateTeamCollection", collectionID=item,
                     newTitle="Renamed")
    assert renamed["title"] == "Renamed" and renamed["parent"]["id"] == parent
    req = change("TeamRequestAdded", "CreateRequestInCollection", collectionID=parent,
                 data={"teamID": tid, "title": "Test", "request": '{"method":"GET"}'})
    assert req["collectionID"] == parent and json.loads(req["request"])["method"] == "GET"
    updated = change("TeamRequestUpdated", "UpdateRequest", requestID=req["id"],
                     data={"title": "Renamed"})
    assert updated["title"] == "Renamed" and updated["id"] == req["id"]
    order = change("TeamRequestOrderUpdated", "UpdateLookUpRequestOrder", collectionID=parent,
                   requestID=req["id"])
    assert order["request"]["id"] == req["id"] and order["nextRequest"] is None
    moved = change("TeamRequestMoved", "MoveRESTTeamRequest", requestID=req["id"], collectionID=item)
    assert moved["collectionID"] == item
    assert change("TeamRootCollectionsSorted", "SortTeamCollections", teamID=tid,
                  sortOption="TITLE_ASC") is True
    assert change("TeamChildCollectionSorted", "SortTeamCollections", teamID=tid,
                  parentCollectionID=parent, sortOption="TITLE_DESC") == parent
    assert change("TeamRequestDeleted", "DeleteRequest", requestID=req["id"]) == req["id"]
    assert change("TeamCollectionRemoved", "DeleteCollection", collectionID=item) == item
    assert observed == set(PERSONAL + SHARED)
    print(f"All {len(observed)} collection UI subscriptions passed over {ws.subprotocol}")


if __name__ == "__main__":
    for modern in (False, True):
        _, token = user()
        tid = run(token, "CreateTeam", name="Sync")["createTeam"]["id"]
        with listen(token, PERSONAL + SHARED, tid, modern=modern) as ws:
            exercise(ws, token, tid)
