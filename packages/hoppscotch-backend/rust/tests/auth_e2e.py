"""Run with a disposable migrated database and the HTTP server pointed at it.

No external mail, OAuth provider or test-only HTTP routes are required. The
fixture replaces a few settings while this script owns the test database.
"""
import base64
from concurrent.futures import ThreadPoolExecutor
import hashlib
import hmac
import time
from contextlib import contextmanager
from email import message_from_bytes, policy
from http.cookies import SimpleCookie
from html import unescape
import json
import os
import queue
import re
import socketserver
import threading
import urllib.error
import urllib.parse
import urllib.request
import uuid

from common import ROOT, db, gql, http, user


class LocalSMTP(socketserver.StreamRequestHandler):
    def handle(self):
        self.wfile.write(b"220 localhost\r\n")
        for line in self.rfile:
            cmd = line.split()[0].upper()
            if cmd == b"EHLO":
                self.wfile.write(b"250-localhost\r\n250 AUTH PLAIN\r\n")
                continue
            if cmd == b"AUTH":
                self.server.credentials.put(base64.b64decode(line.split()[2]))
                self.wfile.write(b"235 OK\r\n")
                continue
            if cmd == b"QUIT":
                self.wfile.write(b"221 closing\r\n")
                return
            if cmd == b"DATA":
                self.wfile.write(b"354 send message\r\n")
                raw = bytearray()
                for part in self.rfile:
                    if part == b".\r\n":
                        break
                    raw.extend(part)
                self.server.messages.put(message_from_bytes(raw, policy=policy.default))
            self.wfile.write(b"250 localhost\r\n")


@contextmanager
def test_settings(port):
    settings = {
        "VITE_ALLOWED_AUTH_PROVIDERS": "EMAIL,GITHUB,GOOGLE,MICROSOFT",
        "MAILER_SMTP_URL": f"smtp://127.0.0.1:{port}?ignoreTLS=true",
        "MAILER_SMTP_ENABLE": "true", "MAILER_USE_CUSTOM_CONFIGS": "true",
        "MAILER_SMTP_HOST": "127.0.0.1", "MAILER_SMTP_PORT": str(port),
        "MAILER_SMTP_SECURE": "false", "MAILER_SMTP_IGNORE_TLS": "true",
        "MAILER_SMTP_USER": "", "MAILER_SMTP_PASSWORD": "", "MAILER_SMTP_AUTH_TYPE": "login",
        "MAILER_ADDRESS_FROM": "Hoppscotch <test@example.org>",
    }
    for provider in ("GOOGLE", "MICROSOFT", "GITHUB"):
        settings[provider + "_CLIENT_ID"] = "e2e-client"
        settings[provider + "_CLIENT_SECRET"] = "e2e-placeholder"
        settings[provider + "_CALLBACK_URL"] = f"{ROOT}/v1/auth/{provider.lower()}/callback"

    def quote(value):
        return "NULL" if value is None else "'" + value.replace("'", "''") + "'"

    def apply(rows):
        values = ",".join(f"({quote(k)},{quote(v)},{enc})" for k, v, enc in rows)
        db(f'''UPDATE "InfraConfig" SET value=t.value,"isEncrypted"=t.enc
               FROM (VALUES {values}) t(k,value,enc) WHERE name=t.k''')

    keys = ",".join(map(quote, settings))
    original = json.loads(db(f'''SELECT json_agg(json_build_array(name,value,"isEncrypted"))
                                 FROM "InfraConfig" WHERE name IN ({keys})'''))
    assert len(original) == len(settings)
    try:
        apply((k, v, False) for k, v in settings.items())
        yield
    finally:
        apply(original)


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


# Keep all HTTP requests within the test process and service.
local = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())


def raw(path, *, body=None, cookies=None, jwt=None):
    req = urllib.request.Request(ROOT + "/v1/auth/" + path)
    if body is not None:
        req.data = json.dumps(body).encode()
        req.add_header("Content-Type", "application/json")
    if jwt:
        req.add_header("Authorization", "Bearer " + jwt)
    if cookies:
        req.add_header("Cookie", cookies)
    try:
        result = local.open(req, timeout=20)
    except urllib.error.HTTPError as exc:
        result = exc
    with result:
        result.read()
        jar = SimpleCookie()
        for line in result.headers.get_all("Set-Cookie", []):
            jar.load(line)
        return result.status, result.headers, jar


