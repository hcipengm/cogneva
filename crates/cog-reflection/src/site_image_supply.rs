// census-keep: shapes=file-destroys — rm -rf 删除的是本次 Job 的 emptyDir 里自建的 worktree 后再重新 clone；删除后可重取，不丢宿主或持久数据，由源码远端兜住
//! Site image supply follows one fixed order of paths.
//!
//! A revision's image has to be present in every site that runs the revision.
//! The order is a rule, not a preference:
//!
//! 1. local: the image is already on this machine (containerd or buildah store);
//! 2. same site LAN: the site's own registry already serves the image;
//! 3. public source build: the site fetches the source from a reachable public
//!    remote (or its local git mirror) and builds the image here;
//! 4. cross-site tunnel: only when the first three paths are unavailable.
//!
//! The deployer must not let a site cache silently proxy a mainline image from
//! the writer site over the tunnel and call that normal supply. The pure
//! `select_path` below is the single place that orders the four possibilities;
//! the site build job it renders performs the same order and records which path
//! actually answered.

use serde_json::{json, Value};

use crate::registry_sites::cache_name;

pub const JOB_PREFIX: &str = "cogneva-site-image-";

/// Public remotes are only tried after the site's local git mirror. They are
/// addresses of the upstream release repositories, not tunable capacities.
pub const DEFAULT_SOURCE_REMOTES: &str =
    "file:///host-git-mirror\nhttps://gitee.com/hcipengm/cogneva.git\nhttps://github.com/hcipengm/cogneva.git";

/// OCI label carrying the source revision on a built image.
pub const OCI_REVISION_LABEL: &str = "org.opencontainers.image.revision";

/// The path that supplies one image to one site. Their declaration order is the
/// priority order; `Hold` means none of the four can be used right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SupplyPath {
    Local,
    SiteLan,
    SourceBuild,
    CrossSiteTunnel,
    Hold,
}

impl SupplyPath {
    pub fn label(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::SiteLan => "site-lan",
            Self::SourceBuild => "source-build",
            Self::CrossSiteTunnel => "tunnel",
            Self::Hold => "hold",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        match label {
            "local" => Some(Self::Local),
            "site-lan" => Some(Self::SiteLan),
            "source-build" => Some(Self::SourceBuild),
            "tunnel" => Some(Self::CrossSiteTunnel),
            "hold" => Some(Self::Hold),
            _ => None,
        }
    }
}

/// What was observed for one `(site, image)` pair before choosing a path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SiteImageObservation {
    /// The image (matching the requested revision) is already local to the
    /// machine taking the decision: containerd or the buildah store.
    pub local_present: bool,
    /// The site-local registry already serves this revision.
    pub site_lan_present: bool,
    /// At least one public source remote (or the site's git mirror) answers
    /// and can provide the revision for a local rebuild.
    pub public_source_reachable: bool,
    /// The writer site's registry can be reached over the cross-site tunnel.
    pub tunnel_available: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SupplyDecision {
    pub path: SupplyPath,
    pub reason: &'static str,
}

/// Pick the first available path in the declaration order. A path is chosen
/// only when its own observation says it can carry the image; a later path is
/// never chosen while an earlier one is available.
pub fn select_path(observation: SiteImageObservation) -> SupplyDecision {
    if observation.local_present {
        return SupplyDecision {
            path: SupplyPath::Local,
            reason: "image already present locally",
        };
    }
    if observation.site_lan_present {
        return SupplyDecision {
            path: SupplyPath::SiteLan,
            reason: "site-local registry already serves this revision",
        };
    }
    if observation.public_source_reachable {
        return SupplyDecision {
            path: SupplyPath::SourceBuild,
            reason: "site can fetch the source from a public remote to rebuild",
        };
    }
    if observation.tunnel_available {
        return SupplyDecision {
            path: SupplyPath::CrossSiteTunnel,
            reason: "local, site LAN and public source paths are unavailable",
        };
    }
    SupplyDecision {
        path: SupplyPath::Hold,
        reason: "no image supply path is currently available",
    }
}

/// Inputs for the site-local build Job. The deployer renders one Job per
/// non-writer site; the Job itself executes the same priority order.
#[derive(Clone, Debug)]
pub struct SiteBuildJobSpec<'a> {
    pub namespace: &'a str,
    pub site: &'a str,
    pub site_label: &'a str,
    pub rev: &'a str,
    pub builder_image: &'a str,
    pub source_remotes: &'a str,
    /// The declared node-local registry endpoint (`localhost:<NodePort>`), used
    /// only to find an image already present in the node's containerd.
    pub local_registry: &'a str,
}

/// Pick the Job's builder image from the tags the target site's own registry
/// serves. New sites carry the bootstrap-seeded `:local`; old sites that never
/// received it still have a mainline tag that already ran there, and any of
/// those images carries buildah/git. The builder image only supplies the tools
/// for the supply Job; the image being built is still the requested revision.
pub fn builder_image_for_site(
    tags: &[String],
    preferred_main_tag: Option<&str>,
    local_registry: &str,
) -> String {
    let registry = local_registry.trim_end_matches('/');
    if let Some(tag) = preferred_main_tag.filter(|tag| tags.iter().any(|t| t == *tag)) {
        return format!(
            "{registry}/{}:{tag}",
            crate::mainline_deployer::IMAGE_REPOSITORY
        );
    }
    if tags.iter().any(|tag| tag == "local") {
        return crate::mainline_deployer::local_image(registry);
    }
    if let Some(tag) = tags.iter().find(|tag| tag.starts_with("main-")) {
        return format!(
            "{registry}/{}:{tag}",
            crate::mainline_deployer::IMAGE_REPOSITORY
        );
    }
    crate::mainline_deployer::local_image(registry)
}

