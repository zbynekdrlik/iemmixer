#!/usr/bin/env bash
set -euo pipefail
# The Gen 3 box's hard-cut layout (#155; rules in .claude/rules/gen3-new-box.md
# section 3): the box must survive any power cut, also one in the middle of a
# write. provision.sh stages it in the admin's ~/.cache/iem-gen3-provision
# beside iem-root, iem-root-once.service, repart-hook and repart-premount and
# runs it as root after provision-root.sh:
#
#   sudo -n bash .cache/iem-gen3-provision/harden-root.sh
#
# Idempotent, each step a line `<step> changed` or `<step> unchanged`. It
# never reboots; a step whose effect needs one says so (`reboot:` lines).
# Refused with nothing changed: not root, the root already the read-only
# overlay (`sudo iem-root maint`, reboot, then provision), a stack unit
# running.
#
# Steps, in order:
#   grub     /etc/default/grub.d/99-iemmixer-hardcut.cfg: `$iem_once` on the
#            kernel's command line (grub expands it from grubenv: the one-boot
#            words iem-root maint and the split below set, cleared at the boot
#            they apply to by iem-root-once.service), fsck.repair=yes, no
#            menu wait after a cut (GRUB_RECORDFAIL_TIMEOUT=0); update-grub
#            when it changed or the menu lacks `$iem_once`.
#   split    when the disk has no iem-data partition: the initramfs split
#            (fdisk installed, repart-hook and repart-premount as
#            /etc/initramfs-tools/{hooks,scripts/local-premount}/iem-repart,
#            update-initramfs for every kernel) and grubenv's
#            iem_once=iem.repart=ROOT_GIB: the next boot shrinks the root to
#            ROOT_GIB and makes the rest iem-data. The steps after it wait for
#            that boot (`split pending`).
#   data     /data (LABEL=iem-data, noatime) in fstab and mounted; each state
#            folder of the box (BINDS: the stack's, the device's, dantesync's
#            drift and config, fleetbackup's, remoteos-mcp's, the journal)
#            copied once to /data/<name> and bind-mounted over its path
#            (fstab, x-systemd.requires-mounts-for=/data); a folder the box
#            lacks is passed over, but the stack's two are made. The journal
#            restarted when its folder moved.
#   swap     /data/swapfile (the memory in whole GiB, 2 to 8) and
#            data-swapfile.swap (overlayroot comments out every swap file of
#            fstab, so a unit), on; the root's old /swapfile off, out of fstab
#            and deleted.
#   overlay  overlayroot installed, /etc/overlayroot.conf
#            `tmpfs:swap=1,recurse=0` (the root read-only, its writes in
#            memory; /data and /boot/efi stay as they are), /boot/efi mounted
#            ro, iem-root at /usr/local/sbin/iem-root, iem-root-once.service
#            enabled, update-initramfs for every kernel when overlayroot came
#            or its config changed. The box boots protected from then on.
#
# IEM_HARDEN_LIB=1 sources the functions only (the tests' seam).

# The root keeps this much; IEM_HARDEN_ROOT_GIB for a smaller test disk.
ROOT_GIB="${IEM_HARDEN_ROOT_GIB:-24}"
[[ "$ROOT_GIB" =~ ^[1-9][0-9]*$ ]] || { echo "harden-root.sh: IEM_HARDEN_ROOT_GIB is no whole number" >&2; exit 2; }
LABEL=iem-data
DATA=/data
BINDS=(iemmixer:/var/lib/iemmixer iem-dante:/var/lib/iem-dante dantesync:/etc/dantesync
  fleetbackup:/var/lib/fleetbackup remoteos-mcp:/etc/remoteos-mcp remoteos-mcp-venvs:/opt/remoteos-mcp-venvs
  journal:/var/log/journal)
MADE_BINDS=(iemmixer iem-dante)
GRUB_CFG=/etc/default/grub.d/99-iemmixer-hardcut.cfg
GRUB_ONCE=/etc/grub.d/01_iem_once
GRUB_ENV_UNITS=(grub2-common.service grub-initrd-fallback.service)
OVERLAY_CONF=/etc/overlayroot.conf
OVERLAY_LINE='overlayroot="tmpfs:swap=1,recurse=0"'
SWAP_UNIT=/etc/systemd/system/data-swapfile.swap
OLD_SWAP=/swapfile
STACK_UNITS=(iem-engine.service iem-server.service iem-dante.service)

die() {
  echo "harden-root.sh: $*" >&2
  exit 1
}

# Whether fstab ($1) has a line whose mount point (field 2) is $2.
fstab_has() {
  awk -v m="$2" '$1 !~ /^#/ && $2 == m { found = 1 } END { exit !found }' "$1"
}

