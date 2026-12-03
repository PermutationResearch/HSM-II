#!/usr/bin/env python3
"""Run the compiled compression checks against exclusively owned local services.

This runner never invokes Cargo and never connects to ambient databases or S3.
It retains redacted evidence, deletes its UUID bucket, and joins its services.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import signal
import socket
import subprocess
import tempfile
import time
from urllib.parse import quote
import uuid


LIVE_TEST = "live::company_store_live_postgres_s3_roundtrip_and_refusals"
ORDINARY_COUNT = 4
BASELINE_ASSERTIONS = (
    "current goal's source evidence must survive bounded compression",
)


def file_digest(path, algorithm="sha256"):
    digest = hashlib.new(algorithm)
    with path.open("rb") as source:
        for block in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def private_write(path, text):
    path.write_text(text, encoding="utf-8")
    path.chmod(0o600)


def reserve_ports(count):
    """Reserve TCP endpoints, including customary companion gRPC endpoints."""
    held = []
    ports = []
    try:
        for _attempt in range(1000):
            if len(ports) == count:
                break
            base = 20000 + secrets.randbelow(19000)
            if base in ports or base + 10000 in ports:
                continue
            pair = []
            try:
                for port in (base, base + 10000):
                    endpoint = socket.socket()
                    pair.append(endpoint)
                    endpoint.bind(("127.0.0.1", port))
                held.extend(pair)
                ports.append(base)
            except OSError:
                for endpoint in pair:
                    endpoint.close()
        if len(ports) != count:
            raise RuntimeError("could not reserve isolated service endpoints in 1000 attempts")
        return ports, held
    except BaseException:
        for endpoint in held:
            endpoint.close()
        raise


class Runner:
    def __init__(self, args):
        self.args = args
        self.checkout = args.checkout.resolve(strict=True)
        self.binary = args.test_binary.resolve(strict=True) if args.test_binary else None
        self.weed = args.s3_server.resolve(strict=True)
        self.pg = args.pg_bin.resolve(strict=True)
        self.aws = args.aws.resolve(strict=True)
        for path in (self.weed, self.aws, *([self.binary] if self.binary else [])):
            if not path.is_file() or not os.access(path, os.X_OK):
                raise RuntimeError(f"executable required: {path}")
        for name in ("initdb", "pg_ctl", "psql", "createdb"):
            if not os.access(self.pg / name, os.X_OK):
                raise RuntimeError(f"PostgreSQL executable missing: {name}")
        # Fail invalid migration inputs before allocating any service resources.
        self.migrations = self.snapshot_migrations()
        binary_digest = file_digest(self.binary) if self.binary else None
        server_digest = file_digest(self.weed)
        root = args.work_root.resolve(strict=True)
        info = root.stat()
        if not root.is_dir() or info.st_uid != os.getuid() or info.st_mode & 0o077:
            raise RuntimeError("--work-root must be an existing, owner-only directory")
        self.run_id = uuid.uuid4().hex
        self.work = Path(tempfile.mkdtemp(prefix="compression-live-", dir=root))
        self.logs = self.work / "logs"
        self.logs.mkdir(mode=0o700)
        self.data = self.work / "owned-data"
        self.data.mkdir(mode=0o700)
        checkpoints = self.data / "checkpoints"
        checkpoints.mkdir(mode=0o700)
        # UNIX socket paths cannot grow with the external volume's directory name.
        self.sockets = Path(tempfile.mkdtemp(prefix="cos-compression-socket-", dir="/private/tmp"))
        self.db = "company_compression_pilot_test_" + self.run_id
        self.bucket = "company-compression-pilot-" + self.run_id
        self.passwords = {lane: secrets.token_hex(24) for lane in (
            "MIGRATION", "RUNTIME", "EXECUTOR", "RECONCILER", "READONLY", "VCS_BROKER")}
        self.admin_password = secrets.token_hex(24)
        self.access = "compression" + secrets.token_hex(12)
        self.secret = secrets.token_hex(32)
        self.redactions = [*self.passwords.values(), self.admin_password, self.access, self.secret]
        # Explicit allowlist: no ambient database, credential, agent, or AWS config.
        self.env = {key: os.environ[key] for key in ("HOME", "USER", "LOGNAME", "LANG", "LC_ALL")
                    if key in os.environ}
        self.env.update({"PATH": str(self.pg) + ":/opt/homebrew/bin:/usr/bin:/bin",
                         "TMPDIR": str(self.data), "PGCONNECT_TIMEOUT": "5",
                         "HSM_COMPANY_OS_IGNORE_ENV_FILES": "1", "APP_ENV": "development",
                         "HSM_CREDENTIAL_BOUNDARY": "off",
                         "HSM_HARNESS_TOOL_CHECKPOINT_DIR": str(checkpoints),
                         "HSM_HARNESS_CHECKPOINT_DIR": str(checkpoints)})
        self.seq = 0
        self.pg_started = False
        self.server = None
        self.server_log = None
        self.bucket_created = False
        self.reservations = []
        self.report = {
            "schema": "company.tool_compression_live_checks.v1", "run_id": self.run_id,
            "mode": "infrastructure_only" if args.infrastructure_only else "company_integration",
            "scope": ("infrastructure only: PostgreSQL migrations/runtime LOGIN and exact S3 object roundtrip; "
                      "Company store and compression integration tests not run" if args.infrastructure_only else
                      "isolated local PostgreSQL and SeaweedFS S3; controlled provider and recording journal"),
            "test_binary": str(self.binary) if self.binary else None, "test_binary_sha256": binary_digest,
            "s3_server": str(self.weed), "s3_server_sha256": server_digest,
            "database_name": self.db, "bucket": self.bucket,
            "checks": [], "cleanup": {}, "status": "running",
        }
        self.report["migrations"] = [{key: row[key] for key in ("name", "version", "sha384")}
                                     for row in self.migrations]
        self.write_report()

    def redact(self, output):
        for secret in self.redactions:
            output = output.replace(secret, "<redacted>")
        return output

    def write_report(self):
        temporary = self.work / "report.json.tmp"
        private_write(temporary, json.dumps(self.report, indent=2) + "\n")
        temporary.replace(self.work / "report.json")

    def execute(self, name, argv, *, env=None, input_text=None, timeout=600, check=True):
        self.seq += 1
        log = self.logs / f"{self.seq:02d}-{name}.log"
        process = subprocess.Popen([str(part) for part in argv], cwd=self.checkout,
                                   env=env or self.env, stdin=subprocess.PIPE,
                                   stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                   text=True, start_new_session=True)
        try:
            output, _ = process.communicate(input_text, timeout=timeout)
        except BaseException:
            if process.poll() is None:
                os.killpg(process.pid, signal.SIGTERM)
                try:
                    process.communicate(timeout=10)
                except subprocess.TimeoutExpired:
                    os.killpg(process.pid, signal.SIGKILL)
                    process.communicate()
            raise
        output = self.redact(output)
        private_write(log, output)
        self.report["checks"].append({"name": name, "exit_code": process.returncode,
                                      "log": str(log), "status": "passed" if process.returncode == 0 else "failed"})
        self.write_report()
        print(f"{name}: exit {process.returncode}", flush=True)
        if check and process.returncode:
            raise RuntimeError(f"{name} failed: {output[-4000:]} (log: {log})")
        return process.returncode, output

    def snapshot_migrations(self):
        rows = []
        versions = set()
        for path in sorted((self.checkout / "migrations").glob("*.sql")):
            match = re.fullmatch(r"(\d+)__(.+)\.sql", path.name)
            if not match:
                raise RuntimeError(f"unsupported migration filename: {path.name}")
            version = int(match.group(1))
            if version in versions:
                raise RuntimeError(f"duplicate migration version: {version}")
            versions.add(version)
            text = path.read_text(encoding="utf-8")
            if re.search(r"^\s*\\", text, flags=re.MULTILINE):
                raise RuntimeError(f"psql meta-command prohibited: {path.name}")
            rows.append({"name": path.name, "version": version, "sha384": file_digest(path, "sha384"),
                         "description": match.group(2).replace("_", " "), "text": text})
        if not rows:
            raise RuntimeError("no migrations found")
        return rows

    def assert_inputs_unchanged(self):
        current = [(row["name"], row["sha384"]) for row in self.snapshot_migrations()]
        expected = [(row["name"], row["sha384"]) for row in self.migrations]
        if current != expected:
            raise RuntimeError("migration inputs changed during run; refusing mixed evidence")
        if self.binary and file_digest(self.binary) != self.report["test_binary_sha256"]:
            raise RuntimeError("test binary changed during run")

    def url(self, login, password):
        return f"postgresql://{login}:{quote(password, safe='')}@127.0.0.1:{self.pg_port}/{self.db}"

    def psql(self, name, sql, login="compression_admin"):
        env = dict(self.env, PGPASSWORD=self.passwords["MIGRATION"] if login == "company_migration_login"
                   else self.admin_password)
        return self.execute(name, [self.pg / "psql", "-Xq", "-v", "ON_ERROR_STOP=1", "-U", login,
                                   "-d", self.db], env=env, input_text=sql)

    def start_postgres(self):
        self.pg_data = self.data / "postgres"
        password_file = self.data / "admin-password"
        private_write(password_file, self.admin_password)
        self.execute("postgres-initialize", [self.pg / "initdb", "-D", self.pg_data,
                     "-U", "compression_admin", "--no-locale", "--encoding=UTF8", "--auth-local=trust",
                     "--auth-host=scram-sha-256", f"--pwfile={password_file}",
                     "-c", "shared_memory_type=mmap", "-c", "dynamic_shared_memory_type=posix"])
        self.env.update(PGHOST=str(self.sockets), PGPORT=str(self.pg_port), PGUSER="compression_admin")
        self.execute("postgres-start", [self.pg / "pg_ctl", "-D", self.pg_data,
                     "-l", self.data / "postgres.raw.log", "-o",
                     f"-p {self.pg_port} -k {self.sockets} -c listen_addresses=127.0.0.1 -c shared_memory_type=mmap",
                     "-w", "start"], timeout=60)
        self.pg_started = True
        self.execute("postgres-create-owned-database", [self.pg / "createdb", self.db])
        bootstrap_env = dict(self.env, COMPANY_OS_SUPERUSER_URL=self.url("compression_admin", self.admin_password))
        bootstrap_env.update({"COMPANY_OS_" + lane + "_PASSWORD": value for lane, value in self.passwords.items()})
        self.execute("postgres-role-bootstrap", ["bash", self.checkout / "infrastructure/docker/postgres-init/10-company-os-roles.sh"],
                     env=bootstrap_env)
        self.psql("postgres-owned-schema", f"""
            CREATE EXTENSION IF NOT EXISTS vector;
            CREATE EXTENSION IF NOT EXISTS pgcrypto;
            ALTER DATABASE {self.db} OWNER TO hsm_company_migration_owner;
            REVOKE CREATE ON SCHEMA public FROM PUBLIC;
            GRANT USAGE, CREATE ON SCHEMA public TO hsm_company_migration_owner, hsm_vcs_ledger_owner, hsm_review_ledger_owner;
            SET ROLE hsm_company_migration_owner;
            CREATE TABLE _sqlx_migrations(version BIGINT PRIMARY KEY, description TEXT NOT NULL,
                installed_on TIMESTAMPTZ NOT NULL DEFAULT now(), success BOOLEAN NOT NULL,
                checksum BYTEA NOT NULL, execution_time BIGINT NOT NULL);
        """)
        self.assert_inputs_unchanged()
        statements = ["SET ROLE hsm_company_migration_owner;"]
        for row in self.migrations:
            transaction = not row["text"].startswith("-- no-transaction")
            description = row["description"].replace("'", "''")
            statements.extend(["BEGIN;" if transaction else "", row["text"],
                f"INSERT INTO _sqlx_migrations(version,description,success,checksum,execution_time) VALUES "
                f"({row['version']},'{description}',true,decode('{row['sha384']}','hex'),0);",
                "COMMIT;" if transaction else ""])
        self.psql("postgres-all-current-migrations", "\n".join(statements), "company_migration_login")
        self.psql("postgres-version-and-migration-count", "SELECT version(); SELECT count(*) FROM _sqlx_migrations;")
        _, recorded = self.execute("postgres-verify-migration-checksums", [self.pg / "psql", "-XAt", "-v", "ON_ERROR_STOP=1",
            "-U", "compression_admin", "-d", self.db, "-c",
            "SELECT version::text || ':' || encode(checksum,'hex') FROM _sqlx_migrations WHERE success ORDER BY version"])
        expected = [f"{row['version']}:{row['sha384']}" for row in sorted(self.migrations, key=lambda row: row["version"])]
        if recorded.strip().splitlines() != expected:
            raise RuntimeError("SQLx migration metadata did not match every captured migration checksum")

    def aws_env(self):
        return dict(self.env, AWS_ACCESS_KEY_ID=self.access, AWS_SECRET_ACCESS_KEY=self.secret,
                    AWS_DEFAULT_REGION="us-east-1", AWS_CONFIG_FILE="/dev/null", AWS_SHARED_CREDENTIALS_FILE="/dev/null",
                    AWS_EC2_METADATA_DISABLED="true", AWS_PAGER="")

    def aws_command(self, *arguments):
        return [self.aws, "--endpoint-url", self.endpoint, "--no-cli-pager", "--cli-connect-timeout", "3",
                "--cli-read-timeout", "15", "s3api", *arguments]

    def start_s3(self):
        auth = self.data / "s3-auth.json"
        private_write(auth, json.dumps({"identities": [{"name": "compression-fixture",
            "credentials": [{"accessKey": self.access, "secretKey": self.secret}],
            "actions": ["Admin", "Read", "Write"]}]}))
        store = self.data / "s3"
        store.mkdir(mode=0o700)
        self.server_log = (self.data / "seaweed.raw.log").open("w", encoding="utf-8")
        argv = [self.weed, "mini", f"-dir={store}", "-ip=127.0.0.1", "-ip.bind=127.0.0.1",
                f"-s3.config={auth}", "-admin.ui=false", "-webdav=false", "-s3.port.iceberg=0", "-s3.port.lance=0",
                "-master.telemetry=false", "-master.volumeSizeLimitMB=16", "-volume.max=1", "-volume.index=leveldb",
                "-s3.readerCacheSizeMB=16", "-s3.cacheCapacityMB=0",
                f"-filer.localSocket={self.sockets / 'filer.sock'}", f"-s3.localSocket={self.sockets / 's3.sock'}"]
        for kind, port in self.s3_ports.items():
            argv.extend([f"-{kind}.port={port}", f"-{kind}.port.grpc={port + 10000}"])
        self.server = subprocess.Popen([str(part) for part in argv], cwd=self.checkout,
                                       env=dict(self.env, GOMEMLIMIT="128MiB"), stdout=self.server_log,
                                       stderr=subprocess.STDOUT, start_new_session=True)
        self.report["owned_s3_pid"] = self.server.pid
        self.write_report()
        deadline = time.monotonic() + 60
        while time.monotonic() < deadline:
            if self.server.poll() is not None:
                raise RuntimeError("owned SeaweedFS exited before becoming ready")
            result = subprocess.run(self.aws_command("list-buckets"), env=self.aws_env(), cwd=self.checkout,
                                    capture_output=True, text=True, timeout=25, check=False)
            if result.returncode == 0:
                break
            time.sleep(0.5)
        else:
            raise RuntimeError("owned S3 endpoint did not become ready within 60 seconds")
        # Even an interrupted create call can have taken effect: own this UUID
        # before issuing the request so finally always checks its existence.
        self.bucket_created = True
        self.execute("s3-create-owned-bucket", self.aws_command("create-bucket", "--bucket", self.bucket), env=self.aws_env())

    def test_env(self, enabled):
        checkpoints = self.data / "checkpoints"
        checkpoints.mkdir(mode=0o700, exist_ok=True)
        return dict(self.env, APP_ENV="development", HSM_COMPANY_OS_IGNORE_ENV_FILES="1",
                    HSM_COMPANY_OS_AUTO_MIGRATE="0", HSM_CREDENTIAL_BOUNDARY="off",
                    HSM_TOOL_COMPRESSION_LIVE_TEST="1", HSM_TASK_AWARE_TOOL_COMPRESSION=str(enabled),
                    HSM_TOOL_COMPRESSION_LIVE_DATABASE_URL=self.url("company_runtime_login", self.passwords["RUNTIME"]),
                    HSM_TOOL_COMPRESSION_LIVE_FIXTURE_DATABASE_URL=self.url("compression_admin", self.admin_password),
                    HSM_OBJECT_STORE="s3", HSM_S3_ENDPOINT=self.endpoint, HSM_S3_REGION="us-east-1",
                    HSM_S3_BUCKET=self.bucket, HSM_S3_ACCESS_KEY_ID=self.access, HSM_S3_SECRET_ACCESS_KEY=self.secret,
                    HSM_S3_KEY_PREFIX="compression-pilot-" + self.run_id, HSM_S3_FORCE_PATH_STYLE="true",
                    HSM_HARNESS_TOOL_CHECKPOINT_DIR=str(checkpoints), HSM_HARNESS_CHECKPOINT_DIR=str(checkpoints))

    def probe_infrastructure(self):
        runtime_env = dict(self.env, PGHOST="127.0.0.1", PGPASSWORD=self.passwords["RUNTIME"])
        _, output = self.execute("infrastructure-runtime-login-and-role", [self.pg / "psql", "-XAt",
            "-v", "ON_ERROR_STOP=1", "-U", "company_runtime_login", "-d", self.db], env=runtime_env,
            input_text="SET ROLE hsm_company_runtime; SELECT current_user, current_database();")
        if f"hsm_company_runtime|{self.db}" not in output.splitlines():
            raise RuntimeError("isolated runtime LOGIN did not assume its expected capability role")
        # Exactly 32 KiB, valid UTF-8, with unicode, quotes and newlines.
        payload = (('αβγ "quoted" original evidence\n' * 2000).encode()[:32768]
                   .decode("utf-8", errors="ignore").encode())
        payload += b" " * (32768 - len(payload))
        source = self.data / "infrastructure-original.txt"
        recovered = self.data / "infrastructure-recalled.txt"
        source.write_bytes(payload)
        source.chmod(0o600)
        key = "infrastructure-" + self.run_id + "/original.txt"
        self.execute("infrastructure-s3-put-original", self.aws_command("put-object", "--bucket", self.bucket,
                     "--key", key, "--body", source), env=self.aws_env())
        self.execute("infrastructure-s3-get-original", self.aws_command("get-object", "--bucket", self.bucket,
                     "--key", key, recovered), env=self.aws_env())
        if recovered.read_bytes() != payload or file_digest(source) != file_digest(recovered):
            raise RuntimeError("real S3 readback did not preserve the exact original UTF-8 bytes and SHA256")
        self.report["infrastructure_probe"] = {
            "status": "passed", "bytes": len(payload), "sha256": file_digest(source),
            "runtime_login": "company_runtime_login", "effective_role": "hsm_company_runtime",
            "company_store_and_compression_tests": "not_run",
        }
        self.write_report()

    def run(self):
        _, version = self.execute("s3-native-version", [self.weed, "version"])
        self.report["s3_native_version"] = version.strip()
        if not re.search(r"\b4\.48\b", version):
            raise RuntimeError("this fixture requires the reviewed SeaweedFS 4.48 binary")
        _, version = self.execute("postgres-native-version", [self.pg / "postgres", "--version"])
        major = re.search(r"PostgreSQL\) (\d+)\.", version)
        if not major or int(major.group(1)) < 16:
            raise RuntimeError("Company OS role bootstrap requires PostgreSQL 16 or newer")
        if not self.args.infrastructure_only:
            _, listing = self.execute("compiled-test-list", [self.binary, "--list"])
            names = re.findall(r"^(.+): test$", listing, flags=re.MULTILINE)
            if LIVE_TEST not in names or len(names) != ORDINARY_COUNT + 1:
                raise RuntimeError("compiled test binary must contain exactly four ordinary and one live test")
            _, output = self.execute("ordinary-company-integration-tests", [self.binary, "--skip", LIVE_TEST,
                                      "--test-threads=1", "--nocapture"])
            if "test result: ok. 4 passed; 0 failed" not in output:
                raise RuntimeError("ordinary integration result did not prove four tests passed")
        ports, self.reservations = reserve_ports(5)
        self.pg_port = ports[0]
        self.s3_ports = dict(zip(("master", "volume", "filer", "s3"), ports[1:]))
        self.endpoint = f"http://127.0.0.1:{self.s3_ports['s3']}"
        self.report.update(postgres_port=self.pg_port, s3_endpoint=self.endpoint)
        for reservation in self.reservations:
            reservation.close()
        self.reservations.clear()
        self.start_postgres()
        self.start_s3()
        if self.args.infrastructure_only:
            self.probe_infrastructure()
            self.assert_inputs_unchanged()
            return
        argv = [self.binary, "--exact", LIVE_TEST, "--ignored", "--test-threads=1", "--nocapture"]
        self.assert_inputs_unchanged()
        code, output = self.execute("baseline-regression-must-fail", argv, env=self.test_env(0), check=False)
        expected = code != 0 and "test result: FAILED. 0 passed; 1 failed" in output and any(
            assertion in output for assertion in BASELINE_ASSERTIONS)
        self.report["checks"][-1]["status"] = "expected_failure" if expected else "failed"
        self.write_report()
        if not expected:
            raise RuntimeError("baseline did not fail specifically at the task-aware goal evidence assertion")
        _, output = self.execute("task-aware-live-postgres-s3", argv, env=self.test_env(1))
        if "test result: ok. 1 passed; 0 failed" not in output:
            raise RuntimeError("live integration result did not prove one test passed")
        self.assert_inputs_unchanged()

    def cleanup_bucket(self):
        # A create request may have succeeded remotely despite an interrupted
        # client. Verify this exact UUID before attempting object cleanup.
        _, listed = self.execute("s3-find-owned-bucket", self.aws_command("list-buckets"), env=self.aws_env())
        exists = any(bucket["Name"] == self.bucket for bucket in json.loads(listed).get("Buckets", []))
        if exists:
            _, output = self.execute("s3-list-owned-leftovers", self.aws_command("list-objects-v2", "--bucket", self.bucket),
                                     env=self.aws_env())
            keys = [item["Key"] for item in json.loads(output).get("Contents", [])]
            for offset in range(0, len(keys), 1000):
                payload = self.data / "owned-object-deletions.json"
                private_write(payload, json.dumps({"Objects": [{"Key": key} for key in keys[offset:offset + 1000]], "Quiet": True}))
                _, deleted = self.execute("s3-delete-owned-leftovers", self.aws_command("delete-objects", "--bucket", self.bucket,
                                           "--delete", "file://" + str(payload)), env=self.aws_env())
                if deleted.strip() and json.loads(deleted).get("Errors"):
                    raise RuntimeError("S3 refused deletion of an owned object")
            self.execute("s3-delete-owned-bucket", self.aws_command("delete-bucket", "--bucket", self.bucket), env=self.aws_env())
        _, listed = self.execute("s3-verify-owned-bucket-absent", self.aws_command("list-buckets"), env=self.aws_env())
        if any(bucket["Name"] == self.bucket for bucket in json.loads(listed).get("Buckets", [])):
            raise RuntimeError("owned bucket remains after cleanup")
        self.report["cleanup"]["owned_bucket_removed_and_verified"] = True

    def cleanup(self):
        errors = []
        for reservation in self.reservations:
            reservation.close()
        bucket_safe = not self.bucket_created
        if self.bucket_created and self.server is not None and self.server.poll() is None:
            try:
                self.cleanup_bucket()
                bucket_safe = True
            except Exception as error:
                errors.append(self.redact(str(error)))
        elif self.bucket_created:
            errors.append("S3 exited before bucket cleanup; owned data retained")
        server_stopped = self.server is None
        if self.server is not None:
            try:
                if self.server.poll() is None:
                    os.killpg(self.server.pid, signal.SIGTERM)
                    try:
                        self.server.wait(timeout=20)
                    except subprocess.TimeoutExpired:
                        os.killpg(self.server.pid, signal.SIGKILL)
                        self.server.wait(timeout=10)
                server_stopped = True
                self.report["cleanup"]["owned_s3_process_joined"] = True
            except Exception as error:
                errors.append(str(error))
        if self.server_log:
            self.server_log.close()
        pg_stopped = not (self.data / "postgres" / "postmaster.pid").exists()
        if not pg_stopped:
            try:
                self.execute("postgres-stop-owned-cluster", [self.pg / "pg_ctl", "-D", self.data / "postgres",
                             "-m", "immediate", "-w", "stop"], timeout=60)
                pg_stopped = True
                self.report["cleanup"]["owned_postgres_stopped"] = True
            except Exception as error:
                errors.append(self.redact(str(error)))
        for name in ("postgres", "seaweed"):
            raw = self.data / (name + ".raw.log")
            if raw.exists():
                private_write(self.logs / (name + ".log"), self.redact(raw.read_text(encoding="utf-8", errors="replace")))
                raw.unlink()
        # Credentials are never retained, even if owned service data needs review.
        for name in ("admin-password", "s3-auth.json"):
            (self.data / name).unlink(missing_ok=True)
        if server_stopped and pg_stopped:
            shutil.rmtree(self.sockets)
            self.report["cleanup"]["owned_socket_directory_removed"] = True
            if bucket_safe:
                shutil.rmtree(self.data)
                self.report["cleanup"]["owned_service_data_removed"] = True
        self.report["cleanup"]["errors"] = errors
        self.write_report()
        return errors


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--work-root", type=Path, required=True, help="existing owner-only directory for isolated data and evidence")
    parser.add_argument("--test-binary", type=Path, help="already compiled company_tool_output_recall test executable; required for integration mode")
    parser.add_argument("--infrastructure-only", action="store_true",
                        help="check migrations, runtime LOGIN and real S3 bytes without running Company compression tests")
    parser.add_argument("--s3-server", type=Path, required=True, help="reviewed SeaweedFS 4.48 weed executable")
    parser.add_argument("--checkout", type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument("--pg-bin", type=Path, default=Path("/opt/homebrew/opt/postgresql@16/bin"))
    parser.add_argument("--aws", type=Path, default=Path("/opt/homebrew/bin/aws"))
    args = parser.parse_args()
    if not args.infrastructure_only and args.test_binary is None:
        parser.error("--test-binary is required unless --infrastructure-only is selected")
    os.umask(0o077)
    runner = Runner(args)
    print(f"Owned evidence directory: {runner.work}", flush=True)
    def interrupted(signum, _frame):
        raise InterruptedError(f"received signal {signum}")
    previous = {sig: signal.signal(sig, interrupted) for sig in (signal.SIGINT, signal.SIGTERM)}
    failure = None
    try:
        runner.run()
    except BaseException as error:
        failure = runner.redact(str(error))
        runner.report["error"] = failure
    finally:
        # A second interrupt must not terminate cleanup midway.
        for sig in previous:
            signal.signal(sig, signal.SIG_IGN)
        cleanup_errors = runner.cleanup()
        for sig, handler in previous.items():
            signal.signal(sig, handler)
        runner.report["status"] = "passed" if failure is None and not cleanup_errors else "failed"
        runner.write_report()
    print(f"Result: {runner.report['status']}; report: {runner.work / 'report.json'}", flush=True)
    if failure:
        print(failure, flush=True)
    return 0 if runner.report["status"] == "passed" else 1


if __name__ == "__main__":
    raise SystemExit(main())