/// The immutable tag name for a revision, matching `mainline_deployer::main_tag`.
pub fn image_tag(rev: &str) -> String {
    format!("main-{}", crate::mainline_deployer::rev12(rev))
}

/// Deterministic, DNS-safe Job name for one `(site, revision)` pair.
pub fn job_name(site: &str, rev: &str) -> String {
    let safe: String = site
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' {
                ch.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let safe = safe.trim_matches('-');
    let short = crate::mainline_deployer::rev12(rev);
    let keep = 63usize.saturating_sub(JOB_PREFIX.len() + short.len() + 1);
    let site_part: String = safe.chars().take(keep).collect();
    let site_part = site_part.trim_end_matches('-');
    format!("{JOB_PREFIX}{site_part}-{short}")
}

pub fn site_registry_host(namespace: &str, site: &str, port: u16) -> String {
    format!(
        "{}.{}.{}:{}",
        cache_name(site),
        namespace,
        cog_core::topology::CLUSTER_DOMAIN,
        port
    )
}

/// The shell body run inside the site build Job. It tries the four paths in
/// order and prints the path that answered. `buildah` and `python3` come from
/// the runtime image; the site's buildah host store is shared through the
/// hostPath mount so a rebuild reuses layers on this node.
fn build_script() -> String {
    r#"set -eu
export HOME=/root
export BUILDAH_ISOLATION=chroot
root=/var/lib/containers/storage
runroot=/var/lib/containers/runroot
mkdir -p "$root" "$runroot" /work
# 镜像只带 CNI 插件、不带 netavark；节点 buildah store 里已有镜像时 buildah 会自动
# 选 netavark 并在 STEP 1 失败。探测到 CNI 插件目录时显式把 buildah 固定在 CNI
# 后端；镜像以后换成自带 netavark 或其他布局时退回 buildah 自己的选择。
if [ -d /usr/lib/cni ] || [ -d /usr/libexec/cni ] || [ -d /usr/local/libexec/cni ]; then
    printf '[network]\nnetwork_backend = "cni"\n' > /work/containers.conf
    export CONTAINERS_CONF=/work/containers.conf
fi

cgroup_v2="$(awk -F: '$1=="0" && $2=="" {print $3}' /proc/self/cgroup 2>/dev/null | head -1)"
cgroup_mem="$(awk -F: '$2=="memory" {print $3}' /proc/self/cgroup 2>/dev/null | head -1)"
cgroup_cpu="$(awk -F: '$2=="cpu" {print $3}' /proc/self/cgroup 2>/dev/null | head -1)"
cgroup_dir=""
if [ -n "$cgroup_v2" ] && [ -d "/sys/fs/cgroup${cgroup_v2}" ]; then
    cgroup_dir="/sys/fs/cgroup${cgroup_v2}"
elif [ -n "$cgroup_mem" ] && [ -d "/sys/fs/cgroup/memory${cgroup_mem}" ]; then
    cgroup_dir="/sys/fs/cgroup/memory${cgroup_mem}"
fi

# 构建可用内存与 CPU 宽度全部从当前环境读取：容器 cgroup 上限、宿主
# MemAvailable（两者取较小）、cgroup CPU 配额/在线 CPU。
mem_budget_bytes=""
for limit_file in "${cgroup_dir:+$cgroup_dir/memory.max}" /sys/fs/cgroup/memory.max "${cgroup_dir:+$cgroup_dir/memory.limit_in_bytes}" /sys/fs/cgroup/memory/memory.limit_in_bytes; do
    [ -n "$limit_file" ] && [ -r "$limit_file" ] || continue
    v="$(cat "$limit_file" 2>/dev/null || true)"
    case "$v" in
        ''|max|*[!0-9]*) ;;
        *) if [ "$v" -gt 0 ]; then mem_budget_bytes="$v"; break; fi ;;
    esac
done
avail_kb="$(awk '/^MemAvailable:/{print $2; exit}' /proc/meminfo 2>/dev/null || true)"
case "$avail_kb" in
    ''|*[!0-9]*) ;;
    *) avail_bytes=$((avail_kb * 1024)); if [ -z "$mem_budget_bytes" ] || [ "$avail_bytes" -lt "$mem_budget_bytes" ]; then mem_budget_bytes="$avail_bytes"; fi ;;
esac
cpu_jobs="$(nproc 2>/dev/null || echo 1)"
case "$cpu_jobs" in ''|*[!0-9]*) cpu_jobs=1 ;; esac
for cpu_file in "${cgroup_dir:+$cgroup_dir/cpu.max}" /sys/fs/cgroup/cpu.max; do
    [ -n "$cpu_file" ] && [ -r "$cpu_file" ] || continue
    set -- $(cat "$cpu_file" 2>/dev/null || true)
    if [ "${1:-max}" != "max" ] && [ "${2:-0}" -gt 0 ] 2>/dev/null; then
        cpu_jobs=$(( ($1 + $2 - 1) / $2 ))
    fi
    break
