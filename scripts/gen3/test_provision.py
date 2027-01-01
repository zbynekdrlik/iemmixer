"""Tests for the Gen 3 box's provisioning (#72 phase D):
provision-root.sh on a temporary root (IEM_PROVISION_ROOT) with stand-in
commands first on PATH that play the box's users, units, owners and the TPM
(`systemd-creds`), every call logged, and a stand-in of dstack's dante-box
(#210) in an archive like the release's; verify_box.py on what the root script
made (IEM_VERIFY_ROOT, the same stand-ins and a stand-in `sudo`); provision.sh
against a stand-in `ssh` and `scp`. The rendered sudoers rule goes through the
runner's real `visudo -cf` and `cvtsudoers`. Every value is synthetic (P6)."""
from __future__ import annotations

import gzip
import hashlib
import importlib.util
import io
import json
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import unittest
import urllib.request
from pathlib import Path

from test_deploy import expand, roster_people, sudo_lines, template_lines

HERE = Path(__file__).resolve().parent
PROVISION = HERE / "provision.sh"
VERIFY = HERE / "verify_box.py"
STAGE_FILES = ("provision-root.sh", "sudo-lines.txt")
# dstack's dante-box (#210): the release's tag and its archive's sha256.
BOX_REF = HERE / "dante-box.ref"
ARCHIVE = "dante-box.tar.gz"
BOX_LIB = "/usr/local/lib/dstack/dante-box"
BOX_SETTINGS = "/etc/dstack/box.toml"
BOX_STEPS = ("journal", "realtime", "apt", "sleep", "swap", "clock", "display", "mdns-cap", "boot")
# The hard-cut layout's files (#155), staged from hardcut/.
HARDCUT_FILES = ("harden-root.sh", "iem-root", "iem-root-once.service", "repart-hook", "repart-premount")
# dante-box stands in here (it sets the real computer): `setup` wants its
# settings and the program's group, as the real one, installs itself and names
# the card as the real one does; `check` answers as the world's db.json says.
STANDIN_BOX = """import json, os, shutil, sys, tomllib
ROOT, WORLD, HERE = os.environ["FAKE_ROOT"], os.environ["FAKE_WORLD"], os.path.dirname(os.path.abspath(__file__))
STEPS = %r
with open(os.path.join(WORLD, "calls.log"), "a", encoding="utf-8") as f:
    f.write(json.dumps({"argv": ["dante-box", *sys.argv[1:]],
                        "write": sys.argv[1:] == ["setup"] and not os.path.isdir(ROOT + "/usr/local/lib/dstack")}) + "\\n")
with open(os.path.join(WORLD, "db.json"), encoding="utf-8") as f:
    db = json.load(f)
with open(os.path.join(ROOT, "etc/dstack/box.toml"), "rb") as f:
    settings = tomllib.load(f)
nic = settings["dante_nic"]
if sys.argv[1:] == ["setup"]:
    if settings["program_group"] not in db["group"]:
        sys.exit("dante-box: program_group: the group is not on this computer")
    if os.environ.get("FAKE_BOX_FAILS"):
        print("journal changed")
        sys.exit(f"dante-box: boot: after its change still: {nic} has no NAPI thread")
    lib = os.path.join(ROOT, "usr/local/lib/dstack/dante-box")
    fresh = not os.path.isdir(lib)
    print(f"note: {nic}0 is another card")
    if fresh:
        shutil.copytree(HERE, lib)
        print(f"boot: {nic} has no packet threads (threaded 0, not 1)")
    for step in STEPS:
        print(step, "changed" if fresh else "unchanged")
    sys.exit(0)
assert sys.argv[1:] == ["check"], sys.argv
if db.get("box_silent"):
    sys.exit("dante-box: the settings are no TOML")
for step in STEPS:
    bad = step in db.get("box_fails", [])
    print(f"{'FAIL' if bad else 'ok':<5} {step}")
    if bad:
        print(f"      {nic} is not as it should be")
if db.get("box_ends"):
    sys.exit("dante-box: cut short")
if db.get("box_restart"):
    print("RESTART  the real-time kernel and the free CPUs run from the next restart of this computer")
sys.exit(1 if db.get("box_fails") or db.get("box_restart") else 0)
""" % (BOX_STEPS,)
# What our own steps left before #210: the run that set dante-box up removes
# it, so that no value is set twice.
OLD_UNITS = ("iem-napi.service", "iem-mdns-cap.service")
OLD_FILES = (*(f"etc/systemd/system/{u}" for u in OLD_UNITS), "etc/udev/rules.d/60-iemmixer-display.rules",
             "etc/tmpfiles.d/iemmixer-display.conf", "etc/tmpfiles.d/iemmixer-idle.conf",
             "etc/tmpfiles.d/iemmixer-workqueue.conf", "etc/systemd/journald.conf.d/50-iemmixer.conf",
             "etc/iemmixer/dante-mdns-cap.nft", "usr/local/lib/iemmixer/napi-priority",
             "usr/local/lib/iemmixer/nic-standard-apply", "usr/local/lib/iemmixer/nic-standard.json",
             "usr/local/lib/iemmixer/nic-standard-check.py")
ADMIN = "tester"
NTP = "ntp-master.test"
IFACE = "ethz9"
# Another card of the box; its name starts with the Dante one's.
OTHER = "ethz90"
# The test pepper and every file of the hashes made with it.
PHASE_C_PINS = ("pepper.test", "pins.json", "pin_hashes.json", "pin_hashes_carried.json")
STEPS = ("user", "folders", "state", "pepper", "phase-c", "dante-box", "old-setup", "stack", "sudoers")
CHECKS = ("user", "units", "boot", "sudoers", "pepper", "no_test_pepper", "state", "dante_box", "mdns_hub")
# verify's information beside the checks, never part of pass.
INFO = ("tpm2", "realtime_running", "root_protected")

STACK = ("iem-engine.service", "iem-server.service", "iem-dante.service")
# The stack's state folders (the units' StateDirectory=), and find's question
# about them: the first path not owned by iemmixer:iemmixer.
STATE_DIRS = ("var/lib/iemmixer", "var/lib/iem-dante")
FOREIGN = ["-not", "-user", "iemmixer", "-print", "-quit", "-o", "-not", "-group", "iemmixer", "-print", "-quit"]
FIND_STATE = ["find", "-P", "/var/lib/iemmixer", "/var/lib/iem-dante", *FOREIGN]
CHOWN_STATE = ["chown", "-R", "-h", "iemmixer:iemmixer", "--", "/var/lib/iemmixer", "/var/lib/iem-dante"]