# $1 replaced by $1.iem-new so a power cut leaves the old file or the new
# one, never a partial one: the new file synced, renamed over, its folder
# synced.
commit() {
  sync -- "$1.iem-new"
  mv -f -T -- "$1.iem-new" "$1"
  sync -- "$(dirname -- "$1")"
}

# fstab ($1) with exactly line $3 for mount point $2 (an older line for it
# replaced, fields compared space-normalised); sets wrote.
fstab_add() {
  local existing want
  wrote=0
  existing="$(awk -v m="$2" '$1 !~ /^#/ && $2 == m { $1 = $1; print }' "$1")"
  want="$(printf '%s\n' "$3" | awk '{ $1 = $1; print }')"
  [ "$existing" != "$want" ] || return 0
  awk -v m="$2" -v l="$3" '$1 !~ /^#/ && $2 == m { next } { print } END { print l }' "$1" > "$1.iem-new"
  commit "$1"
  wrote=1
}

# fstab ($1) without the uncommented lines whose first field is $2.
fstab_drop() {
  awk -v f="$2" '$1 !~ /^#/ && $1 == f { next } { print }' "$1" > "$1.iem-new"
  commit "$1"
}

# fstab ($1)'s line for mount point $2 with `ro` first among its options;
# sets wrote.
fstab_ro() {
  wrote=0
  awk -v m="$2" '
    $1 !~ /^#/ && $2 == m && $4 !~ /(^|,)ro(,|$)/ { $4 = "ro," $4; changed = 1 }
    { print }
    END { exit !changed }
  ' "$1" > "$1.iem-new" && wrote=1
  if [ "$wrote" = 1 ]; then commit "$1"; else rm -f -- "$1.iem-new"; fi
}

# Whether initramfs image $1 holds a path matching $2 (the listing read
# whole first: grep -q leaving a pipe early would fail it under pipefail).
initrd_has() {
  local list
  list="$(lsinitramfs "$1")" || return 1
  grep -q -- "$2" <<< "$list"
}

# The memory in whole GiB, rounded up, at least 2 and at most 8.
swap_gib() {
  local kb g
  kb="$(awk '$1 == "MemTotal:" { print $2 }' /proc/meminfo)"
  [[ "$kb" =~ ^[0-9]+$ ]] || die "the box's memory could not be read (MemTotal of /proc/meminfo)"
  g=$(((kb + 1048575) / 1048576))
  [ "$g" -ge 2 ] || g=2
  [ "$g" -le 8 ] || g=8
  echo "$g"
}

# The grub.d script (after 00_header's load_env) that exports $iem_once: a
# submenu entry (the box's saved "Advanced options" one) sees only exported
# variables, so without it the one-boot words never reach that kernel.
grub_once_script() {
  printf '%s\n' '#!/bin/sh' '# #155: written by scripts/gen3/hardcut/harden-root.sh' \
    "echo 'export iem_once'"
}

# Whether grub.cfg ($1) passes the one-boot words to its kernels: $iem_once
# on the linux lines and exported after grubenv's load_env.
grub_cfg_ok() {
  grep -q -F '$iem_once' "$1" || return 1
  awk '/^[ \t]*load_env([ \t]|$)/ { loaded = 1 } loaded && /^[ \t]*export[ \t]+iem_once[ \t]*$/ { ok = 1 }
    END { exit !ok }' "$1"
}

# The drop-in for GRUB_ENV_UNITS: Ubuntu's units run grub-editenv on
# /boot/grub/grubenv at every boot, which fails under the overlay (both read
# failed at every protected boot). They are skipped while the overlay's lower
# (iem-root's LOWER) is mounted and run on a maintenance boot. recordfail
# stays set, which is harmless: GRUB_RECORDFAIL_TIMEOUT=0.
grub_env_dropin() {
  printf '%s\n' '# #155: written by scripts/gen3/hardcut/harden-root.sh' '[Unit]' \
    'ConditionPathIsMountPoint=!/media/root-ro'
}

[ "${IEM_HARDEN_LIB:-}" != 1 ] || return 0

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
for name in iem-root iem-root-once.service repart-hook repart-premount; do
  [ -f "$here/$name" ] || die "$here/$name is missing: provision.sh copies it beside this script"
done
[ "$(id -u)" = 0 ] || die "not root: nothing changed"
[ "$(findmnt -no FSTYPE /)" != overlay ] ||
  die "the root is the read-only overlay: run 'sudo iem-root maint', reboot, then provision again: nothing changed"
for unit in "${STACK_UNITS[@]}"; do
  if systemctl is-active --quiet "$unit"; then die "$unit is running: stop the stack first: nothing changed"; fi
done