done
if [ -n "$cgroup_cpu" ]; then
    quota_f="/sys/fs/cgroup/cpu${cgroup_cpu}/cpu.cfs_quota_us"
    period_f="/sys/fs/cgroup/cpu${cgroup_cpu}/cpu.cfs_period_us"
    if [ -r "$quota_f" ] && [ -r "$period_f" ]; then
        q="$(cat "$quota_f" 2>/dev/null || true)"; p="$(cat "$period_f" 2>/dev/null || true)"
        case "$q$p" in ''|*[!0-9]*) ;; *) if [ "${q:-0}" -gt 0 ] && [ "${p:-0}" -gt 0 ]; then cpu_jobs=$(( (q + p - 1) / p )); fi ;; esac
    fi
fi

# 每节点自适应：首次构建用 1 路并实测本容器 cgroup 的匿名内存峰值，之后用
# 实测每路预算与当前内存/CPU 上限求并行度；若上一次尝试在构建中被杀，下一次
# 上限压到那次路数减一。没有固定容量常量。
state_dir=/var/lib/containers
per_job_file="$state_dir/site-build-cargo-per-job-bytes"
attempt_file="$state_dir/site-build-cargo-attempt-jobs"
cap_file="$state_dir/site-build-cargo-jobs-cap"
per_job=0
if [ -r "$per_job_file" ]; then
    v="$(cat "$per_job_file" 2>/dev/null || true)"
    case "$v" in ''|*[!0-9]*) ;; *) per_job="$v" ;; esac
fi
cap=0
if [ -r "$cap_file" ]; then
    v="$(cat "$cap_file" 2>/dev/null || true)"
    case "$v" in ''|*[!0-9]*) ;; *) cap="$v" ;; esac
fi
if [ -r "$attempt_file" ]; then
    v="$(cat "$attempt_file" 2>/dev/null || true)"
    rm -f "$attempt_file" 2>/dev/null || true
    case "$v" in
        ''|*[!0-9]*) ;;
        *) if [ "$v" -gt 1 ]; then
               new_cap=$((v - 1))
               if [ "$cap" -le 0 ] || [ "$new_cap" -lt "$cap" ]; then
                   cap="$new_cap"
                   printf '%s\n' "$cap" > "$cap_file" 2>/dev/null || true
               fi
           fi ;;
    esac
fi
cargo_jobs=1
if [ "$per_job" -gt 0 ] && [ -n "$mem_budget_bytes" ]; then
    cargo_jobs=$((mem_budget_bytes / per_job))
fi
[ "$cargo_jobs" -lt 1 ] && cargo_jobs=1
[ "$cargo_jobs" -gt "$cpu_jobs" ] && cargo_jobs="$cpu_jobs"
if [ "$cap" -gt 0 ] && [ "$cargo_jobs" -gt "$cap" ]; then cargo_jobs="$cap"; fi
[ "$cargo_jobs" -lt 1 ] && cargo_jobs=1

sample_cgroup_anon() {
    [ -n "$cgroup_dir" ] && [ -r "$cgroup_dir/memory.stat" ] || { echo 0; return; }
    awk '$1=="anon"{a=$2} $1=="total_rss"{t=$2} $1=="rss"{r=$2} END{print (a>0?a:(t>0?t:r))+0}' "$cgroup_dir/memory.stat" 2>/dev/null || echo 0
}
cgroup_oom_kills() {
    [ -n "$cgroup_dir" ] && [ -r "$cgroup_dir/memory.events" ] || { echo 0; return; }
    awk '$1=="oom_kill"{print $2; exit}' "$cgroup_dir/memory.events" 2>/dev/null || echo 0
}
local_registry="${LOCAL_REGISTRY_HOST%/}"
push_image="$SITE_REGISTRY_HOST/cogneva:$TAG"
src_image="$WRITER_REGISTRY_HOST/cogneva:$TAG"

record_result() {
    path="$1"; local_flag="$2"; lan_flag="$3"; public_flag="$4"; tunnel_flag="$5"; detail="${6:-}"
    printf 'site-image-supply path=%s local=%s site_lan=%s public_source=%s tunnel=%s %s\n' \
        "$path" "$local_flag" "$lan_flag" "$public_flag" "$tunnel_flag" "$detail"
    printf 'path=%s local=%s site_lan=%s public_source=%s tunnel=%s\n' \
        "$path" "$local_flag" "$lan_flag" "$public_flag" "$tunnel_flag" >> /dev/termination-log 2>/dev/null || true
}

# Host containerd/ctr view, so an image already present on this node counts as
# the local path even if it was loaded by k3s rather than buildah.
ctr_kind=""
containerd_sock=""
for sock in /host-run/k3s/containerd/containerd.sock /host-run/containerd/containerd.sock; do
    if [ -S "$sock" ]; then
        if [ -x /host-usr/local/bin/k3s ]; then
            ctr_kind=k3s; containerd_sock="$sock"; break
        elif [ -x /host-usr/bin/ctr ]; then
            ctr_kind=ctr; containerd_sock="$sock"; break
        elif [ -x /host-usr/bin/nerdctl ]; then
            ctr_kind=nerdctl; containerd_sock="$sock"; break
        fi
    fi
