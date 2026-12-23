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
    /// Node site where the build Job runs. Usually the target site; the
    /// deployer may choose a roomier site when the target node cannot carry a
    /// source build. The Job still pushes to `site`'s registry.
    pub builder_site: &'a str,
    pub site_label: &'a str,
    pub rev: &'a str,
    pub builder_image: &'a str,
    pub source_remotes: &'a str,
    /// The declared node-local registry endpoint (`localhost:<NodePort>`), used
    /// only to find an image already present in the node's containerd.
    pub local_registry: &'a str,
    /// Container bounds derived from the chosen builder node's allocatable
    /// resources and the namespace's admission constraints. `None` leaves the
    /// pod to the namespace defaults.
    pub resources: Option<SiteBuildResources>,
}

/// A ready non-writer node's measured allocatable capacity. The source build
/// Job is sized from this reading rather than a fixed constant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuilderSite {
    pub site: String,
    pub memory_bytes: u64,
    pub cpu_millicores: u64,
}

/// The CPU and memory bound one site build container may use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SiteBuildResources {
    pub cpu_millicores: u64,
    pub memory_bytes: u64,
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

/// Pick the non-writer site whose ready nodes have the most allocatable
/// memory, from the live node readings. The public source build needs memory
/// for the Rust workspace; a small site node keeps its local image paths but
/// does not have to carry the build alone when another site in the cluster is
/// roomier. `None` when no non-writer site has a readable ready node.
pub fn builder_site_for(nodes: &Value, site_label: &str, writer_site: &str) -> Option<BuilderSite> {
    let mut best: Option<BuilderSite> = None;
    for node in nodes
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let ready = node
            .pointer("/status/conditions")
            .and_then(Value::as_array)
            .is_some_and(|conditions| {
                conditions.iter().any(|condition| {
                    condition.get("type").and_then(Value::as_str) == Some("Ready")
                        && condition.get("status").and_then(Value::as_str) == Some("True")
                })
            });
        if !ready {
            continue;
        }
        if node.pointer("/spec/unschedulable").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        // The site build Job carries no tolerations; a NoSchedule/NoExecute taint
        // makes the node unusable for it even while the node reports Ready.
        if node
            .pointer("/spec/taints")
            .and_then(Value::as_array)
            .is_some_and(|taints| {
                taints.iter().any(|taint| {
                    matches!(
                        taint.get("effect").and_then(Value::as_str),
                        Some("NoSchedule") | Some("NoExecute")
                    )
                })
            })
        {
            continue;
        }
        let Some(site) = node
            .pointer("/metadata/labels")
            .and_then(|labels| labels.get(site_label))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|site| !site.is_empty() && *site != writer_site)
        else {
            continue;
        };
        let memory = node
            .pointer("/status/allocatable/memory")
            .and_then(Value::as_str)
            .and_then(crate::workload_resources::parse_memory_bytes)
            .unwrap_or(0);
        let cpu = node
            .pointer("/status/allocatable/cpu")
            .and_then(Value::as_str)
            .and_then(crate::workload_resources::parse_cpu_millicores)
            .unwrap_or(0);
        if memory == 0 || cpu == 0 {
            continue;
        }
        let candidate = BuilderSite {
            site: site.to_string(),
            memory_bytes: memory,
            cpu_millicores: cpu,
        };
        let take = match &best {
            None => true,
            Some(seen) => {
                candidate.memory_bytes > seen.memory_bytes
                    || (candidate.memory_bytes == seen.memory_bytes && candidate.site < seen.site)
            }
        };
        if take {
            best = Some(candidate);
        }
    }
    best
}

