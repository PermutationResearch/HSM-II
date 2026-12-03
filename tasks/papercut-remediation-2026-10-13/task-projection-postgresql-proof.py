#!/usr/bin/env python3
"""Private PostgreSQL proof of task endpoint SELECTs; no Rust/SQLx/HTTP coverage.

Default execution only validates/prepares the plan. --run explicitly creates and
joins a task-owned cluster, with TCP disabled and a private Unix socket. No live
database URLs or ambient database credentials are accepted or inherited.
"""
import argparse, ast, csv, datetime, hashlib, io, json, os, pathlib, re
import secrets, shutil, subprocess, sys, tempfile

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--source", type=pathlib.Path, default=pathlib.Path("src/company_os/http_tasks.rs"))
parser.add_argument("--queries-dir", type=pathlib.Path, default=pathlib.Path(__file__).resolve().parent)
parser.add_argument("--cases-source", type=pathlib.Path, default=pathlib.Path(__file__).with_name("task-projection-query-proof.py"))
parser.add_argument("--pg-bin", type=pathlib.Path, default=pathlib.Path("/opt/homebrew/opt/postgresql@16/bin"))
parser.add_argument("--output", type=pathlib.Path, default=pathlib.Path("/private/tmp/papercut-round3-pg-projection.json"))
parser.add_argument("--run", action="store_true", help="Start the private cluster only after parent compiler-coordinator permission")
args = parser.parse_args()

# Read fixture literals without importing/executing its SQLite runner.
contract = {}
for node in ast.parse(args.cases_source.read_text()).body:
    if isinstance(node, ast.Assign):
        for target in node.targets:
            if isinstance(target, ast.Name) and target.id in ("base", "cases"):
                contract[target.id] = ast.literal_eval(node.value)
assert len(contract["cases"]) == 13, "Expected the existing 13 two-endpoint cases plus one list visibility case"
source = args.source.read_text()
queries = {"before": {}, "after": {}}
for label, marker in (("get", "let snapshot = sqlx::query_as::<_, TaskRunSnapRow>("),
                      ("list", "let snaps = sqlx::query_as::<_, TaskRunSnapRow>(")):
    queries["before"][label] = (args.queries_dir / f"papercut-task-projection-{label}-before.sql").read_text()
    fragment = source[source.index(marker):]
    queries["after"][label] = re.search(r'r#"([\s\S]*?)"#', fragment).group(1)
    assert max(map(int, re.findall(r"\$(\d+)", queries["before"][label]))) == 2
    assert max(map(int, re.findall(r"\$(\d+)", queries["after"][label]))) == 6
    assert "=ANY($3)" in queries["after"][label]
    if label == "list":
        assert "=ANY($2)" in queries["before"][label] and "=ANY($2)" in queries["after"][label]
for name in ("initdb", "pg_ctl", "psql"):
    if not (args.pg_bin / name).is_file():
        parser.error(f"Missing PostgreSQL executable: {args.pg_bin / name}")

report = {
    "schema": "papercut.postgresql-projection-proof.v1",
    "coverage": "Exact endpoint SELECT SQL with original PostgreSQL ANY, UUID and timestamptz types; PREPARE/EXECUTE parameter binding. Not Rust, SQLx, HTTP serialization, deployed service, migrations or engine coverage.",
    "state": "prepared-not-run",
    "contract_source": str(args.cases_source.resolve()),
    "source": str(args.source.resolve()),
    "query_sha256": {mode: {endpoint: hashlib.sha256(sql.encode()).hexdigest() for endpoint, sql in items.items()} for mode, items in queries.items()},
    "planned_cases_per_version": 27,
    "isolation": "Only task-owned temporary PostgreSQL cluster; private 0700 Unix socket; TCP disabled; scrubbed subprocess environment; no existing database URL/env; no full migrations",
}
if not args.run:
    print(json.dumps(report, indent=2))
    sys.exit(0)