work="$(mktemp -d)"
trap 'rm -rf -- "$work"' EXIT
cat > "$work/grub.cfg" << 'EOF'
# The Gen 3 box's hard-cut layout (#155). Written by
# scripts/gen3/hardcut/harden-root.sh. $iem_once is grubenv's one-boot words
# (iem-root maint, the disk split); iem-root-once.service removes them at the
# boot they apply to. fsck repairs what a power cut left without asking, and
# a boot after a cut never waits on the menu.
GRUB_CMDLINE_LINUX="$GRUB_CMDLINE_LINUX fsck.repair=yes \$iem_once"
GRUB_RECORDFAIL_TIMEOUT=0
EOF
grub_once_script > "$work/grub-once"
grub_env_dropin > "$work/grub-env-dropin"
cat > "$work/swap" << EOF
# The Gen 3 box's swap (#155): on the data partition, since the root is
# read-only and overlayroot comments out every swap file of fstab. Written by
# scripts/gen3/hardcut/harden-root.sh.
[Unit]
Description=Swap on the data partition
RequiresMountsFor=$DATA

[Swap]
What=$DATA/swapfile

[Install]
WantedBy=swap.target
EOF
cat > "$work/overlayroot.conf" << EOF
# The Gen 3 box's read-only root (#155). Written by
# scripts/gen3/hardcut/harden-root.sh; one writable boot: sudo iem-root maint.
$OVERLAY_LINE
EOF

# $1 mode, $2 the box path, $3 the source; sets wrote and changed.
put() {
  wrote=0
  if [ -f "$2" ] && cmp -s -- "$3" "$2" && [ "$(stat -c '%a %U' -- "$2")" = "${1#0} root" ]; then return 0; fi
  install -D -m "$1" -o root -g root -- "$3" "$2.iem-new"
  commit "$2"
  wrote=1
  changed=1
}

apt_install() {
  if [ "$(dpkg-query -W -f '${Status}' "$1" 2> /dev/null || true)" = "install ok installed" ]; then return 0; fi
  DEBIAN_FRONTEND=noninteractive apt-get update || die "apt-get update failed"
  DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends "$1" || die "apt-get install $1 failed"
  changed=1
}

split_pending=0

step_grub() {
  local any=0
  put 0644 "$GRUB_CFG" "$work/grub.cfg"
  [ "$wrote" = 0 ] || any=1
  put 0755 "$GRUB_ONCE" "$work/grub-once"
  [ "$wrote" = 0 ] || any=1
  if [ "$any" = 1 ] || ! grub_cfg_ok /boot/grub/grub.cfg; then
    update-grub || die "update-grub failed: run it again before any reboot"
    changed=1
    grub_cfg_ok /boot/grub/grub.cfg || die "grub.cfg does not pass \$iem_once (exported after load_env) after update-grub: look at it"
  fi
}

step_split() {
  if blkid -L "$LABEL" > /dev/null 2>&1; then
    # The split's boot is done: its words go (iem-root-once.service, from the
    # overlay step on, clears any later ones at their boot).
    if grub-editenv list | grep -q '^iem_once=iem\.repart='; then
      grub-editenv /boot/grub/grubenv unset iem_once
      changed=1
    fi
    return 0
  fi
  apt_install fdisk
  put 0755 /etc/initramfs-tools/hooks/iem-repart "$here/repart-hook"
  put 0755 /etc/initramfs-tools/scripts/local-premount/iem-repart "$here/repart-premount"
  if [ "$changed" = 1 ] || ! initrd_has "/boot/initrd.img-$(uname -r)" 'local-premount/iem-repart'; then
    update-initramfs -u -k all || die "update-initramfs failed"
    changed=1
  fi
  if [ "$(grub-editenv list | sed -n 's/^iem_once=//p')" != "iem.repart=$ROOT_GIB" ]; then
    grub-editenv /boot/grub/grubenv set "iem_once=iem.repart=$ROOT_GIB"
    changed=1
  fi
  split_pending=1
  echo "reboot: the next boot splits the disk (the root to $ROOT_GIB GiB, the rest $LABEL); then provision again"
}