/// The container bound for a site source build: the smallest of the chosen
/// builder node's allocatable capacity, the namespace `LimitRange` container
/// maxima, and whatever the namespace `ResourceQuota` still leaves unused.
/// Every term is a live reading; no size is invented here.
pub fn site_build_resources(
    builder: &BuilderSite,
    limit_ranges: &Value,
    quotas: &Value,
) -> Option<SiteBuildResources> {
    let mut cpu = builder.cpu_millicores;
    let mut memory = builder.memory_bytes;
    if cpu == 0 || memory == 0 {
        return None;
    }
    for item in limit_ranges
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        for limit in item
            .pointer("/spec/limits")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            match limit.get("type").and_then(Value::as_str) {
                Some("Container") | Some("Pod") => {}
                _ => continue,
            }
            if let Some(max) = limit
                .pointer("/max/cpu")
                .and_then(Value::as_str)
                .and_then(crate::workload_resources::parse_cpu_millicores)
            {
                cpu = cpu.min(max);
            }
            if let Some(max) = limit
                .pointer("/max/memory")
                .and_then(Value::as_str)
                .and_then(crate::workload_resources::parse_memory_bytes)
            {
                memory = memory.min(max);
            }
        }
    }
    for quota in quotas
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        for (keys, is_cpu) in [
            (["limits.cpu", "requests.cpu"], true),
            (["limits.memory", "requests.memory"], false),
        ] {
            for key in keys {
                let Some(hard) = quota
                    .pointer("/status/hard")
                    .and_then(|hard| hard.get(key))
                    .and_then(Value::as_str)
                else {
                    continue;
                };
                let used = quota
                    .pointer("/status/used")
                    .and_then(|used| used.get(key))
                    .and_then(Value::as_str)
                    .unwrap_or("0");
                let remaining = if is_cpu {
                    let hard = crate::workload_resources::parse_cpu_millicores(hard);
                    let used = crate::workload_resources::parse_cpu_millicores(used);
                    match (hard, used) {
                        (Some(hard), Some(used)) => hard.saturating_sub(used),
                        _ => continue,
                    }
                } else {
                    let hard = crate::workload_resources::parse_memory_bytes(hard);
                    let used = crate::workload_resources::parse_memory_bytes(used);
                    match (hard, used) {
                        (Some(hard), Some(used)) => hard.saturating_sub(used),
                        _ => continue,
                    }
                };
                if is_cpu {
                    cpu = cpu.min(remaining);
                } else {
                    memory = memory.min(remaining);
                }
            }
        }
    }
    if cpu == 0 || memory == 0 {
        return None;
    }
    Some(SiteBuildResources {
        cpu_millicores: cpu,
        memory_bytes: memory,
    })
}

/// Site-image Jobs for revisions other than `rev`. The deployer removes these
/// before dispatching a new revision's supply: a superseded job left running
/// builds two revisions at the same site concurrently, over the node's
/// single-build budget.
pub fn stale_job_names(jobs: &Value, rev: &str) -> Vec<String> {
    let suffix = format!("-{}", crate::mainline_deployer::rev12(rev));
    jobs.pointer("/items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|job| {
            job.pointer("/metadata/labels/cogneva.io~1site-image-supply")
                .and_then(Value::as_str)
                == Some("true")
        })
        .filter_map(|job| job.pointer("/metadata/name").and_then(Value::as_str))
        .filter(|name| name.starts_with(JOB_PREFIX) && !name.ends_with(&suffix))
        .map(str::to_string)
        .collect()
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
/// Shell snippet that decides the network profile the same way the meta-bootstrap
/// does (same restricted-net signals, same `COGNEVA_CN_MIRROR` override) and, in
/// a restricted network, defaults to the domestic mirrors from cog-core's shared
/// tables — measuring real download throughput to pick the crates mirror instead
/// of risking the foreign origin.
fn mirror_selection_script() -> String {
    use cog_core::contract::transport::{
        MirrorCandidate, APT_CN_MIRRORS, CN_MIRROR_ENV, CRATES_CN_MIRRORS, DOCKER_IO_CN_MIRRORS,
        NPM_CN_MIRRORS, RESTRICTED_NET_SIGNALS, RUSTUP_CN_MIRRORS,
    };
    fn specs(table: &[MirrorCandidate]) -> String {
        table
            .iter()
            .map(|c| format!("'{}|{}|{}'", c.value, c.aux, c.probe_url))
            .collect::<Vec<_>>()
            .join(" ")
    }
    fn samples(table: &[MirrorCandidate]) -> String {
        table
            .iter()
            .map(|c| format!("'{}|{}'", c.value, c.sample_url))
            .collect::<Vec<_>>()
            .join(" ")
    }
    let signals = RESTRICTED_NET_SIGNALS.join(" ");
    format!(
        r#"# Network profile and mirrors are shared with the meta-bootstrap: same
# restricted-net signals, same {cn_env} override; a restricted network defaults
# to domestic mirrors and picks the crates mirror by measured download speed.
cn_mirror=""
cn_reason=""
case "${{{cn_env}:-}}" in
    1) cn_mirror=1; cn_reason="{cn_env}=1" ;;
    0) cn_mirror=0; cn_reason="{cn_env}=0" ;;