# One stand-in for every command the box's scripts call by name, dispatched
# on its own name. The box's state is FAKE_WORLD/db.json; each call is one
# JSON line of calls.log, marked a write unless it only reads.
FAKE = r'''
import hashlib, json, os, subprocess, sys

WORLD = os.environ["FAKE_WORLD"]
ROOT = os.environ["FAKE_ROOT"]
name = os.path.basename(sys.argv[0])
args = sys.argv[1:]
DB = os.path.join(WORLD, "db.json")
READS = {"id", "getent", "stat", "visudo", "sudo", "find", "curl"}
UNIT_DEFAULT = {"LoadState": "not-found", "UnitFileState": "", "ActiveState": "inactive", "User": "",
                "DropInPaths": ""}
REAL_VISUDO = next((p for p in ("/usr/sbin/visudo", "/usr/bin/visudo", "/sbin/visudo") if os.access(p, os.X_OK)), None)


def load():
    with open(DB, encoding="utf-8") as f:
        return json.load(f)


def save(db):
    with open(DB, "w", encoding="utf-8") as f:
        json.dump(db, f, indent=1, sort_keys=True)


def is_write():
    if name in READS:
        return False
    if name == "systemctl":
        return args[:1] != ["show"]
    if name == "systemd-creds":
        return args[:1] == ["encrypt"]
    return True


with open(os.path.join(WORLD, "calls.log"), "a", encoding="utf-8") as f:
    f.write(json.dumps({"argv": [name] + args, "write": is_write()}) + "\n")


def fail(text, code=1):
    sys.stderr.write(f"{name}: {text}\n")
    sys.exit(code)


def unit_of(db, unit):
    return {**UNIT_DEFAULT, **db["units"].get(unit, {}), "Id": unit}


def stat_text(fmt, path):
    st = os.stat(path)
    owner, group = load()["owners"].get(os.path.realpath(path), "root root").split()
    out = fmt.replace("%a", format(st.st_mode & 0o7777, "o")).replace("%U", owner).replace("%G", group)
    return out.replace("%s", str(st.st_size)).replace("%n", path)


def reload(db):
    unit_dir = os.path.join(ROOT, "etc/systemd/system")
    for entry in sorted(os.listdir(unit_dir)):
        path = os.path.join(unit_dir, entry)
        if "@" in entry or not entry.endswith((".service", ".timer", ".target")) or not os.path.isfile(path):
            continue
        p = db["units"].setdefault(entry, dict(UNIT_DEFAULT))
        if p["LoadState"] == "not-found":
            p.update(LoadState="loaded", UnitFileState="disabled", ActiveState="inactive")
        user, dropins = "", []
        for line in open(path, encoding="utf-8"):
            if line.startswith("User="):
                user = line.split("=", 1)[1].strip()
        if os.path.isdir(path + ".d"):
            for conf in sorted(os.listdir(path + ".d")):
                dropins.append(f"/etc/systemd/system/{entry}.d/{conf}")
                for line in open(os.path.join(path + ".d", conf), encoding="utf-8"):
                    if line.startswith("User="):
                        user = line.split("=", 1)[1].strip()
        p["User"] = user if entry.endswith(".service") else ""
        p["DropInPaths"] = " ".join(dropins)


# find's question about the stack's state (provision-root.sh, and verify_box.py
# through sudo): the first path not owned by iemmixer:iemmixer.
FOREIGN = ["-not", "-user", "iemmixer", "-print", "-quit", "-o", "-not", "-group", "iemmixer", "-print", "-quit"]


def owner_key(path):
    """The owners' key of the path itself: a link's own, never its target's."""
    return os.path.join(os.path.realpath(os.path.dirname(path)), os.path.basename(path))


def walk(top):
    """top and everything under it, depth first, never through a link."""
    yield top
    if os.path.isdir(top) and not os.path.islink(top):
        for entry in sorted(os.listdir(top)):
            yield from walk(os.path.join(top, entry))


def find_foreign(tops, shown):
    """find -P <tops> FOREIGN: the first path that is not iemmixer's, shown
    as the caller sees it; a top that is not there is an error, the others
    still searched."""
    owners, rc = load()["owners"], 0
    for top in tops:
        if not os.path.lexists(top):
            sys.stderr.write(f"find: '{shown(top)}': No such file or directory\n")
            rc = 1
            continue
        for path in walk(top):
            if owners.get(owner_key(path), "root root") != "iemmixer iemmixer":
                print(shown(path))
                sys.exit(rc)
    sys.exit(rc)


if name == "id":
    db = load()
    if args == ["-u"]:
        print(db["uid"])
    elif args == ["-un"]:
        print(db["user"])
    else:
        fail("unexpected id call", 97)
elif name == "getent":
    table, key = args
    line = load()[table].get(key)
    if line is None:
        sys.exit(2)
    print(line)
elif name == "groupadd":
    db = load()
    assert args[0] == "--system", args
    group = args[-1]
    if group in db["group"]:
        fail(f"group '{group}' already exists", 9)
    db["group"][group] = f"{group}:x:{db['next_id']}:"
    db["next_id"] += 1
    save(db)
elif name == "useradd":
    db = load()
    opts, user = args[:-1], args[-1]
    want = ["--system", "--gid", "iemmixer", "--no-create-home", "--home-dir", "/nonexistent", "--shell",
            "/usr/sbin/nologin"]
    if opts != want:
        fail(f"unexpected options {opts}", 97)
    gid = db["group"]["iemmixer"].split(":")[2]
    db["passwd"][user] = f"{user}:x:{db['next_id']}:{gid}::/nonexistent:/usr/sbin/nologin"
    db["next_id"] += 1
    save(db)
elif name == "usermod":
    db = load()
    if args[:3] != ["--append", "--groups", "iemmixer"]:
        fail("unexpected usermod", 97)
    gname, pw, gid, members = db["group"]["iemmixer"].split(":")
    members = [m for m in members.split(",") if m] + [args[3]]
    db["group"]["iemmixer"] = ":".join([gname, pw, gid, ",".join(members)])
    save(db)
elif name == "install":
    real, owner, group, positional, dirs, rest = [], None, None, [], False, list(args)
    while rest:
        a = rest.pop(0)
        if a == "--":
            positional += rest
            break
        if a in ("-o", "-g"):
            value = rest.pop(0)
            owner, group = (value, group) if a == "-o" else (owner, value)
        elif a == "-m":
            real += [a, rest.pop(0)]
        elif a.startswith("-"):
            real.append(a)
            dirs = dirs or a == "-d"
        else:
            positional.append(a)
    rc = subprocess.run(["/usr/bin/install", *real, "--", *positional]).returncode
    if rc:
        sys.exit(rc)
    db = load()
    for target in (positional if dirs else positional[-1:]):
        db["owners"][os.path.realpath(target)] = f"{owner or 'root'} {group or 'root'}"
    save(db)
elif name == "find":
    if args[:1] != ["-P"] or args[-len(FOREIGN):] != FOREIGN or len(args) <= 1 + len(FOREIGN):
        fail("unexpected find", 97)
    find_foreign(args[1:-len(FOREIGN)], lambda p: p)
elif name == "chown":
    if args[:4] != ["-R", "-h", "iemmixer:iemmixer", "--"] or len(args) < 5:
        fail("unexpected chown", 97)
    db = load()
    for top in args[4:]:
        if not os.path.lexists(top):
            fail(f"cannot access '{top}': No such file or directory")
        for path in walk(top):
            db["owners"][owner_key(path)] = "iemmixer iemmixer"
    save(db)
elif name == "stat":
    rest = [a for a in args if a != "--"]
    assert rest[0] == "-c", rest
    if not os.path.exists(rest[2]):
        fail(f"cannot statx '{rest[2]}': No such file or directory")
    print(stat_text(rest[1], rest[2]))
elif name == "systemctl":
    db = load()
    verb, rest = args[0], args[1:]
    if verb == "show":
        props, value_only, units = [], False, []
        for a in rest:
            if a.startswith("--property="):
                props = a.split("=", 1)[1].split(",")
            elif a == "--value":
                value_only = True
            else:
                units.append(a)
        blocks = []
        for unit in units:
            p = unit_of(db, unit)
            blocks.append("\n".join(p[k] if value_only else f"{k}={p[k]}" for k in props))
        print(("\n" if value_only else "\n\n").join(blocks))
        sys.exit(0)
    if verb == "daemon-reload":
        reload(db)
        save(db)
        sys.exit(0)
    now = "--now" in rest
    for unit in (a for a in rest if not a.startswith("--")):
        p = db["units"].setdefault(unit, dict(UNIT_DEFAULT))
        if verb == "mask":
            p.update(LoadState="masked", UnitFileState="masked")
            if now:
                p["ActiveState"] = "inactive"
        elif verb in ("enable", "disable"):
            if p["LoadState"] != "loaded":
                fail(f"Unit file {unit} does not exist.")
            p["UnitFileState"] = "enabled" if verb == "enable" else "disabled"
            if now:
                p["ActiveState"] = "active" if verb == "enable" else "inactive"
        elif verb in ("start", "restart"):
            if p["LoadState"] != "loaded":
                fail(f"Unit {unit} not found.", 5)
            p["ActiveState"] = "active"
        elif verb == "stop":
            p["ActiveState"] = "inactive"
        else:
            fail(f"unexpected systemctl {verb}", 97)
    save(db)
elif name == "systemd-creds":
    if args[:1] == ["has-tpm2"]:
        sys.exit(int(os.environ.get("FAKE_TPM2_RC", "1")))
    if args[:4] != ["encrypt", "--name=pepper", "--with-key=auto", "-"] or len(args) != 5:
        fail("unexpected systemd-creds", 97)
    data = sys.stdin.buffer.read()
    with open(os.path.join(WORLD, "creds-input.hex"), "w", encoding="utf-8") as f:
        f.write(data.hex())
    fd = os.open(args[4], os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o666)
    os.write(fd, b"FAKE-SEALED " + hashlib.sha256(data).hexdigest().encode() + b"\n")
    os.close(fd)
elif name == "visudo":
    if args[:1] != ["-cf"] or REAL_VISUDO is None:
        fail("unexpected visudo call, or no visudo on this machine", 127)
    sys.exit(subprocess.run([REAL_VISUDO, *args]).returncode)
elif name == "sudo":
    rest = args[1:] if args[:1] == ["-n"] else fail("a sudo without -n", 97)
    if rest == ["visudo", "-c"]:
        path = os.path.join(ROOT, "etc/sudoers.d/iemmixer-gen3")
        if not os.path.exists(path) or REAL_VISUDO is None:
            fail("visudo: unable to open the rule")
        sys.exit(subprocess.run([REAL_VISUDO, "-cf", path], stdout=subprocess.DEVNULL).returncode)
    if rest[:2] == ["stat", "-c"] and len(rest) == 4:
        path = ROOT + rest[3]
        if not os.path.exists(path):
            fail("stat: No such file or directory")
        print(stat_text(rest[2], path))
        sys.exit(0)
    if rest[:2] == ["find", "-P"] and rest[-len(FOREIGN):] == FOREIGN and len(rest) > 2 + len(FOREIGN):
        find_foreign([ROOT + p for p in rest[2:-len(FOREIGN)]], lambda p: p[len(ROOT):])
    if rest == ["python3", "-I", "-B", "/usr/local/lib/dstack/dante-box", "check"]:
        if not os.path.isdir(ROOT + rest[3]):
            fail(f"can't find '__main__' module in '{rest[3]}'")
        sys.exit(subprocess.run([sys.executable, "-I", "-B", ROOT + rest[3], "check"]).returncode)
    if rest[:1] == ["find"] and rest[2:] == ["-name", "pepper.test"]:
        base = ROOT + rest[1]
        if not os.path.isdir(base):
            fail(f"find: '{rest[1]}': No such file or directory")
        for folder, _, files in os.walk(base):
            for leaf in files:
                if leaf == "pepper.test":
                    print(os.path.join(folder, leaf)[len(ROOT):])
        sys.exit(0)
    fail("a password is required")
elif name == "curl":
    if args != ["-fsS", "--max-time", "3", "http://127.0.0.1:8712/api/status"]:
        fail("no stand-in for this curl", 97)
    hub = os.path.join(ROOT, "fake-hub.json")
    if not os.path.exists(hub):
        sys.exit(7)
    print(open(hub, encoding="utf-8").read())
else:
    fail("no stand-in for this name", 97)
'''

FAKE_NAMES = ("id", "getent", "groupadd", "useradd", "usermod", "install", "stat", "systemctl", "systemd-creds",
              "visudo", "chown", "find", "sudo", "curl")


def write(path: Path, text: str | bytes, mode: int | None = None) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    if isinstance(text, bytes):
        path.write_bytes(text)
    else:
        path.write_text(text, encoding="utf-8")
    if mode is not None:
        path.chmod(mode)


def box_archive(files: dict[str, str] | None = None) -> bytes:
    """An archive like the release's: dante-box/<file>."""
    out = io.BytesIO()
    with tarfile.open(fileobj=out, mode="w") as tar:
        for name, text in (files or {"dante-box/__main__.py": STANDIN_BOX}).items():
            info = tarfile.TarInfo(name)
            info.size, info.mode = len(text.encode()), 0o644
            tar.addfile(info, io.BytesIO(text.encode()))
    return gzip.compress(out.getvalue(), mtime=0)


def ref_of(blob: bytes) -> str:
    return f"v9.9.9 {hashlib.sha256(blob).hexdigest()}\n"



