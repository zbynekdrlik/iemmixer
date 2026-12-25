"""Tests for the Gen 3 box's hard-cut layout (#155): iem-root (the read-only
root's writes on purpose) on a temporary lower root with a stand-in mount
table, `mount` and `grub-editenv` first on PATH; the initramfs split's
`plan` (repart-premount sourced as a library). Every value is synthetic (P6)."""
from __future__ import annotations

import importlib.machinery
import importlib.util
import os
import stat
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
HARDCUT = HERE / "hardcut"


def load_iem_root():
    loader = importlib.machinery.SourceFileLoader("iem_root", str(HARDCUT / "iem-root"))
    spec = importlib.util.spec_from_loader("iem_root", loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


MOUNTINFO_OVERLAY = """\
20 1 0:20 / / rw,relatime - overlay overlayroot rw,lowerdir={lower}
21 20 8:2 / {lower} ro,relatime - ext4 /dev/sda2 ro
22 20 8:3 / /data rw,noatime - ext4 /dev/sda3 rw
"""
MOUNTINFO_PLAIN = """\
20 1 8:2 / / rw,relatime - ext4 /dev/sda2 rw
22 20 8:3 / /data rw,noatime - ext4 /dev/sda3 rw
"""

# A stand-in grub-editenv: `<file> list|set k=v|unset k` on a plain k=v file.
GRUB_EDITENV = """#!/usr/bin/env python3
import sys
path, cmd, *args = sys.argv[1:]
try:
    lines = [l for l in open(path).read().splitlines() if l and not l.startswith("#")]
except FileNotFoundError:
    lines = []
env = dict(l.split("=", 1) for l in lines)
if cmd == "list":
    print("\\n".join(f"{k}={v}" for k, v in env.items()))
    sys.exit(0)
if cmd == "set":
    k, v = args[0].split("=", 1)
    env[k] = v
elif cmd == "unset":
    env.pop(args[0], None)
open(path, "w").write("".join(f"{k}={v}\\n" for k, v in env.items()))
with open(path + ".log", "a") as f:
    f.write(" ".join(sys.argv[2:]) + "\\n")
"""
MOUNT = """#!/bin/sh
echo "$*" >> "$FAKE_LOG"
case "$*" in *remount,ro*) [ -z "$FAKE_RO_FAILS" ] || exit 32 ;; esac
"""


class IemRootTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp())
        self.lower = self.tmp / "lower"
        self.lower.mkdir()
        self.mounts = self.tmp / "mountinfo"
        self.log = self.tmp / "mount.log"
        bin_dir = self.tmp / "bin"
        bin_dir.mkdir()
        for name, text in (("grub-editenv", GRUB_EDITENV), ("mount", MOUNT)):
            (bin_dir / name).write_text(text)
            (bin_dir / name).chmod(0o755)
        self.env = {**os.environ, "PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}",
                    "IEM_ROOT_LOWER": str(self.lower), "IEM_ROOT_MOUNTS": str(self.mounts), "FAKE_LOG": str(self.log)}
        self.overlay(True)
        self.mod = load_iem_root()
        self.mod.LOWER = self.lower
        self.mod.MOUNTS = self.mounts

    def tearDown(self) -> None:
        subprocess.run(["rm", "-rf", str(self.tmp)], check=True)

    def overlay(self, on: bool) -> None:
        text = MOUNTINFO_OVERLAY if on else MOUNTINFO_PLAIN
        self.mounts.write_text(text.format(lower=self.lower))

    def run_cli(self, *args: str) -> subprocess.CompletedProcess:
        return subprocess.run([sys.executable, "-I", str(HARDCUT / "iem-root"), *args], env=self.env,
                              capture_output=True, text=True, timeout=30)

    def test_status_reads_the_overlay(self) -> None:
        self.assertEqual(self.run_cli("status").stdout.strip(), "protected")
        self.overlay(False)
        self.assertEqual(self.run_cli("status").stdout.strip(), "writable")
        self.mounts.write_text(MOUNTINFO_OVERLAY.format(lower=self.lower).replace("ro,relatime", "rw,relatime"))
        self.assertEqual(self.run_cli("status").stdout.strip(), "lower-writable")

    def test_a_lower_that_stays_read_write_fails_the_persist_and_says_so(self) -> None:
        r = subprocess.run(
            [sys.executable, "-I", str(HARDCUT / "iem-root"), "persist", "/etc/systemd/system"],
            env={**self.env, "FAKE_RO_FAILS": "1"}, capture_output=True, text=True, timeout=30)
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("stays read-write", r.stderr)
        self.assertIn("reboot the box", r.stderr)
        self.assertEqual(self.log.read_text().count("remount,ro"), self.mod.RO_TRIES)

    def test_persist_refuses_paths_outside_the_allowed_folders(self) -> None:
        for path in ("/etc/passwd", "/opt/iemmixer/../../etc/shadow", "opt/iemmixer", "/opt/iemmixerx/bin",
                     "/opt/iemmixer/./bin"):
            r = self.run_cli("persist", path)
            self.assertEqual(r.returncode, 1, path)
            self.assertIn("iem-root:", r.stderr)
        self.assertFalse(self.log.exists(), "nothing was remounted")

    def test_persist_takes_the_two_binaries_and_nothing_beside_them(self) -> None:
        # dstack#602: dsync's binary is outside the stack's folders; without
        # it here the next boot brings the old version back.
        # The mDNS hub's too (#179).
        for path in ("/usr/local/bin/dantesync", "/usr/local/bin/dmdns"):
            self.assertEqual(self.mod.check_path(path), Path(path))
        for other in ("/usr/local/bin", "/usr/local/bin/dantesync-1.18.0", "/usr/local/bin/dantesync/x",
                      "/usr/local/bin/dmdns/x", "/usr/local/bin/dmdns-1.0.2",
                      "/usr/local/sbin/iem-root"):
            with self.assertRaises(self.mod.Refused, msg=other):
                self.mod.check_path(other)

    def test_the_command_line(self) -> None:
        self.assertEqual(self.run_cli().returncode, 2)
        self.assertEqual(self.run_cli("bogus").returncode, 2)
        self.assertEqual(self.run_cli("maint", "x").returncode, 2)
        self.assertEqual(self.run_cli("persist").returncode, 1)

    def tree(self) -> Path:
        live = self.tmp / "live"
        (live / "slot-b/bin").mkdir(parents=True)
        (live / "slot-b/bin/iem-engine").write_bytes(b"new engine")
        (live / "slot-b/bin/iem-engine").chmod(0o755)
        (live / "slot-b/bin/BUILD").write_text("sha\n")
        os.symlink("slot-b/bin", live / "bin")
        return live

    def test_copy_into_writes_files_and_links_and_keeps_what_the_lower_had(self) -> None:
        live = self.tree()
        target = self.lower / "opt/iemmixer"
        (target / "slot-a/bin").mkdir(parents=True)
        (target / "slot-a/bin/iem-engine").write_bytes(b"old engine")
        os.symlink("slot-a/bin", target / "bin")
        written = self.mod.copy_into(live, target)
        self.assertEqual(written, 3)
        self.assertEqual(os.readlink(target / "bin"), "slot-b/bin")
        self.assertEqual((target / "slot-b/bin/iem-engine").read_bytes(), b"new engine")
        self.assertEqual(stat.S_IMODE((target / "slot-b/bin/iem-engine").stat().st_mode), 0o755)
        self.assertEqual((target / "slot-a/bin/iem-engine").read_bytes(), b"old engine", "nothing deleted")
        self.assertEqual(list(target.rglob("*" + self.mod.SUFFIX)), [], "no temporary file left")
        self.assertEqual(self.mod.copy_into(live, target), 0, "a second copy writes nothing")

    def test_a_temporary_file_left_by_a_cut_is_replaced_and_never_copied(self) -> None:
        live = self.tree()
        (live / ("BUILD" + self.mod.SUFFIX)).write_text("half")
        target = self.lower / "opt/iemmixer"
        target.mkdir(parents=True)
        (target / "slot-b/bin").mkdir(parents=True)
        (target / "slot-b/bin" / ("BUILD" + self.mod.SUFFIX)).write_text("half")
        self.mod.copy_into(live, target)
        self.assertFalse((target / ("BUILD" + self.mod.SUFFIX)).exists())
        self.assertEqual((target / "slot-b/bin/BUILD").read_text(), "sha\n")
        self.assertFalse((target / "slot-b/bin" / ("BUILD" + self.mod.SUFFIX)).exists())

    def test_a_link_where_the_live_root_has_a_folder_is_refused(self) -> None:
        live = self.tree()
        target = self.lower / "opt/iemmixer"
        target.mkdir(parents=True)
        os.symlink("elsewhere", target / "slot-b")
        with self.assertRaises(self.mod.Refused):
            self.mod.copy_into(live, target)

    def test_persist_without_the_overlay_copies_nothing(self) -> None:
        self.overlay(False)
        r = self.run_cli("persist", "/etc/systemd/system")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("nothing to copy", r.stdout)
        self.assertFalse(self.log.exists())

    def test_persist_remounts_rw_then_ro_even_when_the_copy_fails(self) -> None:
        def boom():
            raise OSError("disk full")
        calls = []
        old = self.mod.subprocess.run
        self.mod.subprocess.run = lambda cmd, **kw: calls.append(cmd)
        try:
            with self.assertRaises(OSError):
                self.mod.with_lower_writable(boom)
        finally:
            self.mod.subprocess.run = old
        self.assertEqual([c[2] for c in calls], ["remount,rw", "remount,ro"])

    def test_a_failed_write_whose_lower_stays_read_write_names_both(self) -> None:
        def boom():
            raise OSError("disk full")
        calls = []
        old, old_wait = self.mod.subprocess.run, self.mod.RO_WAIT_S

        def run(cmd, **kw):
            calls.append(cmd[2])
            if cmd[2] == "remount,ro":
                raise subprocess.CalledProcessError(32, cmd)
        self.mod.subprocess.run, self.mod.RO_WAIT_S = run, 0
        try:
            with self.assertRaises(self.mod.Refused) as caught:
                self.mod.with_lower_writable(boom)
        finally:
            self.mod.subprocess.run, self.mod.RO_WAIT_S = old, old_wait
        self.assertIn("stays read-write", str(caught.exception))
        self.assertIn("disk full", str(caught.exception))
        self.assertEqual(calls, ["remount,rw"] + ["remount,ro"] * self.mod.RO_TRIES)

    def test_maint_and_clear_once_on_a_root_with_its_own_boot(self) -> None:
        env = self.lower / "boot/grub/grubenv"
        env.parent.mkdir(parents=True)
        env.write_text("saved_entry=rt\n")
        r = self.run_cli("maint")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("iem_once=overlayroot=disabled", env.read_text())
        self.assertIn("saved_entry=rt", env.read_text())
        self.assertEqual(self.log.read_text().split("\n")[:2], [f"-o remount,rw {self.lower}", f"-o remount,ro {self.lower}"])
        r = self.run_cli("clear-once")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertNotIn("iem_once", env.read_text())
        log_lines = self.log.read_text().splitlines()
        r = self.run_cli("clear-once")
        self.assertIn("nothing set", r.stdout)
        self.assertEqual(self.log.read_text().splitlines(), log_lines, "nothing set: no remount")


