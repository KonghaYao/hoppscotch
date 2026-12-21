"""GraphQL membership, invitation, sharing and isolation checks on a disposable DB.

Use the same environment as workflow_e2e.py. SMTP should be disabled or
directed at a local test server. All test addresses use example.org.
"""

from concurrent.futures import ThreadPoolExecutor
import json
import re

from common import db, gql, http, user
from workflow_e2e import run


def race(jwt_pair, query, error):
    """Two valid operations compete. Exactly one must commit."""
    def call(jwt):
        return http("POST", "/graphql", jwt, {"query": query})

    with ThreadPoolExecutor(max_workers=2) as pool:
        results = list(pool.map(call, jwt_pair))
    success = [r["data"] for r in results if not r.get("errors")]
    failures = [r["errors"][0]["message"] for r in results if r.get("errors")]
    assert len(success) == 1 and failures == [error], results
    return success[0]


def membership():
    owner_uid, owner = user()
    member_uid, member = user()
    _, stranger = user()
    _, admin = user(admin=True)

    assert run(owner, "GetSMTPStatus")["isSMTPEnabled"] is False
    run(owner, "CreateTeam", name="   ", denied=True)
    tid = run(owner, "CreateTeam", name="Collaboration")["createTeam"]["id"]
    run(owner, "DeleteUser", denied=True)
    run(owner, "UpdateTeamMemberRole", teamID=tid, userUid=owner_uid, newRole="VIEWER", denied=True)
    run(owner, "CreateTeamInvitation", teamID=tid, inviteeEmail="invalid", inviteeRole="OWNER", denied=True)
    address = member_uid + "@example.org"
    invite = run(owner, "CreateTeamInvitation", teamID=tid, inviteeEmail=address.upper(),
                 inviteeRole="VIEWER")["createTeamInvitation"]
    iid = invite["id"]
    assert invite["creatorUid"] == owner_uid
    run(owner, "CreateTeamInvitation", teamID=tid, inviteeEmail=address, inviteeRole="OWNER", denied=True)
    run(stranger, "GetInviteDetails", inviteID=iid, denied=True)
    run(stranger, "AcceptTeamInvitation", inviteID=iid, denied=True)
    details = run(member, "GetInviteDetails", inviteID=iid)["teamInvitation"]
    assert details["team"]["id"] == tid and details["creator"]["uid"] == owner_uid
    gql(member, '''query($i:ID!){teamInvitation(inviteID:$i){team{teamEnvironments{variables}}}}''',
        {"i": iid}, error=True)
    run(member, "RevokeTeamInvitation", inviteID=iid, denied=True)
    joined = race((member, member),
                  'mutation{acceptTeamInvitation(inviteID:"%s"){role user{uid}}}' % iid,
                  "team_invite/no_invite_found")
    assert joined["acceptTeamInvitation"] == {"role": "VIEWER", "user": {"uid": member_uid}}
    listed = run(owner, "GetTeamMembers", teamID=tid)["team"]["members"]
    assert {row["user"]["uid"] for row in listed} == {owner_uid, member_uid}
    cursor = listed[0]["membershipID"]
    assert run(owner, "GetTeamMembers", teamID=tid, cursor=cursor)["team"]["members"] == listed[1:]
    assert run(owner, "pendingInvites", teamID=tid)["team"]["teamInvitations"] == []
    run(owner, "CreateTeamInvitation", teamID=tid, inviteeEmail=address, inviteeRole="OWNER", denied=True)
    uncleared = run(owner, "CreateTeamInvitation", teamID=tid, inviteeEmail="extra@example.org",
                    inviteeRole="EDITOR")["createTeamInvitation"]["id"]
    assert run(owner, "RevokeTeamInvitation", inviteID=uncleared)["revokeTeamInvitation"]
    assert run(owner, "RenameTeam", teamID=tid, newName="Shared")["renameTeam"]["name"] == "Shared"
    env = run(owner, "CreateTeamEnvironment", teamID=tid, name="QA", variables='[{"key":"a"}]')
    eid = env["createTeamEnvironment"]["id"]
    run(member, "CreateDuplicateEnvironment", id=eid, denied=True)
    run(owner, "UpdateTeamMemberRole", teamID=tid, userUid=member_uid, newRole="EDITOR")
    duplicate = run(member, "CreateDuplicateEnvironment", id=eid)["createDuplicateEnvironment"]
    assert duplicate["name"] == "QA - Duplicate" and duplicate["id"] != eid
    assert json.loads(duplicate["variables"]) == [{"key": "a"}]
    clear = 'mutation($id:ID!){deleteAllVariablesFromTeamEnvironment(id:$id){variables}}'
    assert gql(member, clear, {"id": eid})["deleteAllVariablesFromTeamEnvironment"]["variables"] == "[]"
    detail = gql(admin, '''query($id: ID!){infra{teamInfo(teamID:$id){
        ownersCount editorsCount viewersCount teamEnvironments{id name}
        teamMembers{user{uid}}}}}''', {"id": tid})["infra"]["teamInfo"]
    assert detail["ownersCount"] == detail["editorsCount"] == 1 and detail["viewersCount"] == 0
    assert len(detail["teamEnvironments"]) == len(detail["teamMembers"]) == 2
    run(owner, "CreateUserEnvironment", name="Private", variables="[]")
    gql(owner, 'mutation{updateUserSessions(currentSession:"{}",sessionType:REST){uid}}')
    members = gql(member, '''query($id:ID!){team(teamID:$id){members{user{
        uid currentRESTSession environments{id} RESTHistory{id}
    }}}}''', {"id": tid})["team"]["members"]
    profile = next(m["user"] for m in members if m["user"]["uid"] == owner_uid)
    assert profile == {"uid": owner_uid, "currentRESTSession": None,
                       "environments": [], "RESTHistory": []}
    run(owner, "UpdateTeamMemberRole", teamID=tid, userUid=member_uid, newRole="OWNER")
    assert race((owner, member), 'mutation{leaveTeam(teamID:"%s")}' % tid,
                "team/only_one_owner")["leaveTeam"]
    assert db(f'''SELECT count(*) FROM "TeamMember" WHERE "teamID"='{tid}' AND role='OWNER' ''') == "1"
    assert gql(admin, 'mutation{deleteTeamByAdmin(teamID:"%s")}' % tid)["deleteTeamByAdmin"]
    assert run(owner, "DeleteUser")["deleteUser"]
    assert db(f'''SELECT count(*) FROM "UserEnvironment" WHERE "userUid"='{owner_uid}' ''') == "0"