if shutil.disk_usage("/private/tmp").free < 256 * 1024 * 1024:
    raise SystemExit("Refusing private initdb with less than256MiB available")
cluster_root = pathlib.Path(tempfile.mkdtemp(prefix="p376pg-", dir="/private/tmp"))
os.chmod(cluster_root, 0o700)
data = cluster_root / "data"
socket_dir = cluster_root / "socket"
socket_dir.mkdir(mode=0o700)
port = 30000 + secrets.randbelow(20000)
role = "projection_fixture"
env = {"PATH": f"{args.pg_bin}:/usr/bin:/bin", "LC_ALL": "C", "TZ": "UTC"}
started = False
cleanup_ok = False

def command(argv, *, sql=None, timeout=30, check=True):
    result = subprocess.run([str(x) for x in argv], input=sql, text=True,
                            capture_output=True, env=env, timeout=timeout)
    if check and result.returncode:
        raise RuntimeError(f"{pathlib.Path(str(argv[0])).name} exited{result.returncode}: {result.stderr.strip()} {result.stdout.strip()}")
    return result

def psql(sql):
    return command([args.pg_bin / "psql", "-X", "-qAt", "--csv", "-v", "ON_ERROR_STOP=1",
                    "-h", socket_dir, "-p", str(port), "-U", role, "-d", "postgres"], sql=sql).stdout

IDS = {"a": "00000000-0000-4000-8000-000000000001",
       "b": "00000000-0000-4000-8000-000000000002",
       "t": "00000000-0000-4000-8000-000000000011",
       "r": "00000000-0000-4000-8000-000000000021",
       "other": "00000000-0000-4000-8000-000000000031",
       "different": "00000000-0000-4000-8000-000000000041",
       "generation": "00000000-0000-4000-8000-000000000051"}

def literal(value, uuid=False):
    if value is None:
        return "NULL"
    if uuid:
        value = IDS[value]
    return "'" + str(value).replace("'", "''") + "'"

def fixtures(f):
    sql = "TRUNCATE task_run_snapshots,tasks,agent_runs;\n"
    sql += "INSERT INTO tasks VALUES(" + ",".join([literal("t", True), literal("a", True), literal(f["state"]), literal(f["terminal_run"], True)]) + ");\n"
    sql += "INSERT INTO task_run_snapshots VALUES(" + ",".join([
        literal("t", True), literal("a", True), literal(f["snapshot_run"], True),
        literal("generation", True), literal(f["snapshot_status"]), "0",
        literal("snapshot log"), literal(f["snapshot_finished"]), literal("2026-10-12T00:00:00Z")]) + ");\n"
    if f["canonical_run"] is not None:
        sql += "INSERT INTO agent_runs VALUES(" + ",".join([
            literal(f["canonical_run"], True), literal(f["canonical_company"], True),
            literal(f["canonical_task"], True), literal(f["canonical_status"]), literal(f["canonical_finished"])]) + ");\n"
    return sql

def normalized(timestamp):
    if not timestamp:
        return None
    return datetime.datetime.fromisoformat(timestamp.replace("Z", "+00:00")).astimezone(datetime.timezone.utc).isoformat().replace("+00:00", "Z")

def execute(mode, endpoint, f):
    types = ["uuid", "uuid" if endpoint == "get" else "uuid[]"]
    params = [literal("a", True), literal("t", True) if endpoint == "get" else f"ARRAY[{literal('t', True)}]::uuid[]"]
    if mode == "after":
        types += ["text[]", "text", "text", "text"]
        params += ["ARRAY['waiting','success','error','cancelled']::text[]", "'cancelled'", "'error'", "'running'"]
    sql = fixtures(f)
    sql += "PREPARE projection(" + ",".join(types) + ") AS\n" + queries[mode][endpoint] + ";\n"
    sql += "EXECUTE projection(" + ",".join(params) + ");\n"
    rows = list(csv.reader(io.StringIO(psql(sql))))
    if len(rows) > 1:
        raise AssertionError(f"Unexpected multiple rows: {mode}/{endpoint}")
    return rows[0] if rows else None