def oauth():
    for name in ("google", "github", "microsoft"):
        status, headers, jar = raw(name + "?redirect_uri=https://untrusted.example.org")
        assert status == 302
        location = urllib.parse.urlparse(headers["Location"])
        query = urllib.parse.parse_qs(location.query)
        assert query["client_id"] == ["e2e-client"]
        assert query["redirect_uri"] == [f"{ROOT}/v1/auth/{name}/callback"]
        state = query["state"][0]
        assert len(jar) == 1
        nonce = next(iter(jar.values()))
        assert nonce.key.endswith("_" + name) and nonce["httponly"]
        # A missing browser nonce or a malformed state must fail locally.
        for s, cookie in [(state, None), (state + ".bad", nonce.OutputString().split(";")[0])]:
            callback = name + "/callback?" + urllib.parse.urlencode({"state": s, "code": "rejected"})
            status, _, clear = raw(callback, cookies=cookie)
            assert status == 401 and clear[nonce.key]["max-age"] == "0"


def original_jwt(uid, *, duration=3600, origin=None):
    # Original backend signs access tokens without a token kind or a nonce.
    origin = origin or os.environ["VITE_BASE_URL"]
    now = int(time.time())
    claims = dict(iss=origin, aud=[origin], sub=uid, iat=now, exp=now + duration)
    def b64(data):
        return base64.urlsafe_b64encode(data).rstrip(b"=")
    payload = b64(b'{"alg":"HS256","typ":"JWT"}') + b"." + b64(json.dumps(claims).encode())
    sig = hmac.new(os.environ["JWT_SECRET"].encode(), payload, hashlib.sha256).digest()
    return (payload + b"." + b64(sig)).decode()


def multipart(msg):
    assert msg.get_content_type() == "multipart/alternative"
    plain = msg.get_body(("plain",)).get_content()
    html = msg.get_body(("html",)).get_content()
    assert "email-masthead" in html and "button--green" in html
    return plain, html


def invitation_emails(smtp):
    from workflow_e2e import run
    uid, admin = user(admin=True)
    address = f"{uuid.uuid4().hex}@example.org"
    # SMTP URL transport with a local unauthenticated relay.
    db("""UPDATE "InfraConfig" SET value='false' WHERE name='MAILER_USE_CUSTOM_CONFIGS'""")
    gql(admin, 'mutation($to:String!){inviteNewUser(inviteeEmail:$to){inviteeEmail}}', {"to":address})
    msg = smtp.messages.get(timeout=3)
    assert msg["Subject"] == "Sign in to Hoppscotch"
    plain, html = multipart(msg)
    assert address in html and os.environ["VITE_BASE_URL"] in plain

    # Explicit host/port with SMTP AUTH. Ensure template values are escaped.
    db("""UPDATE "InfraConfig" SET value=CASE name
       WHEN 'MAILER_USE_CUSTOM_CONFIGS' THEN 'true'
       WHEN 'MAILER_SMTP_USER' THEN 'tester'
       WHEN 'MAILER_SMTP_PASSWORD' THEN 'local-password'
       END WHERE name IN ('MAILER_SMTP_USER','MAILER_SMTP_PASSWORD','MAILER_USE_CUSTOM_CONFIGS')""")
    team = run(admin, "CreateTeam", name="QA <example> & friends")["createTeam"]
    invitation = run(admin, "CreateTeamInvitation", teamID=team["id"], inviteeRole="VIEWER",
                     inviteeEmail=address)["createTeamInvitation"]
    assert smtp.credentials.get(timeout=3) == b"\0tester\0local-password"
    msg = smtp.messages.get(timeout=3)
    assert msg["Subject"] == "A user has invited you to join a team workspace in Hoppscotch"
    plain, html = multipart(msg)
    link = "/join-team?id=" + invitation["id"]
    assert link in plain and link in unescape(html)
    assert "QA &lt;example&gt; &amp; friends" in html and "<example>" not in html
    assert uid in html


