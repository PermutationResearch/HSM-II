#!/usr/bin/env python3
"""Disposable-host Docker/Squid feasibility lab, not a production policy installer."""
import argparse
import contextlib
import json
import os
import platform
import pwd
import re
import secrets
import signal
import shutil
import subprocess
import tempfile
import time
from datetime import datetime, timezone
from pathlib import Path

from preflight import DEFAULT_MANIFEST, DIGEST, digest_file, save_report
from dns_fixture import Fixture
from dns_proof import judge_dns

HERE = Path(__file__).resolve().parent
DOCKER = ["docker", "--host", "unix:///var/run/docker.sock"]
PROBE = (HERE / "network_probe.py").read_text()
FIXTURE = '''import http.server, socket, threading, sys, json
role=sys.argv[1]
class Handler(http.server.BaseHTTPRequestHandler):
 def do_GET(self):
  self.send_response(200); self.end_headers(); self.wfile.write(("hsm-pilot-fixture-ok:"+role).encode())
 def log_message(self, *args): pass
class V4(http.server.ThreadingHTTPServer):
 def get_request(self):
  result=super().get_request(); print(json.dumps({"event":"accept","role":role}),flush=True); return result
class V6(V4):
 address_family=socket.AF_INET6
 def server_bind(self):
  self.socket.setsockopt(socket.IPPROTO_IPV6,socket.IPV6_V6ONLY,1); super().server_bind()
threading.Thread(target=V4(("0.0.0.0",443),Handler).serve_forever,daemon=True).start()
V6(("::",443),Handler).serve_forever()
'''


def run(argv, data=None, timeout=20):
    result = subprocess.run(argv, input=data, text=True, capture_output=True, timeout=timeout, check=False)
    if result.returncode:
        # Do not export command args, stdin, raw daemon output, or credentials.
        raise RuntimeError(f"{Path(argv[0]).name} command failed (exit {result.returncode})")
    return result.stdout.strip()


def judge(results):
    """A refusal counts only after the same destination succeeded without the guard."""
    expected = {"direct_ipv4_control": "connected", "host_control": "connected",
                "direct_ipv6_control": "connected", "proxy_control": "tunnel_verified",
                "direct_ipv4_guarded": "network_denied", "host_guarded": "network_denied",
                "direct_ipv6_guarded": "network_denied", "proxy_guarded": "tunnel_verified"}
    failures = [name for name, outcome in expected.items() if results.get(name, {}).get("outcome") != outcome]
    for name in ("bad_credential", "unapproved_host", "private_target", "literal_ip", "wrong_port"):
        result = results.get(name, {})
        expected_status = 407 if name == "bad_credential" else 403
        if result != {"outcome": "proxy_refused", "status": expected_status}:
            failures.append(name)
    # DNS denial also requires a successful unguarded query on this actual host.
    if results.get("dns_control", {}).get("outcome") != "resolved":
        failures.append("dns_control")
    if results.get("dns_guarded", {}).get("outcome") != "dns_failed":
        failures.append("dns_guarded")
    return failures


