"""Tests for scripts/gen3/install-dmdns.sh and dmdns.service (#179): the
install runs against a stand-in `ssh` and `scp` first on PATH that play the
box in a temporary folder, the release comes from a local folder through
curl's file:// URLs. Every value is synthetic (P6)."""
from __future__ import annotations

import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from test_deploy import UNITS, expand, one, parse_unit, sudo_lines, template_lines
from test_install_dantesync import FAKE_SCP

HERE = Path(__file__).resolve().parent
INSTALL = HERE / "install-dmdns.sh"
UNIT = HERE / "dmdns.service"
HOST = "tester@gen3.test"
TAG = "v9.8.7"
ASSET = f"dmdns-{TAG}-linux-x86_64"
MACHINE = "box-test"
STAGE = ".cache/dmdns-install"
BIN = "/usr/local/bin/dmdns"
UNIT_PATH = "/etc/systemd/system/dmdns.service"
ENVFILE = "/etc/iemmixer/dmdns.env"
PERSIST = (f"sudo -n /usr/local/sbin/iem-root persist {BIN} {UNIT_PATH} "
           f"/etc/systemd/system/multi-user.target.wants/dmdns.service {ENVFILE}")
STATUS = "curl -fsS --max-time 3 http://127.0.0.1:8712/api/status"
INSTALL_SCRIPT = ("set -e\n"
                  f"sudo -n install -D -m 0755 {STAGE}/dmdns {BIN}\n"
                  f"sudo -n install -D -m 0644 {STAGE}/dmdns.service {UNIT_PATH}\n"
                  f"sudo -n install -D -m 0644 {STAGE}/dmdns.env {ENVFILE}\n"
                  "sudo -n systemctl daemon-reload\n"
                  "sudo -n systemctl enable dmdns\n"
                  "sudo -n systemctl restart dmdns")
GOOD = {"version": "9.8.7", "health": "ok", "machine": {"name": MACHINE}, "apps": []}

FAKE_SSH = r'''
import hashlib, json, os, shutil, sys
box = os.environ["FAKE_BOX"]
args = sys.argv[1:]
open(os.path.join(box, "calls.log"), "a").write(json.dumps(["ssh"] + args) + "\n")
while args and args[0] == "-o":
    args = args[2:]
cmd = " ".join(args[1:])
home, root = os.path.join(box, "home"), os.path.join(box, "root")
env = os.environ.get

if cmd.startswith(": install-dmdns survey\n"):
    if env("FAKE_ROOT") is not None:
        print("root " + env("FAKE_ROOT"))
    if env("FAKE_OLD_IEM_ROOT"):
        print("iem-root-old")
elif cmd.startswith("mkdir -p "):
    os.makedirs(os.path.join(home, cmd.split()[-1]), exist_ok=True)
elif cmd == ".cache/dmdns-install/dmdns --version":
    if env("FAKE_FLAG_ON"):
        open(env("IEMMIXER_EVENT_NOW"), "w").write("now\n")
    print(env("FAKE_VERSION", "dmdns 9.8.7"))
elif cmd.startswith("set -e\n"):
    for line in cmd.splitlines()[1:]:
        words = line.split()[2:]
        if env("FAKE_SUDO_FAILS") and words[:2] == env("FAKE_SUDO_FAILS").split():
            sys.stderr.write("sudo: a password is required\n")
            sys.exit(1)
        if words[0] == "install":
            target = os.path.join(root, words[5].lstrip("/"))
            os.makedirs(os.path.dirname(target), exist_ok=True)
            shutil.copyfile(os.path.join(home, words[4]), target)
elif cmd.startswith("sha256sum "):
    for path in cmd.split()[1:]:
        digest = hashlib.sha256(open(os.path.join(root, path.lstrip("/")), "rb").read()).hexdigest()
        print((env("FAKE_SUM") or digest) + "  " + path)
elif cmd == "curl -fsS --max-time 3 http://127.0.0.1:8712/api/status":
    left = int(env("FAKE_DEAF", "0"))
    count = os.path.join(box, "asked")
    asked = int(open(count).read()) if os.path.exists(count) else 0
    open(count, "w").write(str(asked + 1))
    if asked < left:
        sys.exit(7)
    print(env("FAKE_STATUS"))
elif cmd.startswith("sudo -n /usr/local/sbin/iem-root persist "):
    if env("FAKE_PERSIST_FAILS"):
        sys.exit(1)
    print("persist: 4 entries written into the root")
else:
    sys.stderr.write("unexpected command: " + cmd + "\n")
    sys.exit(97)
'''


class InstallTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.box = self.tmp / "box"
        (self.box / "home").mkdir(parents=True)
        (self.box / "root").mkdir()
        bin_dir = self.tmp / "bin"
        bin_dir.mkdir()
        for name, body in (("ssh", FAKE_SSH), ("scp", FAKE_SCP)):
            p = bin_dir / name
            p.write_text(f"#!{sys.executable}\n{body}", encoding="utf-8")
            p.chmod(0o755)
        self.flag = self.tmp / "EVENT-NOW"
        self.release = self.tmp / "releases" / TAG
        self.release.mkdir(parents=True)
        self.binary = b"a synthetic hub"
        (self.release / ASSET).write_bytes(self.binary)
        self.sha = hashlib.sha256(self.binary).hexdigest()
        (self.release / f"{ASSET}.sha256").write_text(f"{self.sha}  {ASSET}\n", encoding="utf-8")
        self.env = {**os.environ, "PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}", "FAKE_BOX": str(self.box),
                    "IEMMIXER_EVENT_NOW": str(self.flag), "DMDNS_RELEASE_BASE": self.release.parent.as_uri(),
                    "GEN3_DMDNS_WAIT_S": "0", "FAKE_STATUS": json.dumps(GOOD)}
        self.full = ["--host", HOST, "--version", TAG, "--sha256", self.sha, "--machine", MACHINE]

    def install(self, *, args: list[str] | None = None, **env: str) -> subprocess.CompletedProcess:
        (self.box / "calls.log").unlink(missing_ok=True)
        return subprocess.run(["bash", str(INSTALL), *(self.full if args is None else args)],
                              env={**self.env, **env}, capture_output=True, text=True, timeout=60)

    def remote(self) -> list[str]:
        """The remote command of every ssh call, in order."""
        log, out = self.box / "calls.log", []
        for line in log.read_text(encoding="utf-8").splitlines() if log.exists() else []:
            args = json.loads(line)
            if args[0] == "ssh":
                args = args[1:]
                while args[0] == "-o":
                    args = args[2:]
                self.assertEqual(args[0], HOST)
                out.append(" ".join(args[1:]))
        return out

    def with_value(self, flag: str, value: str) -> list[str]:
        i = self.full.index(flag)
        return [*self.full[:i + 1], value, *self.full[i + 2:]]

    def refused(self, r: subprocess.CompletedProcess, reason: str) -> None:
        """Refused with nothing installed on the box."""
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn(reason, r.stderr)
        self.assertEqual(list((self.box / "root").iterdir()), [])

    def test_an_install_puts_the_hub_in_place_and_reads_it_back(self) -> None:
        r = self.install(FAKE_ROOT="protected")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.remote()[1:], [
            f"mkdir -p {STAGE}", f"{STAGE}/dmdns --version", INSTALL_SCRIPT, f"sha256sum {BIN} {UNIT_PATH}", STATUS,
            PERSIST])
        root = self.box / "root"
        self.assertEqual((root / BIN.lstrip("/")).read_bytes(), self.binary)
        self.assertEqual((root / UNIT_PATH.lstrip("/")).read_bytes(), UNIT.read_bytes())
        self.assertEqual((root / ENVFILE.lstrip("/")).read_text(encoding="utf-8"), f"IEM_MACHINE={MACHINE}\n")
        self.assertIn("persist: 4 entries written into the root", r.stdout)
        self.assertIn("a running engine (3.3.16 or later) moves to it within 10 s", r.stdout)
        # Neither the box nor its name is printed (P6), and the engine is left alone.
        self.assertNotIn(MACHINE, r.stdout + r.stderr)
        self.assertNotIn("iem-engine", "\n".join(self.remote()))

    def test_every_sudo_line_the_install_sends_is_in_the_template(self) -> None:
        self.assertEqual(self.install(FAKE_ROOT="protected").returncode, 0)
        allowed = {(runas, text) for runas, command in template_lines() for text in expand(command)}
        lines = sudo_lines(self.remote())
        self.assertEqual(len(lines), 7)
        for runas, command, _listed in lines:
            self.assertIn((runas, command), allowed, command)

    def test_a_root_that_is_the_disk_needs_no_copy(self) -> None:
        for env in ({}, {"FAKE_ROOT": "writable", "FAKE_OLD_IEM_ROOT": "1"}):
            with self.subTest(env=env):
                r = self.install(**env)
                self.assertEqual(r.returncode, 0, r.stderr)
                self.assertNotIn(PERSIST, self.remote())

    def test_an_unfit_read_only_root_is_refused_before_any_copy(self) -> None:
        for env, reason in (({"FAKE_ROOT": "protected", "FAKE_OLD_IEM_ROOT": "1"}, "sudo iem-root maint"),
                            ({"FAKE_ROOT": "perhaps"}, "said 'perhaps'"), ({"FAKE_ROOT": ""}, "said nothing")):
            with self.subTest(reason=reason):
                self.refused(self.install(**env), reason)
                self.assertEqual(len(self.remote()), 1)

    def test_a_failed_copy_into_the_read_only_root_fails_the_install(self) -> None:
        r = self.install(FAKE_ROOT="protected", FAKE_PERSIST_FAILS="1")
        self.assertEqual(r.returncode, 1)
        self.assertIn("the next boot runs without it", r.stderr)

    def test_a_download_that_is_not_the_pin_never_reaches_the_box(self) -> None:
        self.refused(self.install(args=self.with_value("--sha256", "0" * 64)), "not --sha256")
        self.refused(self.install(args=self.with_value("--version", "v9.9.9")), "failed: nothing was copied")
        (self.release / ASSET).write_bytes(b"other bytes")
        self.refused(self.install(), f"not {self.sha}: nothing was copied")
        self.assertEqual(self.remote(), [])

    def test_a_staged_binary_of_another_version_is_never_installed(self) -> None:
        self.refused(self.install(FAKE_VERSION="dmdns 9.8.70"), "not dmdns 9.8.7: nothing installed")

    def test_the_event_flag_refuses_before_and_during(self) -> None:
        self.refused(self.install(FAKE_FLAG_ON="1"), "nothing installed")
        self.refused(self.install(), "nothing was downloaded or changed")
        self.assertEqual(self.remote(), [])

    def test_a_refused_sudo_stops_before_the_read_back(self) -> None:
        r = self.install(FAKE_SUDO_FAILS="systemctl enable")
        self.assertEqual(r.returncode, 1)
        self.assertIn("the install on the box stopped", r.stderr)
        self.assertEqual(self.remote()[-1], INSTALL_SCRIPT)

    def test_installed_files_that_are_not_the_ones_sent_fail(self) -> None:
        r = self.install(FAKE_SUM="f" * 64)
        self.assertEqual(r.returncode, 1)
        self.assertIn("is not the one sent", r.stderr)

    def test_a_hub_that_is_not_well_fails_and_is_not_copied(self) -> None:
        for change, reason in (({"version": "9.8.6"}, "another version answers"), ({"health": "warn"}, "health warn"),
                               ({"machine": None}, "it has another machine name"),
                               ({"machine": {"name": "other"}}, "it has another machine name")):
            with self.subTest(reason=reason):
                r = self.install(FAKE_ROOT="protected", FAKE_STATUS=json.dumps({**GOOD, **change}))
                self.assertEqual(r.returncode, 1)
                self.assertIn(reason, r.stderr)
                self.assertIn(f"copy it into the read-only root, or the next boot runs what was there before: "
                              f"{PERSIST.replace('sudo -n', 'sudo')}", r.stderr)
                self.assertNotIn(PERSIST, self.remote())
        self.assertNotIn("read-only root", self.install(FAKE_STATUS="[]").stderr)
        for text, reason in (("[]", "its answer is no status"), ("<html>", "its answer is no status")):
            self.assertIn(reason, self.install(FAKE_STATUS=text).stderr)
        self.assertIn("no answer", self.install(FAKE_DEAF="99").stderr)

    def test_a_hub_that_answers_late_is_waited_for(self) -> None:
        r = self.install(FAKE_DEAF="1", GEN3_DMDNS_WAIT_S="3")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.remote().count(STATUS), 2)

    def test_a_bad_command_line_is_exit_2_and_calls_nothing(self) -> None:
        cases = [([a for a in self.full[2:]], "--host is missing"), (self.full[:-2], "--machine is missing"),
                 ([*self.full, "--host"], "--host needs a value"), ([*self.full, "--x"], "unknown argument '--x'"),
                 (self.with_value("--host", "-oProxyCommand=true"), "not an option"),
                 (self.with_value("--version", "9.8.7"), "not a release tag"),
                 (self.with_value("--sha256", self.sha.upper()), "64 lowercase hex"),
                 (self.with_value("--machine", "a b"), "not a machine name"),
                 (self.with_value("--machine", "$(id)"), "not a machine name")]
        for argv, want in cases:
            with self.subTest(want=want):
                r = self.install(args=argv)
                self.assertEqual(r.returncode, 2, r.stderr)
                self.assertIn(want, r.stderr)
                self.assertEqual(self.remote(), [])


