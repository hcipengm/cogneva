#!/usr/bin/env bash
# Copy the newest etcd snapshot from this server to the disaster-recovery host.
#
# Why on the server: the snapshot files sit under the k3s server's data
# directory and only root can read them, so the copy has to start where the
# bytes are. The target is a host reached over ssh -- the worker site keeps its
# own copy, because a site-level failure is answered by rebuilding from a copy
# that is not in the failed site. The host is named by the installation's
# environment file, never by this script: a hostname written here is a machine
# the next deployment cannot rename.
#
# What is copied: the newest snapshot by mtime. What is kept on the target: the
# last COGNEVA_DR_KEEP files, so the target does not grow without bound. The
# copy is streamed under a dot-name and renamed into place, so a reader never
# sees half a snapshot.
#
# Inputs are environment only (the timer's EnvironmentFile supplies them):
#   COGNEVA_ETCD_SNAPSHOT_DIR  where this server writes snapshots
#   COGNEVA_DR_SSH             the ssh destination (user@host); required
#   COGNEVA_DR_SSH_AS          run the ssh client as this user when this script
#                              runs as root (the key may live with a user, not root)
#   COGNEVA_DR_SNAPSHOT_DIR    where the target keeps its copies
#   COGNEVA_DR_KEEP            how many copies the target keeps
#   COGNEVA_DR_ETCDUTL         how to reach etcdutl on the target for the
#                              readability check; empty skips the check
set -euo pipefail

src="${COGNEVA_ETCD_SNAPSHOT_DIR:-/var/lib/rancher/k3s/server/db/snapshots}"
target="${COGNEVA_DR_SSH:-}"
as_user="${COGNEVA_DR_SSH_AS:-}"
dst="${COGNEVA_DR_SNAPSHOT_DIR:-/var/lib/rancher/k3s/server/db/snapshots}"
keep="${COGNEVA_DR_KEEP:-3}"
etcdutl="${COGNEVA_DR_ETCDUTL:-etcdutl}"

say() { printf '[%s] %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$*"; }
die() { printf 'sync-etcd-snapshot-dr: %s\n' "$*" >&2; exit 2; }

[ -n "${target}" ] || die "COGNEVA_DR_SSH is empty: name the DR host in the unit's environment file; this script does not guess one"
case "${keep}" in ''|*[!0-9]*|0) die "COGNEVA_DR_KEEP must be a positive integer: ${keep}" ;; esac
[ -d "${src}" ] || die "snapshot directory does not exist: ${src}"

# The ssh client, optionally under the user that owns the key. Root's own home
# usually has no key, and copying one there would be a second credential home.
ssh_run() {
    if [ "$(id -u)" = 0 ] && [ -n "${as_user}" ]; then
        sudo -u "${as_user}" ssh -o BatchMode=yes -o StrictHostKeyChecking=accept-new "${target}" "$@"
    else
        ssh -o BatchMode=yes -o StrictHostKeyChecking=accept-new "${target}" "$@"
    fi
}

# The snapshot directory on the target is root-only (it is the k3s server's own
# directory), so the remote side needs root too. `sudo -n` is deliberate: an
# interactive prompt would hang a timer forever, and "the target has no
# passwordless sudo" has to surface as an error, not as a wait.
ssh_root() {
    ssh_run "sudo -n bash -c $(printf '%q' "$1")"
}

newest="$(ls -1t "${src}" 2>/dev/null | head -1 || true)"
[ -n "${newest}" ] || die "no snapshot in ${src}"
local_size="$(stat -c %s "${src}/${newest}")"

say "newest snapshot ${newest} (${local_size} B) -> ${target}:${dst}"

remote_size="$(ssh_root "stat -c %s '${dst}/${newest}' 2>/dev/null || echo -1" || echo -1)"
if [ "${remote_size}" = "${local_size}" ]; then
    say "target already holds this snapshot; nothing to copy"
else
    ssh_root "mkdir -p '${dst}'"
    # Stream the bytes: the local file is root-only, so a remote pull could not
    # read it. The partial name keeps a reader from seeing half a file. The
    # stream is compressed because the cross-site link is the scarce resource
    # (measured 14,082,080 B of bolt data gzips to 2,841,993 B) and etcd reads
    # the decompressed file on the target.
    gzip -c "${src}/${newest}" | ssh_root "gzip -dc > '${dst}/.${newest}.partial' && mv '${dst}/.${newest}.partial' '${dst}/${newest}'"
    say "copied ${newest} (${local_size} B on the target)"
fi

# Retention on the target: newest first, drop everything past the keep count.
ssh_root "ls -1t '${dst}' | grep -v '^\\.' | tail -n +$(( keep + 1 )) | while IFS= read -r f; do rm -f -- \"${dst}/\${f}\"; done" || true

# Readability: a copy nobody can read is a number, not a recovery point. The
# check is deliberately the reader's own tool (`etcdutl snapshot status`), not a
# checksum this script could reproduce from the bytes it just sent.
if [ -n "${etcdutl}" ]; then
    if ssh_run "command -v ${etcdutl} >/dev/null 2>&1"; then
        ssh_root "${etcdutl} snapshot status '${dst}/${newest}' -w table" \
            || die "the copy exists but etcdutl cannot read it: ${dst}/${newest}"
        say "snapshot readable on the target"
    else
        say "etcdutl is not on the target; the readability check was not judged (not passed)"
    fi
fi
say "done"
