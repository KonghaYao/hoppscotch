"""Upgrade a separate schema containing legacy Prisma data, then restart twice.

The parent runner uses a throwaway PostgreSQL database with pg_trgm in public.
The fixture installs the original SQL up to 2024-07 and records checksums in
Prisma's ledger. No production credentials, external services or Node required.
"""

import base64
from contextlib import contextmanager
import hashlib
import hmac
import json
import os
from pathlib import Path
import socket
import subprocess
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid

from common import db, client

BIN = os.getenv("BACKEND_BIN", "./target/debug/hoppscotch-backend")
MIGRATIONS = sorted(Path("../prisma/migrations").glob("*/migration.sql"))
SCHEMA = "Upgrade_" + uuid.uuid4().hex
# Node crypto.createCipheriv('aes-256-cbc') fixture as in config.rs.
KEY = "0123456789abcdef0123456789abcdef"
SEALED = ("00112233445566778899aabbccddeeff:"
          "0e75d2827052a14716a67a30252f364c02c59ff08bc43c7c6124ac34eb9387c9")
LEGACY_SECRET = b"fixture-legacy-secret-marked-for-upgrade"
PROXY = "https://old-admin.example.org"
BASE = os.environ["VITE_BASE_URL"]


def execute(sql):
    return db(f'SET search_path TO "{SCHEMA}", public; ' + sql)


def fixture():
    # Keep a separate ledger and a complete set of the tables as they were.
    execute("CREATE TABLE _prisma_migrations (LIKE public._prisma_migrations INCLUDING ALL)")
    for path in MIGRATIONS:
        name = path.parent.name
        if name > "20240725043411_infra_config_encryption":
            break
        checksum = hashlib.sha256(path.read_bytes()).hexdigest()
        execute(path.read_text() + f"""
          INSERT INTO _prisma_migrations
          (id,checksum,migration_name,finished_at,applied_steps_count)
          VALUES ('{uuid.uuid4()}','{checksum}','{name}',now(),1)""")
    execute(f"""
        INSERT INTO "User"(uid,email,"isAdmin") VALUES ('legacy','old@example.org',true);
        INSERT INTO "Team"(id,name) VALUES ('team','Old team');
        INSERT INTO "TeamMember"(id,"teamID","userUid",role)
            VALUES ('member','team','legacy','OWNER');
        INSERT INTO "InfraConfig"(id,name,value,"isEncrypted","updatedOn") VALUES
          ('old-secret','GITHUB_CLIENT_SECRET','{SEALED}',true,now()),
          ('old-jwt','JWT_SECRET','{LEGACY_SECRET.decode()}',false,now()),
          ('old-proxy','PROXY_APP_URL','{PROXY}',false,now()),
          ('old-callback','GITHUB_CALLBACK_URL','http://deprecated.example.org',false,now()),
          ('old-client','GITHUB_CLIENT_ID','fixture-client',false,now()),
          ('old-scope','GITHUB_SCOPE','user:email',false,now()),
          ('old-provider','VITE_ALLOWED_AUTH_PROVIDERS','GITHUB,GOOGLE',false,now());
    """)


def jwt():
    def b64(data):
        return base64.urlsafe_b64encode(data).rstrip(b"=")
    now = int(time.time())
    claims = dict(iss=BASE, aud=[BASE], sub="legacy", iat=now, exp=now + 600)
    data = b64(b'{"alg":"HS256","typ":"JWT"}') + b"." + b64(json.dumps(claims).encode())
    return (data + b"." + b64(hmac.new(LEGACY_SECRET, data, hashlib.sha256).digest())).decode()


def environment(schema=SCHEMA):
    url = urllib.parse.urlsplit(os.environ["DATABASE_URL"])
    args = dict(urllib.parse.parse_qsl(url.query))
    args.update(schema=schema, connection_limit=2, connect_timeout=3)
    return dict(os.environ, DATABASE_URL=url._replace(query=urllib.parse.urlencode(args)).geturl(),
                DATA_ENCRYPTION_KEY=KEY, PROXY_APP_URL="https://first.example.org")


@contextmanager
def serve(env):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    root = f"http://127.0.0.1:{port}"
    child = subprocess.Popen([BIN, "serve"], env=dict(env, PORT=str(port), VITE_BACKEND_API_URL=root + "/v1"))
    try:
        for _ in range(100):
            assert child.poll() is None, "upgrade server stopped"
            try:
                with client.open(root + "/health", timeout=2) as response:
                    if response.status == 200:
                        break
            except urllib.error.URLError:
                time.sleep(0.05)
        else:
            raise RuntimeError("upgraded server failed to start")
        yield root
    finally:
        if child.poll() is None:
            child.terminate()
        child.wait(timeout=10)


