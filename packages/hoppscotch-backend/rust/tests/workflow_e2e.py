"""Exercise the UI's unmodified documents against a live disposable server."""

import json
from pathlib import Path

from common import gql, user

PACKAGES = Path(__file__).resolve().parents[3]
DOCUMENT_DIRS = {
    "common": PACKAGES / "hoppscotch-common/src/helpers/backend/gql",
    "web": PACKAGES / "hoppscotch-selfhost-web/src/api",
    "admin": PACKAGES / "hoppscotch-sh-admin/src/helpers/backend/gql",
}
DOCUMENTS = DOCUMENT_DIRS["common"]
used = set()


def document_path(document):
    package, sep, name = document.partition("/")
    if not sep:
        package, name = "common", document
    if "/" in name:
        # The web package keeps CreateUserEnvironment in both folders.
        return DOCUMENT_DIRS[package] / f"{name}.graphql"
    operation, = DOCUMENT_DIRS[package].glob(f"*/{name}.graphql")
    return operation


def run(token, document, *, denied=False, **variables):
    operation = document_path(document)
    used.add(operation)
    return gql(token, operation.read_text(encoding="utf-8"), variables, error=denied)


def team_flow():
    uid, owner = user()
    member_uid, member = user()
    assert run(owner, "Me")["me"]["uid"] == uid
    team = run(owner, "CreateTeam", name="Workspace")["createTeam"]
    tid = team["id"]
    assert team["myRole"] == "OWNER" and team["ownersCount"] == 1
    assert team["members"][0]["user"]["uid"] == uid
    assert team["members"][0]["role"] == "OWNER"
    assert run(owner, "GetMyTeams")["myTeams"][0]["id"] == tid
    assert not run(member, "GetMyTeams")["myTeams"]
    run(member, "GetTeam", teamID=tid, denied=True)
    run(owner, "LeaveTeam", teamID=tid, denied=True)

    root = run(owner, "CreateNewRootCollection", title="API", teamID=tid)
    root_id = root["createRootCollection"]["id"]
    child = run(owner, "CreateChildCollection", childTitle="Jobs", collectionID=root_id)
    child_id = child["createChildCollection"]["id"]
    roots = run(owner, "RootCollectionsOfTeam", teamID=tid)["rootCollectionsOfTeam"]
    assert [r["id"] for r in roots] == [root_id]
    children = run(owner, "GetCollectionChildren", collectionID=root_id)["collection"]["children"]
    assert [c["id"] for c in children] == [child_id]
    folder = run(owner, "GetSingleCollection", collectionID=child_id)["collection"]
    assert folder["parent"]["id"] == root_id

    request = {"name": "Jobs", "method": "GET", "endpoint": "<<base>>/jobs"}
    created = run(
        owner, "CreateRequestInCollection", collectionID=child_id,
        data={"teamID": tid, "title": "Jobs", "request": json.dumps(request)},
    )["createRequestInCollection"]
    rid = created["id"]
    assert created["collection"]["team"]["id"] == tid
    assert created["collection"]["id"] == child_id
    run(member, "GetSingleRequest", requestID=rid, denied=True)
    run(member, "GetCollectionRequests", collectionID=child_id, denied=True)
    run(member, "DeleteCollection", collectionID=child_id, denied=True)

    # Use the admin console to grant initial membership without sending mail.
    _, admin = user(admin=True)
    email = run(member, "GetUserInfo")["me"]["email"]
    viewer = run(
        admin, "admin/AddUserToTeamByAdmin", userEmail=email, teamID=tid, role="VIEWER",
    )["addUserToTeamByAdmin"]
    assert viewer["role"] == "VIEWER" and viewer["user"]["uid"] == member_uid
    reqs = run(member, "GetCollectionRequests", collectionID=child_id)["requestsInCollection"]
    assert len(reqs) == 1 and reqs[0]["id"] == rid
    assert json.loads(reqs[0]["request"]) == request
    run(member, "DeleteRequest", requestID=rid, denied=True)
    run(member, "CreateTeamEnvironment", teamID=tid, name="Blocked", variables="[]", denied=True)
    role = run(owner, "UpdateTeamMemberRole", userUid=member_uid, teamID=tid, newRole="EDITOR")
    assert role["updateTeamAccessRole"]["role"] == "EDITOR"
    run(member, "RenameTeam", teamID=tid, newName="Blocked", denied=True)

    request["endpoint"] = "<<base>>/tasks"
    updated = run(
        member, "UpdateRequest", requestID=rid,
        data={"title": "Tasks", "request": json.dumps(request)},
    )["updateRequest"]
    assert updated["title"] == "Tasks"
    saved = run(owner, "GetSingleRequest", requestID=rid)["request"]
    assert saved["collectionID"] == child_id and json.loads(saved["request"]) == request
    folders = json.loads(run(owner, "ExportAsJSON", teamID=tid)["exportCollectionsToJSON"])
    exported = folders[0]["folders"][0]["requests"][0]
    assert exported["id"] == rid and exported["endpoint"] == request["endpoint"]

    values = [{"key": "base", "value": "https://api.example.org", "secret": False}]
    env = run(member, "CreateTeamEnvironment", teamID=tid, name="Test", variables="[]")
    eid = env["createTeamEnvironment"]["id"]
    run(owner, "UpdateTeamEnvironment", id=eid, name="Shared", variables=json.dumps(values))
    envs = run(member, "GetTeamEnvironments", teamID=tid)["team"]["teamEnvironments"]
    assert len(envs) == 1 and envs[0]["teamID"] == tid
    assert envs[0]["id"] == eid and json.loads(envs[0]["variables"]) == values
    assert run(owner, "RemoveTeamMember", userUid=member_uid, teamID=tid)["removeTeamMember"]
    run(member, "GetTeamEnvironments", teamID=tid, denied=True)
    run(member, "DeleteTeamEnvironment", id=eid, denied=True)
    assert run(owner, "DeleteTeamEnvironment", id=eid)["deleteTeamEnvironment"]
    assert run(owner, "DeleteCollection", collectionID=root_id)["deleteCollection"]
    run(owner, "GetSingleRequest", requestID=rid, denied=True)
    assert run(owner, "DeleteTeam", teamID=tid)["deleteTeam"]
    assert not run(owner, "GetMyTeams")["myTeams"]