esac
reachable() {{
    code="$(curl -sS -o /dev/null --connect-timeout 3 --max-time 5 -w '%{{http_code}}' "$1" 2>/dev/null || true)"
    [ -n "$code" ] && [ "$code" != "000" ]
}}
if [ -z "$cn_mirror" ]; then
    blocked=""
    for url in {signals}; do
        reachable "$url" || blocked="$blocked $url"
    done
    if [ -n "$blocked" ]; then
        cn_mirror=1
        cn_reason="restricted (unreachable:$blocked)"
    else
        cn_mirror=0
        cn_reason="open (all signals reachable)"
    fi
fi
echo "site-image-supply network profile: cn_mirror=$cn_mirror ($cn_reason)" >&2
mirror_args=""
add_mirror_arg() {{ mirror_args="$mirror_args --build-arg $1=$2"; }}
measure_bps() {{
    curl -fsSL -o /dev/null --connect-timeout 4 --max-time 10 -w '%{{speed_download}}' "$1" 2>/dev/null || printf '0'
}}
pick_reachable() {{
    first=""; chosen=""; arch="$(uname -m)"
    for spec in "$@"; do
        spec="$(printf '%s' "$spec" | sed "s/{{arch}}/$arch/g")"
        value="${{spec%%|*}}"; rest="${{spec#*|}}"; aux="${{rest%%|*}}"; probe="${{rest#*|}}"
        [ -n "$first" ] || first="$value|$aux"
        if reachable "$probe"; then chosen="$value|$aux"; break; fi
    done
    [ -n "$chosen" ] || chosen="$first"
    printf '%s' "$chosen"
}}
pick_fastest() {{
    best=""; best_bps=0; fallback=""
    for spec in "$@"; do
        value="${{spec%%|*}}"; sample="${{spec#*|}}"
        [ -n "$fallback" ] || fallback="$value"
        bps="$(measure_bps "$sample")"
        case "$bps" in ''|*[!0-9.]*) bps=0 ;; esac
        echo "site-image-supply mirror speed: $value=${{bps}}B/s" >&2
        if awk -v a="$bps" -v b="$best_bps" 'BEGIN {{ exit !(a > b) }}'; then
            best="$value"; best_bps="$bps"
        fi
    done
    if [ -n "$best" ]; then printf '%s' "$best"; else printf '%s' "$fallback"; fi
}}
configure_public_build_mirrors() {{
    if [ "$cn_mirror" != "1" ]; then
        echo "site-image-supply mirrors: open network, keeping default origins" >&2
        return 0
    fi
    rustup_spec="$(pick_reachable {rustup})"
    rustup_dist="${{rustup_spec%%|*}}"
    rustup_update="${{rustup_spec#*|}}"
    add_mirror_arg RUST_TOOLCHAIN stable
    add_mirror_arg RUSTUP_DIST_SERVER "$rustup_dist"
    add_mirror_arg RUSTUP_UPDATE_ROOT "$rustup_update"
    crates_mirror="$(pick_fastest {crates})"
    add_mirror_arg CARGO_REGISTRY_SPARSE "$crates_mirror"
    apt_host="$(pick_fastest {apt})"
    add_mirror_arg APT_MIRROR_HOST "$apt_host"
    npm_spec="$(pick_reachable {npm})"
    npm_registry="${{npm_spec%%|*}}"
    add_mirror_arg NPM_REGISTRY "$npm_registry"
    docker_spec="$(pick_reachable {docker})"
    docker_mirror="${{docker_spec%%|*}}"
    mkdir -p /etc/containers/registries.conf.d
    printf 'unqualified-search-registries = ["docker.io"]\n[[registry]]\nprefix = "docker.io"\nlocation = "docker.io"\n[[registry.mirror]]\nlocation = "%s"\n' "$docker_mirror" > /etc/containers/registries.conf.d/000-cogneva-mirrors.conf
    echo "site-image-supply mirrors: rustup=$rustup_dist crates=$crates_mirror apt=$apt_host npm=$npm_registry docker=$docker_mirror" >&2
}}
configure_public_build_mirrors"#,
        cn_env = CN_MIRROR_ENV,
        signals = signals,
        rustup = specs(RUSTUP_CN_MIRRORS),
        crates = samples(CRATES_CN_MIRRORS),
        apt = samples(APT_CN_MIRRORS),
        npm = specs(NPM_CN_MIRRORS),
        docker = specs(DOCKER_IO_CN_MIRRORS),
    )
}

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

