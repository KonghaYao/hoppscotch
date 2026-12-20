"""Run against a disposable database, serially with the other E2E suites.

Exercise the actual self-hosted admin application's unmodified GraphQL documents
and the separate REST API authorized by infrastructure tokens.
"""

import json
from pathlib import Path
from uuid import uuid4

from websockets.sync.client import connect

from common import ROOT, db, gql, http, user

DOCS = Path(__file__).resolve().parents[3] / "hoppscotch-sh-admin/src/helpers/backend/gql"
used = set()


def run(token, document, *, denied=False, **args):
    path = next(DOCS.glob(f"*/{document}.graphql"))
    used.add(path)
    return gql(token, path.read_text(encoding="utf-8"), args, error=denied)


def onboarding():
    # Isolate the setup screen from configurations created by the auth suite.
    db("""UPDATE "InfraConfig" SET value='false' WHERE name='ONBOARDING_COMPLETED'""")
    assert not http("GET", "/v1/onboarding/status")["onboardingCompleted"]
    payload = {
        "VITE_ALLOWED_AUTH_PROVIDERS": "GITHUB",
        "GITHUB_CLIENT_ID": "e2e",
        "GITHUB_CLIENT_SECRET": "e2e-secret",
        "GITHUB_CALLBACK_URL": "http://localhost:3170/v1/auth/github/callback",
        "GITHUB_SCOPE": "user:email",
        "MAILER_SMTP_ENABLE": "false",
        "JWT_SECRET": "must-be-ignored",
    }
    path = "/v1/onboarding/config"
    http("POST", path, body={"VITE_ALLOWED_AUTH_PROVIDERS": "EMAIL"}, status=400)
    assert all(v is None for v in http("GET", path + "?token=wrong").values())
    token = http("POST", path, body=payload, status=201)["token"]
    assert token
    state = http("GET", "/v1/onboarding/status")
    assert state["onboardingCompleted"]
    if state["canReRunOnboarding"]:
        assert all(v is None for v in http("GET", path + "?token=wrong").values())
        recovered = http("GET", path + "?token=" + token)
        assert recovered["GITHUB_CLIENT_SECRET"] == payload["GITHUB_CLIENT_SECRET"]
        assert "JWT_SECRET" not in recovered and "ONBOARDING_RECOVERY_TOKEN" not in recovered
    stored = db("""SELECT value FROM "InfraConfig" WHERE name='GITHUB_CLIENT_SECRET'""")
    assert ":" in stored and "e2e-secret" not in stored


def settings(admin, regular):
    assert http("GET", "/v1/site/setup", admin)["name"] == "IS_FIRST_TIME_INFRA_SETUP"
    http("GET", "/v1/site/setup", regular, status=403)
    assert http("PUT", "/v1/site/setup", admin)["value"] == "false"
    http("GET", "/v1/onboarding/config", status=400)
    http("POST", "/v1/onboarding/config", body={}, status=400)
    run(regular, "InfraConfigs", configNames=["GITHUB_CLIENT_SECRET"], denied=True)
    run(admin, "InfraConfigs", configNames=["VITE_ALLOWED_AUTH_PROVIDERS"], denied=True)
    assert run(admin, "AllowedAuthProviders")["allowedAuthProviders"] == ["GITHUB"]
    run(admin, "EnableAndDisableSso", providerInfo=[dict(provider="GITHUB", status="DISABLE")], denied=True)
    run(admin, "EnableAndDisableSso", providerInfo=[dict(provider="GITHUB", status="ENABLE")])
    assert run(admin, "AllowedAuthProviders")["allowedAuthProviders"] == ["GITHUB"]
    assert not run(regular, "IsSMTPEnabled")["isSMTPEnabled"]
    run(admin, "UpdateInfraConfigs", infraConfigs=[
        dict(name="MAILER_SMTP_USER", value="partial"),
        dict(name="MAILER_SMTP_PASSWORD", value=""),
    ], denied=True)
    run(admin, "ToggleSMTP", status="DISABLE")
    run(admin, "ToggleUserHistoryStore", status="DISABLE")
    assert gql(regular, "{isUserHistoryEnabled {value}}")["isUserHistoryEnabled"]["value"] == "DISABLE"
    run(admin, "ToggleUserHistoryStore", status="ENABLE")
    assert not run(admin, "ToggleAnalyticsCollection", status="DISABLE")["toggleAnalyticsCollection"]
    url = "https://proxy.example.org"
    update = [dict(name="PROXY_APP_URL", value=url), dict(name="GITHUB_CLIENT_SECRET", value="changed")]
    run(admin, "UpdateInfraConfigs", infraConfigs=update)
    assert gql(None, "{proxyAppUrl {value}}")["proxyAppUrl"]["value"] == url
    run(admin, "UpdateInfraConfigs", infraConfigs=[
        dict(name="PROXY_APP_URL", value="https://new.example.org"),
        dict(name="RATE_LIMIT_MAX", value="-1"),
    ], denied=True)
    read = run(admin, "InfraConfigs", configNames=[item["name"] for item in update])["infraConfigs"]
    assert {item["name"]: item["value"] for item in read} == {"GITHUB_CLIENT_SECRET": "changed", "PROXY_APP_URL": url}


