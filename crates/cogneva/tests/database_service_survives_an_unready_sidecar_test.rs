//! The database's Service must keep publishing endpoints while the pod is not
//! Ready.
//!
//! The metrics sidecar shares its pod with the database. On 2026-10-25 that
//! sidecar exited at startup over a flag its image does not know, so the pod
//! never went Ready — and because `postgres` is a **single-replica headless
//! Service**, "not Ready ⇒ no endpoint" reads to every client as "the database
//! does not exist". Postgres itself was serving the whole time; the gateway
//! failed its own migrations against the empty service name, and the pod could
//! not even be replaced, since a rolling update only proceeds from a Ready pod.
//!
//! With one replica there is nothing to fail over to, so withholding the
//! address buys no safety: it only converts one container's crash into the
//! disappearance of the database. Publishing the address instead leaves the
//! failure where it belongs — a client that connects while postgres is really
//! down gets `connection refused`, which names the thing that is broken.
//!
//! The cluster already answers this shape this way elsewhere: the registry
//! Service publishes not-ready addresses for the same reason, so this is the
//! rule being applied rather than a new one.
//!
//! Reading the carriers rather than the template alone: what gets applied is
//! the rendered output, and a field that exists in `values`/templates but never
//! reaches the render is a different way to have the same outage. The template
//! is read too, because a re-render must not drop the field back out.
//!
//! The multi-site profile carries a different database: the Patroni pair, and
//! its carrier is the typed renderer (the chart profile disables the
//! single-replica shape, and the pair is delivered from the renderer's typed
//! input). The headless Service there is judged on the same rule — a joining
//! instance that is not Ready yet still needs its address published — while the
//! leader Services gate on the `role=primary` label the pair writes.

use crate::common;

use common::routes::{read_repo, rendered_root};

/// Every file carrier of the single-replica database Service: the chart
/// template that is the authority, the static copy the in-cluster puller
/// applies, and the two rendered profiles that still carry that shape.
const FILE_CARRIERS: &[&str] = &[
    "deploy/helm/cogneva/templates/postgres.yaml",
    "deploy/k3s/postgres-service.yaml",
    "deploy/rendered/k3s-single/30-service-postgres.yaml",
    "deploy/rendered/k8s-standard/30-service-postgres.yaml",
];

/// The multi-site database's carrier: the typed renderer, read in-process.
fn multi_render() -> Vec<serde_json::Value> {
    let inputs = cogneva::render::Inputs {
        namespace: "delivery-ns".into(),
        profile: cogneva::render::Profile::Multi,
        ready_servers: 3,
        image: "registry.example.invalid/cogneva:test".into(),
        secrets_create: false,
        gateway_max_replicas: 1,
        security_gateway_max_replicas: 1,
        limit_range: cogneva::render::LimitRangeInputs {
            default_cpu: "1437m".into(),
            default_memory: "2669Mi".into(),
            request_cpu: String::new(),
            request_memory: String::new(),
            min_cpu: "10m".into(),
            min_memory: "16Mi".into(),
            pvc_default_storage: "1Gi".into(),
            pvc_max_storage: "935Gi".into(),
            pvc_min_storage: "1Gi".into(),
            largest_cpu_milli: None,
            largest_memory_bytes: None,
            largest_source: cogneva::render::LargestLimitSource::Unmeasured,
        },
        workload_resources: {
            let mut m = std::collections::BTreeMap::new();
            for (name, rc, rm, lc, lm) in [
                ("cogneva", "230m", "1104Mi", "4", "12Gi"),
                ("cogneva-edge", "500m", "512Mi", "2", "3Gi"),
                ("cogneva-evolution", "2050m", "3408Mi", "8", "16Gi"),
                ("cogneva-security-gateway", "10m", "32Mi", "500m", "512Mi"),
                ("cogneva-sandbox-executor", "50m", "144Mi", "4", "8Gi"),
            ] {
                m.insert(
                    name.to_string(),
                    cogneva::render::ContainerResources {
                        requests_cpu: rc.into(),
                        requests_memory: rm.into(),
                        limits_cpu: lc.into(),
                        limits_memory: lm.into(),
                    },
                );
            }
            m
        },
        topology: Default::default(),
        config: cogneva::render::ConfigInputs {
            cogneva_json: r#"{"app":{"name":"cogneva","log_level":"info","data_dir":"/var/lib/cogneva-data","app_dir":"/opt/cogneva"},"providers":{"db":{"provider":"mysql"},"pg":{"provider":"postgres"},"media":{"provider":"local-sfu"},"storage":{"provider":"seaweedfs"}},"dag_executor":{"workspace_id":"default","consumer_group":"cogneva"},"sandbox_executor_url":"http://cogneva-sandbox-executor:9090","redis_host":"redis-0.redis.cogneva.svc.cluster.local:6379"}"#.into(),
            prompts: std::collections::BTreeMap::from([("default.yaml".to_string(), "# fixture\n".to_string())]),
            evolution_config: r#"{"COGNEVA_SELF_EVOLUTION_EXECUTOR_ENABLED":"true"}"#.into(),
            db_role_bootstrap: r##"{"db-role-bootstrap.sh":"#!/bin/sh\n"}"##.into(),
            registry_sites: r#"{"writerSite":"server","siteLabel":"cogneva.io/site","mirrorHost":"localhost:30500","server":"http://127.0.0.1:30500"}"#.into(),
        },
        raw: false,
    };
    cogneva::render::render(&inputs).expect("the multi profile renders")
}