def administration():
    owner_uid, owner = user()
    other_uid, other = user()
    _, admin = user(admin=True)
    query = 'mutation($u:ID!){createTeamByAdmin(name:"Managed",userUid:$u){id myRole}}'
    gql(owner, query, {"u": owner_uid}, error=True)
    team = gql(admin, query, {"u": owner_uid})["createTeamByAdmin"]
    assert team["myRole"] is None
    tid = team["id"]
    email = other_uid + "@example.org"
    for _ in range(2):
        iid = run(owner, "CreateTeamInvitation", teamID=tid, inviteeEmail=email,
                  inviteeRole="OWNER")["createTeamInvitation"]["id"]
        if _ == 0:
            revoke = 'mutation{revokeTeamInviteByAdmin(inviteID:"%s")}' % iid
            gql(owner, revoke, error=True)
            assert gql(admin, revoke)["revokeTeamInviteByAdmin"]
    member = gql(admin, '''mutation($t:ID!, $e:String!){
        addUserToTeamByAdmin(teamID:$t, userEmail:$e, role:VIEWER){role user{uid}}}''',
                 {"t": tid, "e": email})["addUserToTeamByAdmin"]
    assert member == {"role": "VIEWER", "user": {"uid": other_uid}}
    run(other, "AcceptTeamInvitation", inviteID=iid, denied=True)
    assert gql(admin, 'query{teamsOfUserByAdmin(userUid:"%s"){id}}' % other_uid) == {
        "teamsOfUserByAdmin": [{"id": tid}]}
    update = gql(admin, '''mutation($t:ID!, $u:ID!){
        c:changeUserRoleInTeamByAdmin(teamID:$t, userUID:$u, newRole:EDITOR){role}
        r:renameTeamByAdmin(teamID:$t,newName:"Changed"){name}
    }''', {"t": tid, "u": other_uid})
    assert update == {"c": {"role": "EDITOR"}, "r": {"name": "Changed"}}
    assert gql(admin, '''mutation($t:ID!,$u:ID!){
        removeUserFromTeamByAdmin(teamID:$t,userUid:$u)}''',
               {"t": tid, "u": other_uid})["removeUserFromTeamByAdmin"]
    assert run(owner, "DeleteTeam", teamID=tid)["deleteTeam"]