def token_flow(admin, uid, regular, team_id):
    path = "/v1/infra/users"
    http("GET", path, status=401)
    http("GET", path, admin, status=401)
    run(regular, "CreateInfraToken", label="invalid", denied=True)
    run(admin, "CreateInfraToken", label="xx", denied=True)
    run(admin, "CreateInfraToken", label="invalid", expiryInDays=2, denied=True)
    created = run(admin, "CreateInfraToken", label="admin e2e", expiryInDays=7)["createInfraToken"]
    token, tid = created["token"], created["info"]["id"]
    assert created["info"]["expiresOn"]
    assert any(item["id"] == tid for item in run(admin, "InfraTokens")["infraTokens"])
    result = http("GET", path + "?searchString=" + uid, token)
    assert len(result) == 1 and result[0]["uid"] == uid
    assert "refreshToken" not in result[0] and "currentRESTSession" not in result[0]
    account = path + "/" + uid
    assert http("GET", account, token) == result[0]
    assert http("PATCH", account, token, {"displayName": "Infra test"})["displayName"] == "Infra test"
    http("GET", path + "/no-such-user", token, status=404)
    http("GET", path + "?skip=-1", token, status=400)
    space = http("GET", account + "/workspaces", token)[0]
    assert space["id"] == team_id and space["role"] == "OWNER" and space["owner_count"] == 1
    for state in (True, False):
        http("PATCH", account + "/admin-status", token, {"isAdmin": state})
        assert http("GET", account, token)["isAdmin"] == state
    http("DELETE", account, token, status=400)  # sole team owner
    extra, _ = user()
    http("DELETE", path + "/" + extra, token)
    http("GET", path + "/" + extra, token, status=404)
    invites = "/v1/infra/user-invitations"
    invitee = f"{uuid4().hex}@example.org"
    assert http("POST", invites, token, {"inviteeEmail": invitee}, status=201)["invitationLink"]
    assert any(i["inviteeEmail"] == invitee for i in http("GET", invites, token))
    http("DELETE", invites, token, {"inviteeEmails": [invitee]})
    db(f"""UPDATE "InfraToken" SET "expiresOn"=now()-interval '1 day' WHERE id='{tid}'""")
    assert http("GET", path, token, status=401)["message"] == "infra_token/expired"
    run(admin, "RevokeInfraToken", id=tid)
    assert http("GET", path, token, status=401)["message"] == "infra_token/invalid_token"