site_budget_wrapper=__SITE_BUDGET_WRAPPER__
build_unfit_code=__UNFIT_EXIT_CODE__
budget_attempt_file=__CARGO_BUDGET_ATTEMPT_FILE__
local_registry="${LOCAL_REGISTRY_HOST%/}"
# The k3s bundled ctr is a static Go binary and its own resolver failed on the
# site-registry Service FQDN inside site jobs even while libc/curl resolved it;
# resolve the host through the pod resolver once and push to that address.
site_registry_port="${SITE_REGISTRY_HOST##*:}"
site_registry_name="${SITE_REGISTRY_HOST%:*}"
site_registry_ip="$(getent hosts "$site_registry_name" 2>/dev/null | awk '{print $1; exit}')"
if [ -n "$site_registry_ip" ]; then
    push_registry="$site_registry_ip:$site_registry_port"
else
    push_registry="$SITE_REGISTRY_HOST"
fi
push_image="$push_registry/cogneva:$TAG"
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

# Reclaim buildah working containers and dangling layers left by earlier jobs
# (evicted or killed jobs never reach their own cleanup). Named images stay in
# place so the local-push branch and the layer cache keep working; without
# this, a small site node crosses its eviction threshold after a few builds.
buildah --root "$root" --runroot "$runroot" rm --all >/dev/null 2>&1 || true
buildah --root "$root" --runroot "$runroot" rmi --prune >/dev/null 2>&1 || true

# 1. local: an image with this revision is already on this node (containerd or
# the shared buildah store). Push that local image to the site registry.
if [ -n "$ctr_kind" ]; then
    local_alias="$(printf '%s' "$local_registry" | sed 's/^localhost:/127.0.0.1:/')"
    # Check the declared local registry names and any other local reference
    # already carrying this revision's tag: the image may have been loaded
    # under the writer or another site's registry name.
    for ctr_ref in "$local_registry/cogneva:$TAG" "$local_alias/cogneva:$TAG" \
        $(ctr_run images ls -q 2>/dev/null | grep -E "/cogneva:$TAG$" || true); do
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
# Any local tag carrying this revision counts, not only this site's push name:
# the shared buildah store on a builder node already holds the image another
# site's job built, and finding it here avoids paying for a second source build.
for local_ref in $(buildah --root "$root" --runroot "$runroot" images --format '{{.Name}}:{{.Tag}}' 2>/dev/null | grep -E ":$TAG$" || true); do
    rev="$(image_revision "$local_ref")"
    if [ "$rev" != "$REV" ]; then
        continue
    fi
    if [ "$local_ref" = "$push_image" ] \
        || buildah --root "$root" --runroot "$runroot" tag "$local_ref" "$push_image"; then
        if buildah --root "$root" --runroot "$runroot" push --tls-verify=false "$push_image"; then
            record_result local 1 0 0 0 "source=buildah"
            exit 0
        fi
    fi