class World(unittest.TestCase):
    """A phase C box: the stack's units with their 10-user.conf drop-ins, the
    stack's state the admin's (phase C ran the stack as the admin) with the
    synthetic band's test pepper, dantesync installed, two wired cards."""

    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.root = self.tmp / "root"
        self.world = self.tmp / "world"
        self.stage = self.tmp / "home" / ".cache" / "iem-gen3-provision"
        self.worktmp = self.tmp / "tmp"
        for folder in (self.root, self.world, self.stage, self.worktmp):
            folder.mkdir(parents=True)
        self.bin = self.tmp / "bin"
        self.bin.mkdir()
        for name in FAKE_NAMES:
            p = self.bin / name
            p.write_text(f"#!{sys.executable}\n{FAKE}", encoding="utf-8")
            p.chmod(0o755)
        for name in STAGE_FILES:
            shutil.copyfile(HERE / name, self.stage / name)
        (self.stage / ARCHIVE).write_bytes(box_archive())
        write(self.stage / "dante-box.ref", ref_of(box_archive()))
        write(self.stage / "ntp-server", NTP + "\n")
        write(self.stage / "roster-ids", "".join(p + "\n" for p in roster_people()))
        self.env = {**os.environ, "PATH": f"{self.bin}{os.pathsep}{os.environ['PATH']}",
                    "FAKE_WORLD": str(self.world), "FAKE_ROOT": str(self.root),
                    "IEM_PROVISION_ROOT": str(self.root), "IEM_VERIFY_ROOT": str(self.root),
                    "TMPDIR": str(self.worktmp)}
        self.build_box()

    def build_box(self) -> None:
        r = self.root
        # The programs sudo-lines.txt names, where sudo's secure_path finds them.
        for program in self.template_programs():
            write(r / ("usr/sbin" if program == "visudo" else "usr/bin") / program, "#!/bin/sh\n", 0o755)
        write(r / "usr/local/bin/dantesync", "#!/bin/sh\n", 0o755)
        write(r / "etc/systemd/system/dantesync.service", "[Service]\nUser=root\nExecStart=/usr/local/bin/dantesync\n")
        write(r / "etc/dantesync/config.json", json.dumps({"ntp_server": NTP, "ntp_server_mode": {"enabled": False}}))
        # What install-dmdns.sh leaves; the stack is stopped, so nothing is linked (#179).
        write(r / "fake-hub.json", json.dumps({"health": "ok", "apps": []}))
        write(r / "etc/iemmixer/iem-dante.env", f"IEM_DANTE_IFACE={IFACE}\n")
        (r / "etc/iemmixer").chmod(0o755)
        for unit in STACK:
            write(r / "etc/systemd/system" / unit, "[Service]\nExecStart=/opt/iemmixer/bin/iem-engine run\n")
            write(r / "etc/systemd/system" / f"{unit}.d" / "10-user.conf", f"[Service]\nUser={ADMIN}\n")
        # Phase C's state, all the admin's: the server's secrets (0600 in a
        # 0775 folder, the admin's umask), its site, roster status, push
        # subscriptions and lineups, the engine's persistence, the device's
        # state file and its phase B copy.
        secrets = r / "var/lib/iemmixer/site/secrets"
        for leaf in (*PHASE_C_PINS, "jwt_secret", "vapid_private"):
            write(secrets / leaf, f"synthetic {leaf}\n", 0o600)
        for rel, mode in (("site/iemmixer.toml", 0o644), ("site/roster.toml", 0o644),
                          ("site/roster.status.json", 0o644), ("site/push_subscriptions.json", 0o600),
                          ("site/push_subs_v2_migrated", 0o644), ("site/lineups/active.json", 0o644),
                          ("site/lineups/lineup1/customizations/member1.json", 0o644),
                          ("engine/current.json", 0o644), ("engine/gen-1-r1.json", 0o644)):
            write(r / "var/lib/iemmixer" / rel, f"synthetic {rel}\n", mode)
        for leaf in ("state.toml", "state.toml.phase-b-32x16"):
            write(r / "var/lib/iem-dante" / leaf, f"synthetic {leaf}\n", 0o644)
        for rel, mode in (("var/lib/iemmixer", 0o755), ("var/lib/iem-dante", 0o755), ("var/lib/iemmixer/site", 0o755),
                          ("var/lib/iemmixer/site/secrets", 0o775)):
            (r / rel).chmod(mode)
        owners = {str(path.resolve()): f"{ADMIN} {ADMIN}"
                  for top in STATE_DIRS for path in (r / top, *(r / top).rglob("*"))}
        (r / "etc/sudoers.d").mkdir(parents=True)
        for card in (IFACE, OTHER, "lo"):
            (r / "sys/class/net" / card).mkdir(parents=True)
        units = {
            **{u: {"LoadState": "loaded", "UnitFileState": "disabled", "ActiveState": "inactive", "User": ADMIN,
                   "DropInPaths": f"/etc/systemd/system/{u}.d/10-user.conf"} for u in STACK},
            "dantesync.service": {"LoadState": "loaded", "UnitFileState": "disabled", "ActiveState": "inactive",
                                  "User": "root"},
            "dmdns.service": {"LoadState": "loaded", "UnitFileState": "enabled", "ActiveState": "active"},
        }
        # Phase C's deploy left the standalone device enabled on this box.
        units["iem-dante.service"]["UnitFileState"] = "enabled"
        self.save_db({
            "uid": "0", "user": ADMIN, "next_id": 990, "owners": owners,
            "passwd": {ADMIN: f"{ADMIN}:x:1000:1000::/home/{ADMIN}:/bin/bash", "root": "root:x:0:0::/root:/bin/bash"},
            "group": {ADMIN: f"{ADMIN}:x:1000:"},
            "units": units,
        })

    @staticmethod
    def template_programs() -> set[str]:
        return {command.split()[0] for _runas, command in template_lines() if not command.startswith("/")}

    # The world.

    def db(self) -> dict:
        return json.loads((self.world / "db.json").read_text(encoding="utf-8"))

    def save_db(self, db: dict) -> None:
        (self.world / "db.json").write_text(json.dumps(db, indent=1, sort_keys=True), encoding="utf-8")

    def set_unit(self, unit: str, **props: str) -> None:
        db = self.db()
        db["units"].setdefault(unit, {"LoadState": "loaded", "UnitFileState": "disabled",
                                      "ActiveState": "inactive"}).update(props)
        self.save_db(db)

    def set_owner(self, rel: str, owner: str) -> None:
        db = self.db()
        db["owners"][str((self.root / rel).resolve())] = owner
        self.save_db(db)

    def state(self) -> dict[str, tuple[int, str]]:
        """Every path of the stack's state folders, the folders included:
        (mode, 'owner group')."""
        owners, out = self.db()["owners"], {}
        for top in STATE_DIRS:
            for path in (self.root / top, *sorted((self.root / top).rglob("*"))):
                out[str(path.relative_to(self.root))] = (path.lstat().st_mode & 0o7777,
                                                         owners.get(str(path.resolve()), "root root"))
        return out

    def calls(self) -> list[dict]:
        log = self.world / "calls.log"
        if not log.exists():
            return []
        return [json.loads(line) for line in log.read_text(encoding="utf-8").splitlines()]

    def clear_calls(self) -> None:
        (self.world / "calls.log").unlink(missing_ok=True)

    def norm(self, arg: str) -> str:
        """A path in a logged call as the box sees it."""
        for prefix, shown in ((str(self.stage), "<stage>"), (str(self.worktmp), "<tmp>"), (str(self.root), "")):
            if arg.startswith(prefix + "/"):
                rest = arg[len(prefix):]
                return f"{shown}{rest}" if shown != "<tmp>" else "<tmp>"
        return arg

    def writes(self) -> list[list[str]]:
        return [[self.norm(a) for a in c["argv"]] for c in self.calls() if c["write"]]

    def tree(self) -> dict[str, tuple[int, bytes]]:
        """Every file under the root: (mode, bytes)."""
        out = {}
        for path in sorted(self.root.rglob("*")):
            if path.is_file():
                out[str(path.relative_to(self.root))] = (path.stat().st_mode, path.read_bytes())
        return out

    def snapshot(self) -> Path:
        saved = self.tmp / f"saved-{len(list(self.tmp.glob('saved-*')))}"
        shutil.copytree(self.root, saved / "root", symlinks=True)
        shutil.copyfile(self.world / "db.json", saved / "db.json")
        return saved

    def restore(self, saved: Path) -> None:
        shutil.rmtree(self.root)
        shutil.copytree(saved / "root", self.root, symlinks=True)
        shutil.copyfile(saved / "db.json", self.world / "db.json")
        self.clear_calls()

    # The scripts.

    def provision(self, *argv: str, **env: str) -> subprocess.CompletedProcess:
        args = list(argv) or ["--admin", ADMIN, "--ntp-file", str(self.stage / "ntp-server"),
                              "--roster-file", str(self.stage / "roster-ids"), "--iface", IFACE]
        return subprocess.run(["bash", str(self.stage / "provision-root.sh"), *args], env={**self.env, **env},
                              stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=120)

    def provisioned(self) -> subprocess.CompletedProcess:
        r = self.provision()
        self.assertEqual(r.returncode, 0, r.stderr)
        return r

    @staticmethod
    def steps(r: subprocess.CompletedProcess) -> dict[str, str]:
        out = {}
        for line in r.stdout.splitlines():
            m = re.fullmatch(r"([a-z_-]+) (changed|unchanged)", line)
            if m:
                out[m.group(1)] = m.group(2)
        return out

    def deploy_units(self) -> None:
        """What deploy.sh installs: phase D's units, then daemon-reload."""
        for name in (*STACK, "iem-alarm@.service", "iem-restart-alarm@.service", "iem.slice"):
            shutil.copyfile(HERE / name, self.root / "etc/systemd/system" / name)
        self.run_fake("systemctl", "daemon-reload")

    def run_fake(self, name: str, *args: str) -> None:
        subprocess.run([str(self.bin / name), *args], env=self.env, check=True, capture_output=True)

    def verify(self, **env: str) -> subprocess.CompletedProcess:
        with open(VERIFY, "rb") as script:
            return subprocess.run([sys.executable, "-"], stdin=script, env={**self.env, **env},
                                  capture_output=True, text=True, timeout=120)

    def verify_line(self, r: subprocess.CompletedProcess) -> dict[str, int]:
        lines = r.stdout.strip().splitlines()
        self.assertEqual(len(lines), 1, r.stdout)
        return json.loads(lines[0])["verify"]


