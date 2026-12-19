//! Redis: the persistence store behind the queues.
//!
//! One member with its own claim; a one-shot AOF repair before the server, and
//! two sidecars that turn the server's text output into scraper-visible
//! readings. Redis has no HTTP endpoint, so the startup/liveness probes are
//! socket probes and readiness asks `redis-cli ping`.

use super::stateful;
use super::{field_env, labels, Inputs, Profile, PLACEMENT_LABEL, SITE_SERVER};
use cog_core::paths::APP_DIR;
use cog_core::topology::CLUSTER_DOMAIN;
use serde_json::{json, Value};

const REDIS_IMAGE: &str = "redis:7-alpine";
// cap: fixed — the redis protocol port the Service and DSNs name.
const REDIS_PORT: u16 = 6379;
// cap: fixed — the Redis Sentinel port the sentinel contract names.
const SENTINEL_PORT: u16 = 26379;
// cap: fixed — one Sentinel per server site node; quorum 2 of 3 tolerates one.
const SENTINEL_REPLICAS: usize = 3;
const SENTINEL_RESOURCES: &str = r#"
requests: { cpu: 20m, memory: 32Mi }
limits: { cpu: 200m, memory: 128Mi }
"#;
const REDIS_STORAGE: &str = "5Gi";
const REDIS_PASSWORD_KEY: &str = "redis-password";
const SECRET_NAME: &str = cog_core::topology::SECRET_INTERNAL;
const AOF_REPORT_VOLUME: &str = "aof-report";
const AOF_REPORT_PATH: &str = "/report";
// cap: fixed — the exporter sidecar port beside the store.
const AOF_METRICS_PORT: u16 = 9100;
const AOF_EXPORTER_IMAGE: &str = "quay.io/prometheus/node-exporter:v1.12.1-distroless";

const REDIS_RESOURCES: &str = r#"
requests: { cpu: 100m, memory: 128Mi }
limits: { cpu: 500m, memory: 2Gi }
"#;
const AOF_REPAIR_RESOURCES: &str = r#"
requests: { cpu: 10m, memory: 32Mi }
limits: { cpu: 200m, memory: 256Mi }
"#;
const AOF_EXPORTER_RESOURCES: &str = r#"
requests: { cpu: 10m, memory: 16Mi }
limits: { cpu: 100m, memory: 64Mi }
"#;
const INFO_EXPORTER_RESOURCES: &str = r#"
requests: { cpu: 10m, memory: 16Mi }
limits: { cpu: 500m, memory: 64Mi }
"#;

/// The one-shot AOF repair. The probe before the subcommand is deliberate: an
/// image predating `repair-aof` must stand aside with a warning instead of
/// holding the pod in Init.
const AOF_REPAIR_TEMPLATE: &str = r#"report=/report/aof-repair.prom
if ! __COGNEVA_BIN__ --help 2>&1 | grep -q 'repair-aof'; then
  printf '%s 0\n' cogneva_aof_repair_verdict_published > "$report"
  echo "aof-repair: level=warn this image predates the repair-aof command; nothing was inspected"
  exit 0
fi
__COGNEVA_BIN__ repair-aof /data/appendonlydir --metrics-file "$report"
rc=$?
if [ ! -s "$report" ]; then
  printf '%s 0\n' cogneva_aof_repair_verdict_published > "$report"
  echo "aof-repair: level=warn no verdict was published (rc=$rc); the AOF findings are unobservable"
fi
exit $rc
"#;
fn aof_repair() -> String {
    AOF_REPAIR_TEMPLATE.replace("__COGNEVA_BIN__", &format!("{APP_DIR}/cogneva"))
}