def email_flow(messages):
    address = f"{uuid.uuid4().hex}@example.org"
    http("POST", "/v1/auth/signin", body={"email": "invalid"}, status=400)
    http("POST", "/v1/auth/signin", body={"email": address, "isAdmin": True}, status=400)
    http("POST", "/v1/auth/verify", body={"token": "empty"}, status=400)
    device = http("POST", "/v1/auth/signin?origin=admin", body={"email": address}, status=201)
    assert set(device) == {"deviceIdentifier"}
    msg = messages.get(timeout=3)
    assert str(msg["To"]) == address
    assert msg["Subject"] == "Sign in to Hoppscotch"
    plain, html = multipart(msg)
    token = re.search(r"/enter[?]token=([A-Za-z0-9_-]+)", plain)[1]
    admin = os.getenv("VITE_ADMIN_URL", "http://localhost:3100")
    assert admin in plain and f'href="{admin}/enter?token={token}"' in unescape(html)
    assert address in html
    assert raw("verify", body={"token": token, "deviceIdentifier": "wrong"})[0] == 404
    login = dict(token=token, **device)

    with ThreadPoolExecutor(max_workers=2) as pool:
        responses = list(pool.map(lambda _: raw("verify", body=login), range(2)))
    assert sorted(status for status, _, _ in responses) == [200, 404]
    jar = next(jar for status, _, jar in responses if status == 200)
    for key in ("access_token", "refresh_token"):
        assert jar[key]["httponly"] and jar[key]["samesite"].lower() == "lax"
        assert int(jar[key]["max-age"]) > 0
    access, refresh = jar["access_token"].value, jar["refresh_token"].value
    who = http("GET", "/v1/auth/verify-token", headers={"Cookie": "access_token=" + access})
    assert who["isValid"] and who["message"] == "Token is valid"
    assert gql(access, "query { me { uid email } }")["me"] == {"uid": who["uid"], "email": address}
    assert http("GET", "/v1/auth/verify-token", access, headers={"Cookie": "access_token= "}) == who
    assert http("GET", "/v1/auth/verify-token", original_jwt(who["uid"])) == who
    for invalid in [
        refresh, original_jwt(who["uid"], duration=-60),
        original_jwt(who["uid"], duration=7 * 86400),
        original_jwt(who["uid"], origin="https://other.example.org"),
    ]:
        http("GET", "/v1/auth/verify-token", invalid, status=401)
    with ThreadPoolExecutor(max_workers=2) as pool:
        rotated = list(pool.map(lambda _: raw("refresh", cookies="refresh_token=" + refresh), range(2)))
    assert sorted(status for status, _, _ in rotated) == [200, 404]
    fresh = next(jar for status, _, jar in rotated if status == 200)
    assert fresh["refresh_token"].value != refresh
    assert http("GET", "/v1/auth/verify-token", fresh["access_token"].value) == who
    assert raw("refresh", cookies="refresh_token=" + refresh)[0] == 404
    assert raw("refresh", cookies="refresh_token=" + access)[0] == 401
    http("GET", "/v1/auth/desktop?redirect_uri=http://localhost.example.org", access, status=400)
    pair = http("GET", "/v1/auth/desktop?redirect_uri=http://127.0.0.1:8080/auth", access)
    assert set(pair) == {"access_token", "refresh_token"}
    assert http("GET", "/v1/auth/verify-token", pair["access_token"]) == who
    status, _, desktop_jar = raw("refresh", jwt=pair["refresh_token"])
    assert status == 200
    assert http("GET", "/v1/auth/verify-token", desktop_jar["access_token"].value) == who
    assert raw("refresh", jwt=pair["refresh_token"])[0] == 404
    status, _, clear = raw("logout")
    assert status == 200 and all(clear[n]["max-age"] == "0" for n in pair)

    # Reusing an email address with a different case cannot create a second user.
    second = http("POST", "/v1/auth/signin", body={"email": address.upper()}, status=201)
    mail = messages.get(timeout=3)
    code = re.search(r"/enter[?]token=([A-Za-z0-9_-]+)", multipart(mail)[0])[1]
    assert db(f"""SELECT count(*) FROM "User" WHERE lower(email)='{address}'""") == "1"
    db(f"""UPDATE "VerificationToken" SET "expiresOn"=now()-interval '1 minute' WHERE token='{code}'""")
    assert raw("verify", body=dict(token=code, **second))[0] == 401
    return who["uid"], pair["access_token"]