def personal_flow():
    uid, token = user()
    _, other = user()
    request = {"name": "健康检查", "method": "GET", "endpoint": "https://example.org/health"}
    raw = json.dumps(request)
    folder = run(token, "CreateRESTRootUserCollection", title="Private")["createRESTRootUserCollection"]
    fid = folder["id"]
    item = run(
        token, "CreateRESTUserRequest", collectionID=fid, title=request["name"], request=raw,
    )["createRESTUserRequest"]
    assert json.loads(item["request"]) == request
    run(other, "DeleteUserRequest", requestID=item["id"], denied=True)
    assert not run(other, "GetUserRootCollections")["rootRESTUserCollections"]
    private = run(token, "ExportUserCollectionsToJSON", collectionType="REST")
    data = json.loads(private["exportUserCollectionsToJSON"]["exportedCollection"])
    assert data[0]["requests"][0]["id"] == item["id"]

    env = run(token, "CreateUserEnvironment", name="Mine", variables="[]")["createUserEnvironment"]
    assert env["userUid"] == uid and not env["isGlobal"]
    run(other, "UpdateUserEnvironment", id=env["id"], name="Wrong", variables="[]", denied=True)
    envs = run(token, "GetUserEnvironments")["me"]["environments"]
    assert any(e["id"] == env["id"] and e["name"] == "Mine" for e in envs)
    assert run(token, "DeleteUserEnvironments", id=env["id"])["deleteUserEnvironment"]

    settings = run(token, "CreateUserSettings", properties="{}")["createUserSettings"]
    assert json.loads(settings["properties"]) == {}
    props = {"theme": "dark", "compact": True}
    run(token, "UpdateUserSettings", properties=json.dumps(props))
    saved = run(token, "GetUserSettings")["me"]["settings"]
    assert saved["id"] == settings["id"] and json.loads(saved["properties"]) == props

    metadata = {"status": 200, "duration": 6}
    history = run(
        token, "CreateUserHistory", reqData=raw, resMetadata=json.dumps(metadata), reqType="REST",
    )["createUserHistory"]
    hid = history["id"]
    run(other, "ToggleHistoryStarStatus", id=hid, denied=True)
    run(other, "RemoveRequestFromHistory", id=hid, denied=True)
    run(token, "ToggleHistoryStarStatus", id=hid)
    mine = run(token, "GetRestUserHistory", take=1)["me"]
    assert not mine["GQLHistory"] and len(mine["RESTHistory"]) == 1
    entry = mine["RESTHistory"][0]
    assert entry["id"] == hid and entry["userUid"] == uid and entry["isStarred"]
    assert entry["reqType"] == "REST" and entry["executedOn"]
    assert json.loads(entry["request"]) == request
    assert json.loads(entry["responseMetadata"]) == metadata
    run(token, "RemoveRequestFromHistory", id=hid)
    assert not run(token, "GetRestUserHistory")["me"]["RESTHistory"]

    code = run(token, "CreateShortcode", request=raw)["createShortcode"]["id"]
    run(other, "DeleteShortcode", code=code, denied=True)
    assert run(token, "GetMyShortcodes")["myShortcodes"][0]["id"] == code
    shared = run(None, "ResolveShortcode", code=code)["shortcode"]
    assert json.loads(shared["request"]) == request
    assert run(token, "DeleteShortcode", code=code)["revokeShortcode"]
    run(None, "ResolveShortcode", code=code, denied=True)