/// The INFO poller and the WAL census. It writes the textfile the exporter
/// serves; the cadence travels with the reading so staleness is measurable.
const INFO_EXPORTER: &str = r#"report=/report/redis-info.prom
props=/report/.redis-info.props
walprops=/report/.redis-wal.props
interval=30
wal_interval=300
# How many keys start with `wal:` and how long the longest one is.
# The log list of each agent is never deleted, so this is the pair
# that says whether the per-session cap is holding and how much of
# the dataset the logs are. One EVAL walks the keyspace server side
# and LLENs each match, because the shell would otherwise fork a
# client per key; that walk is why it runs on its own slower clock
# rather than with every INFO. It reads keys, never writes them.
wal_census='local c=0 local n=0 local cur="0" repeat local r=redis.call("SCAN",cur,"MATCH","wal:*","COUNT",1000) cur=r[1] for i=1,#r[2] do local l=redis.call("LLEN",r[2][i]) if l>n then n=l end c=c+1 end until cur=="0" return {c,n}'
value() { sed -n "s/^$1://p" "$props" | head -n 1 | tr -d '\r'; }
line() { sed -n "$2p" "$1" 2>/dev/null | head -n 1; }
scanned=0
while true; do
  if redis-cli -h 127.0.0.1 -p 6379 -a "$REDIS_PASSWORD" --no-auth-warning INFO \
      > "$props" 2>/dev/null && grep -q '^used_memory:' "$props"; then
    now=$(date +%s)
    # The census writes its own file and is read back from it, so a
    # failed scan leaves the last pair and an ageing timestamp
    # rather than dropping the series out of the exposition.
    if [ $((now - scanned)) -ge "$wal_interval" ]; then
      census=$(redis-cli -h 127.0.0.1 -p 6379 -a "$REDIS_PASSWORD" --no-auth-warning \
        EVAL "$wal_census" 0 2>/dev/null)
      wal_keys=$(printf '%s\n' "$census" | sed -n '1p')
      wal_max=$(printf '%s\n' "$census" | sed -n '2p')
      case "$wal_keys$wal_max" in
        ''|*[!0-9]*) : ;;
        *) printf '%s\n%s\n%s\n' "$wal_keys" "$wal_max" "$now" \
             > "$walprops.tmp" && mv "$walprops.tmp" "$walprops"
           scanned=$now ;;
      esac
    fi
    db0=$(value db0)
    keys=${db0#*keys=}
    keys=${keys%%,*}
    {
      printf '%s %s\n' "cogneva_redis_memory_used_bytes" "$(value used_memory)"
      printf '%s %s\n' "cogneva_redis_connected_clients" "$(value connected_clients)"
      printf '%s %s\n' "cogneva_redis_maxclients" "$(value maxclients)"
      printf '%s %s\n' "cogneva_redis_info_interval_seconds" "$interval"
      printf '%s %s\n' "cogneva_redis_info_updated_timestamp_seconds" "$now"
      printf '%s %s\n' "cogneva_redis_wal_scan_interval_seconds" "$wal_interval"
      wal_keys=$(line "$walprops" 1)
      wal_max=$(line "$walprops" 2)
      wal_at=$(line "$walprops" 3)
      [ -n "$wal_at" ] && printf '%s %s\n' "cogneva_redis_wal_scan_timestamp_seconds" "$wal_at"
    } > "$report.tmp" && mv "$report.tmp" "$report"
  fi
  sleep "$interval"
done
"#;

fn resources(yaml: &str) -> serde_yaml::Value {
    serde_yaml::from_str(yaml).expect("fixed resource convention")
}

fn secret_env(name: &str, secret: &str, key: &str) -> stateful::EnvVar {
    stateful::EnvVar {
        name: name.into(),
        value: String::new(),
        field_path: None,
        secret_key_ref: Some(stateful::SecretKeyRef {
            name: secret.into(),
            key: key.into(),
        }),
    }
}

fn mount(name: &str, path: &str) -> stateful::VolumeMount {
    stateful::VolumeMount {
        name: name.into(),
        mount_path: path.into(),
        read_only: false,
    }
}

pub fn backend(inputs: &Inputs) -> stateful::BackendSpec {
    let probes = stateful::ProbeSet {
        startup: stateful::ProbeSet::tcp_probe("redis", 0, 5, 5, 60),
        liveness: stateful::ProbeSet::tcp_probe("redis", 0, 20, 10, 6),
        readiness: stateful::Probe {
            action: stateful::ProbeAction::Exec {
                command: vec![
                    "sh".into(),
                    "-c".into(),
                    "redis-cli -a \"$REDIS_PASSWORD\" --no-auth-warning ping".into(),
                ],
            },
            initial_delay_seconds: 0,
            period_seconds: 10,
            timeout_seconds: 10,
            failure_threshold: 6,
        },
    };
    stateful::BackendSpec {
        name: "redis".into(),
        app_name: "redis".into(),
        service_name: "redis".into(),
        component: "message-queue".into(),
        legacy_app_selector: None,
        image: REDIS_IMAGE.into(),
        command: vec![
            "sh".into(),
            "-c".into(),
            format!(
                "redis-server --appendonly yes --dir /data \
                 --requirepass \"$REDIS_PASSWORD\" --masterauth \"$REDIS_PASSWORD\" \
                 --replica-announce-ip \"$POD_NAME.redis.{}.{CLUSTER_DOMAIN}\" \
                 --replica-announce-port {REDIS_PORT}",
                inputs.namespace
            ),
        ],
        args: Vec::new(),
        env: vec![
            secret_env("REDIS_PASSWORD", SECRET_NAME, REDIS_PASSWORD_KEY),
            field_env("POD_NAME"),
        ],
        ports: vec![stateful::Port {
            name: "redis".into(),
            port: REDIS_PORT,
        }],
        mount_path: "/data".into(),
        storage: REDIS_STORAGE.into(),
        storage_class: None,
        resources: resources(REDIS_RESOURCES),
        probes,
        pod_management_policy: String::new(),
        anti_affinity: false,
        replicas: Some(1),
        init_containers: vec![stateful::SidecarSpec {
            name: "aof-repair".into(),
            image: inputs.image.clone(),
            image_pull_policy: "Always",
            command: vec!["sh".into(), "-c".into(), aof_repair()],
            args: Vec::new(),
            env: Vec::new(),
            ports: Vec::new(),
            resources: resources(AOF_REPAIR_RESOURCES),
            startup_probe: None,
            liveness_probe: None,
            readiness_probe: None,
            mounts: vec![
                mount("data", "/data"),
                mount(AOF_REPORT_VOLUME, AOF_REPORT_PATH),
            ],
        }],
        sidecars: vec![
            stateful::SidecarSpec {
                name: "redis-info-exporter".into(),
                image: REDIS_IMAGE.into(),
                image_pull_policy: "IfNotPresent",
                command: vec!["sh".into(), "-c".into(), INFO_EXPORTER.into()],
                args: Vec::new(),
                env: vec![secret_env(
                    "REDIS_PASSWORD",
                    SECRET_NAME,
                    REDIS_PASSWORD_KEY,
                )],
                ports: Vec::new(),
                resources: resources(INFO_EXPORTER_RESOURCES),
                startup_probe: None,
                liveness_probe: None,
                readiness_probe: None,
                mounts: vec![mount(AOF_REPORT_VOLUME, AOF_REPORT_PATH)],
            },
            stateful::SidecarSpec {
                name: "aof-report-exporter".into(),
                image: AOF_EXPORTER_IMAGE.into(),
                image_pull_policy: "IfNotPresent",
                command: Vec::new(),
                args: vec![
                    "--collector.disable-defaults".into(),
                    "--collector.textfile".into(),
                    format!("--collector.textfile.directory={AOF_REPORT_PATH}"),
                ],
                env: Vec::new(),
                ports: vec![stateful::Port {
                    name: "aof-metrics".into(),
                    port: AOF_METRICS_PORT,
                }],
                resources: resources(AOF_EXPORTER_RESOURCES),
                startup_probe: None,
                liveness_probe: None,
                readiness_probe: None,
                mounts: vec![stateful::VolumeMount {
                    name: AOF_REPORT_VOLUME.into(),
                    mount_path: AOF_REPORT_PATH.into(),
                    read_only: true,
                }],
            },
        ],
        extra_mounts: Vec::new(),
        empty_dir_volumes: vec![stateful::EmptyDirVolume {
            name: AOF_REPORT_VOLUME.into(),
            size_limit: Some("1Mi".into()),
        }],
        services: vec![stateful::BackendService {
            name: "redis".into(),
            headless: true,
            publish_not_ready_addresses: false,
            port_names: vec!["redis".into()],
        }],
    }
}

/// The replica member: a stable StatefulSet identity with its own dynamic
/// claim, following the primary Service by DNS. The renderer injects the
/// required anti-affinity against the primary in `render/mod.rs`.
pub fn replica_backend(inputs: &Inputs) -> stateful::BackendSpec {
    let probes = stateful::ProbeSet {
        startup: stateful::ProbeSet::tcp_probe("redis", 0, 5, 5, 60),
        liveness: stateful::ProbeSet::tcp_probe("redis", 0, 20, 10, 6),
        readiness: stateful::Probe {
            action: stateful::ProbeAction::Exec {
                command: vec![
                    "sh".into(),
                    "-c".into(),
                    "redis-cli -a \"$REDIS_PASSWORD\" --no-auth-warning ping".into(),
                ],
            },
            initial_delay_seconds: 0,
            period_seconds: 10,
            timeout_seconds: 10,
            failure_threshold: 6,
        },
    };
    stateful::BackendSpec {
        name: "redis-replica".into(),
        app_name: "redis-replica".into(),
        service_name: "redis-replica".into(),
        component: "message-queue".into(),
        legacy_app_selector: Some("redis-replica".into()),
        image: REDIS_IMAGE.into(),
        command: vec![
            "sh".into(),
            "-c".into(),
            format!(
                "exec redis-server --appendonly yes --dir /data \
                 --requirepass \"$REDIS_PASSWORD\" --masterauth \"$REDIS_PASSWORD\" \
                 --replicaof redis.{}.{} {REDIS_PORT} \
                 --replica-announce-ip \"$POD_NAME.redis-replica.{}.{}\" \
                 --replica-announce-port {REDIS_PORT}",
                inputs.namespace, CLUSTER_DOMAIN, inputs.namespace, CLUSTER_DOMAIN,
            ),
        ],
        args: Vec::new(),
        env: vec![
            secret_env("REDIS_PASSWORD", SECRET_NAME, REDIS_PASSWORD_KEY),
            field_env("POD_NAME"),
        ],
        ports: vec![stateful::Port {
            name: "redis".into(),
            port: REDIS_PORT,
        }],
        mount_path: "/data".into(),
        storage: REDIS_STORAGE.into(),
        storage_class: None,
        resources: resources(REDIS_RESOURCES),
        probes,
        pod_management_policy: String::new(),
        anti_affinity: false,
        replicas: Some(1),
        init_containers: Vec::new(),
        sidecars: Vec::new(),
        extra_mounts: Vec::new(),
        empty_dir_volumes: Vec::new(),
        services: vec![stateful::BackendService {
            name: "redis-replica".into(),
            headless: true,
            publish_not_ready_addresses: true,
            port_names: vec!["redis".into()],
        }],
    }
}

/// Three Sentinels watching the stable primary member name. The sidecar loop
/// follows redis-0's Pod IP only while redis-0 is still the active master; it
/// never drags an active promoted master back to the demoted redis-0.
pub fn sentinel(inputs: &Inputs) -> Vec<Value> {
    let labels = json!(labels("redis-sentinel", "message-queue"));
    // The live Deployment predates the standard labels and its selector is
    // immutable. Keep `app: redis-sentinel` there and carry both selector
    // labels on the pods so the Service selecting the standard labels finds
    // them.
    let selector = json!({"app": "redis-sentinel"});
    let mut pod_labels = labels.clone();
    if let Some(map) = pod_labels.as_object_mut() {
        map.insert("app".to_string(), json!("redis-sentinel"));
    }
    let ns = &inputs.namespace;
    let primary = format!("redis-0.redis.{ns}.{CLUSTER_DOMAIN}");
    let ns = ns.clone();
    let command = format!(
        r#"cat > /data/sentinel.conf <<CONF
port {SENTINEL_PORT}
sentinel resolve-hostnames yes
sentinel announce-hostnames yes
sentinel monitor cogneva-master {primary} {REDIS_PORT} 2
sentinel auth-pass cogneva-master $REDIS_PASSWORD
sentinel down-after-milliseconds cogneva-master 5000
sentinel failover-timeout cogneva-master 60000
sentinel parallel-syncs cogneva-master 1
CONF
(
  while true; do
    sleep 5
    ip=$(nslookup {primary} 2>/dev/null | awk '/^Address: / && $2 !~ /:/ {{print $2}}' | tail -n1)
    [ -n "$ip" ] || continue
    prev=$(cat /data/redis-0.last-ip 2>/dev/null || true)
    if [ -z "$prev" ]; then
      echo "$ip" > /data/redis-0.last-ip
      continue
    fi
    cur=$(redis-cli -p {SENTINEL_PORT} sentinel get-master-addr-by-name cogneva-master 2>/dev/null | sed -n 1p)
    primary_identity=0
    case "$cur" in
      "$prev"|{primary}) primary_identity=1 ;;
    esac
    if [ "$ip" != "$prev" ] && [ "$primary_identity" = 1 ]; then
      redis-cli -p {SENTINEL_PORT} sentinel remove cogneva-master >/dev/null 2>&1 || true
      redis-cli -p {SENTINEL_PORT} sentinel monitor cogneva-master "$ip" {REDIS_PORT} 2 >/dev/null 2>&1 || true
      redis-cli -p {SENTINEL_PORT} sentinel set cogneva-master auth-pass "$REDIS_PASSWORD" >/dev/null 2>&1 || true
      redis-cli -p {SENTINEL_PORT} sentinel set cogneva-master down-after-milliseconds 5000 >/dev/null 2>&1 || true
      redis-cli -p {SENTINEL_PORT} sentinel set cogneva-master failover-timeout 60000 >/dev/null 2>&1 || true
      redis-cli -p {SENTINEL_PORT} sentinel set cogneva-master parallel-syncs 1 >/dev/null 2>&1 || true
    fi
    if [ "$ip" != "$prev" ]; then
      echo "$ip" > /data/redis-0.last-ip
    fi
  done
) &
exec redis-server /data/sentinel.conf --sentinel
"#
    );
    let service = json!({
        "apiVersion": "v1",
        "kind": "Service",
        "metadata": {"name": "redis-sentinel", "namespace": ns, "labels": labels},
        "spec": {
            "clusterIP": "None",
            "publishNotReadyAddresses": true,
            "selector": labels,
            "ports": [{"name": "sentinel", "port": SENTINEL_PORT, "targetPort": "sentinel"}],
        },
    });
    let mut pod = json!({
        "containers": [{
            "name": "sentinel",
            "image": REDIS_IMAGE,
            "imagePullPolicy": "IfNotPresent",
            "command": ["sh", "-c"],
            "args": [command],
            "env": [{"name": "REDIS_PASSWORD", "valueFrom": {"secretKeyRef": {
                "name": SECRET_NAME, "key": REDIS_PASSWORD_KEY,
            }}}],
            "ports": [{"name": "sentinel", "containerPort": SENTINEL_PORT}],
            "resources": resources(SENTINEL_RESOURCES),
            "volumeMounts": [{"name": "data", "mountPath": "/data"}],
        }],
        "affinity": {"podAntiAffinity": {"preferredDuringSchedulingIgnoredDuringExecution": [{
            "weight": 100,
            "podAffinityTerm": {
                "topologyKey": "kubernetes.io/hostname",
                "labelSelector": {"matchLabels": {"app": "redis-sentinel"}},
            },
        }]}},
        "volumes": [{"name": "data", "emptyDir": {}}],
    });
    if inputs.profile == Profile::Multi {
        pod["nodeSelector"] = json!({PLACEMENT_LABEL: SITE_SERVER});
    }
    let deployment = json!({
        "apiVersion": "apps/v1",
        "kind": "Deployment",
        "metadata": {"name": "redis-sentinel", "namespace": ns, "labels": labels},
        "spec": {
            "replicas": SENTINEL_REPLICAS,
            "selector": {"matchLabels": selector},
            "template": {
                "metadata": {"labels": pod_labels},
                "spec": pod,
            },
        },
    });
    vec![service, deployment]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::test_fixtures;

    #[test]
    fn redis_is_one_member_with_the_repair_and_both_readers() {
        let spec = backend(&test_fixtures::b());
        assert_eq!(spec.replicas, Some(1));
        assert_eq!(spec.storage, REDIS_STORAGE);
        assert_eq!(spec.init_containers.len(), 1);
        assert_eq!(spec.init_containers[0].name, "aof-repair");
        assert_eq!(
            spec.init_containers[0].image,
            "localhost:30500/cogneva:rev-42"
        );
        assert_eq!(spec.init_containers[0].image_pull_policy, "Always");
        assert_eq!(spec.sidecars[0].image_pull_policy, "IfNotPresent");
        assert!(spec.init_containers[0].command[2].contains("repair-aof"));
        assert_eq!(spec.init_containers[0].image_pull_policy, "Always");
        assert!(spec.command[2].contains("--masterauth \"$REDIS_PASSWORD\""));
        assert!(spec.command[2].contains("--replica-announce-ip"));
        assert!(spec.env.iter().any(|e| e.name == "POD_NAME"));
        assert_eq!(spec.sidecars.len(), 2);
        assert_eq!(spec.sidecars[0].image_pull_policy, "IfNotPresent");
        assert_eq!(spec.sidecars[0].name, "redis-info-exporter");
        assert!(spec.sidecars[0].command[2].contains("cogneva_redis_memory_used_bytes"));
        assert_eq!(spec.sidecars[1].name, "aof-report-exporter");
        assert_eq!(spec.sidecars[1].ports[0].port, AOF_METRICS_PORT);
        assert!(spec.sidecars[1].mounts[0].read_only);
        assert_eq!(spec.empty_dir_volumes[0].size_limit.as_deref(), Some("1Mi"));
        assert!(matches!(
            spec.probes.startup.action,
            stateful::ProbeAction::Tcp { .. }
        ));
        assert!(matches!(
            spec.probes.readiness.action,
            stateful::ProbeAction::Exec { .. }
        ));
    }

    #[test]
    fn the_replica_is_a_stable_member_following_the_primary_service() {
        let spec = replica_backend(&test_fixtures::a());
        assert_eq!(spec.name, "redis-replica");
        assert_eq!(spec.app_name, "redis-replica");
        assert_eq!(spec.service_name, "redis-replica");
        assert_eq!(spec.legacy_app_selector.as_deref(), Some("redis-replica"));
        assert_eq!(spec.replicas, Some(1));
        let command = &spec.command[2];
        assert!(command.contains("--masterauth \"$REDIS_PASSWORD\""));
        assert!(command.contains("--replicaof redis.cogneva.svc.cluster.local 6379"));
        assert!(command.contains(
            "--replica-announce-ip \"$POD_NAME.redis-replica.cogneva.svc.cluster.local\""
        ));
        assert!(spec
            .services
            .iter()
            .any(|s| s.name == "redis-replica" && s.headless && s.publish_not_ready_addresses));
    }

    #[test]
    fn three_sentinels_watch_the_stable_primary_name_without_reverting_failover() {
        let docs = sentinel(&test_fixtures::a());
        assert_eq!(docs[0]["kind"], "Service");
        assert_eq!(docs[0]["spec"]["clusterIP"], "None");
        assert_eq!(docs[1]["kind"], "Deployment");
        assert_eq!(docs[1]["spec"]["replicas"], 3);
        let script = docs[1]["spec"]["template"]["spec"]["containers"][0]["args"][0]
            .as_str()
            .expect("sentinel script");
        assert!(script.contains("sentinel resolve-hostnames yes"));
        assert!(script.contains(
            "sentinel monitor cogneva-master redis-0.redis.cogneva.svc.cluster.local 6379 2"
        ));
        assert!(script.contains("redis-0.last-ip"));
        assert!(script.contains("primary_identity=0"));
        assert!(docs[1]["spec"]["template"]["spec"]["nodeSelector"]["cogneva.site"] == "server");
        assert_eq!(
            docs[1]["spec"]["selector"]["matchLabels"],
            json!({"app": "redis-sentinel"})
        );
        let pod_labels = &docs[1]["spec"]["template"]["metadata"]["labels"];
        assert_eq!(pod_labels["app"], "redis-sentinel");
        assert_eq!(pod_labels[cog_core::topology::LABEL_NAME], "redis-sentinel");
        assert_eq!(
            pod_labels[cog_core::topology::LABEL_COMPONENT],
            "message-queue"
        );
        assert_eq!(
            docs[0]["spec"]["selector"],
            json!({
                cog_core::topology::LABEL_NAME: "redis-sentinel",
                cog_core::topology::LABEL_COMPONENT: "message-queue",
            })
        );
    }
}