done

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
__MIRROR_SELECTION__
export SITE_BUILD_ROOT="$root" SITE_BUILD_RUNROOT="$runroot" SITE_BUILD_PUSH_IMAGE="$push_image" SITE_BUILD_REV="$REV" SITE_BUILD_MIRROR_ARGS="$mirror_args"
cat > /work/site-build-cmd.sh <<'CMD'
#!/bin/sh
set -eu
# shellcheck disable=SC2086
exec buildah --root "$SITE_BUILD_ROOT" --runroot "$SITE_BUILD_RUNROOT" bud --layers --isolation chroot --network host --tls-verify=false --build-arg "VERSION=$SITE_BUILD_REV" --build-arg "GIT_REVISION=$SITE_BUILD_REV" --build-arg "VERSION_ID=$SITE_BUILD_REV" --build-arg "CARGO_BUILD_JOBS=$CARGO_BUILD_JOBS" $SITE_BUILD_MIRROR_ARGS -t "$SITE_BUILD_PUSH_IMAGE" -f Dockerfile .
CMD
chmod +x /work/site-build-cmd.sh
for remote in $SOURCE_REMOTES; do
    rm -rf /work/worktree
    mkdir -p /work/worktree
    if (cd /work/worktree && git init -q && git remote add origin "$remote" && (git fetch -q origin "$REV" || git fetch -q origin main) && git checkout -q "$REV"); then
        remote_unfit=0
        while :; do
            wrapper_status=0
            (cd /work/worktree && sh -c "$site_budget_wrapper") || wrapper_status=$?
            if [ "$wrapper_status" -eq 0 ]; then
                built_rev="$(image_revision "$push_image")"
                if [ "$built_rev" != "$REV" ]; then
                    echo "site-image-supply source build produced revision ${built_rev:-<empty>} instead of $REV" >&2
                    break
                fi
                if buildah --root "$root" --runroot "$runroot" push --tls-verify=false "$push_image"; then
                    record_result source-build 0 0 1 0 "remote=$remote"
                    exit 0
                fi
                break
            fi
            if [ "$wrapper_status" -eq "$build_unfit_code" ] || [ "$wrapper_status" -gt 128 ]; then
                echo "site-image-supply: source build unavailable (status=$wrapper_status) on remote=$remote" >&2
                remote_unfit=1
                break
            fi
            if [ -f "$budget_attempt_file" ]; then
                echo "site-image-supply: build OOM-killed at the current width; retrying at the lowered measured budget" >&2
                continue
            fi
            break
        done
        if [ "$remote_unfit" = "1" ]; then
            break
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
    .replace("__MIRROR_SELECTION__", &mirror_selection_script())
    .replace("__OCI_REVISION_LABEL__", OCI_REVISION_LABEL)
    .replace(
        "__SITE_BUDGET_WRAPPER__",
        &cog_core::build_budget::shell_quote(&cog_core::build_budget::render_run_wrapper(
            cog_core::build_budget::CONTAINER_STATE_DIR,
            cog_core::build_budget::SamplingMode::Cgroup,
            "sh /work/site-build-cmd.sh",
        )),
    )
    .replace(
        "__UNFIT_EXIT_CODE__",
        &cog_core::build_budget::UNFIT_EXIT_CODE.to_string(),
    )
    .replace(
        "__CARGO_BUDGET_ATTEMPT_FILE__",
        &format!(
            "{}/{}",
            cog_core::build_budget::CONTAINER_STATE_DIR,
            cog_core::build_budget::ATTEMPT_FILE
        ),
    )
}