class PlanTests(unittest.TestCase):
    DUMP = """label: gpt
device: /dev/sda
unit: sectors

/dev/sda1 : start=        2048, size=     2097152, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B
/dev/sda2 : start=     2099200, size=   247457792, type=0FC63DAF-8483-4772-8E79-3D69D8477DE4
"""

    def plan(self, dump: str, node: str, gib: str) -> subprocess.CompletedProcess:
        script = f'IEM_REPART_LIB=1 . "{HARDCUT / "repart-premount"}"; plan "$1" "$2" "$3"'
        return subprocess.run(["sh", "-c", script, "sh", dump, node, gib], capture_output=True, text=True, timeout=10)

    def test_the_last_partition_shrinks_to_whole_gib(self) -> None:
        r = self.plan(self.DUMP, "/dev/sda2", "24")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout.strip(), f"2 2099200 {24 * 2097152} shrink")

    def test_refusals(self) -> None:
        cases = {
            ("/dev/sda2", "2x"): "no whole number",
            ("/dev/sda2", ""): "no whole number",
            ("/dev/sda9", "24"): "not in the partition table",
            ("/dev/sda1", "0"): "not the last partition",
            ("/dev/sda2", "119"): "fewer than",
        }
        for (node, gib), why in cases.items():
            r = self.plan(self.DUMP, node, gib)
            self.assertNotEqual(r.returncode, 0, (node, gib))
            self.assertIn(why, r.stderr, (node, gib))
        self.assertEqual(r.stdout, "")

    def test_a_root_already_at_its_size_and_last_runs_the_rest_of_the_split(self) -> None:
        # A cut after the partition's shrink, before the data partition.
        dump = self.DUMP.replace("size=   247457792", f"size=    {24 * 2097152}")
        r = self.plan(dump, "/dev/sda2", "24")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout.strip(), f"2 2099200 {24 * 2097152} shrink")

    def test_a_partition_after_a_root_at_its_size_is_the_one_to_format(self) -> None:
        # A cut after the data partition was made, before its mke2fs.
        dump = (self.DUMP.replace("size=   247457792", f"size=    {24 * 2097152}")
                + f"/dev/sda3 : start=    {2099200 + 24 * 2097152}, size=    1000, type=0FC63DAF\n")
        r = self.plan(dump, "/dev/sda2", "24")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout.strip(), f"2 2099200 {24 * 2097152} format /dev/sda3")
        # A root of another size with a partition after it is never touched.
        r = self.plan(dump, "/dev/sda2", "23")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("not the last partition", r.stderr)
        self.assertEqual(r.stdout, "")

    def test_sectors_follow_the_dump_s_sector_size(self) -> None:
        dump = self.DUMP.replace("unit: sectors", "unit: sectors\nsector-size: 4096")
        r = self.plan(dump, "/dev/sda2", "24")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout.strip(), f"2 2099200 {24 * 262144} shrink")
        r = self.plan(self.DUMP.replace("unit: sectors", "unit: sectors\nsector-size: 520"), "/dev/sda2", "24")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("sector size 520", r.stderr)

    # The tools the box's initramfs has (busybox's, the hook's; lsinitramfs,
    # 2026-12-16): no `head`. The split's first boot on the box failed for it.
    INITRAMFS_TOOLS = ("awk", "basename", "blkid", "cat", "cut", "dirname", "echo", "grep", "printf",
                       "readlink", "sed", "sh", "sleep", "sort", "tail", "test", "tr", "[", "uniq", "wc")

    def test_plan_needs_only_the_initramfs_s_tools(self) -> None:
        tools = Path(tempfile.mkdtemp())
        try:
            for name in self.INITRAMFS_TOOLS:
                found = shutil.which(name)
                if found:
                    (tools / name).symlink_to(found)
            dump = (self.DUMP.replace("size=   247457792", f"size=    {24 * 2097152}")
                    + f"/dev/sda3 : start=    {2099200 + 24 * 2097152}, size=    1000, type=0FC63DAF\n")
            script = f'IEM_REPART_LIB=1 . "{HARDCUT / "repart-premount"}"; plan "$1" "$2" "$3"'
            for d, want in ((dump, f"2 2099200 {24 * 2097152} format /dev/sda3"),
                            (self.DUMP.replace("unit: sectors", "unit: sectors\nsector-size: 4096"),
                             f"2 2099200 {24 * 262144} shrink")):
                r = subprocess.run([str(tools / "sh"), "-c", script, "sh", d, "/dev/sda2", "24"],
                                   capture_output=True, text=True, timeout=10, env={"PATH": str(tools)})
                self.assertEqual((r.returncode, r.stdout.strip(), r.stderr), (0, want, ""))
        finally:
            shutil.rmtree(tools)

    def test_an_nvme_node_reads_its_partition_number(self) -> None:
        dump = self.DUMP.replace("/dev/sda", "/dev/nvme0n1p")
        dump = dump.replace("/dev/nvme0n1p1 :", "/dev/nvme0n1p1 :").replace("device: /dev/nvme0n1p", "device: /dev/nvme0n1")
        r = self.plan(dump, "/dev/nvme0n1p2", "24")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertTrue(r.stdout.startswith("2 2099200 "))