def request(root, query):
    req = urllib.request.Request(root + "/graphql", data=json.dumps({"query": query}).encode(),
                                 headers={"Authorization": "Bearer " + jwt(), "Content-Type": "application/json"})
    with client.open(req, timeout=5) as response:
        reply = json.load(response)
    assert not reply.get("errors"), reply
    return reply["data"]


def fresh_schema():
    # The pg_trgm extension already lives in public. The dedicated schema must
    # receive every table, including both trigram indexes and its own ledger.
    schema = "New_" + uuid.uuid4().hex
    db(f'CREATE SCHEMA "{schema}"')
    try:
        subprocess.run([BIN, "migrate"], env=environment(schema), check=True, timeout=20,
                       stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        assert int(db(f'SELECT count(*) FROM "{schema}"._prisma_migrations')) == len(MIGRATIONS)
        assert db(f"""SELECT count(*) FROM pg_indexes WHERE schemaname='{schema}'
                      AND indexname LIKE '%trgm_idx'""") == "2"
    finally:
        db(f'SET client_min_messages=warning; DROP SCHEMA "{schema}" CASCADE')


def check_upgrade():
    env = environment()
    for _ in range(2):
        subprocess.run([BIN, "migrate"], env=env, check=True, timeout=20)
    assert int(execute("SELECT count(*) FROM _prisma_migrations")) == len(MIGRATIONS)
    assert execute("""SELECT role FROM "TeamMember" WHERE id='member'""") == "OWNER"
    # Invalid keys must fail at startup, before changing legacy rows.
    bad = subprocess.run([BIN, "serve"], env=dict(env, DATA_ENCRYPTION_KEY="x" * 32, PORT="0"),
                         capture_output=True, timeout=10)
    assert bad.returncode and b"DATA_ENCRYPTION_KEY" in bad.stderr
    assert execute("""SELECT "isEncrypted" FROM "InfraConfig" WHERE id='old-jwt'""") == "f"
    with serve(env) as root:
        data = request(root, """{
            admin {uid}
            allowedAuthProviders
            proxyAppUrl {value}
            infraConfigs(configNames:[GITHUB_CLIENT_SECRET,GITHUB_CALLBACK_URL,ONBOARDING_COMPLETED]) {name value}
        }""")
        assert data["admin"]["uid"] == "legacy"
        assert data["allowedAuthProviders"] == ["GITHUB"]
        assert data["proxyAppUrl"]["value"] == PROXY
        assert {r["name"]: r["value"] for r in data["infraConfigs"]} == {
            "GITHUB_CLIENT_SECRET": "hoppscotch • 兼容",
            "GITHUB_CALLBACK_URL": root + "/v1/auth/github/callback",
            "ONBOARDING_COMPLETED": "true",
        }
        assert execute("""SELECT value FROM "InfraConfig" WHERE id='old-secret'""") == SEALED
        encrypted = execute("""SELECT value FROM "InfraConfig" WHERE id='old-jwt' AND "isEncrypted" """)
        assert ":" in encrypted and LEGACY_SECRET.decode() not in encrypted
        request(root, '''mutation {updateInfraConfigs(infraConfigs:[
            {name: PROXY_APP_URL, value: "https://admin.example.org"}
        ]){name}}''')
    with serve(env) as root:
        assert request(root, "{proxyAppUrl{value}}")["proxyAppUrl"]["value"] == "https://admin.example.org"
        assert execute("""SELECT value FROM "InfraConfig" WHERE id='old-jwt'""") == encrypted
    with serve(dict(env, PROXY_APP_URL="https://override.example.org")) as root:
        assert request(root, "{proxyAppUrl{value}}")["proxyAppUrl"]["value"] == "https://override.example.org"
    execute("""UPDATE _prisma_migrations SET checksum='bad' WHERE migration_name='20230406064219_init'""")
    bad = subprocess.run([BIN, "migrate"], env=env, capture_output=True, timeout=10)
    assert bad.returncode and b"checksum mismatch" in bad.stderr


if __name__ == "__main__":
    fresh_schema()
    db(f'CREATE SCHEMA "{SCHEMA}"')
    try:
        fixture()
        check_upgrade()
    finally:
        db(f'SET client_min_messages=warning; DROP SCHEMA "{SCHEMA}" CASCADE')
    print("PASS Prisma upgrade, custom schema, legacy JWT, encrypted settings, restart and migration checks")
