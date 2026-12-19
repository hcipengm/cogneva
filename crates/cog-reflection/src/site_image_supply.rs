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

fn site_registry_host(namespace: &str, site: &str, port: u16) -> String {
    format!(
        "{}.{}.svc.cluster.local:{}",
        cache_name(site),
        namespace,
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
mkdir -p "$root" "$runroot"
push_image="$SITE_REGISTRY_HOST/cogneva:$TAG"
src_image="$WRITER_REGISTRY_HOST/cogneva:$TAG"

record_path() {
    printf 'site-image-supply path=%s %s\n' "$1" "${2:-}"
    printf 'path=%s\n' "$1" >> /dev/termination-log 2>/dev/null || true
}

# 1. local: an image with this revision is already in this node's buildah store.
if buildah --root "$root" --runroot "$runroot" images --format '{{.Name}}:{{.Tag}}' 2>/dev/null | grep -Fxq "$push_image"; then
    rev="$(buildah --root "$root" --runroot "$runroot" inspect --type image --format '{{.Docker.Config.Labels "org.opencontainers.image.revision"}}' "$push_image" 2>/dev/null || true)"
    if [ "$rev" = "$REV" ]; then
        if buildah --root "$root" --runroot "$runroot" push --tls-verify=false "$push_image"; then
            record_path local
            exit 0
        fi
    fi
fi

# 2. same-site LAN: the site registry already holds this revision locally.
manifest_accept="application/vnd.oci.image.manifest.v1+json, application/vnd.oci.image.index.v1+json, application/vnd.docker.distribution.manifest.v2+json"
if curl -fsS -H "Accept: $manifest_accept" "$SITE_REGISTRY_URL/v2/cogneva/manifests/$TAG" -o /tmp/site-manifest.json 2>/dev/null; then
    cfg_digest="$(python3 -c 'import json; print(json.load(open("/tmp/site-manifest.json"))["config"]["digest"])' 2>/dev/null || true)"
    if [ -n "$cfg_digest" ] && curl -fsS "$SITE_REGISTRY_URL/v2/cogneva/blobs/$cfg_digest" -o /tmp/site-config.json 2>/dev/null; then
        served_rev="$(python3 -c 'import json; print(json.load(open("/tmp/site-config.json")).get("config",{}).get("Labels",{}).get("org.opencontainers.image.revision",""))' 2>/dev/null || true)"
        if [ "$served_rev" = "$REV" ]; then
            record_path site-lan
            exit 0
        fi
    fi
fi

# 3. public source rebuild: local git mirror first, then the public remotes.
for remote in $SOURCE_REMOTES; do
    rm -rf /work/worktree
    mkdir -p /work/worktree
    if (cd /work/worktree && git init -q && git remote add origin "$remote" && (git fetch -q origin "$REV" || git fetch -q origin main) && git checkout -q "$REV"); then
        if (cd /work/worktree && buildah --root "$root" --runroot "$runroot" bud --isolation chroot --network host --tls-verify=false --build-arg "VERSION=$REV" --build-arg "GIT_REVISION=$REV" -t "$push_image" -f Dockerfile .); then
            built_rev="$(buildah --root "$root" --runroot "$runroot" inspect --type image --format '{{.Docker.Config.Labels "org.opencontainers.image.revision"}}' "$push_image" 2>/dev/null || true)"
            if [ "$built_rev" != "$REV" ]; then
                echo "site-image-supply source build produced revision ${built_rev:-<empty>} instead of $REV" >&2
                continue
            fi
            if buildah --root "$root" --runroot "$runroot" push --tls-verify=false "$push_image"; then
                record_path source-build "remote=$remote"
                exit 0
            fi
        fi
    fi
done

# 4. cross-site tunnel: last resort only, after every earlier path failed.
if [ "${TUNNEL_FALLBACK:-0}" = "1" ]; then
    if buildah --root "$root" --runroot "$runroot" pull --tls-verify=false "$src_image" \
        && buildah --root "$root" --runroot "$runroot" tag "$src_image" "$push_image" \
        && buildah --root "$root" --runroot "$runroot" push --tls-verify=false "$push_image"; then
        record_path tunnel
        exit 0
    fi
fi

record_path hold "all supply paths failed"
exit 1
"#
    .to_string()
}

/// Kubernetes Job that supplies `rev` into `site`'s local registry. It runs on a
/// node of that site (so the job image and the registry write stay inside the
/// site), mounts the node's buildah store, and carries the priority order in
/// its script rather than leaning on a cross-site pull-through proxy.
pub fn site_build_job(spec: &SiteBuildJobSpec<'_>, registry_port: u16) -> Value {
    let tag = image_tag(spec.rev);
    let host = site_registry_host(spec.namespace, spec.site, registry_port);
    let writer = format!(
        "cogneva-registry.{}.svc.cluster.local:{}",
        spec.namespace, registry_port
    );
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
                            {"name": "SITE_REGISTRY_HOST", "value": host},
                            {"name": "SITE_REGISTRY_URL", "value": url},
                            {"name": "WRITER_REGISTRY_HOST", "value": writer},
                            {"name": "SOURCE_REMOTES", "value": spec.source_remotes},
                            {"name": "TUNNEL_FALLBACK", "value": "1"}
                        ],
                        "volumeMounts": [
                            {"name": "buildah-store", "mountPath": "/var/lib/containers"},
                            {"name": "site-build-work", "mountPath": "/work"},
                            {"name": "git-mirror", "mountPath": "/host-git-mirror", "readOnly": true}
                        ]
                    }],
                    "volumes": [
                        {"name": "buildah-store", "hostPath": {"path": "/var/lib/cogneva-buildah", "type": "DirectoryOrCreate"}},
                        {"name": "site-build-work", "emptyDir": {}},
                        {"name": "git-mirror", "hostPath": {"path": "/var/lib/cogneva-data/git-mirror", "type": "DirectoryOrCreate"}}
                    ]
                }
            }
        }
    })
}

/// Read the path a site build Job wrote to its termination message.
pub fn path_from_termination_message(message: &str) -> Option<&str> {
    message.lines().find_map(|line| {
        line.trim()
            .strip_prefix("path=")
            .map(str::trim)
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
        let local = script.find("record_path local").expect("local branch");
        let lan = script
            .find("record_path site-lan")
            .expect("site-lan branch");
        let source = script
            .find("record_path source-build")
            .expect("source-build branch");
        let tunnel = script.find("record_path tunnel").expect("tunnel branch");
        assert!(local < lan && lan < source && source < tunnel);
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
    fn job_names_are_deterministic_and_fit_the_kubernetes_limit() {
        let a = job_name("site-a", "0123456789abcdef");
        assert_eq!(a, "cogneva-site-image-site-a-0123456789ab");
        assert_eq!(a, job_name("site-a", "0123456789abcdef"));
        assert!(a.len() <= 63);
    }
}
