#!/usr/bin/env bash
# Make the filesystem under a local-path claim as large as its declaration.
#
# A local-path volume is a directory on a logical volume. The volume-capacity
# loop raises the claim's declared size from the measured peak, but a directory
# does not grow because a number in a PVC grew: the filesystem holding it is the
# real bound. This runs on the node that owns the directory, reads the claims
# bound on it, and extends the LV that backs the mount until the filesystem is at
# least as large as the declaration.
#
# Two decisions, both measured:
#
# - **Whether to grow.** The claim's request is compared with the filesystem's
#   own size (`stat -f` on the mount that contains the PV's path). A request that
#   already fits is not a request to grow; running again is a no-op.
# - **By how much.** Exactly the shortfall, rounded up to a whole MiB; the
#   declaration is the headroom, so no second percentage is invented here.
#
# When the volume group has less free space than the shortfall, nothing is
# extended: a partial extension would move the boundary without closing it, and
# the next round would ask again. The line says `clamped`, names both numbers,
# and leaves the steady `data_volume_over_declared_size` alert to carry it.
#
# Only LV-backed mounts are touched. A directory on a bare partition or on a
# filesystem neither LVM nor this script can online-extend is reported and left
# alone -- guessing a device would be worse than saying this one is out of reach.
set -euo pipefail

read -r -a KUBECTL <<< "${KUBECTL:-kubectl}"
read -r -a FINDMNT <<< "${FINDMNT:-findmnt}"
read -r -a LVS <<< "${LVS:-lvs}"
read -r -a VGS <<< "${VGS:-vgs}"
read -r -a LVEXTEND <<< "${LVEXTEND:-lvextend}"
read -r -a RESIZE2FS <<< "${RESIZE2FS:-resize2fs}"

export KUBECONFIG="${KUBECONFIG:-/etc/rancher/k3s/k3s.yaml}"
DRY_RUN="${DRY_RUN:-0}"
node="${NODE_NAME:-$(cat /proc/sys/kernel/hostname 2>/dev/null || hostname)}"

MiB=1048576

# A Kubernetes quantity as the apiserver writes it -> bytes.
#
# Binary suffixes are the ones a storage request uses; decimal suffixes are
# accepted because the apiserver normalises to them for some claims. An unknown
# suffix is an error rather than zero: reading it as zero would call every claim
# satisfied.
to_bytes() {
    local q="${1// /}" num suffix
    case "$q" in
        ''|*[!0-9A-Za-z.]*) return 1 ;;
    esac
    num="${q%%[!0-9.]*}"
    suffix="${q#"$num"}"
    case "$suffix" in
        ''|B) ;;
        Ki) num=$(awk -v n="$num" 'BEGIN{printf "%.0f", n*1024}') ;;
        Mi) num=$(awk -v n="$num" 'BEGIN{printf "%.0f", n*1024*1024}') ;;
        Gi) num=$(awk -v n="$num" 'BEGIN{printf "%.0f", n*1024*1024*1024}') ;;
        Ti) num=$(awk -v n="$num" 'BEGIN{printf "%.0f", n*1024*1024*1024*1024}') ;;
        k|K) num=$(awk -v n="$num" 'BEGIN{printf "%.0f", n*1000}') ;;
        M) num=$(awk -v n="$num" 'BEGIN{printf "%.0f", n*1000000}') ;;
        G) num=$(awk -v n="$num" 'BEGIN{printf "%.0f", n*1000000000}') ;;
        T) num=$(awk -v n="$num" 'BEGIN{printf "%.0f", n*1000000000000}') ;;
        *) return 1 ;;
    esac
    case "$num" in
        ''|*[!0-9]*) return 1 ;;
    esac
    printf '%s' "$num"
}

fs_bytes() { # <path> -> bytes of the filesystem containing it
    stat -f -c '%b %S' "$1" | awk '{printf "%.0f", $1 * $2}'
}

# Both volume shapes a local claim can have: a hostPath PV (dynamic local-path)
# and a `local` PV (the static ones this cluster pins to a hand-made directory).
# Either way the path is the directory whose filesystem bounds the claim.
pv_rows="$("${KUBECTL[@]}" get pv -o jsonpath='{range .items[*]}{.metadata.name}{"|"}{.spec.hostPath.path}{"|"}{.spec.local.path}{"|"}{.spec.claimRef.namespace}{"|"}{.spec.claimRef.name}{"|"}{.spec.nodeAffinity.required.nodeSelectorTerms[0].matchExpressions[0].values[0]}{"\n"}{end}')" || {
    echo "local volumes: cannot read persistent volumes; nothing judged this round" >&2
    exit 1
}

grown=0
judged=0
while IFS='|' read -r _pv host_path local_path ns claim pv_node; do
    path="${host_path:-$local_path}"
    [ -n "${path:-}" ] && [ -n "${pv_node:-}" ] || continue
    [ "$pv_node" = "$node" ] || continue
    judged=$((judged + 1))

    request="$("${KUBECTL[@]}" get pvc -n "$ns" "$claim" -o jsonpath='{.spec.resources.requests.storage}' 2>/dev/null || true)"
    [ -n "$request" ] || { echo "local volumes: $ns/$claim has no declared size; left alone"; continue; }
    want="$(to_bytes "$request")" || { echo "local volumes: cannot read the size '$request' of $ns/$claim; left alone"; continue; }

    source_and_target="$("${FINDMNT[@]}" -n -T "$path" -o TARGET,SOURCE 2>/dev/null | head -1 || true)"
    [ -n "$source_and_target" ] || { echo "local volumes: $path is not a mount; left alone"; continue; }
    read -r target source <<< "$source_and_target"
    device="${source%%[*}"
    case "$device" in
        /dev/mapper/*|/dev/*vg*/*) ;;
        *) echo "local volumes: $path sits on $device, not an LV; left alone"; continue ;;
    esac

    have="$(fs_bytes "$target")"
    [ "$want" -gt "$have" ] || continue

    need=$((want - have))
    vg="$("${LVS[@]}" --noheadings -o vg_name "$device" 2>/dev/null | tr -d '[:space:]' || true)"
    [ -n "$vg" ] || { echo "local volumes: cannot name the volume group of $device; left alone"; continue; }
    free="$("${VGS[@]}" --noheadings --units b --nosuffix -o vg_free "$vg" 2>/dev/null | tr -d '[:space:]' || true)"
    case "$free" in
        ''|*[!0-9]*) echo "local volumes: cannot read free space in $vg; left alone"; continue ;;
    esac
    if [ "$free" -lt "$need" ]; then
        echo "local volumes: clamped $ns/$claim (needs $need more bytes, $vg has $free free); not extended"
        continue
    fi

    mib=$(( (need + MiB - 1) / MiB ))
    echo "local volumes: $ns/$claim wants $want bytes, $target has $have; extending $device by ${mib}MiB from $vg"
    if [ "$DRY_RUN" = "1" ]; then
        grown=$((grown + 1))
        continue
    fi
    "${LVEXTEND[@]}" -L "+${mib}M" "$device" >/dev/null
    "${RESIZE2FS[@]}" "$device" >/dev/null
    grown=$((grown + 1))
done <<< "$pv_rows"

echo "local volumes: judged $judged claim(s) on $node, grew $grown"