def subscriptions(admin, regular):
    url = ROOT.replace("http", "ws", 1) + "/graphql"
    invitation = "subscription {userInvited {inviteeEmail adminUid}}"
    status_path = Path(__file__).resolve().parents[3] / (
        "hoppscotch-selfhost-web/src/api/subscriptions/UserHistoryStoreStatusChanged.graphql"
    )
    status = status_path.read_text(encoding="utf-8")
    used.add(status_path)

    def subscribe(ws, jwt, query):
        ws.send(json.dumps({"type": "connection_init", "payload": {"authorization": f"Bearer {jwt}"}}))
        assert json.loads(ws.recv(timeout=3))["type"] == "connection_ack"
        ws.send(json.dumps({"type": "subscribe", "id": "event", "payload": {"query": query}}))

    def ready(ws):
        # Complete a database-backed operation on the same connection so the
        # server polls the pending subscription before we publish the event.
        ws.send(json.dumps({"id": "ready", "type": "subscribe", "payload": {"query": "{isSMTPEnabled}"}}))
        item = json.loads(ws.recv(timeout=5))
        assert item["id"] == "ready" and "isSMTPEnabled" in item["payload"]["data"], item
        assert json.loads(ws.recv(timeout=5)) == {"id": "ready", "type": "complete"}

    def receive(ws):
        item = json.loads(ws.recv(timeout=3))
        assert item["id"] == "event" and item["type"] == "next", item
        return item["payload"]["data"]

    with connect(url, subprotocols=["graphql-transport-ws"], proxy=None) as ws:
        subscribe(ws, regular, invitation)
        item = json.loads(ws.recv(timeout=3))
        assert "FORBIDDEN" in str(item), item

    with connect(url, subprotocols=["graphql-transport-ws"], proxy=None) as ws:
        subscribe(ws, admin, invitation)
        ready(ws)
        address = f"{uuid4().hex}@example.org"
        run(admin, "InviteNewUser", inviteeEmail=address)
        assert receive(ws)["userInvited"]["inviteeEmail"] == address
        run(admin, "RevokeUserInvitationsByAdmin", inviteeEmails=[address])

    with connect(url, subprotocols=["graphql-transport-ws"], proxy=None) as ws:
        subscribe(ws, regular, status)
        ready(ws)
        for change in ("DISABLE", "ENABLE"):
            run(admin, "ToggleUserHistoryStore", status=change)
            assert receive(ws)["infraConfigUpdate"] == change