done

ctr_run() {
    case "$ctr_kind" in
        k3s) /host-usr/local/bin/k3s ctr --address "$containerd_sock" -n k8s.io "$@" ;;
        ctr) /host-usr/bin/ctr --address "$containerd_sock" -n k8s.io "$@" ;;
        nerdctl) /host-usr/bin/nerdctl -a "$containerd_sock" -n k8s.io "$@" ;;
        *) return 1 ;;
    esac
}

# buildah inspect 的完整 JSON 把镜像配置放在顶层 "Config"（一个 JSON 字符串），
# 不在 "Docker" 下；用模板取 map 键在 buildah 1.33 上返回空串，会让刚建好的镜像
# 被误判成没有 revision。统一用 python 从 `buildah inspect` 的 JSON 里读标签。
image_revision() {
    buildah --root "$root" --runroot "$runroot" inspect --type image "$1" 2>/dev/null | python3 -c 'import sys,json
def labels_of(c):
    if isinstance(c,str):
        try:
            c=json.loads(c)
        except Exception:
            return {}
    if not isinstance(c,dict):
        return {}
    inner=c.get("config")
    if isinstance(inner,dict) and isinstance(inner.get("Labels"),dict):
        return inner["Labels"]
    if isinstance(c.get("Labels"),dict):
        return c["Labels"]
    return {}
try:
    d=json.load(sys.stdin)
except Exception:
    raise SystemExit(0)
cands=[d.get("Config")]
for key in ("Docker","OCIv1"):
    v=d.get(key)
    if isinstance(v,dict):
        cands.append(v.get("Config"))
for c in cands:
    labels=labels_of(c)
    if labels:
        label="__OCI_REVISION_LABEL__"
        print(labels.get(label,""))
        break
' 2>/dev/null || true
}

# 1. local: an image with this revision is already on this node (containerd or
# the shared buildah store). Push that local image to the site registry.
if [ -n "$ctr_kind" ]; then
    local_alias="$(printf '%s' "$local_registry" | sed 's/^localhost:/127.0.0.1:/')"
    for ref_host in "$local_registry" "$local_alias"; do
        ctr_ref="$ref_host/cogneva:$TAG"
        ctr_run images ls -q 2>/dev/null | grep -Fxq "$ctr_ref" || continue
        inspect="$(ctr_run images inspect --content "$ctr_ref" 2>/dev/null || true)"
        ctr_rev="$(printf '%s' "$inspect" | python3 -c 'import sys,json
try:
    d=json.load(sys.stdin)
except Exception:
    raise SystemExit(0)
if isinstance(d, dict):
    s=d.get("ImageSpec") or {}
    if not s and isinstance(d.get("images"), list) and d["images"]:
        s=d["images"][0].get("ImageSpec") or {}
    l=(s.get("config") or {}).get("Labels") or {}
    print(l.get("__OCI_REVISION_LABEL__", ""))