def personal_tokens(uid, token):
    path = "/v1/access-tokens/"
    _, other = user()
    assert http("GET", "/v1/auth/verify/admin", token) == {"isAdmin": False}
    _, admin = user(admin=True)
    assert http("GET", "/v1/auth/verify/admin", admin) == {"isAdmin": True}
    http("POST", path + "create", token, dict(label="ok", expiryInDays=7), status=400)
    http("POST", path + "create", token, dict(label="name", expiryInDays=3), status=400)

    def create(jwt, days):
        return http("POST", path + "create", jwt, dict(label="CLI", expiryInDays=days), status=201)

    created = create(token, 7)
    pat = created["token"]
    pid = created["info"]["id"]
    assert pat.startswith("pat-") and created["info"]["expiresOn"]
    assert http("GET", path + "list?offset=0&limit=10", token) == [created["info"]]
    assert not http("GET", path + "list?offset=0&limit=10", other)
    outsider = create(other, None)
    assert outsider["info"]["expiresOn"] is None
    http("DELETE", path + "revoke?id=" + pid, other, status=404)
    team, folder, child, env = [uuid.uuid4().hex for _ in range(4)]
    db(f"""INSERT INTO "Team"(id,name) VALUES ('{team}','Test');
           INSERT INTO "TeamMember"(id,role,"userUid","teamID") VALUES ('{uuid.uuid4()}','VIEWER','{uid}','{team}');
           INSERT INTO "TeamCollection"(id,"parentID","teamID",title,"orderIndex","updatedOn")
           VALUES ('{folder}',NULL,'{team}','Top',1,now()),('{child}','{folder}','{team}','Nested',1,now());
           UPDATE "TeamCollection" SET data='{{"description":"Tests"}}' WHERE id='{folder}';
           INSERT INTO "TeamRequest"(id,"collectionID","teamID",title,request,"orderIndex","updatedOn")
           VALUES ('{uuid.uuid4()}','{child}','{team}','GQL','{{"query":"query {{ me {{ uid }} }}"}}',2,now()),
                  ('{uuid.uuid4()}','{child}','{team}','GET','{{"method":"GET"}}',1,now());
           INSERT INTO "TeamEnvironment"(id,"teamID",name,variables)
           VALUES ('{env}','{team}','CLI','[{{"key":"base","value":"https://example.org"}}]');""")
    for suffix in ["collection/" + folder, "environment/" + env]:
        assert http("GET", path + suffix, outsider["token"], status=400) == {"reason": "INVALID_ID"}
        assert http("GET", path + suffix, token, status=400) == {"reason": "TOKEN_INVALID"}
    collection = http("GET", path + "collection/" + folder, pat)
    assert json.loads(collection["data"]) == {"description": "Tests"}
    child_row = collection["folders"][0]
    assert child_row["data"] is None
    assert [r["title"] for r in child_row["requests"]] == ["GET", "GQL"]
    assert json.loads(child_row["requests"][1]["request"]) == {"query": "query { me { uid } }"}
    assert child_row["parentID"] == folder and child_row["id"] == child
    assert json.loads(child_row["requests"][0]["request"]) == {"method": "GET"}
    environment = http("GET", path + "environment/" + env, pat)
    assert environment == dict(id=env, name="CLI", teamID=team,
                               variables=[{"key": "base", "value": "https://example.org"}])
    meta = http("GET", path + "list?offset=0&limit=1", token)[0]
    assert meta["lastUsedOn"] != created["info"]["lastUsedOn"] and "token" not in meta
    assert http("GET", path + "list?offset=1&limit=1", token) == []
    db(f"""UPDATE "PersonalAccessToken" SET "expiresOn"=now()-interval '1 hour' WHERE id='{pid}'""")
    assert http("GET", path + "collection/" + folder, pat, status=400) == {"reason": "TOKEN_EXPIRED"}
    assert http("DELETE", path + "revoke?id=" + pid, token)
    assert http("GET", path + "collection/" + folder, pat, status=400) == {"reason": "TOKEN_INVALID"}


if __name__ == "__main__":
    with socketserver.ThreadingTCPServer(("127.0.0.1", 0), LocalSMTP) as smtp:
        smtp.messages = queue.Queue()
        smtp.credentials = queue.Queue()
        threading.Thread(target=smtp.serve_forever, daemon=True).start()
        try:
            with test_settings(smtp.server_address[1]):
                assert http("GET", "/v1/auth/providers")["providers"] == ["EMAIL", "GITHUB", "GOOGLE", "MICROSOFT"]
                oauth()
                personal_tokens(*email_flow(smtp.messages))
                invitation_emails(smtp)
        finally:
            smtp.shutdown()
    print("PASS auth: local SMTP URL and AUTH, HTML invitations, magic login, cookie and bearer JWT, rotation races, desktop, OAuth state, PAT CLI")