def dashboard():
    aid, admin = user(admin=True)
    uid, regular = user()
    settings(admin, regular)
    subscriptions(admin, regular)
    assert gql(admin, "{admin{uid} infra{executedBy{uid}}}")["admin"]["uid"] == aid
    run(regular, "Metrics", denied=True)
    assert run(admin, "Metrics")["infra"]["usersCount"] >= 2
    assert run(admin, "UsersList", take=1)["infra"]["allUsers"]
    assert run(admin, "UsersListV2", searchString=uid)["infra"]["allUsersV2"][0]["uid"] == uid
    run(admin, "UpdateUserDisplayNameByAdmin", userUID=uid, name="Updated")
    assert run(admin, "UserInfo", uid=uid)["infra"]["userInfo"]["displayName"] == "Updated"
    run(admin, "MakeUsersAdmin", userUIDs=[uid])
    run(regular, "Metrics")
    delegated = run(regular, "CreateInfraToken", label="delegated")["createInfraToken"]
    assert delegated["info"]["expiresOn"] is None
    http("GET", "/v1/infra/users", delegated["token"])
    run(admin, "DemoteUsersByAdmin", userUIDs=[uid])
    http("GET", "/v1/infra/users", delegated["token"], status=401)
    run(admin, "RevokeInfraToken", id=delegated["info"]["id"])
    run(regular, "Metrics", denied=True)
    admins = [u["uid"] for u in gql(admin, "{infra {admins {uid}}}")["infra"]["admins"]]
    run(admin, "DemoteUsersByAdmin", userUIDs=admins, denied=True)
    invitee = f"{uuid4().hex}@example.org"
    run(admin, "InviteNewUser", inviteeEmail=invitee)
    run(admin, "InviteNewUser", inviteeEmail=invitee.upper(), denied=True)
    assert any(i["inviteeEmail"] == invitee for i in run(admin, "InvitedUsers")["infra"]["invitedUsers"])
    run(admin, "RevokeUserInvitationsByAdmin", inviteeEmails=[invitee.upper()])
    run(regular, "CreateTeam", userUid=uid, name="No privilege", denied=True)
    team = run(admin, "CreateTeam", userUid=uid, name="E2E")["createTeamByAdmin"]
    tid = team["id"]
    assert team["members"][0]["user"]["uid"] == uid
    assert run(admin, "TeamInfo", teamID=tid)["infra"]["teamInfo"]["ownersCount"] == 1
    assert run(admin, "TeamListV2", searchString=tid)["infra"]["allTeamsV2"][0]["id"] == tid
    assert run(admin, "TeamsOfUserByAdmin", userUid=uid)["teamsOfUserByAdmin"][0]["id"] == tid
    extra, member = user()
    run(admin, "AddUserToTeamByAdmin", userEmail=extra + "@example.org", role="VIEWER", teamID=tid)
    run(admin, "ChangeUserRoleInTeamByAdmin", userUID=extra, teamID=tid, newRole="EDITOR")
    run(admin, "RemoveUserFromTeamByAdmin", userUid=extra, teamID=tid)
    run(admin, "RenameTeam", uid=tid, name="Renamed")
    invite = run(regular, "CreateTeamInvitation", inviteeEmail=extra + "@example.org",
                 inviteeRole="VIEWER", teamID=tid)["createTeamInvitation"]
    assert run(regular, "pendingInvites", teamID=tid)["team"]["teamInvitations"]
    run(admin, "RevokeTeamInvitation", inviteID=invite["id"])
    invite = run(regular, "CreateTeamInvitation", inviteeEmail=extra + "@example.org",
                 inviteeRole="EDITOR", teamID=tid)["createTeamInvitation"]
    assert run(member, "AcceptTeamInvitation", inviteID=invite["id"])["acceptTeamInvitation"]["role"] == "EDITOR"
    token_flow(admin, uid, regular, tid)
    run(admin, "RemoveTeam", uid=tid)
    code = gql(regular, 'mutation {createShortcode(request:"{}"){id}}')["createShortcode"]["id"]
    assert run(admin, "SharedRequests", email=uid + "@example.org")["infra"]["allShortcodes"][0]["id"] == code
    run(admin, "RevokeShortcodeByAdmin", codeID=code)
    deleted = run(admin, "RemoveUsersByAdmin", userUIDs=[aid, extra])["removeUsersByAdmin"]
    assert {row["userUID"]: row["isDeleted"] for row in deleted} == {aid: False, extra: True}
    run(regular, "RevokeAllUserHistoryByAdmin", denied=True)
    run(regular, "ResetInfraConfigs", denied=True)
    assert run(admin, "ResetInfraConfigs")["resetInfraConfigs"]
    assert not http("GET", "/v1/onboarding/status")["onboardingCompleted"]


if __name__ == "__main__":
    backup = "admin_snapshot_" + uuid4().hex
    db(f'CREATE TABLE {backup} AS TABLE "InfraConfig"')
    try:
        onboarding()
        dashboard()
    finally:
        db(f'''UPDATE "InfraConfig" c SET value=b.value,"isEncrypted"=b."isEncrypted",
               "updatedOn"=b."updatedOn" FROM {backup} b WHERE c.name=b.name;
               DROP TABLE {backup}''')
    print(f"PASS admin dashboard, setup, infrastructure tokens and 2 subscriptions · {len(used)} UI documents")