' 2>/dev/null || true)"
        if [ -z "$ctr_rev" ]; then
            ctr_rev="$(printf '%s' "$inspect" | grep -o '"__OCI_REVISION_LABEL__"[[:space:]]*:[[:space:]]*"[^"]*"' | head -1 | sed 's/.*"__OCI_REVISION_LABEL__"[[:space:]]*:[[:space:]]*"//; s/"$//' || true)"
        fi
        if [ "$ctr_rev" = "$REV" ] && ctr_run images push --plain-http "$push_image" "$ctr_ref" >/dev/null 2>&1; then
            record_result local 1 0 0 0 "source=containerd"
            exit 0
        fi
    done
fi
if buildah --root "$root" --runroot "$runroot" images --format '{{.Name}}:{{.Tag}}' 2>/dev/null | grep -Fxq "$push_image"; then
    rev="$(image_revision "$push_image")"
    if [ "$rev" = "$REV" ]; then
        if buildah --root "$root" --runroot "$runroot" push --tls-verify=false "$push_image"; then
            record_result local 1 0 0 0 "source=buildah"
            exit 0
        fi
    fi
fi

# 2. same-site LAN: the site registry already holds this revision locally.
manifest_accept="application/vnd.oci.image.manifest.v1+json, application/vnd.oci.image.index.v1+json, application/vnd.docker.distribution.manifest.v2+json"
if curl -fsS -H "Accept: $manifest_accept" "$SITE_REGISTRY_URL/v2/cogneva/manifests/$TAG" -o /tmp/site-manifest.json 2>/dev/null; then
    cfg_digest="$(python3 -c 'import json; print(json.load(open("/tmp/site-manifest.json"))["config"]["digest"])' 2>/dev/null || true)"
    if [ -n "$cfg_digest" ] && curl -fsS "$SITE_REGISTRY_URL/v2/cogneva/blobs/$cfg_digest" -o /tmp/site-config.json 2>/dev/null; then
        served_rev="$(python3 -c 'import json; print(json.load(open("/tmp/site-config.json")).get("config",{}).get("Labels",{}).get("__OCI_REVISION_LABEL__",""))' 2>/dev/null || true)"
        if [ "$served_rev" = "$REV" ]; then
            record_result site-lan 0 1 0 0 "source=site-registry"
            exit 0
        fi
    fi
fi

# 3. public source rebuild: local git mirror first, then the public remotes.
# When the direct public registries are unreachable (the normal case on CN
# networks), use reachable public mirrors for the base image and toolchain.
mirror_args=""
add_mirror_arg() { mirror_args="$mirror_args --build-arg $1=$2"; }
configure_public_build_mirrors() {
    if curl -fsS --connect-timeout 3 --max-time 6 -o /dev/null https://registry-1.docker.io/v2/ 2>/dev/null; then
        return 0
    fi
    for mirror in docker.m.daocloud.io docker.1ms.run docker.1panel.live hub.rat.dev; do
        if curl -fsS --connect-timeout 3 --max-time 6 -o /dev/null "https://$mirror/v2/" 2>/dev/null; then
            mkdir -p /etc/containers/registries.conf.d
            printf 'unqualified-search-registries = ["docker.io"]\n[[registry]]\nprefix = "docker.io"\nlocation = "docker.io"\n[[registry.mirror]]\nlocation = "%s"\n' "$mirror" > /etc/containers/registries.conf.d/000-cogneva-mirrors.conf
            break
        fi
    done
    arch="$(uname -m)"
    if curl -fsS --connect-timeout 3 --max-time 6 -o /dev/null "https://mirrors.tuna.tsinghua.edu.cn/rustup/rustup/dist/$arch-unknown-linux-gnu/rustup-init" 2>/dev/null; then
        mirror_args="$mirror_args --build-arg RUST_TOOLCHAIN=stable"
        add_mirror_arg RUSTUP_DIST_SERVER https://mirrors.tuna.tsinghua.edu.cn/rustup
        add_mirror_arg RUSTUP_UPDATE_ROOT https://mirrors.tuna.tsinghua.edu.cn/rustup/rustup
    elif curl -fsS --connect-timeout 3 --max-time 6 -o /dev/null "https://mirrors.ustc.edu.cn/rust-static/rustup/dist/$arch-unknown-linux-gnu/rustup-init" 2>/dev/null; then
        mirror_args="$mirror_args --build-arg RUST_TOOLCHAIN=stable"
        add_mirror_arg RUSTUP_DIST_SERVER https://mirrors.ustc.edu.cn/rust-static
        add_mirror_arg RUSTUP_UPDATE_ROOT https://mirrors.ustc.edu.cn/rust-static/rustup
    fi
    if curl -fsS --connect-timeout 3 --max-time 6 -o /dev/null https://rsproxy.cn/index/config.json 2>/dev/null; then
        add_mirror_arg CARGO_REGISTRY_SPARSE https://rsproxy.cn/index/
    elif curl -fsS --connect-timeout 3 --max-time 6 -o /dev/null https://mirrors.ustc.edu.cn/crates.io-index/config.json 2>/dev/null; then
        add_mirror_arg CARGO_REGISTRY_SPARSE https://mirrors.ustc.edu.cn/crates.io-index/
    fi
    for host in mirrors.tuna.tsinghua.edu.cn mirrors.ustc.edu.cn mirrors.aliyun.com; do
        if curl -fsS --connect-timeout 3 --max-time 6 -o /dev/null "https://$host/ubuntu/dists/noble/Release" 2>/dev/null; then
            add_mirror_arg APT_MIRROR_HOST "$host"
            break
        fi
    done
    for url in https://registry.npmmirror.com https://mirrors.cloud.tencent.com/npm https://repo.huaweicloud.com/repository/npm; do
        if curl -fsS --connect-timeout 3 --max-time 6 -o /dev/null "$url/react" 2>/dev/null; then
            add_mirror_arg NPM_REGISTRY "$url"
            break
        fi
    done
}
configure_public_build_mirrors
for remote in $SOURCE_REMOTES; do
    rm -rf /work/worktree
    mkdir -p /work/worktree
    if (cd /work/worktree && git init -q && git remote add origin "$remote" && (git fetch -q origin "$REV" || git fetch -q origin main) && git checkout -q "$REV"); then
        rm -f /tmp/cgroup-anon-peak /tmp/cgroup-anon-peak.tmp 2>/dev/null || true
        printf '%s\n' "$cargo_jobs" > "$attempt_file" 2>/dev/null || true
        (
            max_anon=0
            while :; do
                v="$(sample_cgroup_anon)"
                case "$v" in ''|*[!0-9]*) v=0 ;; esac
                [ "$v" -gt "$max_anon" ] && max_anon="$v"
                printf '%s\n' "$max_anon" > /tmp/cgroup-anon-peak.tmp 2>/dev/null && mv /tmp/cgroup-anon-peak.tmp /tmp/cgroup-anon-peak 2>/dev/null || true
                sleep 0.2
            done
        ) &
        sampler=$!
        oom_before="$(cgroup_oom_kills)"
        if (cd /work/worktree && buildah --root "$root" --runroot "$runroot" bud --isolation chroot --network host --tls-verify=false --build-arg "VERSION=$REV" --build-arg "GIT_REVISION=$REV" --build-arg "VERSION_ID=$REV" --build-arg "CARGO_BUILD_JOBS=$cargo_jobs" $mirror_args -t "$push_image" -f Dockerfile .); then
            build_ok=1
        else
            build_ok=0
        fi
        kill "$sampler" 2>/dev/null || true
        wait "$sampler" 2>/dev/null || true
        oom_after="$(cgroup_oom_kills)"
        rm -f "$attempt_file" 2>/dev/null || true
        if [ "$oom_after" -gt "$oom_before" ] 2>/dev/null; then
            if [ "$cargo_jobs" -gt 1 ]; then
                new_cap=$((cargo_jobs - 1))
                if [ "$cap" -le 0 ] || [ "$new_cap" -lt "$cap" ]; then
                    cap="$new_cap"
                    printf '%s\n' "$cap" > "$cap_file" 2>/dev/null || true
                fi
            fi
            echo "site-image-supply: cargo build hit cgroup OOM at jobs=$cargo_jobs; retrying lower next time" >&2
            exit 1
        fi
        if [ "$build_ok" = 1 ]; then
            peak="$(cat /tmp/cgroup-anon-peak 2>/dev/null || echo 0)"
            case "$peak" in ''|*[!0-9]*) peak=0 ;; esac
            if [ "$peak" -gt 0 ]; then
                observed_per_job=$(( (peak + cargo_jobs - 1) / cargo_jobs ))
                if [ "$observed_per_job" -gt "$per_job" ]; then
                    per_job="$observed_per_job"
                    printf '%s\n' "$per_job" > "$per_job_file" 2>/dev/null || true
                fi
            fi
            built_rev="$(image_revision "$push_image")"
            if [ "$built_rev" != "$REV" ]; then
                echo "site-image-supply source build produced revision ${built_rev:-<empty>} instead of $REV" >&2
                continue
            fi
            if buildah --root "$root" --runroot "$runroot" push --tls-verify=false "$push_image"; then
                record_result source-build 0 0 1 0 "remote=$remote"
                exit 0
            fi
        fi
    fi
