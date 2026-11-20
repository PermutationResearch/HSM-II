import importlib.util
import io
import json
import os
import socket
import sqlite3
import stat
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest import mock
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MODULE_PATH = ROOT / "scripts" / "ai_history_vault.py"


def load_module():
    spec = importlib.util.spec_from_file_location("ai_history_vault", MODULE_PATH)
    if spec is None or spec.loader is None:
        raise ImportError(f"cannot load vault module from {MODULE_PATH}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def session_lines(*stamps):
    return "".join(json.dumps({"type": "user", "timestamp": stamp, "message": "hi"}) + "\n" for stamp in stamps)


class AiHistoryVaultTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.module = load_module()

    def setUp(self):
        self.scratch = tempfile.TemporaryDirectory()
        self.base = Path(self.scratch.name)
        self.vault = self.base / "vault"
        self.assertEqual(self.run_cli("init"), 0)

    def tearDown(self):
        self.scratch.cleanup()

    def run_cli(self, *args):
        with redirect_stdout(io.StringIO()), redirect_stderr(io.StringIO()):
            return self.module.main(["--vault", str(self.vault), "--limit-mbps", "0", *args])

    def catalog(self):
        return json.loads((self.vault / "CATALOG.json").read_text())["files"]

    def write(self, path, text):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
        return path

    def test_ingests_folder_and_tar_sessions_with_digests_and_event_span(self):
        folder = self.base / "projects"
        self.write(folder / "-proj/a.jsonl", session_lines("2026-07-01T10:00:00Z", "2026-07-02T11:00:00Z"))
        tar_path = self.base / "older.tar"
        self.write(self.base / "staging/-proj/b.jsonl", session_lines("2026-06-01T09:00:00Z"))
        with tarfile.open(tar_path, "w") as archive:
            archive.add(self.base / "staging/-proj/b.jsonl", arcname="-proj/b.jsonl")

        self.assertEqual(self.run_cli("ingest", "--kind", "claude-code", "--source", str(folder), "--label", "live"), 0)
        self.assertEqual(self.run_cli("ingest", "--kind", "claude-code", "--source", str(tar_path), "--label", "tar"), 0)

        files = self.catalog()
        stored = self.vault / "raw/claude-code/projects/-proj/a.jsonl"
        self.assertEqual(stored.read_text(), (folder / "-proj/a.jsonl").read_text())
        self.assertEqual(stat.S_IMODE(stored.stat().st_mode), 0o600)
        entry = files["raw/claude-code/projects/-proj/a.jsonl"]
        self.assertEqual((entry["first_event"], entry["last_event"]), ("2026-07-01T10:00:00Z", "2026-07-02T11:00:00Z"))
        self.assertEqual(files["raw/claude-code/projects/-proj/b.jsonl"]["sources"], ["tar"])

    def test_reingest_is_a_no_op_and_a_longer_transcript_replaces_the_shorter(self):
        folder = self.base / "projects"
        session = self.write(folder / "-proj/a.jsonl", session_lines("2026-07-01T10:00:00Z"))
        self.run_cli("ingest", "--kind", "claude-code", "--source", str(folder), "--label", "live")
        first_digest = self.catalog()["raw/claude-code/projects/-proj/a.jsonl"]["sha256"]

        self.run_cli("ingest", "--kind", "claude-code", "--source", str(folder), "--label", "live")
        self.assertEqual(self.catalog()["raw/claude-code/projects/-proj/a.jsonl"]["sha256"], first_digest)

        with session.open("a", encoding="utf-8") as handle:
            handle.write(session_lines("2026-07-03T08:00:00Z"))
        self.run_cli("ingest", "--kind", "claude-code", "--source", str(folder), "--label", "live")
        stored = self.vault / "raw/claude-code/projects/-proj/a.jsonl"
        self.assertEqual(stored.read_text(), session.read_text())
        self.assertEqual(sorted(p.name for p in stored.parent.iterdir()), ["a.jsonl"], "growth replaces, no variant")

    def test_an_older_shorter_copy_arriving_later_is_already_contained(self):
        newer, older = self.base / "newer", self.base / "older"
        self.write(newer / "-proj/a.jsonl", session_lines("2026-07-01T10:00:00Z", "2026-07-05T10:00:00Z"))
        self.write(older / "-proj/a.jsonl", session_lines("2026-07-01T10:00:00Z"))
        self.run_cli("ingest", "--kind", "claude-code", "--source", str(newer), "--label", "newer")
        self.run_cli("ingest", "--kind", "claude-code", "--source", str(older), "--label", "older")

        folder = self.vault / "raw/claude-code/projects/-proj"
        self.assertEqual(sorted(p.name for p in folder.iterdir()), ["a.jsonl"], "a prefix is not a variant")
        self.assertEqual((folder / "a.jsonl").read_text(), (newer / "-proj/a.jsonl").read_text())
        self.assertEqual(self.catalog()["raw/claude-code/projects/-proj/a.jsonl"]["sources"], ["newer", "older"])

    def test_a_different_copy_is_kept_beside_the_original(self):
        one, two = self.base / "one", self.base / "two"
        self.write(one / "-proj/a.jsonl", session_lines("2026-07-01T10:00:00Z"))
        self.write(two / "-proj/a.jsonl", session_lines("2026-07-09T10:00:00Z"))
        self.run_cli("ingest", "--kind", "claude-code", "--source", str(one), "--label", "one")
        self.run_cli("ingest", "--kind", "claude-code", "--source", str(two), "--label", "two")

        folder = self.vault / "raw/claude-code/projects/-proj"
        names = sorted(p.name for p in folder.iterdir())
        self.assertEqual(len(names), 2, names)
        self.assertEqual((folder / "a.jsonl").read_text(), (one / "-proj/a.jsonl").read_text())
        variant = next(name for name in names if name != "a.jsonl")
        self.assertEqual((folder / variant).read_text(), (two / "-proj/a.jsonl").read_text())

    def test_codex_rollouts_are_filed_by_their_own_date(self):
        name = "rollout-2026-09-18T07-34-38-01a0b44c-0df2-7543-83b4-a07ab10da2b1.jsonl"
        source = self.base / "anywhere"
        self.write(source / "nested/deeper" / name, session_lines("2026-09-18T07:34:38Z"))
        self.write(source / "notes.txt", "not a rollout")
        self.run_cli("ingest", "--kind", "codex", "--source", str(source), "--label", "tar")

        self.assertTrue((self.vault / "raw/codex/sessions/2026/09/18" / name).is_file())
        self.assertEqual(
            [path for path in self.catalog() if path.startswith("raw/codex")],
            [f"raw/codex/sessions/2026/09/18/{name}"],
        )

    def test_compressed_codex_rollouts_are_kept_byte_for_byte(self):
        name = "rollout-2026-10-06T08-00-00-01a0b44c-0df2-7543-83b4-a07ab10da2b2.jsonl.zst"
        source = self.base / "sessions"
        compressed = source / "2026/10/06" / name
        compressed.parent.mkdir(parents=True)
        compressed.write_bytes(b"\x28\xb5\x2f\xfd opaque compressed bytes")
        self.run_cli("ingest", "--kind", "codex", "--source", str(source), "--label", "live")

        stored = self.vault / "raw/codex/sessions/2026/10/06" / name
        self.assertEqual(stored.read_bytes(), compressed.read_bytes())

    def test_appledouble_files_and_symlinks_are_not_ingested(self):
        folder = self.base / "projects"
        real = self.write(folder / "-proj/a.jsonl", session_lines("2026-07-01T10:00:00Z"))
        self.write(folder / "-proj/._a.jsonl", "resource fork")
        os.symlink(real, folder / "-proj/link.jsonl")
        self.run_cli("ingest", "--kind", "claude-code", "--source", str(folder), "--label", "live")

        self.assertEqual(list(self.catalog()), ["raw/claude-code/projects/-proj/a.jsonl"])

    def test_commands_refuse_when_the_vault_is_not_mounted(self):
        self.vault = self.base / "not-mounted"
        self.assertEqual(self.run_cli("capture"), 2)
        self.assertFalse(self.vault.exists(), "a missing vault is never created by a capture")

    def test_verify_reports_a_changed_file(self):
        folder = self.base / "projects"
        self.write(folder / "-proj/a.jsonl", session_lines("2026-07-01T10:00:00Z"))
        self.run_cli("ingest", "--kind", "claude-code", "--source", str(folder), "--label", "live")
        self.assertEqual(self.run_cli("verify"), 0)

        (self.vault / "raw/claude-code/projects/-proj/a.jsonl").write_text("tampered")
        self.assertEqual(self.run_cli("verify"), 1)

    def test_adopt_catalogs_files_written_inside_the_vault(self):
        produced = self.write(self.vault / "derived/adapter-v4/run/corpus.jsonl", session_lines("2026-10-17T01:00:00Z"))
        self.assertEqual(self.run_cli("adopt", "--path", "derived/adapter-v4/run", "--label", "normalizer"), 0)

        entry = self.catalog()["derived/adapter-v4/run/corpus.jsonl"]
        self.assertEqual(entry["size"], produced.stat().st_size)
        self.assertEqual(entry["sources"], ["normalizer"])
        self.assertEqual(self.run_cli("verify"), 0)
        produced.write_text("changed after adoption")
        self.assertEqual(self.run_cli("verify"), 1, "adopted files are covered by verify")

    def test_snapshot_copies_a_database_once_until_it_changes(self):
        database = self.base / "thread_history_1.sqlite"
        connection = sqlite3.connect(database)
        connection.execute("pragma journal_mode=wal")
        connection.execute("create table turns (id integer primary key, body text)")
        connection.executemany("insert into turns (body) values (?)", [("a",), ("b",)])
        connection.commit()

        self.assertEqual(self.run_cli("snapshot", "--database", str(database), "--label", "live", "--only-if-changed"), 0)
        self.assertEqual(self.run_cli("snapshot", "--database", str(database), "--label", "live", "--only-if-changed"), 0)
        copies = [path for path in self.catalog() if path.startswith("db-snapshots/thread_history_1/")]
        self.assertEqual(len(copies), 1, "an unchanged database is not copied twice")
        copy = sqlite3.connect(self.vault / copies[0])
        self.assertEqual(copy.execute("select count(*) from turns").fetchone()[0], 2)
        copy.close()  # an unclosed handle is reported on stderr during a later test, in the middle of its output
        connection.close()



FAKE_HDIUTIL = """#!/bin/sh
# `info` is a read-only question, so only attach and detach are logged as calls.
case "$1" in
  info)
    echo '<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>images</key><array>'
    if [ -n "$FAKE_STUCK_ATTACH" ] && [ ! -e "$FAKE_HDIUTIL_LOG.unstuck" ]; then
      echo "<dict><key>image-path</key><string>$FAKE_IMAGE</string><key>system-entities</key><array>"
      echo '<dict><key>content-hint</key><string>Apple_APFS</string><key>dev-entry</key><string>/dev/disk10</string></dict>'
      echo '<dict><key>content-hint</key><string>GUID_partition_scheme</string><key>dev-entry</key><string>/dev/disk7</string></dict>'
      echo '</array></dict>'
    fi
    echo '</array></dict></plist>'
    exit 0
    ;;
esac
echo "$*" >> "$FAKE_HDIUTIL_LOG"
if [ "$1" = image ]; then shift; fi  # `diskutil image attach` is answered like `hdiutil attach`
case "$1" in
  attach)
    if [ -n "$FAKE_ATTACH_SLOW" ]; then sleep 2; fi
    case " $* " in *" --stdinpass "*)
      cat > "$FAKE_HDIUTIL_LOG.stdin"  # every byte given is the passphrase, as with the real tool
      if [ ! -s "$FAKE_HDIUTIL_LOG.stdin" ]; then echo "hdiutil: attach failed - Authentication error" >&2; exit 1; fi;;
    esac
    if [ -n "$FAKE_STUCK_ATTACH" ] && [ ! -e "$FAKE_HDIUTIL_LOG.unstuck" ]; then
      echo "hdiutil: attach failed - no mountable file systems" >&2; exit 1
    fi
    if [ -n "$FAKE_ATTACH_FAIL" ]; then echo "hdiutil: attach failed - Authentication error" >&2; exit 1; fi
    if [ -z "$FAKE_ATTACH_EMPTY" ]; then mkdir -p "$(dirname "$FAKE_MOUNT")" && mv "$FAKE_STORE" "$FAKE_MOUNT"; fi
    printf '/dev/disk9s1\t41504653-0000-11AA-AA11-0030654\t%s\n' "$FAKE_MOUNT"
    if [ -n "$FAKE_ATTACH_LINGERS" ]; then sleep 2; fi  # mounted, but the command does not return yet
    ;;
  detach)
    if [ "$2" = "/dev/disk7" ]; then
      if [ -n "$FAKE_DETACH_BUSY" ]; then echo "hdiutil: couldn't eject \\"disk7\\" - Resource busy" >&2; exit 16; fi
      : > "$FAKE_HDIUTIL_LOG.unstuck"; echo '"disk7" ejected.'; exit 0
    fi
    if [ -d "$FAKE_MOUNT" ]; then mv "$FAKE_MOUNT" "$FAKE_STORE"; fi
    echo '"disk9" ejected.'
    ;;
esac
"""

FAKE_SECURITY = """#!/bin/sh
# Stands in for /usr/bin/security. `find-generic-password -s NAME` says whether the entry exists; with -w it
# prints the entry's secret followed by a newline, as the real tool does.
echo "$*" >> "$FAKE_SECURITY_LOG"
if [ -n "$FAKE_NO_ENTRY" ]; then echo "security: The specified item could not be found in the keychain." >&2; exit 44; fi
case " $* " in
  *" -w "*)
    if [ -n "$FAKE_READ_DENIED" ]; then echo "security: User interaction is not allowed." >&2; exit 36; fi
    printf '%s\\n' "$FAKE_PASSPHRASE"
    ;;
esac
"""
ENTRY = "test.ai-history-vault"
PASSPHRASE = "correct horse " + "battery staple"  # a made-up value, with a space so truncation would show


class VaultImageFixture(unittest.TestCase):
    """A vault store, its disk image, a fake hdiutil that mounts the store when it attaches the image, and a
    fake security tool that holds one keychain entry."""

    @classmethod
    def setUpClass(cls):
        cls.module = load_module()

    def setUp(self):
        self.scratch = tempfile.TemporaryDirectory()
        self.addCleanup(self.scratch.cleanup)
        base = Path(self.scratch.name)
        self.store, self.mount = base / "store", base / "Volumes" / "AI History Vault"
        self.image = base / "AI-History-Vault.sparsebundle"
        self.image.mkdir()
        with redirect_stdout(io.StringIO()):
            self.assertEqual(self.module.main(["--vault", str(self.store), "init"]), 0)
        self.projects = base / "projects"
        (self.projects / "p").mkdir(parents=True)
        (self.projects / "p" / "s.jsonl").write_text(session_lines("2026-10-20T01:00:00Z"), encoding="utf-8")
        self.hdiutil, self.log = base / "hdiutil", base / "hdiutil.log"
        self.hdiutil.write_text(FAKE_HDIUTIL, encoding="utf-8")
        self.hdiutil.chmod(0o755)
        self.security, self.security_log = base / "security", base / "security.log"
        self.security.write_text(FAKE_SECURITY, encoding="utf-8")
        self.security.chmod(0o755)
        self.keychain_entry = ("--passphrase-item", ENTRY, "--security", str(self.security), "--diskutil", str(self.hdiutil))
        self.env = {"FAKE_HDIUTIL_LOG": str(self.log), "FAKE_STORE": str(self.store), "FAKE_MOUNT": str(self.mount),
                    "FAKE_IMAGE": str(self.image), "FAKE_SECURITY_LOG": str(self.security_log),
                    "FAKE_PASSPHRASE": PASSPHRASE}

    def calls(self):
        return self.log.read_text().splitlines() if self.log.exists() else []

    def security_calls(self):
        return self.security_log.read_text().splitlines() if self.security_log.exists() else []


class VaultImageTests(VaultImageFixture):
    """capture --image: attach an unmounted vault from its disk image, then detach what was attached."""

    def capture(self, *extra, env=None, image=None):
        out, err = io.StringIO(), io.StringIO()
        args = ["--vault", str(self.mount), "--limit-mbps", "0", "capture", "--image", str(image or self.image),
                "--hdiutil", str(self.hdiutil), "--claude-projects", str(self.projects),
                "--codex-home", str(self.projects / "no-codex"), *extra]
        with mock.patch.dict(os.environ, {**self.env, **(env or {})}), redirect_stdout(out), redirect_stderr(err):
            status = self.module.main(args)
        return status, out.getvalue(), err.getvalue()

    def test_an_unmounted_vault_is_attached_captured_and_detached(self):
        status, out, _ = self.capture()
        self.assertEqual(status, 0)
        self.assertEqual(self.calls(), [f"attach -nobrowse {self.image}", f"detach {self.mount}"])
        self.assertFalse(self.mount.exists(), "what the capture attached is detached again")
        catalog = json.loads((self.store / "CATALOG.json").read_text())["files"]
        self.assertTrue(any(path.endswith("s.jsonl") for path in catalog), "the session was captured into the vault")
        self.assertTrue(json.loads(out)["attached"])

    def test_a_vault_that_is_already_mounted_stays_mounted(self):
        self.mount.parent.mkdir(parents=True)
        self.store.rename(self.mount)
        status, out, _ = self.capture()
        self.assertEqual(status, 0)
        self.assertEqual(self.calls(), [], "hdiutil is not called for a vault you mounted")
        self.assertTrue((self.mount / ".ai-history-vault").is_file())
        self.assertFalse(json.loads(out)["attached"])

    def test_a_missing_image_fails_clearly(self):
        status, _, err = self.capture(image=self.image.parent / "unplugged.sparsebundle")
        self.assertEqual(status, 2)
        self.assertIn("not found", json.loads(err)["error"])
        self.assertEqual(self.calls(), [])

    def test_a_failed_attach_fails_clearly(self):
        status, _, err = self.capture(env={"FAKE_ATTACH_FAIL": "1"})
        self.assertEqual(status, 2)
        self.assertIn("could not attach", json.loads(err)["error"])
        self.assertIn("Authentication error", json.loads(err)["error"])

    def test_an_attach_without_a_vault_is_detached_and_fails(self):
        status, _, err = self.capture("--mount-timeout", "1", env={"FAKE_ATTACH_EMPTY": "1"})
        self.assertEqual(status, 2)
        self.assertIn("no vault appeared", json.loads(err)["error"])
        self.assertEqual(self.calls()[-1], f"detach {self.mount}", "an image that held no vault is not left attached")

    def test_a_keychain_entry_unlocks_the_image_and_its_secret_reaches_only_hdiutil(self):
        status, out, err = self.capture(*self.keychain_entry)
        self.assertEqual(status, 0, err)
        self.assertEqual(self.calls(), [f"image attach --stdinpass --nobrowse {self.image}", f"detach {self.mount}"])
        self.assertEqual(Path(f"{self.log}.stdin").read_bytes(), PASSPHRASE.encode(),
                         "the newline `security -w` adds is not part of the passphrase and must be gone")
        self.assertEqual(self.security_calls(), [f"find-generic-password -s {ENTRY}", f"find-generic-password -w -s {ENTRY}"])
        for text in (out, err, self.log.read_text()):
            self.assertNotIn(PASSPHRASE, text, "the passphrase appeared in output or in an argument")
        self.assertTrue(json.loads(out)["attached"])

    def test_a_missing_keychain_entry_fails_before_attaching_and_says_how_to_create_it(self):
        status, _, err = self.capture(*self.keychain_entry, env={"FAKE_NO_ENTRY": "1"})
        self.assertEqual(status, 2)
        self.assertEqual(self.calls(), [], "nothing is attached without a passphrase to give")
        self.assertEqual(self.security_calls(), [f"find-generic-password -s {ENTRY}"],
                         "the secret is not asked for when the entry is missing")
        error = json.loads(err)["error"]
        self.assertIn(f"no keychain entry named {ENTRY}", error)
        self.assertIn(f"security add-generic-password -U -s {ENTRY}", error)

    def test_a_keychain_entry_that_cannot_be_read_fails_naming_the_entry(self):
        status, _, err = self.capture(*self.keychain_entry, env={"FAKE_READ_DENIED": "1"})
        self.assertEqual(status, 2)
        self.assertIn(f"could not read keychain entry {ENTRY}", json.loads(err)["error"])
        self.assertFalse(self.mount.exists(), "nothing is mounted without the passphrase")

    def test_a_wrong_passphrase_in_the_keychain_entry_fails_as_a_failed_attach(self):
        status, _, err = self.capture(*self.keychain_entry, env={"FAKE_ATTACH_FAIL": "1"})
        self.assertEqual(status, 2)
        self.assertIn("Authentication error", json.loads(err)["error"])
        self.assertNotIn(PASSPHRASE, err, "the rejected passphrase is not echoed")

    def test_an_attach_that_outlasts_the_timeout_after_the_passphrase_is_not_blamed_on_the_keychain(self):
        status, _, err = self.capture(*self.keychain_entry, "--mount-timeout", "1", env={"FAKE_ATTACH_SLOW": "1"})
        self.assertEqual(status, 2)
        error = json.loads(err)["error"]
        self.assertIn("did not mount the vault within 1.0s after the passphrase was handed over", error)
        self.assertNotIn("keychain prompt", error, "the keychain entry was read; the attach itself was slow")

    def test_an_attach_command_that_lingers_after_mounting_is_ended_and_the_capture_goes_on(self):
        with mock.patch.object(self.module, "ATTACH_GRACE", 0.2):
            status, out, err = self.capture(*self.keychain_entry, env={"FAKE_ATTACH_LINGERS": "1"})
        self.assertEqual(status, 0, "a mounted vault is captured even when the attach command has not returned")
        self.assertIn("had not returned", json.loads(err.splitlines()[0])["note"])
        self.assertTrue(json.loads(out)["attached"])
        self.assertEqual(self.calls()[-1], f"detach {self.mount}", "what was attached is still detached afterwards")
        catalog = json.loads((self.store / "CATALOG.json").read_text())["files"]
        self.assertTrue(any(path.endswith("s.jsonl") for path in catalog), "the session was captured into the vault")

    def test_an_image_stuck_attached_with_nothing_mounted_is_detached_and_attached_again(self):
        status, out, err = self.capture(env={"FAKE_STUCK_ATTACH": "1"})
        self.assertEqual(status, 0, f"a stuck attachment stopped the capture: {err}")
        self.assertEqual(
            self.calls(),
            ["detach /dev/disk7", f"attach -nobrowse {self.image}", f"detach {self.mount}"],
            "the whole-disk device is detached before the image is attached again",
        )
        self.assertTrue(json.loads(out)["attached"])
        self.assertIn("with no volume mounted", err, "the log says what was recovered")

    def test_a_stuck_attachment_that_will_not_detach_fails_naming_the_device(self):
        status, _, err = self.capture(env={"FAKE_STUCK_ATTACH": "1", "FAKE_DETACH_BUSY": "1"})
        self.assertEqual(status, 2)
        self.assertEqual(self.calls(), ["detach /dev/disk7"], "nothing is attached over a stuck attachment")
        error = json.loads(err.splitlines()[-1])["error"]
        self.assertIn("/dev/disk7", error)
        self.assertIn("Resource busy", error)

    def write_lock(self, text, age_seconds=0):
        lock = self.store / ".capture.lock"
        lock.write_text(text, encoding="utf-8")
        if age_seconds:
            stamp = lock.stat().st_mtime - age_seconds
            os.utime(lock, (stamp, stamp))
        return lock

    def dead_pid(self):
        finished = subprocess.Popen([sys.executable, "-c", "pass"])
        finished.wait()
        return finished.pid

    def test_a_lock_left_by_a_capture_that_is_gone_is_cleared(self):
        self.write_lock(json.dumps({"pid": self.dead_pid(), "host": socket.gethostname(), "started": "2026-11-15T08:30:00+00:00"}))
        status, out, err = self.capture()
        self.assertEqual(status, 0, f"a dead capture's lock blocked this one: {err}")
        self.assertEqual(json.loads(out)["counts"].get("stale_lock_cleared"), 1)
        self.assertFalse((self.store / ".capture.lock").exists(), "the lock is released after the capture")

    def test_an_old_lock_that_names_no_owner_is_cleared(self):
        self.write_lock("", age_seconds=13 * 3600)
        status, out, err = self.capture()
        self.assertEqual(status, 0, f"a days-old lock blocked the capture: {err}")
        self.assertEqual(json.loads(out)["counts"].get("stale_lock_cleared"), 1)

    def test_a_lock_held_by_a_running_capture_refuses_and_is_left_alone(self):
        text = json.dumps({"pid": os.getpid(), "host": socket.gethostname(), "started": "2026-11-20T08:30:00+00:00"})
        self.write_lock(text)
        status, _, err = self.capture()
        self.assertEqual(status, 2, "a second capture ran beside a live one")
        self.assertIn(f"pid {os.getpid()}", json.loads(err)["error"])
        self.assertEqual((self.store / ".capture.lock").read_text(), text, "a live capture's lock is not touched")
        catalog = json.loads((self.store / "CATALOG.json").read_text())["files"]
        self.assertEqual(catalog, {}, "nothing is captured while another capture holds the lock")

    def test_a_recent_lock_that_names_no_owner_refuses(self):
        self.write_lock("", age_seconds=600)
        status, _, err = self.capture()
        self.assertEqual(status, 2, "a recent lock of unknown origin may belong to a running capture")
        self.assertIn("another capture", json.loads(err)["error"])

    def test_every_log_line_says_when_it_was_written(self):
        _, out, _ = self.capture()
        self.assertRegex(json.loads(out)["at"], r"^20\d\d-\d\d-\d\dT")
        _, _, err = self.capture(image=self.image.parent / "unplugged.sparsebundle")
        self.assertRegex(json.loads(err)["at"], r"^20\d\d-\d\d-\d\dT")


class WithVaultTests(VaultImageFixture):
    """with --image -- CMD: run another command with the vault mounted, then detach what was attached."""

    def run_with(self, *command, env=None, options=()):
        out, err = io.StringIO(), io.StringIO()
        args = ["--vault", str(self.mount), "with", "--image", str(self.image), "--hdiutil", str(self.hdiutil), *options,
                "--", *command]
        with mock.patch.dict(os.environ, {**self.env, **(env or {})}), redirect_stdout(out), redirect_stderr(err):
            status = self.module.main(args)
        return status, out.getvalue(), err.getvalue()

    def sees_vault(self, exit_code=0):
        return [sys.executable, "-c", f"import os, sys; sys.exit({exit_code} if os.path.isfile(sys.argv[1]) else 9)",
                str(self.mount / ".ai-history-vault")]

    def test_the_command_runs_on_the_attached_vault_which_is_then_detached(self):
        status, _, _ = self.run_with(*self.sees_vault())
        self.assertEqual(status, 0, "the command saw the vault mounted")
        self.assertEqual(self.calls(), [f"attach -nobrowse {self.image}", f"detach {self.mount}"])
        self.assertFalse(self.mount.exists())

    def test_a_keychain_entry_unlocks_the_image_for_the_command(self):
        status, _, err = self.run_with(*self.sees_vault(), options=self.keychain_entry)
        self.assertEqual(status, 0, err)
        self.assertEqual(self.calls(), [f"image attach --stdinpass --nobrowse {self.image}", f"detach {self.mount}"])
        self.assertEqual(Path(f"{self.log}.stdin").read_bytes(), PASSPHRASE.encode())

    def test_the_command_exit_status_is_returned_and_the_vault_still_detached(self):
        status, _, _ = self.run_with(*self.sees_vault(exit_code=3))
        self.assertEqual(status, 3)
        self.assertEqual(self.calls()[-1], f"detach {self.mount}")

    def test_a_vault_you_mounted_is_left_mounted(self):
        self.mount.parent.mkdir(parents=True)
        self.store.rename(self.mount)
        status, _, _ = self.run_with(*self.sees_vault())
        self.assertEqual(status, 0)
        self.assertEqual(self.calls(), [], "hdiutil is not called for a vault you mounted")

    def test_no_command_fails_before_attaching(self):
        status, _, err = self.run_with()
        self.assertEqual(status, 2)
        self.assertIn("command", json.loads(err)["error"])
        self.assertEqual(self.calls(), [], "nothing is attached for nothing to run")


if __name__ == "__main__":
    unittest.main()