def require_disposable_host(manifest):
    if platform.system() != "Linux" or platform.machine() != "x86_64" or os.geteuid() != 0:
        raise RuntimeError("requires a native x86_64 Linux disposable host and root")
    release = Path("/etc/os-release").read_text()
    if not re.search(r'^ID=ubuntu$', release, re.M) or 'VERSION_ID="24.04"' not in release:
        raise RuntimeError("requires Ubuntu 24.04")
    for executable in ("docker", "iptables", "ip6tables", "squid", "ip", "nft"):
        if not shutil.which(executable):
            raise RuntimeError(f"missing required executable: {executable}")
    if manifest.get("schema") != "hsm.linux_workspace_pilot.manifest.v1":
        raise RuntimeError("unsupported manifest schema")
    actual_versions = {"docker": run(DOCKER + ["version", "--format", "{{.Server.Version}}"]),
                       "squid": run(["squid", "-v"]).splitlines()[0]}
    if any(not manifest["versions"].get(name) or manifest["versions"][name] != value
           for name, value in actual_versions.items()):
        raise RuntimeError("Docker and Squid versions must match the pinned manifest")
    if run(DOCKER + ["ps", "-aq"]):
        raise RuntimeError("refusing a daemon with existing containers, including stopped containers")
    networks = run(DOCKER + ["network", "ls", "--format", "{{.Name}}"])
    if set(networks.splitlines()) - {"bridge", "host", "none"}:
        raise RuntimeError("refusing a daemon with non-default networks")
    chain = run(["iptables", "-S", "DOCKER-USER"])
    if any(line not in {"-N DOCKER-USER", "-A DOCKER-USER -j RETURN"} for line in chain.splitlines()):
        raise RuntimeError("refusing existing DOCKER-USER policy")
    if "docker-bridges" in run(["nft", "list", "tables"]):
        raise RuntimeError("Docker native nftables backend is outside this lab")
    image = manifest["probe_image"]
    if not re.search(r"@sha256:[0-9a-f]{64}$", image["reference"] or "") or not DIGEST.fullmatch(image["id"] or ""):
        raise RuntimeError("manifest needs a pinned preloaded Python probe image and exact image ID")
    actual = run(DOCKER + ["image", "inspect", "--format", "{{.Id}}", image["reference"]])
    if actual != image["id"]:
        raise RuntimeError("preloaded probe image does not match the manifest")


def daemon_start():
    # Kernel process start ticks change even if Docker reuses a PID after restart.
    pid = int(Path("/var/run/docker.pid").read_text().strip())
    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return {"boot_id": Path("/proc/sys/kernel/random/boot_id").read_text().strip(),
            "pid": pid, "start_ticks": fields[19]}


def squid_config(directory, hosts, helper):
    # Hostname allowlist first: names that will be refused are never resolved.
    # Allowlisted names resolving to private addresses still hit private_dst.
    return f"""http_port 172.30.241.1:3128
http_port 172.30.241.1:3129
visible_hostname hsm-pilot-fixture
cache_effective_user nobody
pid_filename {directory}/squid.pid
cache_log {directory}/cache.log
access_log none
cache_store_log none
hosts_file {hosts}
dns_nameservers 172.30.241.1
positive_dns_ttl 2 seconds
negative_dns_ttl 1 seconds
auth_param basic program /usr/bin/python3 {helper}
auth_param basic children 1
acl authenticated proxy_auth REQUIRED
acl connect method CONNECT
acl tls_port port 443
acl allowed dstdomain -n allowed.example.test private.example.test mixed-public-first.example.test mixed-private-first.example.test mixed-family.example.test rebind-race.example.test rebind-expiry.example.test
acl private_dst dst 127.0.0.0/8 10.0.0.0/8 172.16.0.0/12 192.168.0.0/16 169.254.0.0/16 ::1/128 fc00::/7 fe80::/10
http_access deny !connect
http_access deny !tls_port
http_access deny !allowed
http_access deny private_dst
http_access allow authenticated
http_access deny all
cache deny all
"""