done
# 4. cross-site tunnel: last resort only, after every earlier path failed.
if [ "${TUNNEL_FALLBACK:-0}" = "1" ]; then
    if buildah --root "$root" --runroot "$runroot" pull --tls-verify=false "$src_image"; then
        src_rev="$(image_revision "$src_image")"
        if [ "$src_rev" != "$REV" ]; then
            echo "site-image-supply tunnel source has revision ${src_rev:-<empty>} instead of $REV" >&2
        elif buildah --root "$root" --runroot "$runroot" tag "$src_image" "$push_image" \
            && buildah --root "$root" --runroot "$runroot" push --tls-verify=false "$push_image"; then
            record_result tunnel 0 0 0 1 "source=writer-registry"
            exit 0
        fi
    fi
fi

record_result hold 0 0 0 0 "all supply paths failed"
exit 1
"#
    .replace("__OCI_REVISION_LABEL__", OCI_REVISION_LABEL)
}

/// Kubernetes Job that supplies `rev` into `site`'s local registry. It runs on a
/// node of that site (so the job image and the registry write stay inside the
/// site), mounts the node's buildah store, and carries the priority order in
/// its script rather than leaning on a cross-site pull-through proxy.
pub fn site_build_job(spec: &SiteBuildJobSpec<'_>, registry_port: u16) -> Value {
    let tag = image_tag(spec.rev);
    let host = site_registry_host(spec.namespace, spec.site, registry_port);
    let writer = format!(
        "{}.{}.{}:{}",
        cog_core::topology::REGISTRY,
        spec.namespace,
        cog_core::topology::CLUSTER_DOMAIN,
        registry_port
    );
    let git_mirror_host_path = format!("{}/git-mirror", cog_core::paths::DATA_DIR);
    let url = format!("http://{host}");
    let name = job_name(spec.site, spec.rev);
    let script = build_script();
    let mut node_selector = serde_json::Map::new();
    node_selector.insert(spec.site_label.to_string(), json!(spec.site));
    json!({
        "apiVersion": "batch/v1",
        "kind": "Job",
        "metadata": {
            "name": name,
            "namespace": spec.namespace,
            "labels": {
                "cogneva.io/site-image-supply": "true",
                "cogneva.io/site-image-site": spec.site,
            }
        },
        "spec": {
            "backoffLimit": 0,
            "template": {
                "metadata": {
                    "labels": {
                        "cogneva.io/site-image-supply": "true",
                        "cogneva.io/site-image-site": spec.site,
                    }
                },
                "spec": {
                    "restartPolicy": "Never",
                    "nodeSelector": Value::Object(node_selector),
                    "containers": [{
                        "name": "site-build",
                        "image": spec.builder_image,
                        "imagePullPolicy": "IfNotPresent",
                        "command": ["/bin/sh", "-ec", script],
                        "securityContext": {"privileged": true},
                        "env": [
                            {"name": "REV", "value": spec.rev},
                            {"name": "TAG", "value": tag},
                            {"name": "LOCAL_REGISTRY_HOST", "value": spec.local_registry.trim_end_matches('/')},
                            {"name": "SITE_REGISTRY_HOST", "value": host},
                            {"name": "SITE_REGISTRY_URL", "value": url},
                            {"name": "WRITER_REGISTRY_HOST", "value": writer},
                            {"name": "SOURCE_REMOTES", "value": spec.source_remotes},
                            {"name": "TUNNEL_FALLBACK", "value": "1"}
                        ],
                        "volumeMounts": [
                            {"name": "buildah-store", "mountPath": "/var/lib/containers"},
                            {"name": "site-build-work", "mountPath": "/work"},
                            {"name": "git-mirror", "mountPath": "/host-git-mirror", "readOnly": true},
                            {"name": "host-usr", "mountPath": "/host-usr", "readOnly": true},
                            {"name": "host-run", "mountPath": "/host-run", "readOnly": false}
                        ]
                    }],
                    "volumes": [
                        {"name": "buildah-store", "hostPath": {"path": "/var/lib/cogneva-buildah", "type": "DirectoryOrCreate"}},
                        {"name": "site-build-work", "emptyDir": {}},
                        {"name": "git-mirror", "hostPath": {"path": git_mirror_host_path, "type": "DirectoryOrCreate"}},
                        {"name": "host-usr", "hostPath": {"path": "/usr", "type": "Directory"}},
                        {"name": "host-run", "hostPath": {"path": "/run", "type": "Directory"}}
                    ]
                }
            }
        }
    })
}