class ProvisionRootTests(World):
    def test_the_first_run_changes_every_step_in_order_and_starts_nothing_of_the_stack(self) -> None:
        r = self.provisioned()
        self.assertEqual(self.steps(r), {**{step: "changed" for step in STEPS}, "old-setup": "unchanged"})
        self.assertEqual(list(self.steps(r)), list(STEPS))
        tmp_install = ["install", "-D", "-m", "0644", "-o", "root", "-g", "root", "--", "<tmp>"]
        self.assertEqual(self.writes(), [
            ["groupadd", "--system", "iemmixer"],
            ["useradd", "--system", "--gid", "iemmixer", "--no-create-home", "--home-dir", "/nonexistent",
             "--shell", "/usr/sbin/nologin", "iemmixer"],
            ["usermod", "--append", "--groups", "iemmixer", ADMIN],
            ["install", "-d", "-m", "0700", "-o", "root", "-g", "root", "--", "/etc/credstore.encrypted"],
            ["install", "-d", "-m", "0700", "-o", "iemmixer", "-g", "iemmixer", "--", "/var/lib/iemmixer/mint"],
            ["install", "-d", "-m", "0750", "-o", "iemmixer", "-g", "iemmixer", "--", "/var/lib/iemmixer"],
            ["install", "-d", "-m", "0750", "-o", "iemmixer", "-g", "iemmixer", "--", "/var/lib/iem-dante"],
            CHOWN_STATE,
            ["systemd-creds", "encrypt", "--name=pepper", "--with-key=auto", "-",
             "/etc/credstore.encrypted/iemmixer-pepper"],
            ["systemctl", "daemon-reload"],
            [*tmp_install, BOX_SETTINGS],
            ["dante-box", "setup"],
            ["install", "-D", "-m", "0644", "-o", "root", "-g", "root", "--", "<stage>/dante-box.ref",
             "/etc/iemmixer/dante-box.ref"],
            ["systemctl", "disable", "iem-dante.service"],
            ["install", "-D", "-m", "0440", "-o", "root", "-g", "root", "--", "<tmp>",
             "/etc/sudoers.d/.iemmixer-gen3.new"],
        ])
        # Nothing of the stack started, stopped or restarted.
        for call in self.writes():
            if call[0] == "systemctl" and call[1] in ("start", "restart", "stop", "enable"):
                self.assertFalse(set(call) & set(STACK), call)
        # The files, byte for byte, with their modes and owners.
        r = self.root
        settings = tomllib.loads((r / BOX_SETTINGS.lstrip("/")).read_text(encoding="utf-8"))
        self.assertEqual(settings, {"dante_nic": IFACE, "program_group": "iemmixer", "programs": list(STACK)})
        self.assertEqual((r / BOX_LIB.lstrip("/") / "__main__.py").read_text(encoding="utf-8"), STANDIN_BOX)
        self.assertEqual((r / "etc/iemmixer/dante-box.ref").read_bytes(), (self.stage / "dante-box.ref").read_bytes())
        self.assertEqual((r / "etc/sudoers.d/iemmixer-gen3").stat().st_mode & 0o777, 0o440)
        self.assertFalse((r / "etc/sudoers.d/.iemmixer-gen3.new").exists())
        self.assertEqual((r / "etc/credstore.encrypted/iemmixer-pepper").stat().st_mode & 0o777, 0o600)
        self.assertEqual((r / "etc/credstore.encrypted").stat().st_mode & 0o777, 0o700)
        self.assertEqual((r / "var/lib/iemmixer/mint").stat().st_mode & 0o777, 0o700)
        self.assertEqual(self.db()["owners"][str((r / "var/lib/iemmixer/mint").resolve())], "iemmixer iemmixer")
        # Phase C's leftovers are gone; the band's other secrets stay.
        for unit in STACK:
            self.assertFalse((r / "etc/systemd/system" / f"{unit}.d").exists(), unit)
        secrets = r / "var/lib/iemmixer/site/secrets"
        self.assertEqual(sorted(p.name for p in secrets.iterdir()), ["jwt_secret", "vapid_private"])
        # The box's state.
        db = self.db()
        self.assertEqual(db["passwd"]["iemmixer"], "iemmixer:x:991:990::/nonexistent:/usr/sbin/nologin")
        self.assertEqual(db["group"]["iemmixer"], f"iemmixer:x:990:{ADMIN}")
        u = db["units"]
        for unit in STACK:
            self.assertEqual((u[unit]["UnitFileState"], u[unit]["ActiveState"], u[unit]["DropInPaths"]),
                             ("disabled", "inactive", ""), unit)

    def test_the_second_run_changes_nothing(self) -> None:
        self.provisioned()
        before = self.tree()
        self.clear_calls()
        r = self.provisioned()
        self.assertEqual(self.steps(r), {step: "unchanged" for step in STEPS})
        self.assertEqual(self.writes(), [])
        self.assertEqual(self.tree(), before)

    def test_phase_c_s_state_becomes_the_service_user_s(self) -> None:
        # Live on the box (#72 phase D): phase C ran the stack as the admin, so
        # its state was the admin's, and deploy --pins' `pin set-engineer` as
        # iemmixer could not write site/secrets (os error 13). systemd's
        # StateDirectory= takes a tree over only at a unit's start, and the
        # PINs are given before any.
        before = self.state()
        self.assertEqual({owner for _mode, owner in before.values()}, {f"{ADMIN} {ADMIN}"})
        r = self.provisioned()
        self.assertEqual(self.steps(r).get("state"), "changed")
        after = self.state()
        # Nothing deleted but phase C's test pepper and its PIN hashes (the
        # phase-c step); mint is the folders step's.
        gone = {f"var/lib/iemmixer/site/secrets/{leaf}" for leaf in PHASE_C_PINS}
        self.assertEqual(set(after), (set(before) - gone) | {"var/lib/iemmixer/mint"})
        self.assertEqual({owner for _mode, owner in after.values()}, {"iemmixer iemmixer"})
        # The two folders 0750 (the stack shares the group), every other mode
        # as it was: the secrets stay 0600.
        for path, (mode, _owner) in after.items():
            want = {"var/lib/iemmixer": 0o750, "var/lib/iem-dante": 0o750, "var/lib/iemmixer/mint": 0o700}
            self.assertEqual(mode, want.get(path, before.get(path, (None,))[0]), path)
        for leaf in ("jwt_secret", "vapid_private"):
            self.assertEqual(after[f"var/lib/iemmixer/site/secrets/{leaf}"][0], 0o600)
        # One question before the chown and the same one after it, never
        # through a link.
        state_calls = [[self.norm(a) for a in c["argv"]] for c in self.calls() if c["argv"][0] in ("find", "chown")]
        self.assertEqual(state_calls, [FIND_STATE, CHOWN_STATE, FIND_STATE])
        # A second run asks once and sends no chown.
        self.clear_calls()
        r = self.provisioned()
        self.assertEqual(self.steps(r).get("state"), "unchanged")
        self.assertEqual([c["argv"][0] for c in self.calls() if c["argv"][0] in ("find", "chown")], ["find"])
        self.assertEqual(self.writes(), [])
        self.assertEqual(self.state(), after)
        # A file of another user, or of the service user in another group, is
        # taken over again; nothing else is written.
        for owner in ("root root", "iemmixer root"):
            with self.subTest(owner=owner):
                self.set_owner("var/lib/iem-dante/state.toml", owner)
                self.clear_calls()
                r = self.provisioned()
                self.assertEqual(self.steps(r).get("state"), "changed")
                self.assertEqual(self.writes(), [CHOWN_STATE])
                self.assertEqual(self.state(), after)

    def test_the_band_s_pins_stay_when_no_test_pepper_lies_beside_them(self) -> None:
        # With the test pepper the PINs go too (made with it, the test above);
        # without it they are the band's.
        self.provisioned()
        pins = self.root / "var/lib/iemmixer/site/secrets/pins.json"
        write(pins, "the band's\n", 0o600)
        self.set_owner("var/lib/iemmixer/site/secrets/pins.json", "iemmixer iemmixer")
        self.assertEqual(self.steps(self.provisioned()).get("phase-c"), "unchanged")
        self.assertEqual(pins.read_text(), "the band's\n")

    def test_a_state_folder_that_is_a_link_is_refused_never_followed(self) -> None:
        elsewhere = self.root / "srv/zyxstate"
        elsewhere.parent.mkdir(parents=True)
        shutil.move(self.root / "var/lib/iem-dante", elsewhere)
        (self.root / "var/lib/iem-dante").symlink_to(elsewhere)
        r = self.provision()
        self.assertEqual(r.returncode, 1)
        self.assertIn("/var/lib/iem-dante is no folder", r.stderr)
        self.assertNotIn("state", self.steps(r))
        self.assertFalse([c for c in self.writes() if c[0] == "chown" or c[-1].startswith("/var/lib/iem")
                          and c[-1] != "/var/lib/iemmixer/mint"])

    def test_the_pepper_is_made_once_never_overwritten_and_its_bytes_go_nowhere(self) -> None:
        r = self.provisioned()
        data = bytes.fromhex((self.world / "creds-input.hex").read_text())
        self.assertEqual(len(data), 32)
        credential = self.root / "etc/credstore.encrypted/iemmixer-pepper"
        sealed = credential.read_bytes()
        self.assertEqual(sealed, b"FAKE-SEALED " + hashlib.sha256(data).hexdigest().encode() + b"\n")
        # Its bytes are in no file under the root, on no command line, in no
        # output (raw or hex).
        for path in self.root.rglob("*"):
            if path.is_file():
                self.assertNotIn(data, path.read_bytes(), path)
        calls = (self.world / "calls.log").read_bytes()
        self.assertNotIn(data.hex().encode(), calls)
        self.assertNotIn(json.dumps(data.decode("latin-1"))[1:-1].encode(), calls)
        self.assertNotIn(data.hex(), r.stdout + r.stderr)
        # Never made again, never overwritten: a second run, and a run on a
        # box whose credential came another way.
        self.clear_calls()
        self.provisioned()
        self.assertEqual(credential.read_bytes(), sealed)
        credential.write_bytes(b"another credential\n")
        self.provisioned()
        self.assertEqual(credential.read_bytes(), b"another credential\n")
        self.assertFalse([c for c in self.writes() if c[0] == "systemd-creds"])

    def test_an_empty_or_open_credential_is_refused_never_overwritten(self) -> None:
        credential = self.root / "etc/credstore.encrypted/iemmixer-pepper"
        write(credential, b"", 0o600)
        r = self.provision()
        self.assertEqual(r.returncode, 1)
        self.assertIn("never overwritten", r.stderr)
        self.assertEqual(credential.read_bytes(), b"")
        self.assertFalse([c for c in self.writes() if c[0] == "systemd-creds"])
        write(credential, b"sealed elsewhere\n", 0o644)
        r = self.provision()
        self.assertEqual(r.returncode, 1)
        self.assertIn("is 644 root, not 600 root", r.stderr)
        self.assertEqual(credential.read_bytes(), b"sealed elsewhere\n")

    def test_refusals_change_nothing(self) -> None:
        def no_dantesync() -> None:
            (self.root / "usr/local/bin/dantesync").unlink()

        def other_ntp() -> None:
            write(self.root / "etc/dantesync/config.json", json.dumps({"ntp_server": "other-master.test"}))

        def not_json() -> None:
            write(self.root / "etc/dantesync/config.json", "{not json")

        def not_root() -> None:
            db = self.db()
            db["uid"] = "1000"
            self.save_db(db)

        cases = [
            (not_root, "not root"),
            (no_dantesync, "dantesync is not installed"),
            (other_ntp, "a follower of another NTP server"),
            (not_json, "cannot be read (JSONDecodeError)"),
            (lambda: self.set_unit("iem-engine.service", ActiveState="active"), "iem-engine.service is active"),
            (lambda: self.set_unit("iem-dante.service", ActiveState="activating"), "iem-dante.service is activating"),
            (lambda: write(self.root / "etc/iemmixer/iem-dante.env", f"IEM_DANTE_IFACE={OTHER}\n"),
             "--iface is not the Dante card the deploy wrote"),
            (lambda: shutil.rmtree(self.root / "sys/class/net" / IFACE), "--iface names no network card of the box"),
            (lambda: write(self.stage / "dante-box.ref", "v9.9.9 " + "0" * 64 + "\n"),
             "is not the release dante-box.ref pins"),
            (lambda: write(self.stage / "dante-box.ref", "v9.9.9\n"), "dante-box.ref is not one line"),
            (lambda: write(self.root / "proc/self/mountinfo",
                           "20 1 0:20 / / rw - overlay overlayroot rw\n21 20 8:2 / /media/root-ro ro - ext4 /dev/x ro\n"),
             "the root is the read-only overlay"),
        ]
        saved, ref = self.snapshot(), (self.stage / "dante-box.ref").read_text(encoding="utf-8")
        for change, want in cases:
            with self.subTest(want=want):
                self.restore(saved)
                write(self.stage / "dante-box.ref", ref)
                change()
                before, db = self.tree(), self.db()
                r = self.provision()
                self.assertEqual(r.returncode, 1, r.stdout)
                self.assertIn(want, r.stderr)
                self.assertIn("nothing changed", r.stderr)
                self.assertEqual(self.writes(), [])
                self.assertEqual(self.tree(), before)
                self.assertEqual(self.db(), db)
                self.assertEqual(self.steps(r), {})

    def test_a_bad_command_line_is_exit_2_and_changes_nothing(self) -> None:
        ntp, roster = str(self.stage / "ntp-server"), str(self.stage / "roster-ids")
        cases = [
            [],
            ["--admin", ADMIN, "--ntp-file", ntp],
            ["--admin", ADMIN, "--ntp-file", ntp, "--roster-file", roster],
            ["--admin", ADMIN, "--ntp-file", ntp, "--roster-file", roster, "--iface", "eth 9"],
            ["--admin", "root", "--ntp-file", ntp, "--roster-file", roster, "--iface", IFACE],
            ["--admin", "iemmixer", "--ntp-file", ntp, "--roster-file", roster, "--iface", IFACE],
            ["--admin", "Bad Name", "--ntp-file", ntp, "--roster-file", roster, "--iface", IFACE],
            ["--admin", ADMIN, "--ntp-file", str(self.tmp / "missing"), "--roster-file", roster, "--iface", IFACE],
            ["--admin", ADMIN, "--ntp-file", ntp, "--roster-file", roster, "--iface", IFACE, "--extra"],
        ]
        for argv in cases:
            with self.subTest(argv=argv):
                self.clear_calls()
                r = self.provision(*argv) if argv else subprocess.run(
                    ["bash", str(self.stage / "provision-root.sh")], env=self.env, capture_output=True, text=True)
                self.assertEqual(r.returncode, 2, r.stderr)
                self.assertEqual(self.calls(), [])
        write(self.stage / "roster-ids", "member1\nnot an id\n")
        r = self.provision()
        self.assertEqual(r.returncode, 2)
        self.assertIn("not a plain member id", r.stderr)

    def test_the_card_s_name_comes_before_the_first_deploy(self) -> None:
        (self.root / "etc/iemmixer/iem-dante.env").unlink()
        r = self.provisioned()
        self.assertEqual(self.steps(r)["dante-box"], "changed")
        self.assertIn(f'dante_nic = "{IFACE}"', (self.root / BOX_SETTINGS.lstrip("/")).read_text(encoding="utf-8"))

    def old_setup(self) -> None:
        for rel in OLD_FILES:
            write(self.root / rel, f"synthetic {rel}\n")
        for unit in OLD_UNITS:
            self.set_unit(unit, UnitFileState="enabled", ActiveState="active")

    def test_what_our_own_steps_left_goes_once_dante_box_is_set_up(self) -> None:
        # Two boot units that set the same card, two display rules, two units
        # that load the same mDNS table: one of each stays (#210).
        self.old_setup()
        (self.root / OLD_FILES[2]).unlink()
        (self.root / OLD_FILES[2]).symlink_to("/nonexistent")
        r = self.provisioned()
        self.assertEqual(self.steps(r)["old-setup"], "changed")
        for rel in OLD_FILES:
            self.assertFalse(os.path.lexists(self.root / rel), rel)
        writes = self.writes()
        for unit in OLD_UNITS:
            self.assertLess(writes.index(["dante-box", "setup"]), writes.index(["systemctl", "disable", "--now", unit]))
            self.assertNotEqual(self.db()["units"][unit]["UnitFileState"], "enabled")
        self.clear_calls()
        self.assertEqual(self.steps(self.provisioned())["old-setup"], "unchanged")

    def test_a_setup_that_fails_fails_the_run_and_leaves_the_old_one_whole(self) -> None:
        # The next boot then sets the card's values as before; dante-box may
        # have enabled its own unit already, and two at once would build the
        # card's queues over each other: ours goes first (the review of #210).
        self.old_setup()
        r = self.provision(FAKE_BOX_FAILS="1")
        self.assertEqual(r.returncode, 1)
        self.assertIn("dante-box setup failed (exit 1, above)", r.stderr)
        self.assertIn("  dante-box: boot: after its change still: <card> has no NAPI thread", r.stdout)
        self.assertNotIn("dante-box", self.steps(r))
        for rel in OLD_FILES:
            self.assertTrue((self.root / rel).is_file(), rel)
        self.assertEqual(self.db()["units"]["iem-napi.service"]["UnitFileState"], "enabled")
        order = self.root / "etc/systemd/system/iem-napi.service.d/10-before-dante-box.conf"
        self.assertEqual(order.read_text(encoding="utf-8"), "[Unit]\nBefore=dstack-box.service\n")
        writes = self.writes()
        self.assertLess(writes.index(["systemctl", "daemon-reload"], writes.index([
            "install", "-D", "-m", "0644", "-o", "root", "-g", "root", "--", "<tmp>",
            "/etc/systemd/system/iem-napi.service.d/10-before-dante-box.conf"])), writes.index(["dante-box", "setup"]))
        self.assertEqual(self.steps(self.provisioned())["old-setup"], "changed")
        self.assertFalse(order.parent.exists())
        # The pin is the drift's word for what is set up: only after it worked.

    def test_a_box_serving_the_band_stays_enabled_at_boot(self) -> None:
        # Provisioning the serving box on 2026-11-01 (#72) disabled the engine
        # and the server: the next reboot would have left the band silent.
        self.provisioned()
        for unit in ("iem-engine.service", "iem-server.service"):
            self.set_unit(unit, UnitFileState="enabled")
        self.set_unit("iem-dante.service", UnitFileState="enabled")
        self.clear_calls()
        r = self.provisioned()
        self.assertEqual(self.steps(r)["stack"], "changed")
        self.assertEqual(self.writes(), [["systemctl", "disable", "iem-dante.service"]])

    def test_no_site_value_is_printed(self) -> None:
        r = self.provisioned()
        self.assertIn("  boot: <card> has no packet threads", r.stdout)
        self.assertIn("  note: <card> is another card\n", r.stdout)
        r2 = self.provision()
        for out in (r.stdout + r.stderr, r2.stdout + r2.stderr):
            for value in (NTP, ADMIN, IFACE):
                self.assertNotIn(value, out)