/// Kubernetes Job that supplies `rev` into `site`'s local registry. It runs on a
/// node of `builder_site` (frequently the target site itself, or a roomier
/// site when the target cannot carry the source build), mounts that node's
/// buildah store, and carries the priority order in its script rather than
/// leaning on a cross-site pull-through proxy.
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
    node_selector.insert(spec.site_label.to_string(), json!(spec.builder_site));
    let mut container = json!({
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
    });
    if let Some(resources) = spec.resources {
        let cpu = crate::workload_resources::cpu_quantity(resources.cpu_millicores);
        let memory = crate::workload_resources::memory_quantity(resources.memory_bytes);
        container["resources"] = json!({
            "requests": {"cpu": cpu, "memory": memory},
            "limits": {"cpu": cpu, "memory": memory}
        });
    }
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
                    "containers": [container],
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

/// True when a site build Job's Pod is waiting on the scheduler because no
/// node can take its resource request. That is a measurement about the chosen
/// builder node, not a slow build: the site must fall back to the tunnel path.
pub fn pod_is_unschedulable(pods: &Value) -> bool {
    pods.get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .any(|pod| {
            pod.pointer("/status/phase").and_then(Value::as_str) == Some("Pending")
                && pod
                    .pointer("/status/conditions")
                    .and_then(Value::as_array)
                    .is_some_and(|conditions| {
                        conditions.iter().any(|condition| {
                            condition.get("type").and_then(Value::as_str) == Some("PodScheduled")
                                && condition.get("status").and_then(Value::as_str) == Some("False")
                                && condition.get("reason").and_then(Value::as_str)
                                    == Some("Unschedulable")
                        })
                    })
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
    fn stale_jobs_from_other_revisions_are_the_ones_to_remove() {
        let jobs = json!({"items": [
            {"metadata": {"name": "cogneva-site-image-site-a-0123456789ab",
                          "labels": {"cogneva.io/site-image-supply": "true"}}},
            {"metadata": {"name": "cogneva-site-image-site-b-111111111111",
                          "labels": {"cogneva.io/site-image-supply": "true"}}},
            {"metadata": {"name": "cogneva-mainline-0123456789ab",
                          "labels": {"cogneva.io/site-image-supply": "true"}}},
            {"metadata": {"name": "unrelated", "labels": {}}}
        ]});
        assert_eq!(
            stale_job_names(&jobs, "0123456789abcdef"),
            vec!["cogneva-site-image-site-b-111111111111"]
        );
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
    fn the_builder_site_is_the_roomiest_ready_non_writer_site() {
        let nodes = json!({
            "items": [
                {"metadata": {"labels": {"cogneva.io/site": "server"}},
                 "status": {"conditions": [{"type": "Ready", "status": "True"}],
                            "allocatable": {"cpu": "8", "memory": "64Gi"}}},
                {"metadata": {"labels": {"cogneva.io/site": "site-a"}},
                 "status": {"conditions": [{"type": "Ready", "status": "True"}],
                            "allocatable": {"cpu": "2", "memory": "4Gi"}}},
                {"metadata": {"labels": {"cogneva.io/site": "site-b"}},
                 "status": {"conditions": [{"type": "Ready", "status": "True"}],
                            "allocatable": {"cpu": "4", "memory": "8Gi"}}},
                {"metadata": {"labels": {"cogneva.io/site": "down"}},
                 "status": {"conditions": [{"type": "Ready", "status": "False"}],
                            "allocatable": {"cpu": "64", "memory": "128Gi"}}}
            ]
        });
        let builder = builder_site_for(&nodes, "cogneva.io/site", "server").expect("builder");
        assert_eq!(builder.site, "site-b");
        assert_eq!(
            builder,
            BuilderSite {
                site: "site-b".to_string(),
                memory_bytes: 8 * 1024 * 1024 * 1024,
                cpu_millicores: 4000,
            }
        );
        let swapped = json!({
            "items": [
                {"metadata": {"labels": {"cogneva.io/site": "site-a"}},
                 "status": {"conditions": [{"type": "Ready", "status": "True"}],
                            "allocatable": {"cpu": "8", "memory": "16Gi"}}},
                {"metadata": {"labels": {"cogneva.io/site": "site-b"}},
                 "status": {"conditions": [{"type": "Ready", "status": "True"}],
                            "allocatable": {"cpu": "4", "memory": "8Gi"}}}
            ]
        });
        assert_eq!(
            builder_site_for(&swapped, "cogneva.io/site", "server")
                .as_ref()
                .map(|builder| builder.site.as_str()),
            Some("site-a")
        );
    }

    #[test]
    fn build_resources_follow_the_live_node_limit_range_and_quota_readings() {
        let builder = BuilderSite {
            site: "site-a".to_string(),
            memory_bytes: 64 * 1024 * 1024 * 1024,
            cpu_millicores: 24_000,
        };
        let empty = json!({});
        assert_eq!(
            site_build_resources(&builder, &empty, &empty),
            Some(SiteBuildResources {
                cpu_millicores: 24_000,
                memory_bytes: 64 * 1024 * 1024 * 1024,
            })
        );
        let limit_ranges = json!({"items": [{"spec": {"limits": [{
            "type": "Container",
            "max": {"cpu": "8", "memory": "16Gi"}
        }]}}]});
        let quotas = json!({"items": [{"status": {
            "hard": {
                "limits.cpu": "92",
                "requests.cpu": "73",
                "limits.memory": "154Gi",
                "requests.memory": "131Gi"
            },
            "used": {
                "limits.cpu": "83750m",
                "requests.cpu": "13750m",
                "limits.memory": "114848Mi",
                "requests.memory": "17232Mi"
            }
        }}]});
        let bounded = site_build_resources(&builder, &limit_ranges, &quotas).expect("bounded");
        assert_eq!(bounded.cpu_millicores, 8000);
        assert_eq!(bounded.memory_bytes, 16 * 1024 * 1024 * 1024);

        let tighter_quota = json!({"items": [{"status": {
            "hard": {"limits.cpu": "10", "limits.memory": "12Gi"},
            "used": {"limits.cpu": "8", "limits.memory": "10Gi"}
        }}]});
        let tighter = site_build_resources(&builder, &limit_ranges, &tighter_quota).expect("tight");
        assert_eq!(tighter.cpu_millicores, 2000);
        assert_eq!(tighter.memory_bytes, 2 * 1024 * 1024 * 1024);

        let smaller_node = BuilderSite {
            site: "site-b".to_string(),
            memory_bytes: 3 * 1024 * 1024 * 1024,
            cpu_millicores: 3000,
        };
        let from_node =
            site_build_resources(&smaller_node, &limit_ranges, &quotas).expect("node bound");
        assert_eq!(from_node.cpu_millicores, 3000);
        assert_eq!(from_node.memory_bytes, 3 * 1024 * 1024 * 1024);
    }

    #[test]
    fn a_build_job_can_run_on_another_site_and_still_name_its_target() {
        let spec = SiteBuildJobSpec {
            namespace: "cogneva",
            site: "site-a",
            builder_site: "worker",
            site_label: "cogneva.io/site",
            rev: "0123456789abcdef",
            builder_image: "localhost:30500/cogneva:main-old",
            source_remotes: DEFAULT_SOURCE_REMOTES,
            local_registry: "localhost:30500",
            resources: None,
        };
        let job = site_build_job(&spec, 5000);
        assert_eq!(
            job.pointer("/spec/template/spec/nodeSelector/cogneva.io~1site"),
            Some(&json!("worker"))
        );
        assert_eq!(
            job.pointer("/metadata/labels/cogneva.io~1site-image-site"),
            Some(&json!("site-a"))
        );
        assert_eq!(
            job.pointer("/spec/template/spec/containers/0/env/3/value"),
            Some(&json!(
                "cogneva-registry-site-a.cogneva.svc.cluster.local:5000"
            ))
        );
    }

    #[test]
    fn the_rendered_job_carries_the_priority_order_inside_the_site() {
        let spec = SiteBuildJobSpec {
            namespace: "cogneva",
            site: "worker",
            builder_site: "worker",
            site_label: "cogneva.io/site",
            rev: "0123456789abcdef",
            builder_image: "localhost:30500/cogneva:main-old",
            source_remotes: DEFAULT_SOURCE_REMOTES,
            local_registry: "localhost:30500",
            resources: Some(SiteBuildResources {
                cpu_millicores: 8000,
                memory_bytes: 16 * 1024 * 1024 * 1024,
            }),
        };
        let job = site_build_job(&spec, 5000);
        assert_eq!(
            job.pointer("/spec/template/spec/nodeSelector/cogneva.io~1site"),
            Some(&json!("worker"))
        );
        assert_eq!(
            job.pointer("/spec/template/spec/containers/0/resources/limits/cpu"),
            Some(&json!("8"))
        );
        assert_eq!(
            job.pointer("/spec/template/spec/containers/0/resources/limits/memory"),
            Some(&json!("16Gi"))
        );
        assert_eq!(
            job.pointer("/spec/template/spec/containers/0/resources/requests/memory"),
            Some(&json!("16Gi"))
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
        // Environment detection and mirror tables come from the same contract as
        // the meta-bootstrap: all restricted-net signals, the CN override, a
        // speed measurement for the crates mirror, and no dependency on container
        // registry reachability as the switch for mirrors.
        for signal in cog_core::contract::transport::RESTRICTED_NET_SIGNALS {
            assert!(script.contains(signal), "script misses net signal {signal}");
        }
        assert!(script.contains(cog_core::contract::transport::CN_MIRROR_ENV));
        assert!(script.contains("speed_download"));
        for candidate in cog_core::contract::transport::CRATES_CN_MIRRORS {
            assert!(script.contains(candidate.value));
            assert!(script.contains(candidate.sample_url));
        }
        assert!(!script.contains("registry-1.docker.io/v2/ 2>/dev/null; then"));
        let mirrors_start = script
            .find("configure_public_build_mirrors() {")
            .expect("mirror probe function");
        let mirrors_fn = &script[mirrors_start..];
        let mirrors_fn = &mirrors_fn[..mirrors_fn.find("\n}\n").expect("function end")];
        assert!(mirrors_fn.contains("CARGO_REGISTRY_SPARSE"));
        assert!(mirrors_fn.contains("cn_mirror"));
        {
            use std::io::Write;
            let mut child = std::process::Command::new("sh")
                .arg("-n")
                .stdin(std::process::Stdio::piped())
                .spawn()
                .expect("sh -n");
            child
                .stdin
                .take()
                .expect("stdin")
                .write_all(script.as_bytes())
                .expect("write script");
            assert!(
                child.wait().expect("wait sh -n").success(),
                "rendered build script must parse under sh"
            );
        }
        assert!(script.contains("image_revision()"));
        assert!(!script.contains("Docker.Config.Labels \"org.opencontainers.image.revision\""));
        assert!(script.contains("CONTAINERS_CONF=/work/containers.conf"));
        assert!(script.contains("network_backend = \"cni\""));
        assert!(script.contains("rm --all"));
        assert!(script.contains("rmi --prune"));
        assert!(script.contains("site_registry_ip=\"$(getent hosts"));
        let expected_wrapper =
            cog_core::build_budget::shell_quote(&cog_core::build_budget::render_run_wrapper(
                cog_core::build_budget::CONTAINER_STATE_DIR,
                cog_core::build_budget::SamplingMode::Cgroup,
                "sh /work/site-build-cmd.sh",
            ));
        assert!(script.contains("site_budget_wrapper="));
        assert!(script.contains(&expected_wrapper));
        assert!(script.contains("CARGO_BUILD_JOBS=$CARGO_BUILD_JOBS"));
        assert!(script.contains("bud --layers"));
        assert!(script.contains(&format!(
            "build_unfit_code={}",
            cog_core::build_budget::UNFIT_EXIT_CODE
        )));
        assert!(!script.contains("site-build-cargo-per-job-bytes"));
        assert!(!script.contains("/ 1536"));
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