step_data() {
  local entry name path dest moved=0
  fstab_add /etc/fstab "$DATA" "LABEL=$LABEL $DATA ext4 defaults,noatime,nofail 0 2"
  [ "$wrote" = 0 ] || changed=1
  mkdir -p "$DATA"
  if ! findmnt -n "$DATA" > /dev/null; then
    systemctl daemon-reload
    mount "$DATA" || die "mount $DATA failed"
    changed=1
  fi
  for name in "${MADE_BINDS[@]}"; do mkdir -p "$DATA/$name"; done
  for entry in "${BINDS[@]}"; do
    name="${entry%%:*}" path="${entry#*:}" dest="$DATA/$name"
    if [ ! -d "$path" ] && [ ! -d "$dest" ]; then continue; fi
    if ! [ -d "$dest" ] || { ! findmnt -n "$path" > /dev/null && [ -z "$(ls -A "$dest")" ]; }; then
      # The first time: the folder's content goes to /data, then the bind.
      # The stack is stopped (checked above); dantesync, journald and the
      # fleet's services keep running, so a write of theirs between the copy
      # and the bind stays in the hidden root folder: accepted, each rewrites
      # its state (dantesync's drift every 10 minutes, journald restarted
      # below), and stopping the fleet's services is not this script's.
      rm -rf -- "$dest.iem-new"
      mkdir -p -- "$dest.iem-new"
      if [ -d "$path" ]; then cp -a -T -- "$path" "$dest.iem-new"; fi
      sync -f "$DATA"
      rm -rf -- "$dest"
      mv -T -- "$dest.iem-new" "$dest"
      changed=1
    fi
    mkdir -p -- "$path"
    fstab_add /etc/fstab "$path" "$dest $path none bind,nofail,x-systemd.requires-mounts-for=$DATA 0 0"
    [ "$wrote" = 0 ] || changed=1
    if ! findmnt -n "$path" > /dev/null; then
      mount "$path" || die "the bind of $path failed"
      changed=1
      [ "$name" != journal ] || moved=1
    fi
  done
  if [ "$moved" = 1 ]; then systemctl restart systemd-journald.service; fi
}

step_swap() {
  local g
  if [ ! -f "$DATA/swapfile" ]; then
    g="$(swap_gib)"
    (umask 077 && fallocate -l "${g}G" -- "$DATA/swapfile.iem-new")
    mkswap -- "$DATA/swapfile.iem-new" > /dev/null
    mv -T -- "$DATA/swapfile.iem-new" "$DATA/swapfile"
    changed=1
  fi
  put 0644 "$SWAP_UNIT" "$work/swap"
  if [ "$wrote" = 1 ]; then systemctl daemon-reload; fi
  if [ "$(systemctl is-enabled data-swapfile.swap 2> /dev/null || true)" != enabled ]; then
    systemctl enable data-swapfile.swap
    changed=1
  fi
  if ! swapon --show=NAME --noheadings | grep -q -x -F "$DATA/swapfile"; then
    systemctl start data-swapfile.swap
    changed=1
  fi
  swapon --show=NAME --noheadings | grep -q -x -F "$DATA/swapfile" || die "no swap on $DATA/swapfile after its start"
  if swapon --show=NAME --noheadings | grep -q -x -F "$OLD_SWAP"; then
    swapoff -- "$OLD_SWAP"
    changed=1
  fi
  if awk -v f="$OLD_SWAP" '$1 !~ /^#/ && $1 == f { found = 1 } END { exit !found }' /etc/fstab; then
    fstab_drop /etc/fstab "$OLD_SWAP"
    changed=1
  fi
  if [ -e "$OLD_SWAP" ]; then
    rm -f -- "$OLD_SWAP"
    changed=1
  fi
}

step_overlay() {
  local initramfs=0
  apt_install overlayroot
  [ "$changed" = 0 ] || initramfs=1
  put 0644 "$OVERLAY_CONF" "$work/overlayroot.conf"
  [ "$wrote" = 0 ] || initramfs=1
  if fstab_has /etc/fstab /boot/efi; then
    fstab_ro /etc/fstab /boot/efi
    [ "$wrote" = 0 ] || changed=1
  fi
  put 0755 /usr/local/sbin/iem-root "$here/iem-root"
  local reload=0 unit
  put 0644 /etc/systemd/system/iem-root-once.service "$here/iem-root-once.service"
  [ "$wrote" = 0 ] || reload=1
  for unit in "${GRUB_ENV_UNITS[@]}"; do
    put 0644 "/etc/systemd/system/$unit.d/iem-overlay.conf" "$work/grub-env-dropin"
    [ "$wrote" = 0 ] || { reload=1; changed=1; }
  done
  if [ "$reload" = 1 ]; then systemctl daemon-reload; fi
  if [ "$(systemctl is-enabled iem-root-once.service 2> /dev/null || true)" != enabled ]; then
    systemctl enable iem-root-once.service
    changed=1
  fi
  if [ "$initramfs" = 1 ] || ! initrd_has "/boot/initrd.img-$(uname -r)" overlayroot; then
    update-initramfs -u -k all || die "update-initramfs failed"
    changed=1
  fi
  if [ "$changed" = 1 ]; then echo "reboot: the box boots with the read-only root from its next boot"; fi
}

for step in grub split data swap overlay; do
  changed=0
  if [ "$split_pending" = 1 ]; then
    echo "$step pending (the split's boot first)"
    continue
  fi
  "step_$step"
  if [ "$changed" = 1 ]; then echo "$step changed"; else echo "$step unchanged"; fi
done