def harden_lib(call: str) -> subprocess.CompletedProcess:
    """harden-root.sh's functions (IEM_HARDEN_LIB=1), then `call`."""
    script = f'IEM_HARDEN_LIB=1 source "{HARDCUT / "harden-root.sh"}"; {call}'
    return subprocess.run(["bash", "-c", script], capture_output=True, text=True, timeout=30)


# grub.cfg as update-grub writes it on the box (2026-12-16): grubenv loaded at
# the top, the saved entry inside the "Advanced options" submenu. A submenu
# sees only exported variables, so $iem_once there is empty unless exported.
GRUB_CFG_BOX = """if [ -s $prefix/grubenv ]; then
  set have_grubenv=true
  load_env
fi
{export}menuentry 'Ubuntu' {{
	linux /boot/vmlinuz root=UUID=x ro fsck.repair=yes $iem_once quiet
}}
submenu 'Advanced options for Ubuntu' {{
	menuentry 'Ubuntu, with Linux realtime' {{
		linux /boot/vmlinuz-realtime root=UUID=x ro fsck.repair=yes $iem_once quiet
	}}
}}
"""


class GrubOnceTests(unittest.TestCase):
    """#155 on the box: the split's words never reached the kernel, because
    the saved entry sits in a submenu and grub's submenu sees only exported
    variables (the VM booted the top entry, where it worked)."""

    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp())

    def tearDown(self) -> None:
        subprocess.run(["rm", "-rf", str(self.tmp)], check=True)

    def cfg_ok(self, text: str) -> int:
        cfg = self.tmp / "grub.cfg"
        cfg.write_text(text)
        return harden_lib(f'grub_cfg_ok "{cfg}"').returncode

    def test_the_grub_d_script_exports_the_one_boot_words(self) -> None:
        r = harden_lib("grub_once_script | sh")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout, "export iem_once\n")

    def test_grub_cfg_is_ready_only_with_the_words_exported_after_load_env(self) -> None:
        self.assertNotEqual(self.cfg_ok(GRUB_CFG_BOX.format(export="")), 0)
        self.assertEqual(self.cfg_ok(GRUB_CFG_BOX.format(export="export iem_once\n")), 0)
        before = "export iem_once\n" + GRUB_CFG_BOX.format(export="")
        self.assertNotEqual(self.cfg_ok(before), 0)
        no_words = GRUB_CFG_BOX.format(export="export iem_once\n").replace(" $iem_once", "")
        self.assertNotEqual(self.cfg_ok(no_words), 0)


class GrubEnvUnitsTests(unittest.TestCase):
    """#155 on the box: Ubuntu's grub2-common and grub-initrd-fallback run
    grub-editenv on /boot/grub/grubenv at every boot; under the overlay it
    fails (exit 1), so both units read failed at every protected boot. They
    are skipped while the overlay's lower is mounted (iem-root's LOWER) and
    run as before on a maintenance boot."""

    def test_both_units_skip_while_the_lower_is_mounted(self) -> None:
        r = harden_lib('printf "%s\\n" "${GRUB_ENV_UNITS[@]}"; echo ---; grub_env_dropin')
        self.assertEqual(r.returncode, 0, r.stderr)
        units, dropin = r.stdout.split("---\n")
        self.assertEqual(units.split(), ["grub2-common.service", "grub-initrd-fallback.service"])
        lower = load_iem_root().LOWER
        lines = [line for line in dropin.splitlines() if line and not line.startswith("#")]
        self.assertEqual(lines, ["[Unit]", f"ConditionPathIsMountPoint=!{lower}"])


if __name__ == "__main__":
    unittest.main()