/// The YAML documents in a file, split the way `kubectl apply` splits them.
fn documents(text: &str) -> Vec<&str> {
    text.split("\n---\n").collect()
}

/// Whether a document is the database Service. Matched on whole lines: the
/// substring `kind: Service` also occurs in `kind: ServiceMonitor`, and
/// `name: postgres` occurs in the StatefulSet that shares these files.
fn is_postgres_service(doc: &str) -> bool {
    let lines: Vec<&str> = doc.lines().map(str::trim).collect();
    lines.contains(&"kind: Service") && lines.contains(&"name: postgres")
}

/// Whether the Service publishes addresses of pods that are not Ready yet.
fn publishes_not_ready_addresses(doc: &str) -> bool {
    doc.lines().any(|line| {
        line.trim()
            .strip_prefix("publishNotReadyAddresses:")
            .is_some_and(|value| value.trim().trim_matches('"').eq_ignore_ascii_case("true"))
    })
}

#[test]
fn the_database_service_publishes_not_ready_addresses_in_every_carrier() {
    // 四份载体里的三份是渲染产物：读之前让 chart 现场生成。
    rendered_root();
    let mut found = 0;
    let mut failures = Vec::new();
    for carrier in FILE_CARRIERS {
        let text = read_repo(carrier);
        let services: Vec<&str> = documents(&text)
            .into_iter()
            .filter(|doc| is_postgres_service(doc))
            .collect();
        if services.is_empty() {
            failures.push(format!("{carrier}: no postgres Service document"));
            continue;
        }
        found += services.len();
        for doc in services {
            if !publishes_not_ready_addresses(doc) {
                failures.push(format!(
                    "{carrier}: the postgres Service does not publish not-ready addresses; \
                     an unready metrics sidecar in the same pod would take the database's \
                     only endpoint with it"
                ));
            }
        }
    }

    // The multi-site carrier: the pair's headless Service, which the
    // StatefulSet names as its `serviceName`.
    let docs = multi_render();
    match docs
        .iter()
        .find(|doc| doc["kind"] == "Service" && doc["metadata"]["name"] == "patroni-headless")
    {
        Some(headless) => {
            found += 1;
            if headless["spec"]["publishNotReadyAddresses"] != serde_json::json!(true) {
                failures.push(
                    "multi (typed renderer): patroni-headless does not publish not-ready \
                     addresses; a replica joining the pair could not resolve its peer"
                        .into(),
                );
            }
        }
        None => failures.push("multi (typed renderer): no patroni-headless Service".into()),
    }

    assert!(failures.is_empty(), "{}", failures.join("\n"));
    // Control: the scan must have found the object it is judging. A renamed or
    // moved Service would otherwise leave this test vacuously green.
    assert_eq!(
        found,
        FILE_CARRIERS.len() + 1,
        "expected exactly one database Service per carrier, found {found}"
    );
}

#[test]
fn the_matcher_tells_a_publishing_service_from_a_withholding_one() {
    // Control for the predicate itself: it must reject a Service that differs
    // from the accepted one in this field only.
    let publishing = "apiVersion: v1\nkind: Service\nmetadata:\n  name: postgres\nspec:\n  \
                      publishNotReadyAddresses: true\n";
    let withholding = "apiVersion: v1\nkind: Service\nmetadata:\n  name: postgres\nspec:\n  \
                       clusterIP: None\n";
    let other_service = "apiVersion: v1\nkind: Service\nmetadata:\n  name: redis\nspec:\n  \
                         publishNotReadyAddresses: true\n";
    let statefulset =
        "apiVersion: apps/v1\nkind: StatefulSet\nmetadata:\n  name: postgres\nspec:\n  \
                       replicas: 1\n";

    assert!(is_postgres_service(publishing) && publishes_not_ready_addresses(publishing));
    assert!(is_postgres_service(withholding) && !publishes_not_ready_addresses(withholding));
    assert!(!is_postgres_service(other_service));
    assert!(!is_postgres_service(statefulset));
}
