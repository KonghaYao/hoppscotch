"""HTTP mutations → live WebSocket updates against a disposable backend."""

import json
from contextlib import contextmanager

from websockets.sync.client import connect

from common import ROOT, gql, user
from workflow_e2e import DOCUMENTS, DOCUMENT_DIRS, run

# These four API subscriptions have no corresponding frontend document.
EXTRA = {
    "UserSettingsCreated": "subscription{userSettingsCreated{id userUid properties}}",
    "UserEnvironmentDeleteMany": "subscription{userEnvironmentDeleteMany}",
    "UserUpdated": "subscription{userUpdated{uid displayName}}",
    "UserDeleted": "subscription{userDeleted{uid displayName}}",
}
TEAM = [
    "TeamMemberAdded", "TeamMemberUpdated", "TeamMemberRemoved",
    "TeamInvitationAdded", "TeamInvitationRemoved",
    "TeamEnvironmentCreated", "TeamEnvironmentUpdated", "TeamEnvironmentDeleted",
]
PERSONAL = [
    *EXTRA,
    "UserEnvironmentCreated", "UserEnvironmentUpdated", "UserEnvironmentDeleted",
    "UserHistoryCreated", "UserHistoryUpdated", "UserHistoryDeleted",
    "UserHistoryDeletedMany", "UserHistoryAllDeleted",
    "ShortcodeCreated", "ShortcodeUpdated", "ShortcodeDeleted", "UserSettingsUpdated",
]
ADMIN_GQL = DOCUMENT_DIRS["admin"] / "mutations"
URL = ROOT.replace("http", "ws", 1) + "/graphql"


def subscribe(ws, name, query, variables):
    kind = "start" if ws.subprotocol == "graphql-ws" else "subscribe"
    ws.send(json.dumps({"id": name, "type": kind,
                        "payload": {"query": query, "variables": variables}}))


def receive(ws):
    return json.loads(ws.recv(timeout=5))


def result(ws):
    frame = receive(ws)
    assert frame["type"] == ("data" if ws.subprotocol == "graphql-ws" else "next"), frame
    assert not frame["payload"].get("errors"), frame
    return frame["id"], frame["payload"]["data"]


@contextmanager
def listen(token, names, team=None, modern=False, denied=False):
    # Web uses cookies and subscriptions-transport-ws. Also cover the newer
    # protocol with a desktop-style Authorization connection parameter.
    headers = {} if modern else {"Cookie": f"access_token={token}"}
    params = {"Authorization": "Bearer " + token} if modern else {}
    protocol = "graphql-transport-ws" if modern else "graphql-ws"
    with connect(URL, subprotocols=[protocol], additional_headers=headers, proxy=None) as ws:
        ws.send(json.dumps({"type": "connection_init", "payload": params}))
        assert receive(ws)["type"] == "connection_ack"
        for name in names:
            if name in EXTRA:
                doc = EXTRA[name]
            elif name.startswith("Admin"):
                doc = (ADMIN_GQL / (name[5:] + ".graphql")).read_text()
            else:
                doc = (DOCUMENTS / "subscriptions" / (name + ".graphql")).read_text()
            subscribe(ws, name, doc, {"teamID": team} if team else {})
        if not denied:
            # A database-backed query on the same connection serves as a
            # barrier. Avoid racing registration by sleeping a fixed duration.
            subscribe(ws, "ready", "{isSMTPEnabled}", {})
            name, data = result(ws)
            assert name == "ready" and "isSMTPEnabled" in data, (name, data)
            assert receive(ws) == {"id": "ready", "type": "complete"}
        yield ws


def events(ws, *expected):
    remaining = set(expected)
    data = {}
    while remaining:
        name, payload = result(ws)
        assert name in remaining, (remaining, name, payload)
        remaining.remove(name)
        assert len(payload) == 1, payload
        data[name] = next(iter(payload.values()))
    return data


def one(ws, name):
    return events(ws, name)[name]


def refused(ws):
    frame = receive(ws)
    assert frame["payload"]["errors"][0]["message"] == "team/member_not_found", frame
    assert not frame["payload"].get("data")