class UnitTests(unittest.TestCase):
    """dmdns.service and what the stack's units say of it."""

    def setUp(self) -> None:
        self.unit = parse_unit(UNIT)

    def test_the_device_s_units_start_after_the_hub_by_order_only(self) -> None:
        for name in ("iem-engine", "iem-dante"):
            unit = parse_unit(UNITS[name])["Unit"]
            self.assertIn("dmdns.service", unit["After"], name)
            for key in ("Requires", "Wants", "BindsTo", "PartOf", "Requisite", "Upholds"):
                self.assertNotIn("dmdns", " ".join(unit.get(key, [])), (name, key))

    def test_the_hub_starts_once_its_card_has_its_address(self) -> None:
        # It reads the machine's addresses for its status only at its start:
        # after a boot before the network it named none. It waits for nothing
        # else: "online" needs a name server, 120 s without the router (#212).
        for key in ("Wants", "After", "Requires"):
            self.assertNotIn("network", " ".join(self.unit["Unit"].get(key, [])), key)
        line = one(self.unit, "Service", "ExecStartPre")
        self.assertTrue(line.startswith("-/bin/sh -c '"), "a card without an address must not fail the unit")
        script = line[len("-/bin/sh -c '"):-1].replace("$$", "$")
        tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, tmp, True)
        asked = tmp / "asked"
        (tmp / "sleep").write_text("#!/bin/sh\n")

        def run(nth: int, **env: str) -> tuple[int, list[str]]:
            """The wait with a card that has its address at the nth look."""
            asked.unlink(missing_ok=True)
            (tmp / "ip").write_text(f'#!/bin/sh\necho "$*" >> {asked}\n'
                                    f'[ "$(wc -l < {asked})" -lt {nth} ] || echo "2: eth9 inet 192.0.2.1/24"\n')
            for name in ("ip", "sleep"):
                (tmp / name).chmod(0o755)
            r = subprocess.run(["/bin/sh", "-c", script], timeout=60,
                               env={"PATH": f"{tmp}{os.pathsep}{os.environ['PATH']}", **env})
            return r.returncode, asked.read_text().splitlines() if asked.exists() else []

        look = "-4 -o addr show dev eth9"
        self.assertEqual(run(3, IEM_DANTE_IFACE="eth9"), (0, [look] * 3))
        self.assertEqual(run(1000, IEM_DANTE_IFACE="eth9"), (1, [look] * 300))
        # A box whose stack is not deployed yet names no card: no wait.
        self.assertEqual(run(1000), (0, []))

    def test_the_hub_counts_as_started_once_its_port_listens_within_a_bound(self) -> None:
        line = one(self.unit, "Service", "ExecStartPost")
        self.assertTrue(line.startswith("-/bin/sh -c '"), "a hub that never listens must not fail the unit")
        script = line[len("-/bin/sh -c '"):-1].replace("$$", "$")
        tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, tmp, True)
        asked = tmp / "asked"
        (tmp / "ss").write_text(f'#!/bin/sh\necho "$*" >> {asked}\n[ "$(wc -l < {asked})" -lt 3 ] || echo LISTEN\n')
        (tmp / "sleep").write_text("#!/bin/sh\n")
        for name in ("ss", "sleep"):
            (tmp / name).chmod(0o755)
        env = {**os.environ, "PATH": f"{tmp}{os.pathsep}{os.environ['PATH']}", "MAINPID": str(os.getpid())}
        self.assertEqual(subprocess.run(["/bin/sh", "-c", script], env=env, timeout=30).returncode, 0)
        self.assertEqual(asked.read_text().splitlines(), ["-Hltn sport = :18699"] * 3)
        (tmp / "ss").write_text(f'#!/bin/sh\necho x >> {asked}\n')
        asked.unlink()
        self.assertEqual(subprocess.run(["/bin/sh", "-c", script], env=env, timeout=30).returncode, 1)
        self.assertEqual(len(asked.read_text().splitlines()), 50)
        # A hub that already ended is not waited for: its engine would wait too.
        ended = subprocess.Popen(["true"])
        ended.wait()
        asked.unlink()
        env["MAINPID"] = str(ended.pid)
        r = subprocess.run(["/bin/sh", "-c", script], env=env, timeout=30, capture_output=True)
        self.assertEqual(r.returncode, 1)
        self.assertFalse(asked.exists())

    def test_it_always_comes_back_without_privilege_or_realtime(self) -> None:
        for key, value in (("Restart", "always"), ("RestartSec", "1"), ("Slice", "iem.slice"), ("DynamicUser", "yes"),
                           ("NoNewPrivileges", "yes"), ("ProtectSystem", "strict"), ("RestrictRealtime", "yes"),
                           ("CapabilityBoundingSet", ""),
                           ("ExecStart", f"{BIN} --api 0.0.0.0:8712 --machine ${{IEM_MACHINE}}")):
            self.assertEqual(one(self.unit, "Service", key), value, key)
        self.assertEqual(self.unit["Service"]["EnvironmentFile"], [ENVFILE, "-/etc/iemmixer/iem-dante.env"])
        self.assertEqual(one(self.unit, "Unit", "StartLimitIntervalSec"), "0")
        for key in ("CPUSchedulingPolicy", "PrivateNetwork", "IPAddressDeny", "User"):
            self.assertNotIn(key, self.unit["Service"], key)
        self.assertEqual(one(self.unit, "Install", "WantedBy"), "multi-user.target")


if __name__ == "__main__":
    unittest.main()