def selfhost_flow():
    uid, token = user()
    display = run(token, "web/UpdateUserDisplayName", updatedDisplayName="Flow User")
    assert display["updateDisplayName"]["displayName"] == "Flow User"
    assert run(token, "GetUserInfo")["me"]["displayName"] == "Flow User"
    assert run(token, "web/GetProxyAppUrl")["proxyAppUrl"]["name"] == "PROXY_APP_URL"
    assert run(token, "web/IsUserHistoryEnabled")["isUserHistoryEnabled"]["value"] == "ENABLE"
    assert run(token, "web/GetSMTPStatus") == run(token, "admin/IsSMTPEnabled")

    values = [{"key": "lang", "value": "zh"}]
    global_env = run(token, "web/CreateUserGlobalEnvironment", variables=json.dumps(values))
    eid = global_env["createUserGlobalEnvironment"]["id"]
    env = run(token, "web/GetGlobalEnvironments")["me"]["globalEnvironments"]
    assert env["isGlobal"] and env["userUid"] == uid and env["id"] == eid
    assert json.loads(env["variables"]) == values
    run(token, "web/ClearGlobalEnvironments", id=eid)
    cleared = run(token, "web/GetGlobalEnvironments")["me"]["globalEnvironments"]
    assert json.loads(cleared["variables"]) == []

    root = run(token, "web/CreateGQLRootUserCollection", title="Queries")
    fid = root["createGQLRootUserCollection"]["id"]
    child = run(token, "web/CreateGQLChildUserCollection", title="Items", parentUserCollectionID=fid)
    cid = child["createGQLChildUserCollection"]["id"]
    rows = run(token, "web/GetRootGQLUserCollections")["rootGQLUserCollections"]
    assert rows[0]["type"] == "GQL" and rows[0]["childrenGQL"][0]["id"] == cid
    assert not run(token, "web/GetUserRootCollections")["rootRESTUserCollections"]
    raw = json.dumps({"name": "Items", "query": "query Items { items { id } }"})
    request = run(token, "web/CreateGQLUserRequest", title="Items", request=raw, collectionID=cid)
    rid = request["createGQLUserRequest"]["id"]
    run(token, "web/UpdateGQLUserRequest", title="Saved", request=raw, id=rid)
    export = run(token, "web/ExportUserCollectionsToJSON", collectionType="GQL")
    data = json.loads(export["exportUserCollectionsToJSON"]["exportedCollection"])
    saved = data[0]["folders"][0]["requests"][0]
    assert saved["name"] == "Saved" and saved["id"] == rid
    assert run(token, "web/DeleteUserCollection", userCollectionID=fid)["deleteUserCollection"]
    assert not run(token, "web/GetRootGQLUserCollections")["rootGQLUserCollections"]


def admin_flow():
    _, admin = user(admin=True)
    uid, client = user()
    run(client, "admin/Metrics", denied=True)
    run(client, "admin/InfraTokens", denied=True)
    metrics = run(admin, "admin/Metrics")["infra"]
    assert metrics["usersCount"] >= 2
    run(admin, "admin/UpdateUserDisplayNameByAdmin", userUID=uid, name="Operator")
    person = run(admin, "admin/UserInfo", uid=uid)["infra"]["userInfo"]
    assert person["displayName"] == "Operator" and not person["isAdmin"]
    people = run(admin, "admin/UsersListV2", searchString=person["email"], skip=0, take=1)
    assert people["infra"]["allUsersV2"][0]["uid"] == uid

    team = run(admin, "admin/CreateTeam", userUid=uid, name="Admin Workspace")["createTeamByAdmin"]
    tid = team["id"]
    assert team["members"][0]["user"]["uid"] == uid
    assert run(admin, "admin/Metrics")["infra"]["teamsCount"] == metrics["teamsCount"] + 1
    run(admin, "admin/RenameTeam", uid=tid, name="Room " + uid)
    teams = run(admin, "admin/TeamListV2", searchString=uid, skip=0, take=1)["infra"]
    assert teams["allTeamsV2"][0]["id"] == tid
    info = run(admin, "admin/TeamInfo", teamID=tid)["infra"]["teamInfo"]
    assert info["ownersCount"] == 1 and info["teamMembers"][0]["role"] == "OWNER"
    owned = run(admin, "admin/TeamsOfUserByAdmin", userUid=uid)["teamsOfUserByAdmin"]
    assert [t["id"] for t in owned] == [tid]
    assert run(admin, "admin/RemoveTeam", uid=tid)["deleteTeamByAdmin"]
    assert not run(client, "GetMyTeams")["myTeams"]

    run(admin, "admin/CreateInfraToken", label="Temporary", expiryInDays=2, denied=True)
    token = run(admin, "admin/CreateInfraToken", label="Temporary", expiryInDays=7)
    assert token["createInfraToken"]["token"]
    ident = token["createInfraToken"]["info"]["id"]
    listed = run(admin, "admin/InfraTokens", skip=0, take=1)["infraTokens"]
    assert listed[0]["id"] == ident and listed[0]["expiresOn"]
    run(client, "admin/RevokeInfraToken", id=ident, denied=True)
    assert run(admin, "admin/RevokeInfraToken", id=ident)["revokeInfraToken"]


if __name__ == "__main__":
    team_flow()
    personal_flow()
    selfhost_flow()
    admin_flow()
    print(f"Frontend workflows passed using {len(used)} distinct GraphQL documents")
