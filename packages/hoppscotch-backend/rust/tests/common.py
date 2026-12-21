"""HTTP test utilities for a disposable PostgreSQL instance only."""
import base64
import hashlib
import hmac
import json
import os
import subprocess
import time
import urllib.error
import urllib.request
import uuid

ROOT = os.getenv("ROOT", "http://127.0.0.1:3170")
client = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def db(sql):
    return subprocess.check_output(
        ["psql", "-XqAt", "-v", "ON_ERROR_STOP=1", os.environ["DATABASE_URL"], "-c", sql],
        text=True,
    ).strip()


def user(admin=False):
    uid = "c" + uuid.uuid4().hex[:24]
    db(f"""INSERT INTO "User" (uid, email, "isAdmin", "displayName")
           VALUES ('{uid}', '{uid}@example.org', {bool(admin)}, 'User {uid}')""")
    origin = os.getenv("VITE_BASE_URL", "http://localhost:3000")
    now = int(time.time())
    claims = dict(sub=uid, iat=now, exp=now+3600, kind="access", iss=origin, aud=[origin])
    def enc(raw):
        return base64.urlsafe_b64encode(raw).rstrip(b"=")
    token = enc(b'{"alg":"HS256","typ":"JWT"}') + b"." + enc(json.dumps(claims).encode())
    sig = hmac.new(os.environ["JWT_SECRET"].encode(), token, hashlib.sha256).digest()
    return uid, (token + b"." + enc(sig)).decode()


def http(method, path, jwt=None, body=None, headers=None, status=200):
    hdr = {}
    if jwt:
        hdr["Authorization"] = "Bearer " + jwt
    if body is not None and not isinstance(body, bytes):
        if isinstance(body, str):
            body = body.encode()
        else:
            body = json.dumps(body).encode()
            hdr["Content-Type"] = "application/json"
    hdr.update(headers or {})
    req = urllib.request.Request(ROOT + path, data=body, headers=hdr, method=method)
    try:
        response = client.open(req, timeout=20)
    except urllib.error.HTTPError as e:
        response = e
    with response:
        raw = response.read().decode()
        assert response.status == status, (method, path, response.status, status, raw[:500])
        try:
            return json.loads(raw)
        except ValueError:
            return raw


def gql(jwt, query, variables=None, error=False):
    reply = http("POST", "/graphql", jwt, dict(query=query, variables=variables or {}))
    assert bool(reply.get("errors")) == error, (query, reply)
    return reply["errors" if error else "data"]