try:
    report["pg_version"] = command([args.pg_bin / "psql", "--version"]).stdout.strip()
    command([args.pg_bin / "initdb", "-D", data, "-U", role, "--auth-local=trust",
             "--auth-host=reject", "--no-locale", "--encoding=UTF8"])
    settings = f"-c listen_addresses='' -c unix_socket_directories={socket_dir} -c port={port} -c shared_buffers=8MB -c max_connections=8 -c fsync=off -c synchronous_commit=off -c full_page_writes=off -c work_mem=1MB"
    command([args.pg_bin / "pg_ctl", "-D", data, "-w", "-t", "30", "-l", cluster_root / "postgres.log", "-o", settings, "start"], timeout=35)
    started = True
    psql("""SET TIME ZONE 'UTC';
CREATE TABLE task_run_snapshots(task_id uuid,company_id uuid,run_id uuid,dispatch_generation uuid,run_status text,tool_calls bigint,log_tail text,finished_at timestamptz,updated_at timestamptz);
CREATE TABLE tasks(id uuid,company_id uuid,state text,terminal_run_id uuid);
CREATE TABLE agent_runs(id uuid,company_id uuid,task_id uuid,status text,finished_at timestamptz);
""")
    for mode in ("before", "after"):
        results = []
        for endpoint in ("get", "list"):
            for name, overrides, expected_status, expected_finished in contract["cases"]:
                row = execute(mode, endpoint, contract["base"] | overrides)
                actual_status = row[3] if row else None
                actual_finished = normalized(row[6]) if row else None
                passed = bool(row) and actual_status == expected_status and actual_finished == expected_finished and row[2] == IDS["generation"] and row[5] == "snapshot log"
                results.append({"endpoint": endpoint, "case": name, "pass": passed,
                                "expected_status": expected_status, "actual_status": actual_status,
                                "expected_finished": expected_finished, "actual_finished": actual_finished})
        row = execute(mode, "list", contract["base"] | {"state": "done", "terminal_run": "different"})
        results.append({"endpoint": "list", "case": "terminal_run_id mismatch remains hidden", "pass": row is None})
        report[mode] = {"cases": results, "passed": sum(r["pass"] for r in results),
                        "failed": sum(not r["pass"] for r in results)}
    report["state"] = "verified" if report["before"]["passed"] == 17 and report["before"]["failed"] == 10 and report["after"]["passed"] == 27 and report["after"]["failed"] == 0 else "unexpected-result"
except BaseException as error:
    report["state"] = "failed"
    report["error"] = str(error)
finally:
    # Only this script's freshly created data directory is eligible for stop/removal.
    if started or (data / "postmaster.pid").exists():
        try:
            stopped = command([args.pg_bin / "pg_ctl", "-D", data, "-w", "-t", "30", "-m", "immediate", "stop"], timeout=35, check=False)
            cleanup_ok = stopped.returncode == 0
            if not cleanup_ok:
                report["cleanup_error"] = stopped.stderr.strip()
        except BaseException as cleanup_error:
            cleanup_ok = False
            report["cleanup_error"] = str(cleanup_error)
    else:
        cleanup_ok = True
    if cleanup_ok:
        shutil.rmtree(cluster_root)
    else:
        report["retained_owned_cluster"] = str(cluster_root)
    report["cluster_stopped_and_removed"] = cleanup_ok
    args.output.write_text(json.dumps(report, indent=2) + "\n")
print(json.dumps({k: v for k, v in report.items() if k not in ("before", "after")} | {mode: {key: value for key, value in report.get(mode, {}).items() if key != "cases"} for mode in ("before", "after")}))
sys.exit(0 if report["state"] == "verified" and cleanup_ok else 1)