def team_updates(modern):
    _, owner = user()
    uid, member = user()
    tid = run(owner, "CreateTeam", name="Realtime")["createTeam"]["id"]
    with listen(member, ["TeamEnvironmentCreated"], tid, modern=modern, denied=True) as denied:
        refused(denied)
    mirrors = ["AdminTeamInvitationAdded", "AdminTeamInvitationRemoved"]
    with listen(owner, TEAM + mirrors, tid, modern=modern) as ws:
        invite = run(owner, "CreateTeamInvitation", teamID=tid, inviteeEmail=f"{uid}@example.org",
                     inviteeRole="VIEWER")["createTeamInvitation"]
        new = events(ws, "TeamInvitationAdded", mirrors[0])
        assert new["TeamInvitationAdded"] == new[mirrors[0]] == {"id": invite["id"]}
        added = run(member, "AcceptTeamInvitation", inviteID=invite["id"])["acceptTeamInvitation"]
        batch = events(ws, "TeamMemberAdded", "TeamInvitationRemoved", mirrors[1])
        assert batch["TeamInvitationRemoved"] == batch[mirrors[1]] == invite["id"]
        assert batch["TeamMemberAdded"] == {
            "membershipID": added["membershipID"], "role": "VIEWER",
            "user": {"uid": uid, "email": f"{uid}@example.org"}}
        run(owner, "UpdateTeamMemberRole", userUid=uid, teamID=tid, newRole="EDITOR")
        assert one(ws, "TeamMemberUpdated") == dict(batch["TeamMemberAdded"], role="EDITOR")
        env = run(member, "CreateTeamEnvironment", teamID=tid, name="Shared",
                  variables="[]")["createTeamEnvironment"]
        assert one(ws, "TeamEnvironmentCreated") == env
        run(member, "UpdateTeamEnvironment", id=env["id"], name="Shared 2", variables="[1]")
        assert one(ws, "TeamEnvironmentUpdated") == dict(env, name="Shared 2", variables="[1]")
        assert run(member, "DeleteTeamEnvironment", id=env["id"])["deleteTeamEnvironment"]
        assert one(ws, "TeamEnvironmentDeleted") == {"id": env["id"]}
        with listen(member, ["TeamEnvironmentCreated", "TeamMemberRemoved"], tid, modern=modern) as old:
            run(owner, "RemoveTeamMember", teamID=tid, userUid=uid)
            assert one(ws, "TeamMemberRemoved") == one(old, "TeamMemberRemoved") == uid
            # A subscription authorized before removal cannot read future changes.
            run(owner, "CreateTeamEnvironment", teamID=tid, name="Later", variables="[]")
            refused(old)
    run(owner, "DeleteTeam", teamID=tid)


def personal_updates(modern):
    uid, token = user()
    _, admin = user(admin=True)
    with listen(token, PERSONAL, modern=modern) as ws:
        # An unrelated user's event must not appear in our stream.
        run(admin, "UpdateUserDisplayName", updatedDisplayName="Another user")
        run(token, "UpdateUserDisplayName", updatedDisplayName="Personal")
        identity = {"uid": uid, "displayName": "Personal"}
        assert one(ws, "UserUpdated") == identity
        sid = run(token, "CreateUserSettings", properties="{}")["createUserSettings"]["id"]
        assert one(ws, "UserSettingsCreated") == {"id": sid, "userUid": uid, "properties": "{}"}
        run(token, "UpdateUserSettings", properties='{"compact":true}')
        assert one(ws, "UserSettingsUpdated") == {"id": sid, "properties": '{"compact":true}'}
        env = run(token, "CreateUserEnvironment", name="Mine", variables="[]")["createUserEnvironment"]
        assert one(ws, "UserEnvironmentCreated") == env
        changed = run(token, "UpdateUserEnvironment", id=env["id"], name="Renamed",
                      variables="[1]")["updateUserEnvironment"]
        assert one(ws, "UserEnvironmentUpdated") == changed
        run(token, "DeleteUserEnvironments", id=env["id"])
        assert one(ws, "UserEnvironmentDeleted") == {"id": env["id"]}
        run(token, "CreateUserEnvironment", name="Mine", variables="[]")
        one(ws, "UserEnvironmentCreated")
        gql(token, "mutation{deleteUserEnvironments}")
        assert one(ws, "UserEnvironmentDeleteMany") == 1

        hid = run(token, "CreateUserHistory", reqData="{}", resMetadata="{}",
                  reqType="GQL")["createUserHistory"]["id"]
        entry = one(ws, "UserHistoryCreated")
        assert entry["id"] == hid and not entry["isStarred"] and entry["reqType"] == "GQL"
        assert entry["request"] == entry["responseMetadata"] == "{}"
        run(token, "ToggleHistoryStarStatus", id=hid)
        assert one(ws, "UserHistoryUpdated") == dict(entry, isStarred=True)
        run(token, "RemoveRequestFromHistory", id=hid)
        assert one(ws, "UserHistoryDeleted") == {"id": hid, "reqType": "GQL"}
        run(token, "DeleteAllUserHistory", reqType="GQL")
        assert one(ws, "UserHistoryDeletedMany") == {"count": 0, "reqType": "GQL"}
        assert gql(admin, "mutation{revokeAllUserHistoryByAdmin}")["revokeAllUserHistoryByAdmin"]
        assert one(ws, "UserHistoryAllDeleted") is True

        share = run(token, "CreateShortcode", request="{}")["createShortcode"]
        assert one(ws, "ShortcodeCreated") == share
        gql(token, 'mutation($c:ID!){updateEmbedProperties(code:$c, properties:"{}"){id}}',
            {"c": share["id"]})
        assert one(ws, "ShortcodeUpdated") == dict(share, properties="{}")
        run(token, "DeleteShortcode", code=share["id"])
        assert one(ws, "ShortcodeDeleted") == {"id": share["id"]}
        run(token, "DeleteUser")
        assert one(ws, "UserDeleted") == identity


if __name__ == "__main__":
    for modern in (False, True):
        team_updates(modern)
        personal_updates(modern)
    print("PASS 24 WebSocket subscriptions, 22 frontend documents, both protocols and live access revocation")