/// What the site build Job observed and which path it actually took. The
/// deployer parses this back and checks it against `select_path`; a Job that
/// claims a later path while an earlier one was observed is rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SupplyResult {
    pub path: SupplyPath,
    pub observation: SiteImageObservation,
}

/// Parse the structured `path=... local=... site_lan=... public_source=...
/// tunnel=...` line a build Job writes to stdout and its termination message.
pub fn parse_supply_result(message: &str) -> Option<SupplyResult> {
    for line in message.lines() {
        let line = line.trim();
        if !line.starts_with("path=") {
            continue;
        }
        let mut path = None;
        let mut local = None;
        let mut lan = None;
        let mut public = None;
        let mut tunnel = None;
        for token in line.split_whitespace() {
            let Some((key, value)) = token.split_once('=') else {
                continue;
            };
            match key {
                "path" => path = SupplyPath::from_label(value),
                "local" => local = parse_bool_flag(value),
                "site_lan" => lan = parse_bool_flag(value),
                "public_source" => public = parse_bool_flag(value),
                "tunnel" => tunnel = parse_bool_flag(value),
                _ => {}
            }
        }
        return Some(SupplyResult {
            path: path?,
            observation: SiteImageObservation {
                local_present: local?,
                site_lan_present: lan?,
                public_source_reachable: public?,
                tunnel_available: tunnel?,
            },
        });
    }
    None
}