class SudoersTests(World):
    def sudoers_rules(self, path: Path) -> list[tuple[str, str, str]]:
        """(user, runas, command) of every rule, as sudo's own parser reads it."""
        cvtsudoers = shutil.which("cvtsudoers") or "/usr/bin/cvtsudoers"
        r = subprocess.run([cvtsudoers, "-f", "json", str(path)], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        rules = []
        for spec in json.loads(r.stdout)["User_Specs"]:
            users = [u["username"] for u in spec["User_List"]]
            for cmnd in spec["Cmnd_Specs"]:
                self.assertEqual(cmnd["Options"], [{"authenticate": False}])
                runas = [u["username"] for u in cmnd["runasusers"]]
                for c in cmnd["Commands"]:
                    rules.append((users[0], runas[0], c["command"]))
                self.assertEqual((len(users), len(runas)), (1, 1))
        return rules

    def real_visudo(self, path: Path) -> subprocess.CompletedProcess:
        visudo = next((p for p in ("/usr/sbin/visudo", "/usr/bin/visudo", "/sbin/visudo") if os.access(p, os.X_OK)),
                      None)
        self.assertIsNotNone(visudo, "this machine has no visudo; CI's runner has it")
        return subprocess.run([visudo, "-cf", str(path)], capture_output=True, text=True)

    def test_every_line_of_the_template_is_in_the_sudoers_file(self) -> None:
        self.provisioned()
        sudoers = self.root / "etc/sudoers.d/iemmixer-gen3"
        self.assertEqual(self.real_visudo(sudoers).returncode, 0)
        want = []
        for runas, command in template_lines():
            for text in sorted(expand(command)):
                program, _, args = text.partition(" ")
                if not program.startswith("/"):
                    program = ("/usr/sbin/" if program == "visudo" else "/usr/bin/") + program
                want.append((ADMIN, runas, f"{program} {args}"))
        rules = self.sudoers_rules(sudoers)
        self.assertEqual(sorted(rules), sorted(set(want)))
        self.assertEqual(len(rules), len(set(rules)), "a rule twice")
        # The PIN commands' '=' and ':' are escaped as sudoers needs them.
        self.assertIn(r"--property\=LoadCredentialEncrypted\=pepper\:/etc/credstore.encrypted/iemmixer-pepper",
                      sudoers.read_text(encoding="utf-8"))
        # Live 3's by-hand lines are in the template.
        lines = set(template_lines())
        self.assertIn(("root", "systemctl restart iem-engine"), lines)
        self.assertIn(("root", "systemctl reboot"), lines)

    def test_the_rule_escapes_what_sudoers_reads_as_syntax_and_a_bare_command_takes_no_arguments(self) -> None:
        write(self.stage / "sudo-lines.txt", "# a synthetic template\n\n"
              "root | systemctl show --property=Id,User a:b#c\n"
              "iemmixer | cat [x]*?!^\n"
              "root | /opt/zyx/bin/tool\n"
              "root | stat -c %a.%U.%s /x/{slot}\n")
        self.provisioned()
        sudoers = self.root / "etc/sudoers.d/iemmixer-gen3"
        self.assertEqual(self.real_visudo(sudoers).returncode, 0)
        self.assertEqual(self.sudoers_rules(sudoers), [
            (ADMIN, "root", "/usr/bin/systemctl show --property=Id,User a:b#c"),
            (ADMIN, "iemmixer", r"/usr/bin/cat \[x\]\*\?\!\^"),
            (ADMIN, "root", '/opt/zyx/bin/tool ""'),
            (ADMIN, "root", "/usr/bin/stat -c %a.%U.%s /x/a"),
            (ADMIN, "root", "/usr/bin/stat -c %a.%U.%s /x/b"),
        ])

    def test_a_template_the_rule_cannot_be_made_from_is_refused_with_nothing_changed(self) -> None:
        cases = [
            ("root | zyxtool --now\n", "names zyxtool, which is in none of sudo's secure_path folders"),
            ("root | cat {nothing}\n", "a placeholder that is none of"),
            ("admin | cat x\n", "runs a command as neither root nor iemmixer"),
            ("root | cat 'x y'\n", "a quote or a backslash"),
            ("root cat x\n", "not '<runas> | <command>'"),
        ]
        for text, want in cases:
            with self.subTest(want=want):
                write(self.stage / "sudo-lines.txt", text)
                before = self.tree()
                self.clear_calls()
                r = self.provision()
                self.assertEqual(r.returncode, 1, r.stdout)
                self.assertIn(want, r.stderr)
                self.assertIn("nothing changed", r.stderr)
                self.assertEqual(self.writes(), [])
                self.assertEqual(self.tree(), before)


class VerifyTests(World):
    def good_box(self) -> None:
        self.provisioned()
        self.deploy_units()
        self.clear_calls()

    def test_a_provisioned_and_deployed_box_passes(self) -> None:
        self.good_box()
        r = self.verify(FAKE_TPM2_RC="0")
        self.assertEqual(r.returncode, 0, r.stderr)
        line = self.verify_line(r)
        self.assertEqual(line, {"pass": 1, **{check: 1 for check in CHECKS}, "tpm2": 1, "realtime_running": 1,
                                "root_protected": 0})
        self.assertEqual(r.stderr, "")
        # Read only: no call it made changes anything.
        self.assertEqual(self.writes(), [])
        self.assertEqual(self.verify_line(self.verify())["tpm2"], 0)

    def test_each_check_fails_alone_naming_itself(self) -> None:
        self.good_box()
        saved = self.snapshot()

        def db_change(change):
            def apply() -> None:
                db = self.db()
                change(db)
                self.save_db(db)
            return apply

        def unit(name: str, **props: str):
            return db_change(lambda db: db["units"][name].update(props))

        def drop_in() -> None:
            write(self.root / "etc/systemd/system/iem-server.service.d/10-user.conf", f"[Service]\nUser={ADMIN}\n")
            self.run_fake("systemctl", "daemon-reload")

        def test_pepper() -> None:
            # The service user's own file: only no_test_pepper fails.
            write(self.root / "var/lib/iemmixer/site/secrets/pepper.test", "x\n")
            self.set_owner("var/lib/iemmixer/site/secrets/pepper.test", "iemmixer iemmixer")

        cases = {
            "user": (db_change(lambda db: db["group"].update(iemmixer="iemmixer:x:990:")),
                     "the admin is not in the group iemmixer"),
            "units": (drop_in, "iem-server.service does not run as iemmixer"),
            "boot": (unit("iem-dante.service", UnitFileState="enabled"), "iem-dante.service is enabled at boot"),
            "sudoers": (lambda: (self.root / "etc/sudoers.d/iemmixer-gen3").unlink(), "sudo -n visudo -c fails"),
            "pepper": (lambda: (self.root / "etc/credstore.encrypted/iemmixer-pepper").chmod(0o644),
                       "the pepper's credential is not 600 root"),
            "no_test_pepper": (test_pepper, "a plain test pepper is on the box"),
            "state": (lambda: self.set_owner("var/lib/iem-dante/state.toml", f"{ADMIN} {ADMIN}"),
                      "a file of the stack's state is not the service user's"),
            "dante_box": (db_change(lambda db: db.update(box_fails=["journal", "boot"])),
                          "dante-box check: FAIL journal, boot (the lines: sudo python3 -I -B "
                          "/usr/local/lib/dstack/dante-box check)"),
            "mdns_hub": (unit("iem-engine.service", ActiveState="active"),
                         "the engine's device does not use dmdns (it moves to it within 10 s: read again)"),
        }
        self.assertEqual(sorted(cases), sorted(CHECKS))
        for check, (change, reason) in cases.items():
            with self.subTest(check=check):
                self.restore(saved)
                change()
                r = self.verify()
                self.assertEqual(r.returncode, 1, r.stdout)
                line = self.verify_line(r)
                self.assertEqual({k: v for k, v in line.items() if v == 0 and k not in INFO},
                                 {"pass": 0, check: 0})
                self.assertEqual(r.stderr.splitlines(), [f"verify_box: {check}: {reason}"])
                self.assertNotIn("ethz", r.stdout + r.stderr)

    def test_more_ways_each_check_fails(self) -> None:
        self.good_box()
        saved = self.snapshot()

        def unit(name: str, **props: str):
            return lambda: self.set_unit(name, **props)

        def box_says(**answers):
            return lambda: self.save_db({**self.db(), **answers})

        silent = "dante-box check gave no whole answer (exit 1)"
        cases = [
            ("dante_box", box_says(box_silent=True), silent),
            ("dante_box", lambda: write(self.root / "etc/iemmixer/iem-dante.env", f"IEM_DANTE_IFACE={OTHER}\n"),
             "dante-box sets another card than the engine's"),
            ("dante_box", box_says(box_ends=True), silent),
            ("dante_box", lambda: shutil.rmtree(self.root / BOX_LIB.lstrip("/")), silent),
            ("units", lambda: (self.root / "etc/systemd/system/iem-alarm@.service").unlink(),
             "iem-alarm@.service is not installed"),
            ("units", lambda: (self.root / "etc/systemd/system/iem-restart-alarm@.service").unlink(),
             "iem-restart-alarm@.service is not installed"),
            ("units", lambda: write(self.root / "etc/systemd/system/iem-restart-alarm@.service",
                                    "[Service]\nUser=root\n"),
             "iem-restart-alarm@.service does not run as iemmixer"),
            ("units", lambda: (self.root / "etc/systemd/system/iem.slice").unlink(), "iem.slice is not installed"),
            ("units", lambda: write(self.root / "etc/systemd/system/iem.slice", "[Slice]\nCPUWeight=100\n"),
             "iem.slice does not weigh 1000"),
            # The tunnel comes from its own installer: judged where it is installed.
            ("units", lambda: write(self.root / "etc/systemd/system/iem-tunnel.service", "[Service]\nDynamicUser=yes\n"),
             "iem-tunnel.service is not in iem.slice"),
            ("units", lambda: write(self.root / "etc/systemd/system/iem-server.service",
                                    "[Service]\nUser=iemmixer\n"), "iem-server.service is not in iem.slice"),
            ("units", unit("iem-dante.service", LoadState="not-found"), "iem-dante.service is not installed"),
            ("units", lambda: write(self.root / "etc/systemd/system/iem-engine.service",
                                    "[Service]\nAmbientCapabilities=CAP_NET_RAW\n"),
             "iem-engine.service cannot bind PTP's UDP 319"),
            ("user", db_set_passwd(self, "iemmixer:x:991:990::/nonexistent:/bin/bash"), "the service user can log in"),
            ("pepper", lambda: (self.root / "etc/credstore.encrypted/iemmixer-pepper").unlink(),
             "the pepper's credential is not there (sudo -n stat)"),
            ("state", lambda: self.set_owner("var/lib/iemmixer/site/secrets/jwt_secret", "iemmixer root"),
             "a file of the stack's state is not the service user's"),
            ("state", lambda: write(self.root / "var/lib/iemmixer/engine/backup.json", "x\n"),
             "a file of the stack's state is not the service user's"),
            ("state", lambda: self.set_owner("var/lib/iemmixer", f"{ADMIN} {ADMIN}"),
             "a file of the stack's state is not the service user's"),
            ("state", lambda: shutil.rmtree(self.root / "var/lib/iem-dante"),
             "the stack's state folders cannot be searched (sudo -n find)"),
            ("mdns_hub", unit("dmdns.service", UnitFileState="disabled"),
             "dmdns is not enabled and active (install-dmdns.sh)"),
            ("mdns_hub", unit("dmdns.service", ActiveState="activating"),
             "dmdns is not enabled and active (install-dmdns.sh)"),
            ("mdns_hub", lambda: (self.root / "fake-hub.json").unlink(), "dmdns does not answer its status"),
            ("mdns_hub", lambda: write(self.root / "fake-hub.json", "<html>"),
             "could not be read (JSONDecodeError)"),
            ("mdns_hub", lambda: write(self.root / "fake-hub.json", "[]"), "dmdns's health is not ok"),
            ("mdns_hub", lambda: write(self.root / "fake-hub.json", '{"health":"bad","apps":["iem-engine"]}'),
             "dmdns's health is not ok"),
        ]
        for check, change, reason in cases:
            with self.subTest(reason=reason):
                self.restore(saved)
                change()
                r = self.verify()
                self.assertEqual(r.returncode, 1, r.stdout)
                self.assertEqual(self.verify_line(r)[check], 0)
                self.assertIn(f"verify_box: {check}: {reason}", r.stderr)

    def test_a_restart_that_is_due_is_information_never_a_failure(self) -> None:
        # Provision sets the boot state, the reboot after it runs it.
        self.good_box()
        for answers, passed, running in (({}, 1, 1), ({"box_restart": True}, 1, 0),
                                         ({"box_restart": True, "box_fails": ["boot"]}, 0, 0),
                                         ({"box_fails": ["boot"]}, 0, 1), ({"box_silent": True}, 0, 0)):
            with self.subTest(answers=answers):
                db = {k: x for k, x in self.db().items() if not k.startswith("box_")}
                self.save_db({**db, **answers})
                line = self.verify_line(self.verify())
                self.assertEqual((line["pass"], line["dante_box"], line["realtime_running"]), (passed, passed, running))

    def test_root_protected_is_1_only_on_the_overlay_with_the_state_on_data(self) -> None:
        # Information beside the checks (#155): harden-root.sh sets the
        # layout, the reboot after it runs it; verify passes either way.
        self.good_box()
        info = self.root / "proc/self/mountinfo"
        root = "20 1 0:20 / / rw - overlay overlayroot rw\n21 20 8:2 / /media/root-ro ro - ext4 /dev/x ro\n"
        data = ("22 20 8:3 / /data rw - ext4 /dev/y rw\n23 20 8:3 /iemmixer /var/lib/iemmixer rw - ext4 /dev/y rw\n"
                "24 20 8:3 /iem-dante /var/lib/iem-dante rw - ext4 /dev/y rw\n")
        cases = [
            (root + data, 1),
            (root + data.replace("/var/lib/iem-dante", "/var/lib/other"), 0),
            (root, 0),
            ("20 1 8:2 / / rw - ext4 /dev/x rw\n" + data, 0),
            ("garbage\n", 0),
        ]
        for text, want in cases:
            with self.subTest(mountinfo=text):
                write(info, text)
                r = self.verify()
                self.assertEqual(r.returncode, 0, r.stderr)
                line = self.verify_line(r)
                self.assertEqual((line["pass"], line["root_protected"]), (1, want))
        info.unlink()
        self.assertEqual(self.verify_line(self.verify())["root_protected"], 0)

    def test_a_running_engine_linked_to_the_mdns_hub_passes(self) -> None:
        self.good_box()
        self.set_unit("iem-engine.service", ActiveState="active")
        for apps, passes in ((["iem-engine", "dtray"], 1), (["dtray"], 0), ("iem-engine", 0), (None, 0)):
            with self.subTest(apps=apps):
                write(self.root / "fake-hub.json", json.dumps({"health": "ok", "apps": apps}))
                self.assertEqual(self.verify_line(self.verify())["mdns_hub"], passes)
        # The minute after an engine's start: its first lookups pass the box's
        # own mDNS cap, and the hub warns of the ones the cap dropped.
        # A lasting fault is a `warn` too: a hub that sends no lookup at all, a
        # record another device holds the name of (nobody finds ours by it).
        renamed = [{"record": "a", "now": "a (2)", "by": "b"}]
        for relayed, names, passes in ((40, [], 1), (0, [], 0), (40, renamed, 0)):
            write(self.root / "fake-hub.json", json.dumps({
                "health": "warn", "apps": ["iem-engine"], "renamed": names,
                "counts": {"queries_refused": 53, "relayed": relayed}}))
            with self.subTest(relayed=relayed, renamed=bool(names)):
                self.assertEqual(self.verify_line(self.verify())["mdns_hub"], passes)

    def test_before_the_first_phase_d_deploy_units_fails(self) -> None:
        # Phase C's units without their drop-ins name no user: verify says so
        # until deploy.sh installs the service user's units.
        self.provisioned()
        r = self.verify()
        self.assertEqual(r.returncode, 1)
        line = self.verify_line(r)
        self.assertEqual({k for k, v in line.items() if v == 0 and k not in INFO}, {"pass", "units"})
        self.assertIn("verify_box: units: iem-engine.service does not run as iemmixer", r.stderr)

    def test_every_sudo_line_verify_sends_is_in_the_template(self) -> None:
        self.good_box()
        self.verify()
        sent = [" ".join(c["argv"]) for c in self.calls() if c["argv"][0] == "sudo"]
        self.assertEqual(len(sent), 5)
        self.assertIn(f"sudo -n python3 -I -B {BOX_LIB} check", sent)
        self.assertIn(" ".join(["sudo", "-n", *FIND_STATE]), sent)
        allowed = {(runas, text) for runas, command in template_lines() for text in expand(command)}
        for runas, command, _listed in sudo_lines(sent):
            self.assertIn((runas, command), allowed, command)

    def test_the_line_names_no_value(self) -> None:
        self.good_box()
        self.save_db({**self.db(), "box_fails": ["boot"]})
        r = self.verify()
        for value in (ADMIN, IFACE, NTP):
            self.assertNotIn(value, r.stdout + r.stderr)
        line = self.verify_line(r)
        self.assertTrue(all(isinstance(v, int) for v in line.values()), line)
        self.assertEqual(list(line), ["pass", *CHECKS, *INFO])


def db_set_passwd(case: World, line: str):
    def apply() -> None:
        db = case.db()
        db["passwd"]["iemmixer"] = line
        case.save_db(db)
    return apply


# provision.sh's box: ssh and scp in a temporary folder (its home).
FAKE_SSH = r'''
import json, os, shutil, sys
box = os.environ["FAKE_BOX"]
args = sys.argv[1:]
data = sys.stdin.buffer.read() if not sys.stdin.isatty() else b""
with open(os.path.join(box, "calls.log"), "a", encoding="utf-8") as f:
    f.write(json.dumps({"argv": ["ssh"] + args, "stdin": data.decode("utf-8", "replace")}) + "\n")
while args and args[0] == "-o":
    args = args[2:]
cmd = " ".join(args[1:])
home = os.path.join(box, "home")
env = os.environ.get
if cmd == "id -un":
    print(env("FAKE_ADMIN", "boxadmin"))
elif cmd == "systemctl is-active iem-server iem-engine iem-dante":
    states = env("FAKE_STATES", "inactive inactive inactive").split()
    print("\n".join(states))
    sys.exit(0 if all(s == "active" for s in states) else 3)
elif cmd.startswith("mkdir -p "):
    os.makedirs(os.path.join(home, cmd.split()[-1]), exist_ok=True)
elif cmd.startswith("sudo -n bash .cache/iem-gen3-provision/provision-root.sh "):
    print("user changed")
    print("sudoers changed")
    sys.exit(int(env("FAKE_ROOT_RC", "0")))
elif cmd == "sudo -n bash .cache/iem-gen3-provision/harden-root.sh":
    print("grub unchanged")
    print("overlay unchanged")
    sys.exit(int(env("FAKE_HARDEN_RC", "0")))
elif cmd == "python3 -":
    print('{"verify":{"pass":1}}')
    sys.stderr.write(env("FAKE_VERIFY_ERR", ""))
    sys.exit(int(env("FAKE_VERIFY_RC", "0")))
else:
    sys.stderr.write("unexpected command: " + cmd + "\n")
    sys.exit(97)
'''

FAKE_SCP = r'''
import json, os, shutil, sys
box = os.environ["FAKE_BOX"]
args = sys.argv[1:]
with open(os.path.join(box, "calls.log"), "a", encoding="utf-8") as f:
    f.write(json.dumps({"argv": ["scp"] + args, "stdin": ""}) + "\n")
words = []
while args:
    if args[0] == "-o":
        args = args[2:]
    elif args[0] == "-q":
        args = args[1:]
    else:
        words.append(args.pop(0))
*sources, dest = words
folder = os.path.join(box, "home", dest.split(":", 1)[1])
for src in sources:
    shutil.copy(src, os.path.join(folder, os.path.basename(src)))
if os.environ.get("FAKE_FLAG_ON") == "scp":
    open(os.environ["IEMMIXER_EVENT_NOW"], "w").write("now\n")
'''

HOST = "tester@gen3.test"
BOX_ADMIN = "boxadmin"
STAGE = ".cache/iem-gen3-provision"


class ProvisionShTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.box = self.tmp / "box"
        (self.box / "home").mkdir(parents=True)
        bin_dir = self.tmp / "bin"
        bin_dir.mkdir()
        for name, body in (("ssh", FAKE_SSH), ("scp", FAKE_SCP)):
            p = bin_dir / name
            p.write_text(f"#!{sys.executable}\n{body}", encoding="utf-8")
            p.chmod(0o755)
        self.flag = self.tmp / "config" / "EVENT-NOW"
        self.flag.parent.mkdir()
        self.ops = self.tmp / "gen3-dantesync.json"
        self.ops.write_text(json.dumps({"ntp_server": NTP, "system": {"gm_allowlist": ["10.0.0.11"]}}),
                            encoding="utf-8")
        # dstack's releases over file:// and a pin of the stand-in's archive
        # (the seams DANTE_BOX_BASE and DANTE_BOX_REF).
        self.releases = self.tmp / "releases"
        self.archive = self.releases / "v9.9.9" / "dante-box-v9.9.9.tar.gz"
        self.archive.parent.mkdir(parents=True)
        self.archive.write_bytes(box_archive())
        self.ref = self.tmp / "dante-box.ref"
        self.ref.write_text(ref_of(box_archive()), encoding="utf-8")
        self.env = {**os.environ, "PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}", "FAKE_BOX": str(self.box),
                    "IEMMIXER_EVENT_NOW": str(self.flag), "DANTE_BOX_BASE": self.releases.as_uri(),
                    "DANTE_BOX_REF": str(self.ref)}

    def provision(self, *argv: str, **env: str) -> subprocess.CompletedProcess:
        args = list(argv) or ["--host", HOST, "--iface", IFACE, "--ntp-from", str(self.ops)]
        return subprocess.run(["bash", str(PROVISION), *args], env={**self.env, **env}, stdin=subprocess.DEVNULL,
                              capture_output=True, text=True, timeout=60)

    def calls(self) -> list[dict]:
        log = self.box / "calls.log"
        return [json.loads(line) for line in log.read_text().splitlines()] if log.exists() else []

    def remote(self) -> list[str]:
        out = []
        for call in self.calls():
            args = call["argv"][1:]
            if call["argv"][0] != "ssh":
                out.append("scp")
                continue
            while args and args[0] == "-o":
                args = args[2:]
            self.assertEqual(args[0], HOST)
            out.append(" ".join(args[1:]))
        return out

    def test_it_copies_runs_the_root_script_then_verify_and_exits_with_verify(self) -> None:
        r = self.provision()
        self.assertEqual(r.returncode, 0, r.stderr)
        root_line = (f"sudo -n bash {STAGE}/provision-root.sh --admin {BOX_ADMIN} --ntp-file {STAGE}/ntp-server "
                     f"--roster-file {STAGE}/roster-ids --iface {IFACE}")
        self.assertEqual(self.remote(), ["id -un", "systemctl is-active iem-server iem-engine iem-dante",
                                         f"mkdir -p {STAGE}", "scp", root_line,
                                         f"sudo -n bash {STAGE}/harden-root.sh", "python3 -"])
        self.assertTrue(all("BatchMode=yes" in c["argv"] for c in self.calls()))
        stage = self.box / "home" / STAGE
        for name in STAGE_FILES:
            self.assertEqual((stage / name).read_bytes(), (HERE / name).read_bytes(), name)
        self.assertEqual((stage / "ntp-server").read_text(), NTP + "\n")
        self.assertEqual((stage / "roster-ids").read_text().split(), roster_people())
        self.assertEqual((stage / ARCHIVE).read_bytes(), box_archive())
        self.assertEqual((stage / "dante-box.ref").read_text(), ref_of(box_archive()))
        for name in HARDCUT_FILES:
            self.assertEqual((stage / name).read_bytes(), (HERE / "hardcut" / name).read_bytes(), name)
        self.assertEqual(sorted(p.name for p in stage.iterdir()),
                         sorted([*STAGE_FILES, *HARDCUT_FILES, ARCHIVE, "dante-box.ref", "ntp-server", "roster-ids"]))
        self.assertIn("overlay unchanged", r.stdout)
        # verify_box.py goes to the box's python3 on stdin, nothing left there.
        self.assertEqual(self.calls()[-1]["stdin"], VERIFY.read_text(encoding="utf-8"))
        self.assertIn("user changed", r.stdout)
        self.assertIn('{"verify":{"pass":1}}', r.stdout)
        # No site value printed.
        for value in (NTP, BOX_ADMIN, IFACE, "10.0.0.11"):
            self.assertNotIn(value, r.stdout + r.stderr)
        # Its only sudos are the root scripts', which run on the admin's own
        # rule: they have no line in the template (it would be all of root).
        lines = sudo_lines(self.remote())
        self.assertEqual(lines, [("root", root_line[len("sudo -n "):], False),
                                 ("root", f"bash {STAGE}/harden-root.sh", False)])
        self.assertNotIn("bash", {command.split()[0] for _runas, command in template_lines()})
        # verify's exit is its own.
        for rc in ("1", "3"):
            r = self.provision(FAKE_VERIFY_RC=rc, FAKE_VERIFY_ERR="verify_box: units: x\n")
            self.assertEqual(r.returncode, int(rc))
            self.assertIn("verify_box: units", r.stderr)

    def test_the_band_roster_adds_its_ids_to_the_sudo_rule_s_members(self) -> None:
        # The box mints tokens for the band's own people (the
        # live gate's member), so the rule's {member} covers the band roster's
        # ids beside the test roster's, each once, never printed.
        band = self.tmp / "band-roster.toml"
        band.write_text('[[people]]\nid = "zyxband1"\n\n[[people]]\nid = "member1"\n', encoding="utf-8")
        self.assertIn("member1", roster_people())
        r = self.provision("--host", HOST, "--iface", IFACE, "--ntp-from", str(self.ops), "--band-roster", str(band))
        self.assertEqual(r.returncode, 0, r.stderr)
        stage = self.box / "home" / STAGE
        self.assertEqual((stage / "roster-ids").read_text().split(), [*roster_people(), "zyxband1"])
        self.assertNotIn("zyxband1", r.stdout + r.stderr)
        # A missing file or one without plain ids refuses before any call.
        for content, want in ((None, "--band-roster is not a file"),
                              ('[[people]]\nid = "not an id"\n', "ids could not be read"),
                              ("title = 1\n", "ids could not be read")):
            with self.subTest(want=want):
                (self.box / "calls.log").unlink(missing_ok=True)
                path = self.tmp / "missing.toml"
                if content is not None:
                    path = self.tmp / "bad-roster.toml"
                    path.write_text(content, encoding="utf-8")
                r = self.provision("--host", HOST, "--iface", IFACE, "--ntp-from", str(self.ops), "--band-roster", str(path))
                self.assertNotEqual(r.returncode, 0)
                self.assertIn(want, r.stderr)
                self.assertEqual(self.calls(), [])

    def test_the_pin_is_one_release_and_its_checksum(self) -> None:
        # v1.9.1 is the first that refuses a grub file which takes the cores back (dstack#741).
        tag, digest = BOX_REF.read_text(encoding="utf-8").split()
        self.assertEqual(BOX_REF.read_text(encoding="utf-8"), f"{tag} {digest}\n")
        self.assertGreaterEqual(tuple(map(int, tag[1:].split("."))), (1, 9, 1))
        self.assertRegex(digest, r"^[0-9a-f]{64}$")

    def test_the_pinned_release_speaks_as_we_read_it(self) -> None:
        """dstack's real archive at the pin (fetched: a fetch that fails fails
        this test): its checksum, our settings, and its `check` read by
        verify. It runs on this computer, which it only reads."""
        tag, digest = BOX_REF.read_text(encoding="utf-8").split()
        url = f"https://github.com/zbynekdrlik/dstack/releases/download/{tag}/dante-box-{tag}.tar.gz"
        with urllib.request.urlopen(url, timeout=60) as r:
            blob = r.read()
        self.assertEqual(hashlib.sha256(blob).hexdigest(), digest)
        with tarfile.open(fileobj=io.BytesIO(blob)) as tar:
            tar.extractall(self.tmp / "real", filter="data")
        settings = self.tmp / "box.toml"
        script = PROVISION.with_name("provision-root.sh").read_text(encoding="utf-8")
        rendered = script.split('cat > "$work/box.toml" << EOF\n')[1].split("\nEOF\n")[0].split("\n")
        names = ", ".join(f'"{u}"' for u in STACK)
        settings.write_text("\n".join(rendered[:-1]).replace("$iface", IFACE).replace("$SERVICE_USER", "iemmixer")
                            + f"\nprograms = [{names}]\n", encoding="utf-8")
        # As root it would be the same reading; the tests run as no root.
        driver = ("import sys; sys.path.insert(0, sys.argv[1]); import runpy; from box import System; "
                  "System.is_root = lambda self: True; "
                  "main = runpy.run_path(sys.argv[1] + '/__main__.py')['main']; "
                  "sys.exit(main(['--settings', sys.argv[2], 'check']))")
        real = subprocess.run([sys.executable, "-I", "-B", "-c", driver, str(self.tmp / "real/dante-box"), str(settings)],
                              capture_output=True, text=True, timeout=120)
        self.assertEqual(re.findall(r"^(?:ok|FAIL) +(\S+)$", real.stdout, re.M), list(BOX_STEPS), real.stderr)
        spec = importlib.util.spec_from_file_location("verify_box", VERIFY)
        verify = importlib.util.module_from_spec(spec)
        sys.modules["verify_box"] = verify
        self.addCleanup(sys.modules.pop, "verify_box")
        spec.loader.exec_module(verify)
        verify.run = lambda *argv, **kw: real
        # No card of that name here: a whole answer, and a failure by its name.
        with self.assertRaisesRegex(verify.Failed, r"^dante-box check: FAIL .*\bboot\b"):
            verify.check_dante_box(verify.Box())

    def test_an_archive_that_is_not_the_pinned_one_refuses_before_anything_is_sent(self) -> None:
        for change, want in (
                (lambda: self.archive.unlink(), "dante-box could not be fetched at v9.9.9"),
                (lambda: self.archive.write_bytes(b"other"), "is not the one dante-box.ref pins"),
                (lambda: self.ref.write_text("v9.9.9\n"), "dante-box.ref is not one line"),
        ):
            with self.subTest(want=want):
                self.archive.write_bytes(box_archive())
                (self.box / "calls.log").unlink(missing_ok=True)
                change()
                r = self.provision()
                self.assertEqual(r.returncode, 1, r.stderr)
                self.assertIn(want, r.stderr)
                self.assertIn("nothing was sent", r.stderr)
                self.assertEqual(self.calls(), [])

    def test_the_flag_refuses_before_any_call_and_right_before_the_root_script(self) -> None:
        self.flag.write_text("now\n")
        r = self.provision()
        self.assertEqual(r.returncode, 1)
        self.assertIn("an event is on", r.stderr)
        self.assertIn("nothing was sent", r.stderr)
        self.assertEqual(self.calls(), [])
        self.flag.unlink()
        r = self.provision(FAKE_FLAG_ON="scp")
        self.assertEqual(r.returncode, 1)
        self.assertIn("nothing changed on the box", r.stderr)
        self.assertEqual(self.remote()[-1], "scp")

    def test_a_running_stack_or_a_root_login_refuses_before_anything_is_sent(self) -> None:
        for states, want in (("active inactive inactive", "iem-server is 'active'"),
                             ("inactive inactive activating", "iem-dante is 'activating'"),
                             ("inactive deactivating inactive", "iem-engine is 'deactivating'")):
            with self.subTest(states=states):
                (self.box / "calls.log").unlink(missing_ok=True)
                r = self.provision(FAKE_STATES=states)
                self.assertEqual(r.returncode, 1)
                self.assertIn(want, r.stderr)
                self.assertIn("nothing was sent", r.stderr)
                self.assertEqual(self.remote(), ["id -un", "systemctl is-active iem-server iem-engine iem-dante"])
        (self.box / "calls.log").unlink()
        r = self.provision(FAKE_ADMIN="root")
        self.assertEqual(r.returncode, 1)
        self.assertIn("logs in as root", r.stderr)
        self.assertEqual(self.remote(), ["id -un"])

    def test_a_harden_script_that_fails_runs_no_verify(self) -> None:
        r = self.provision(FAKE_HARDEN_RC="1")
        self.assertEqual(r.returncode, 1)
        self.assertIn("harden-root.sh failed on the box", r.stderr)
        self.assertEqual(self.remote()[-1], f"sudo -n bash {STAGE}/harden-root.sh")

    def test_a_root_script_that_fails_runs_no_verify(self) -> None:
        r = self.provision(FAKE_ROOT_RC="1")
        self.assertEqual(r.returncode, 1)
        self.assertIn("provision-root.sh failed on the box", r.stderr)
        self.assertNotIn("python3 -", self.remote())

    def test_a_bad_command_line_or_ops_file_is_exit_2_with_nothing_sent(self) -> None:
        bad_json = self.tmp / "bad.json"
        bad_json.write_text("{not json", encoding="utf-8")
        no_ntp = self.tmp / "no-ntp.json"
        no_ntp.write_text(json.dumps({"ntp_server": " "}), encoding="utf-8")
        cases = [
            [],
            ["--host", HOST, "--iface", IFACE],
            ["--iface", IFACE, "--ntp-from", str(self.ops)],
            ["--host", HOST, "--ntp-from", str(self.ops)],
            ["--host", HOST, "--iface", "eth 9;x", "--ntp-from", str(self.ops)],
            ["--host", "-oProxyCommand=x", "--iface", IFACE, "--ntp-from", str(self.ops)],
            ["--host", HOST, "--iface", IFACE, "--ntp-from", str(self.tmp / "missing.json")],
            ["--host", HOST, "--iface", IFACE, "--ntp-from", str(bad_json)],
            ["--host", HOST, "--iface", IFACE, "--ntp-from", str(no_ntp)],
            ["--host", HOST, "--iface", IFACE, "--ntp-from", str(self.ops), "--now"],
        ]
        for argv in cases:
            with self.subTest(argv=argv):
                r = self.provision(*argv) if argv else subprocess.run(
                    ["bash", str(PROVISION)], env=self.env, capture_output=True, text=True)
                self.assertEqual(r.returncode, 2, r.stderr)
                self.assertEqual(self.calls(), [])
                self.assertNotIn(NTP, r.stderr)


if __name__ == "__main__":
    unittest.main()