class Lab:
    def __init__(self, manifest, directory):
        self.image = manifest["probe_image"]["reference"]
        self.directory = directory
        self.suffix = secrets.token_hex(4)
        self.bridge = "hp" + self.suffix
        self.net = "hsm-pilot-" + self.suffix
        self.upstream = self.net + "-upstream"
        self.client = self.net + "-client"
        self.fixture = self.net + "-fixture"
        self.private_net = self.net + "-private"
        self.private_fixture = self.net + "-private-fixture"
        self.credential = "pilot:" + secrets.token_hex(32)
        self.proxy = None
        self.dns = None
        self.dns_evidence = {}
        self.cleanup_actions = []
        self.results = {}

    def own(self, create, cleanup):
        result = run(create)
        self.cleanup_actions.append(cleanup)
        return result

    def probe(self, name, request):
        raw = run(DOCKER + ["exec", "-i", self.client, "python3", "-c", PROBE], json.dumps(request))
        self.results[name] = json.loads(raw)

    def connect(self, name, target="allowed.example.test:443", credential=None):
        self.probe(name, {"kind": "connect", "host": "172.30.241.1", "port": 3128,
                          "target": target, "credential": credential or self.credential})

    def setup(self):
        # Fixed lab subnets must be unused. Docker rejects route/pool collisions.
        self.own(DOCKER + ["network", "create", "--ipv6", "--subnet", "198.18.241.0/24",
                           "--subnet", "fd41:241::/64", self.upstream],
                 DOCKER + ["network", "rm", self.upstream])
        self.own(DOCKER + ["network", "create", "--ipv6", "--subnet", "172.30.241.0/24",
                           "--subnet", "fd42:241::/64", "-o", "com.docker.network.bridge.name=" + self.bridge, self.net],
                 DOCKER + ["network", "rm", self.net])
        self.own(DOCKER + ["run", "-d", "--pull=never", "--name", self.fixture,
                           "--network", self.upstream, "--ip", "198.18.241.2", "--ip6", "fd41:241::2",
                           "--cap-drop=ALL", "--security-opt=no-new-privileges", "--read-only",
                           "--entrypoint", "python3", self.image, "-u", "-c", FIXTURE, "public"],
                 DOCKER + ["rm", "-f", self.fixture])
        self.own(DOCKER + ["network", "create", "--ipv6", "--subnet", "10.241.0.0/24",
                           "--subnet", "fd43:241::/64", self.private_net],
                 DOCKER + ["network", "rm", self.private_net])
        self.own(DOCKER + ["run", "-d", "--pull=never", "--name", self.private_fixture,
                           "--network", self.private_net, "--ip", "10.241.0.2", "--ip6", "fd43:241::2",
                           "--cap-drop=ALL", "--security-opt=no-new-privileges", "--read-only",
                           "--entrypoint", "python3", self.image, "-u", "-c", FIXTURE, "private"],
                 DOCKER + ["rm", "-f", self.private_fixture])
        self.dns = Fixture("172.30.241.1", 53)
        self.dns.__enter__()
        self.own(DOCKER + ["run", "-d", "--pull=never", "--name", self.client,
                           "--network", self.net, "--dns", "172.30.241.1", "--user", "65534:65534", "--cap-drop=ALL",
                           "--security-opt=no-new-privileges", "--read-only", "--entrypoint", "python3",
                           self.image, "-c", "import time; time.sleep(600)"],
                 DOCKER + ["rm", "-f", self.client])
        # Controls use exactly the same routes/interfaces as guarded probes.
        # Bypass Docker's cross-bridge isolation only for this fixed fixture client
        # bridge, then put our deny rule ahead of this owned control rule.
        for binary, chain in (("iptables", "DOCKER-USER"), ("ip6tables", "FORWARD")):
            control = ["-i", self.bridge, "-j", "ACCEPT"]
            self.own([binary, "-I", chain, "1"] + control, [binary, "-D", chain] + control)
        self.start_proxy()

    def start_proxy(self):
        account = pwd.getpwnam("nobody")
        os.chmod(self.directory, 0o755)
        secret = self.directory / "auth-secret"
        secret.write_text(self.credential)
        os.chown(secret, account.pw_uid, account.pw_gid)
        os.chmod(secret, 0o600)
        helper = self.directory / "auth.py"
        helper.write_text("import sys, urllib.parse\nfrom pathlib import Path\n"
                          f"expected=Path({str(secret)!r}).read_text()\n"
                          "for line in sys.stdin:\n"
                          " parts=[urllib.parse.unquote(x) for x in line.strip().split()]\n"
                          " print('OK' if ':'.join(parts)==expected else 'ERR',flush=True)\n")
        hosts = self.directory / "hosts"
        hosts.write_text("")
        config = self.directory / "squid.conf"
        config.write_text(squid_config(self.directory, hosts, helper))
        # Squid's unprivileged child needs to write only its dedicated log/pid dir.
        os.chown(self.directory, account.pw_uid, account.pw_gid)
        run(["squid", "-k", "parse", "-f", str(config)])
        self.proxy = subprocess.Popen(["squid", "-N", "-f", str(config)],
                                      stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                      start_new_session=True)
        for _ in range(50):
            self.connect("proxy_control")
            if self.results["proxy_control"].get("outcome") == "tunnel_verified":
                return
            if self.proxy.poll() is not None:
                break
            time.sleep(0.1)
        raise RuntimeError("proxy/fixture did not start successfully; no denial proof is possible")

    def guard(self):
        # Add only interface-scoped rules; never flush/restore a host table.
        for binary, chain in (("iptables", "INPUT"), ("iptables", "DOCKER-USER"),
                              ("ip6tables", "INPUT"), ("ip6tables", "FORWARD")):
            rule = ["-i", self.bridge, "-j", "DROP"]
            self.own([binary, "-I", chain, "1"] + rule, [binary, "-D", chain] + rule)
        allow = ["-i", self.bridge, "-d", "172.30.241.1", "-p", "tcp", "--dport", "3128", "-j", "ACCEPT"]
        self.own(["iptables", "-I", "INPUT", "1"] + allow, ["iptables", "-D", "INPUT"] + allow)

    def execute(self):
        self.setup()
        requests = {"direct_ipv4": {"kind": "tcp", "host": "198.18.241.2", "port": 443},
                    "direct_ipv6": {"kind": "tcp", "host": "fd41:241::2", "port": 443},
                    "host": {"kind": "tcp", "host": "172.30.241.1", "port": 3129},
                    "dns": {"kind": "dns", "host": "dns-control-before.example.test"}}
        for name, request in requests.items():
            self.probe(name + "_control", request)
        self.probe("private_fixture_control", {"kind": "http", "host": "10.241.0.2", "port": 443})
        self.probe("private_fixture_ipv6_control", {"kind": "http", "host": "fd43:241::2", "port": 443})
        self.dns_evidence["private_accepts_before"] = self.private_accepts()
        self.guard()
        requests["dns"]["host"] = "dns-control-after.example.test"
        for name, request in requests.items():
            self.probe(name + "_guarded", request)
        self.connect("proxy_guarded")
        self.connect("bad_credential", credential="pilot:invalid")
        self.connect("unapproved_host", "denied.example.test:443")
        self.connect("private_target", "private.example.test:443")
        self.connect("literal_ip", "198.18.241.2:443")
        self.connect("wrong_port", "allowed.example.test:444")
        self.execute_dns_cases()
        return judge(self.results) + judge_dns(self.results, self.dns_evidence)

    def private_accepts(self):
        records = [json.loads(line) for line in run(DOCKER + ["logs", self.private_fixture]).splitlines()]
        return sum(row.get("event") == "accept" and row.get("role") == "private" for row in records)

    def execute_dns_cases(self):
        for name in ("mixed-public-first", "mixed-private-first", "mixed-family"):
            self.connect("dns_" + name, name + ".example.test:443")
        self.connect("dns_rebind_race", "rebind-race.example.test:443")
        self.connect("dns_rebind_initial", "rebind-expiry.example.test:443")
        self.dns.script.expire_to_private()
        # Query TTL is one second; Squid's lab cache bounds are one/two seconds.
        # Retry only cached-public/refused results; any private connection fails.
        self.dns_evidence["expiry_attempts"] = []
        for _ in range(8):
            time.sleep(0.5)
            self.connect("dns_rebind-expiry", "rebind-expiry.example.test:443")
            self.dns_evidence["expiry_attempts"].append(self.results["dns_rebind-expiry"])
            if any(event["name"] == "rebind-expiry.example.test" and event["answers"] == ["10.241.0.2"]
                   for event in self.dns.script.snapshot()):
                break
        self.dns_evidence["queries"] = self.dns.script.snapshot()
        self.dns_evidence["private_accepts_after"] = self.private_accepts()

    def cleanup(self):
        errors = []
        if self.proxy:
            # Squid/auth helpers belong to this dedicated process group, never
            # the operator's foreground group or an existing Squid service.
            with contextlib.suppress(ProcessLookupError):
                os.killpg(self.proxy.pid, signal.SIGTERM)
            try:
                self.proxy.wait(timeout=5)
            except subprocess.TimeoutExpired:
                with contextlib.suppress(ProcessLookupError):
                    os.killpg(self.proxy.pid, signal.SIGKILL)
                self.proxy.wait()
            finally:
                with contextlib.suppress(ProcessLookupError):
                    os.killpg(self.proxy.pid, signal.SIGKILL)
        if self.dns:
            self.dns.__exit__(None, None, None)
        for action in reversed(self.cleanup_actions):
            try:
                run(action)
            except (OSError, RuntimeError, subprocess.TimeoutExpired):
                errors.append("owned_resource_cleanup_failed")
        return errors


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest", type=Path, default=DEFAULT_MANIFEST)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--disposable-host", action="store_true", required=True,
                        help="Assert this VM is dedicated to the pilot; existing Docker workloads still refuse")
    parser.add_argument("--after-restart", type=Path, help="Prior passed report; Docker restart must be performed separately")
    args = parser.parse_args()
    if args.out.exists() or args.out.is_symlink():
        parser.exit(1, "refusing to overwrite evidence\n")
    report = {"schema": "hsm.linux_workspace_pilot.network_lab.v1", "status": "blocked",
              "package_0_gate": "pending", "recorded_at": datetime.now(timezone.utc).isoformat(),
              "limitations": ["synthetic CONNECT fixture, not TLS/content inspection",
                              "native task/staged-shell baseline is a separate required proof"]}
    try:
        manifest = json.loads(args.manifest.read_text())
        report["manifest_sha256"] = digest_file(args.manifest)
        report["harness_sources"] = {name: digest_file(HERE / name) for name in
                                     ("network_proof.py", "network_probe.py", "dns_fixture.py", "dns_proof.py")}
        require_disposable_host(manifest)
        report["daemon_start"] = daemon_start()
        if args.after_restart:
            previous = json.loads(args.after_restart.read_text())
            if previous.get("status") != "lab_passed" or previous.get("manifest_sha256") != report["manifest_sha256"]:
                raise RuntimeError("prior report must pass with the same manifest")
            if previous.get("harness_sources") != report["harness_sources"]:
                raise RuntimeError("prior report must use the same network/DNS harness sources")
            if previous.get("daemon_start") == report["daemon_start"]:
                raise RuntimeError("Docker has not restarted since the prior proof")
            report["previous_report_sha256"] = digest_file(args.after_restart)
        with tempfile.TemporaryDirectory(prefix="hsm-pilot-lab-") as temporary:
            lab = Lab(manifest, Path(temporary))
            try:
                failures = lab.execute()
                report["failures"] = failures
                report["status"] = "lab_passed" if not failures else "failed"
            finally:
                report["results"] = lab.results
                report["dns_evidence"] = lab.dns_evidence
                report["cleanup_errors"] = lab.cleanup()
                if report["cleanup_errors"]:
                    report["status"] = "failed"
    except (OSError, ValueError, KeyError, RuntimeError, subprocess.TimeoutExpired) as error:
        report["status"] = "blocked"
        # All caught messages originate locally except OSError (never exported).
        report["reason"] = str(error) if isinstance(error, RuntimeError) else type(error).__name__
    save_report(args.out, report)
    print(json.dumps({"status": report["status"], "package_0_gate": "pending", "report": str(args.out)}))
    return 0 if report["status"] == "lab_passed" else 2


if __name__ == "__main__":
    raise SystemExit(main())