fn parse_bool_flag(value: &str) -> Option<bool> {
    match value {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

/// Check that a Job's claimed path is exactly what the shared priority rule
/// says to pick for the observations the Job reported. `Hold` is never a
/// successful supply result.
pub fn verify_supply_result(result: &SupplyResult) -> Result<(), String> {
    if result.path == SupplyPath::Hold {
        return Err("site build job ended in hold".to_string());
    }
    let expected = select_path(result.observation);
    if expected.path != result.path {
        return Err(format!(
            "site build job used path {} but the priority rule requires {} ({})",
            result.path.label(),
            expected.path.label(),
            expected.reason
        ));
    }
    Ok(())
}

/// Read the path a site build Job wrote to its termination message.
pub fn path_from_termination_message(message: &str) -> Option<&str> {
    message.lines().find_map(|line| {
        let rest = line.trim().strip_prefix("path=")?;
        rest.split_whitespace()
            .next()
            .filter(|path| !path.is_empty())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick(local: bool, lan: bool, public: bool, tunnel: bool) -> SupplyPath {
        select_path(SiteImageObservation {
            local_present: local,
            site_lan_present: lan,
            public_source_reachable: public,
            tunnel_available: tunnel,
        })
        .path
    }

    #[test]
    fn every_path_wins_over_the_ones_after_it() {
        assert_eq!(pick(true, true, true, true), SupplyPath::Local);
        assert_eq!(pick(false, true, true, true), SupplyPath::SiteLan);
        assert_eq!(pick(false, false, true, true), SupplyPath::SourceBuild);
        assert_eq!(pick(false, false, false, true), SupplyPath::CrossSiteTunnel);
        assert_eq!(pick(false, false, false, false), SupplyPath::Hold);
    }

    #[test]
    fn tunnel_is_never_chosen_while_an_earlier_path_is_available() {
        for local in [false, true] {
            for lan in [false, true] {
                for public in [false, true] {
                    let path = pick(local, lan, public, true);
                    if local || lan || public {
                        assert_ne!(
                            path,
                            SupplyPath::CrossSiteTunnel,
                            "a tunnel was selected although local={local} lan={lan} public={public}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn the_rendered_job_carries_the_priority_order_inside_the_site() {
        let spec = SiteBuildJobSpec {
            namespace: "cogneva",
            site: "worker",
            site_label: "cogneva.io/site",
            rev: "0123456789abcdef",
            builder_image: "localhost:30500/cogneva:main-old",
            source_remotes: DEFAULT_SOURCE_REMOTES,
            local_registry: "localhost:30500",
        };
        let job = site_build_job(&spec, 5000);
        assert_eq!(
            job.pointer("/spec/template/spec/nodeSelector/cogneva.io~1site"),
            Some(&json!("worker"))
        );
        let script = job
            .pointer("/spec/template/spec/containers/0/command/2")
            .and_then(Value::as_str)
            .expect("the build script");
        let local = script.find("record_result local").expect("local branch");
        let lan = script
            .find("record_result site-lan")
            .expect("site-lan branch");
        let source = script
            .find("record_result source-build")
            .expect("source-build branch");
        let tunnel = script.find("record_result tunnel").expect("tunnel branch");
        assert!(local < lan && lan < source && source < tunnel);
        assert!(script.contains("containerd.sock"));
        assert!(script.contains("source=containerd"));
        assert!(script.contains("configure_public_build_mirrors"));
        assert!(script.contains("image_revision()"));
        assert!(!script.contains("Docker.Config.Labels \"org.opencontainers.image.revision\""));
        assert!(script.contains("CONTAINERS_CONF=/work/containers.conf"));
        assert!(script.contains("network_backend = \"cni\""));
        assert!(script.contains("--build-arg \"CARGO_BUILD_JOBS=$cargo_jobs\""));
        assert!(script.contains("/proc/self/cgroup"));
        assert!(script.contains("/memory.max"));
        assert!(script.contains("site-build-cargo-per-job-bytes"));
        assert!(script.contains("site-build-cargo-attempt-jobs"));
        assert!(script.contains("sample_cgroup_anon"));
        assert!(!script.contains("/ 1536"));
        assert!(!script.contains("CARGO_BUILD_JOB_PEAK_MIB"));
        assert!(script.contains("docker.m.daocloud.io"));
        for mount in ["/host-usr", "/host-run"] {
            let volumes = job
                .pointer("/spec/template/spec/containers/0/volumeMounts")
                .and_then(Value::as_array)
                .expect("volumeMounts");
            assert!(volumes
                .iter()
                .any(|m| m.get("mountPath") == Some(&json!(mount))));
        }
        let env = job
            .pointer("/spec/template/spec/containers/0/env")
            .and_then(Value::as_array)
            .expect("env");
        assert!(env.iter().any(|e| {
            e.get("name") == Some(&json!("SITE_REGISTRY_HOST"))
                && e.get("value")
                    == Some(&json!(
                        "cogneva-registry-worker.cogneva.svc.cluster.local:5000"
                    ))
        }));
        assert!(!script.contains("REGISTRY_PROXY_REMOTEURL"));
    }

    #[test]
    fn the_job_path_is_readable_from_its_termination_message() {
        let message = "site-image-supply path=source-build remote=https://gitee.com/hcipengm/cogneva.git\npath=source-build\n";
        assert_eq!(path_from_termination_message(message), Some("source-build"));
        assert_eq!(path_from_termination_message("no path here"), None);
    }

    #[test]
    fn a_job_result_must_match_the_priority_rule_for_its_observations() {
        let local = parse_supply_result(
            "site-image-supply path=local local=1 site_lan=1 public_source=1 tunnel=1 source=containerd\npath=local local=1 site_lan=1 public_source=1 tunnel=1\n",
        )
        .expect("parsed local result");
        assert_eq!(local.path, SupplyPath::Local);
        verify_supply_result(&local).expect("local wins over every later path");

        let valid_tunnel =
            parse_supply_result("path=tunnel local=0 site_lan=0 public_source=0 tunnel=1\n")
                .expect("parsed tunnel");
        verify_supply_result(&valid_tunnel)
            .expect("tunnel is allowed only when earlier paths are unavailable");

        let invalid_tunnel =
            parse_supply_result("path=tunnel local=1 site_lan=0 public_source=0 tunnel=1\n")
                .expect("parsed invalid tunnel");
        assert!(verify_supply_result(&invalid_tunnel).is_err());

        let hold = parse_supply_result("path=hold local=0 site_lan=0 public_source=0 tunnel=0\n")
            .expect("parsed hold");
        assert!(verify_supply_result(&hold).is_err());
        assert!(parse_supply_result("path=tunnel\n").is_none());
    }

    #[test]
    fn the_builder_image_uses_the_site_registry_tag_that_exists() {
        let tags = vec!["local".to_string(), "main-aaa".to_string()];
        assert_eq!(
            builder_image_for_site(&tags, Some("main-aaa"), "localhost:30500"),
            "localhost:30500/cogneva:main-aaa"
        );
        assert_eq!(
            builder_image_for_site(&["main-aaa".to_string()], None, "localhost:30500"),
            "localhost:30500/cogneva:main-aaa"
        );
        assert_eq!(
            builder_image_for_site(&["local".to_string()], Some("main-new"), "localhost:30500"),
            "localhost:30500/cogneva:local"
        );
        assert_eq!(
            builder_image_for_site(&[], None, "localhost:30500"),
            "localhost:30500/cogneva:local"
        );
    }

    #[test]
    fn job_names_are_deterministic_and_fit_the_kubernetes_limit() {
        let a = job_name("site-a", "0123456789abcdef");
        assert_eq!(a, "cogneva-site-image-site-a-0123456789ab");
        assert_eq!(a, job_name("site-a", "0123456789abcdef"));
        assert!(a.len() <= 63);
    }
}