def private_data():
    uid, token = user()
    _, other = user()
    _, admin = user(admin=True)
    assert run(token, "UpdateUserDisplayName", updatedDisplayName="李")["updateDisplayName"]["displayName"] == "李"
    session = 'mutation($s:String!){updateUserSessions(currentSession:$s,sessionType:GQL){currentGQLSession}}'
    gql(token, session, {"s": "bad JSON"}, error=True)
    state = {"tab": "GraphQL", "body": "{hello}"}
    assert json.loads(gql(token, session, {"s": json.dumps(state)})["updateUserSessions"]["currentGQLSession"]) == state
    restored = gql(token, "{me{currentGQLSession currentRESTSession}}")["me"]
    assert json.loads(restored["currentGQLSession"]) == state and restored["currentRESTSession"] is None
    run(token, "UpdateUserSettings", properties="{}", denied=True)
    run(token, "CreateUserSettings", properties="{", denied=True)
    run(token, "CreateUserSettings", properties="{}")
    run(token, "CreateUserSettings", properties="{}", denied=True)
    global_id = race((token, token), 'mutation{createUserGlobalEnvironment(variables:"[1]"){id}}',
                     "user_environment/global_env_already_exists")["createUserGlobalEnvironment"]["id"]
    run(token, "CreateUserGlobalEnvironment", variables="[]", denied=True)
    assert run(other, "CreateUserGlobalEnvironment", variables="[]")["createUserGlobalEnvironment"]["id"]
    run(token, "DeleteUserEnvironments", id=global_id, denied=True)
    personal_id = run(token, "CreateUserEnvironment", name="Private", variables="[]")["createUserEnvironment"]["id"]
    run(token, "ClearGlobalEnvironments", id=personal_id, denied=True)
    assert gql(token, "mutation{deleteUserEnvironments}")["deleteUserEnvironments"] == 1
    run(token, "ClearGlobalEnvironments", id=global_id)
    environment = run(token, "GetGlobalEnvironments")["me"]["globalEnvironments"]
    assert environment["id"] == global_id and environment["userUid"] == uid
    assert environment["isGlobal"] and environment["variables"] == "[]"
    for kind in ("REST", "GQL"):
        run(token, "CreateUserHistory", reqData="{}", resMetadata="{}", reqType=kind)
    assert run(token, "DeleteAllUserHistory", reqType="GQL")["deleteAllUserHistory"] == {
        "count": 1, "reqType": "GQL"}
    history = gql(token, "{me{RESTHistory{id} GQLHistory{id}}}")["me"]
    assert len(history["RESTHistory"]) == 1 and not history["GQLHistory"]
    run(token, "CreateShortcode", request="invalid", denied=True)
    first = run(token, "CreateShortcode", request="{}")["createShortcode"]["id"]
    code = run(token, "CreateShortcode", request='{"name":"abc"}')["createShortcode"]["id"]
    assert re.fullmatch("[A-Za-z0-9]{12}", code)
    ordered = run(token, "GetMyShortcodes")["myShortcodes"]
    assert {entry["id"] for entry in ordered} == {first, code}
    page = gql(token, 'query{myShortcodes(cursor:"%s",take:1){id}}' % ordered[0]["id"])
    assert page["myShortcodes"] == [{"id": ordered[1]["id"]}]
    values = {"code": code, "properties": '{"theme":"dark"}'}
    run(other, "UpdateEmbedProperties", denied=True, **values)
    changed = run(token, "UpdateEmbedProperties", **values)["updateEmbedProperties"]
    assert changed["id"] == code and json.loads(changed["properties"]) == {"theme": "dark"}
    public = gql(None, 'query{shortcode(code:"%s"){properties request}}' % code)["shortcode"]
    assert json.loads(public["properties"]) == {"theme": "dark"}
    assert json.loads(public["request"]) == {"name": "abc"}
    revoke = 'mutation{revokeShortcodeByAdmin(code:"%s")}' % code
    gql(other, revoke, error=True)
    assert gql(admin, revoke)["revokeShortcodeByAdmin"]
    assert run(token, "DeleteUser")["deleteUser"]
    run(None, "ResolveShortcode", code=first, denied=True)


if __name__ == "__main__":
    membership()
    administration()
    private_data()
    print("Team invitations, concurrent ownership, admin operations and personal isolation passed")
