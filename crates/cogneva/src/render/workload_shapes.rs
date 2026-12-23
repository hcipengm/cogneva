//! Workload shape builders for the three front roles.
//!
//! Shapes are Rust object constructors over the shared declarations; every number
//! comes from the named conventions in `profile_shapes::number`, the image tag from
//! `CARGO_PKG_VERSION`, the namespace from the caller and the checksum/resources
//! from the live inputs.

use super::Profile;
use cog_core::topology::{EVOLUTION, SECURITY_GATEWAY};
use serde_json::{json, Value};

// Environment names used only by the workload shapes; each is declared once here.
const SHAPE_ENV_APP_PASSWORD: &str = "APP_PASSWORD";
const SHAPE_ENV_COGNEVA_REQUIRE_TOOL_IDENTITY: &str = "COGNEVA_REQUIRE_TOOL_IDENTITY";
const SHAPE_ENV_COGNEVA_SHUTDOWN_TIMEOUT_MS: &str = "COGNEVA_SHUTDOWN_TIMEOUT_MS";
const SHAPE_ENV_FASTEMBED_CACHE_DIR: &str = "FASTEMBED_CACHE_DIR";
const SHAPE_ENV_MEMORY_ENABLED: &str = cog_core::env::ENV_MEMORY_ENABLED;
const SHAPE_ENV_GIT_CONFIG_COUNT: &str = "GIT_CONFIG_COUNT";
const SHAPE_ENV_GIT_CONFIG_KEY_0: &str = "GIT_CONFIG_KEY_0";
const SHAPE_ENV_GIT_CONFIG_VALUE_0: &str = "GIT_CONFIG_VALUE_0";
const SHAPE_ENV_MEILI_MASTER_KEY: &str = "MEILI_MASTER_KEY";
const SHAPE_ENV_REDIS_PASSWORD: &str = "REDIS_PASSWORD";
const SHAPE_ENV_S3_ACCESS_KEY: &str = "S3_ACCESS_KEY";
const SHAPE_ENV_S3_SECRET_KEY: &str = "S3_SECRET_KEY";
const SHAPE_ENV_TEST_PASSWORD: &str = "TEST_PASSWORD";
const SHAPE_ENV_TZ: &str = "TZ";

fn number(key: &str) -> Option<i64> {
    super::profile_shapes::number(key)
}

pub fn shape(
    workload: &'static str,
    profile: Profile,
    namespace: &str,
    image: &str,
) -> Option<Value> {
    let doc = match (workload, profile) {
        ("cogneva", Profile::Single) => Some(json!({
          "apiVersion": "apps/v1",
          "kind": "Deployment",
          "metadata": {
            "name": "cogneva",
            "namespace": namespace,
            "labels": {
              (cog_core::topology::LABEL_NAME): "cogneva",
              (cog_core::topology::K8S_INSTANCE_LABEL): "cogneva",
              (cog_core::topology::MANAGED_BY_LABEL): "Helm",
              (cog_core::topology::K8S_VERSION_LABEL): env!("CARGO_PKG_VERSION"),
              (cog_core::topology::LABEL_COMPONENT): "gateway",
            },
            "annotations": {
              "cogneva.io/replica-policy": "hpa",
              "cogneva.io/startup-policy": "measured",
            },
          },
          "spec": {
            "strategy": {
              "type": "RollingUpdate",
              "rollingUpdate": {
                "maxSurge": number("rolling_maxSurge_1").expect("known shape number"),
                "maxUnavailable": number("rolling_maxUnavailable_0").expect("known shape number"),
              },
            },
            "selector": {
              "matchLabels": {
                (cog_core::topology::LABEL_NAME): "cogneva",
                (cog_core::topology::LABEL_COMPONENT): "gateway",
              },
            },
            "template": {
              "metadata": {
                "annotations": {
                  "checksum/config": "placeholder",
                },
                "labels": {
                  (cog_core::topology::LABEL_NAME): "cogneva",
                  (cog_core::topology::LABEL_COMPONENT): "gateway",
                  (cog_core::topology::LOGS_LABEL): "self",
                  (cog_core::topology::K8S_VERSION_LABEL): env!("CARGO_PKG_VERSION"),
                },
              },
              "spec": {
                "serviceAccountName": "cogneva",
                "terminationGracePeriodSeconds": number("termination_grace_45").expect("known shape number"),
                "affinity": {
                  "podAntiAffinity": {
                    "preferredDuringSchedulingIgnoredDuringExecution": [
                      {
                        "weight": number("affinity_weight_100").expect("known shape number"),
                        "podAffinityTerm": {
                          "labelSelector": {
                            "matchExpressions": [
                              {
                                "key": cog_core::topology::LABEL_NAME,
                                "operator": "In",
                                "values": [
                                  "cogneva",
                                ],
                              },
                            ],
                          },
                          "topologyKey": "kubernetes.io/hostname",
                        },
                      },
                    ],
                  },
                },
                "containers": [
                  {
                    "name": "cogneva",
                    "image": image,
                    "imagePullPolicy": "Always",
                    "ports": [
                      {
                        "name": "http",
                        "containerPort": number("port_http_8080").expect("known shape number"),
                        "protocol": "TCP",
                      },
                      {
                        "name": "webhook",
                        "containerPort": number("port_webhook_9091").expect("known shape number"),
                        "protocol": "TCP",
                      },
                      {
                        "name": "internal",
                        "containerPort": number("port_internal_8085").expect("known shape number"),
                        "protocol": "TCP",
                      },
                    ],
                    "envFrom": [
                      {
                        "configMapRef": {
                          "name": cog_core::topology::ENV_CONFIGMAP,
                        },
                      },
                    ],
                    "env": [
                      {
                        "name": SHAPE_ENV_TZ,
                        "value": "Asia/Shanghai",
                      },
                      {
                        "name": SHAPE_ENV_COGNEVA_SHUTDOWN_TIMEOUT_MS,
                        "value": super::defaults::SHUTDOWN_BUDGET_MS.to_string(),
                      },
                      {
                        "name": cog_core::paths::BUILD_GATE_LOCK_DIR_ENV,
                        "value": cog_core::paths::BUILD_GATE_LOCK_DIR,
                      },
                      {
                        "name": SHAPE_ENV_APP_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "app-password",
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_REDIS_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "redis-password",
                          },
                        },
                      },
                      {
                        "name": cog_core::env::DATABASE_URL,
                        "value": format!("postgres://cog_app:$(APP_PASSWORD)@postgres.{}.{}:5432/cogneva", namespace, cog_core::topology::CLUSTER_DOMAIN),
                      },
                      {
                        "name": cog_core::env::ENV_ADMIN_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "admin-password",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::DEPLOYMENT_NAME_ENV,
                        "value": "cogneva",
                      },
                      {
                        "name": cog_core::retention::DATABASE_STORAGE_ENV,
                        "value": "10Gi",
                      },
                      {
                        "name": cog_core::env::LLM_ORIGIN,
                        "value": "gateway_pool",
                      },
                      {
                        "name": cog_core::env::ENV_ALERTMANAGER_EMAIL_SMTP_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "smtp-password",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_GRAFANA_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "grafana-admin-password",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::contract::ci::GITHUB_API_BASE_ENV,
                        "value": format!("http://{}:8081/github", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::contract::ci::GITEE_API_BASE_ENV,
                        "value": format!("http://{}:8081/gitee", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::contract::platform_sign::SIGN_BASE_ENV,
                        "value": format!("http://{}:8081", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::env::GIT_PROXY_BASE,
                        "value": format!("http://{}:8081/git", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::env::NATS_STREAM_REPLICAS,
                        "value": "1",
                      },
                      {
                        "name": cog_core::env::ENV_TASK_FACE_SOURCES,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "task-face-sources",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::contract::memory::MEMORY_API_BASE_ENV,
                        "value": "http://127.0.0.1:8085",
                      },
                      {
                        "name": cog_core::env::ENV_PROCESS_REPORT_URL,
                        "value": crate::process_report::DEFAULT_REPORT_URL,
                      },
                      {
                        "name": cog_core::contract::tool::WEB_SEARCH_BASE_ENV,
                        "value": "http://searxng:8080",
                      },
                      {
                        "name": cog_core::env::ENV_OUTWARD_QUERIES,
                        "value": "[{\"cadence_secs\":86400,\"max_items\":2,\"name\":\"rust-runtime\",\"query\":\"tokio axum production reliability incident\"},{\"cadence_secs\":86400,\"max_items\":2,\"name\":\"agent-evaluation\",\"query\":\"LLM agent evaluation benchmark results\"},{\"cadence_secs\":86400,\"max_items\":2,\"channel\":\"external_intel\",\"name\":\"agent-products\",\"query\":\"LLM agent product launch announcement\"}]",
                      },
                      {
                        "name": cog_core::env::ENV_WEB_SEARCH_FALLBACK_BASE,
                        "value": format!("http://{}:8081/search-fallback", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::env::ENV_WEB_FETCH_BASE,
                        "value": "http://crawl4ai:11235",
                      },
                      {
                        "name": cog_core::env::ENV_GATEWAY_GIT_IDENTITY_REPO,
                        "value": "hcipengm/cogneva",
                      },
                      {
                        "name": cog_core::env::WEBHOOK_INTERNAL_SECRET,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "webhook-internal",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_JWT_SECRET,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "jwt-secret",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::INSTANCE_FINGERPRINT,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "instance-fingerprint",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_AGENT_GROUP,
                        "value": "main",
                      },
                      {
                        "name": SHAPE_ENV_MEILI_MASTER_KEY,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "meili-master-key",
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_S3_ACCESS_KEY,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "s3-access-key",
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_S3_SECRET_KEY,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "s3-secret-key",
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_GITHUB_OAUTH_CLIENT_ID,
                        "value": "Ov23liz35yGbAC5vO0OP",
                      },
                      {
                        "name": cog_core::env::ENV_GITEE_OAUTH_REDIRECT_URI,
                        "value": "https://hcipengm.github.io/cogneva/oauth-callback.html",
                      },
                      {
                        "name": cog_core::env::ENV_GITOPS_ENABLED,
                        "value": "true",
                      },
                      {
                        "name": cog_core::env::GITOPS_REPO_URL,
                        "value": cog_core::paths::TREE_REPO,
                      },
                      {
                        "name": cog_core::env::ENV_CLUSTER_NAME,
                        "value": "main",
                      },
                      {
                        "name": cog_core::env::ENV_GITOPS_METRICS_URL,
                        "value": "http://localhost:8080/metrics",
                      },
                      {
                        "name": cog_core::claim_footprint::CLAIM_ENV,
                        "value": "cogneva-data-pvc",
                      },
                      {
                        "name": cog_core::env::ENV_SELF_EVOLUTION_EXECUTOR_ENABLED,
                        "value": "false",
                      },
                      {
                        "name": SHAPE_ENV_FASTEMBED_CACHE_DIR,
                        "value": "/srv/cogneva/models/fastembed",
                      },
                      {
                        "name": cog_core::env::ENV_MEMORY_LOAD_EMBEDDING_MODEL,
                        "value": "true",
                      },
                      {
                        "name": cog_core::env::ENV_MEMORY_LOAD_RERANKER_MODEL,
                        "value": "true",
                      },
                    ],
                    "startupProbe": {
                      "httpGet": {
                        "path": "/health/live",
                        "port": "http",
                      },
                      "failureThreshold": number("startupProbe_failureThreshold_1022").expect("known shape number"),
                      "periodSeconds": number("startupProbe_periodSeconds_5").expect("known shape number"),
                      "timeoutSeconds": number("startupProbe_timeoutSeconds_5").expect("known shape number"),
                    },
                    "livenessProbe": {
                      "httpGet": {
                        "path": "/health/live",
                        "port": "http",
                      },
                      "failureThreshold": number("livenessProbe_failureThreshold_6").expect("known shape number"),
                      "periodSeconds": number("livenessProbe_periodSeconds_20").expect("known shape number"),
                      "timeoutSeconds": number("livenessProbe_timeoutSeconds_10").expect("known shape number"),
                    },
                    "readinessProbe": {
                      "httpGet": {
                        "path": "/health/ready",
                        "port": "http",
                      },
                      "failureThreshold": number("readinessProbe_failureThreshold_6").expect("known shape number"),
                      "periodSeconds": number("readinessProbe_periodSeconds_10").expect("known shape number"),
                      "timeoutSeconds": number("readinessProbe_timeoutSeconds_10").expect("known shape number"),
                    },
                    "volumeMounts": [
                      {
                        "name": "data",
                        "mountPath": "/var/lib/sf-data",
                      },
                      {
                        "name": "app-data",
                        "mountPath": cog_core::paths::DATA_DIR,
                      },
                      {
                        "name": cog_core::topology::CONFIG_CONFIGMAP,
                        "mountPath": cog_core::paths::CONFIG_DIR,
                        "readOnly": true,
                      },
                      {
                        "name": "prompts",
                        "mountPath": format!("{}/prompts", cog_core::paths::CONFIG_DIR),
                        "readOnly": true,
                      },
                      {
                        "name": "git-remote",
                        "mountPath": cog_core::paths::TREE_REPO,
                        "readOnly": true,
                      },
                      {
                        "name": "kubectl-bin",
                        "mountPath": "/usr/local/bin/kubectl",
                        "readOnly": true,
                      },
                      {
                        "name": "model-weights",
                        "mountPath": "/srv/cogneva/models/fastembed",
                        "readOnly": true,
                      },
                      {
                        "name": "build-gate",
                        "mountPath": cog_core::paths::BUILD_GATE_LOCK_DIR,
                        "readOnly": true,
                      },
                    ],
                  },
                ],
                "volumes": [
                  {
                    "name": "data",
                    "emptyDir": {
                    },
                  },
                  {
                    "name": "app-data",
                    "persistentVolumeClaim": {
                      "claimName": "cogneva-data-pvc",
                    },
                  },
                  {
                    "name": cog_core::topology::CONFIG_CONFIGMAP,
                    "configMap": {
                      "name": cog_core::topology::CONFIG_CONFIGMAP,
                      "optional": true,
                    },
                  },
                  {
                    "name": "prompts",
                    "configMap": {
                      "name": cog_core::topology::PROMPTS_CONFIGMAP,
                      "optional": true,
                    },
                  },
                  {
                    "name": "git-remote",
                    "hostPath": {
                      "path": format!("{}/git-remote", cog_core::paths::DATA_DIR),
                      "type": "Directory",
                    },
                  },
                  {
                    "name": "kubectl-bin",
                    "hostPath": {
                      "path": "/usr/local/bin/k3s",
                      "type": "File",
                    },
                  },
                  {
                    "name": "model-weights",
                    "hostPath": {
                      "path": "/srv/cogneva/models/fastembed",
                      "type": "Directory",
                    },
                  },
                  {
                    "name": "build-gate",
                    "hostPath": {
                      "path": cog_core::paths::BUILD_GATE_LOCK_DIR,
                      "type": "DirectoryOrCreate",
                    },
                  },
                ],
                "securityContext": {
                  "runAsNonRoot": true,
                  "runAsUser": number("security_runAsUser_1001").expect("known shape number"),
                  "fsGroup": number("security_fsGroup_1001").expect("known shape number"),
                },
              },
            },
          },
        })),
        ("cogneva", Profile::Standard) => Some(json!({
          "apiVersion": "apps/v1",
          "kind": "Deployment",
          "metadata": {
            "name": "cogneva",
            "namespace": namespace,
            "labels": {
              (cog_core::topology::LABEL_NAME): "cogneva",
              (cog_core::topology::K8S_INSTANCE_LABEL): "cogneva",
              (cog_core::topology::MANAGED_BY_LABEL): "Helm",
              (cog_core::topology::K8S_VERSION_LABEL): env!("CARGO_PKG_VERSION"),
              (cog_core::topology::LABEL_COMPONENT): "gateway",
            },
            "annotations": {
              "cogneva.io/replica-policy": "topology",
              "cogneva.io/startup-policy": "measured",
            },
          },
          "spec": {
            "replicas": number("replicas_1").expect("known shape number"),
            "strategy": {
              "type": "RollingUpdate",
              "rollingUpdate": {
                "maxSurge": number("rolling_maxSurge_1").expect("known shape number"),
                "maxUnavailable": number("rolling_maxUnavailable_0").expect("known shape number"),
              },
            },
            "selector": {
              "matchLabels": {
                (cog_core::topology::LABEL_NAME): "cogneva",
                (cog_core::topology::LABEL_COMPONENT): "gateway",
              },
            },
            "template": {
              "metadata": {
                "annotations": {
                  "checksum/config": "placeholder",
                },
                "labels": {
                  (cog_core::topology::LABEL_NAME): "cogneva",
                  (cog_core::topology::LABEL_COMPONENT): "gateway",
                  (cog_core::topology::LOGS_LABEL): "self",
                  (cog_core::topology::K8S_VERSION_LABEL): env!("CARGO_PKG_VERSION"),
                },
              },
              "spec": {
                "serviceAccountName": "cogneva",
                "terminationGracePeriodSeconds": number("termination_grace_45").expect("known shape number"),
                "affinity": {
                  "podAntiAffinity": {
                    "preferredDuringSchedulingIgnoredDuringExecution": [
                      {
                        "weight": number("affinity_weight_100").expect("known shape number"),
                        "podAffinityTerm": {
                          "labelSelector": {
                            "matchExpressions": [
                              {
                                "key": cog_core::topology::LABEL_NAME,
                                "operator": "In",
                                "values": [
                                  "cogneva",
                                ],
                              },
                            ],
                          },
                          "topologyKey": "kubernetes.io/hostname",
                        },
                      },
                    ],
                  },
                },
                "containers": [
                  {
                    "name": "cogneva",
                    "image": image,
                    "imagePullPolicy": "Always",
                    "ports": [
                      {
                        "name": "http",
                        "containerPort": number("port_http_8080").expect("known shape number"),
                        "protocol": "TCP",
                      },
                      {
                        "name": "webhook",
                        "containerPort": number("port_webhook_9091").expect("known shape number"),
                        "protocol": "TCP",
                      },
                      {
                        "name": "internal",
                        "containerPort": number("port_internal_8085").expect("known shape number"),
                        "protocol": "TCP",
                      },
                    ],
                    "envFrom": [
                      {
                        "configMapRef": {
                          "name": cog_core::topology::ENV_CONFIGMAP,
                        },
                      },
                    ],
                    "env": [
                      {
                        "name": SHAPE_ENV_TZ,
                        "value": "Asia/Shanghai",
                      },
                      {
                        "name": SHAPE_ENV_COGNEVA_SHUTDOWN_TIMEOUT_MS,
                        "value": super::defaults::SHUTDOWN_BUDGET_MS.to_string(),
                      },
                      {
                        "name": cog_core::paths::BUILD_GATE_LOCK_DIR_ENV,
                        "value": cog_core::paths::BUILD_GATE_LOCK_DIR,
                      },
                      {
                        "name": SHAPE_ENV_APP_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "app-password",
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_REDIS_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "redis-password",
                          },
                        },
                      },
                      {
                        "name": cog_core::env::DATABASE_URL,
                        "value": format!("postgres://cog_app:$(APP_PASSWORD)@postgres.{}.{}:5432/cogneva", namespace, cog_core::topology::CLUSTER_DOMAIN),
                      },
                      {
                        "name": cog_core::env::ENV_ADMIN_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "admin-password",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::DEPLOYMENT_NAME_ENV,
                        "value": "cogneva",
                      },
                      {
                        "name": cog_core::retention::DATABASE_STORAGE_ENV,
                        "value": "10Gi",
                      },
                      {
                        "name": cog_core::env::LLM_ORIGIN,
                        "value": "gateway_pool",
                      },
                      {
                        "name": cog_core::env::ENV_ALERTMANAGER_EMAIL_SMTP_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "smtp-password",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_GRAFANA_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "grafana-admin-password",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::contract::ci::GITHUB_API_BASE_ENV,
                        "value": format!("http://{}:8081/github", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::contract::ci::GITEE_API_BASE_ENV,
                        "value": format!("http://{}:8081/gitee", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::contract::platform_sign::SIGN_BASE_ENV,
                        "value": format!("http://{}:8081", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::env::GIT_PROXY_BASE,
                        "value": format!("http://{}:8081/git", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::env::NATS_STREAM_REPLICAS,
                        "value": "1",
                      },
                      {
                        "name": cog_core::env::ENV_TASK_FACE_SOURCES,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "task-face-sources",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::contract::memory::MEMORY_API_BASE_ENV,
                        "value": "http://127.0.0.1:8085",
                      },
                      {
                        "name": cog_core::env::ENV_PROCESS_REPORT_URL,
                        "value": crate::process_report::DEFAULT_REPORT_URL,
                      },
                      {
                        "name": cog_core::contract::tool::WEB_SEARCH_BASE_ENV,
                        "value": "http://searxng:8080",
                      },
                      {
                        "name": cog_core::env::ENV_WEB_SEARCH_FALLBACK_BASE,
                        "value": format!("http://{}:8081/search-fallback", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::env::ENV_WEB_FETCH_BASE,
                        "value": "http://crawl4ai:11235",
                      },
                      {
                        "name": cog_core::env::ENV_GATEWAY_GIT_IDENTITY_REPO,
                        "value": "hcipengm/cogneva",
                      },
                      {
                        "name": cog_core::env::WEBHOOK_INTERNAL_SECRET,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "webhook-internal",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_JWT_SECRET,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "jwt-secret",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::INSTANCE_FINGERPRINT,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "instance-fingerprint",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_AGENT_GROUP,
                        "value": "main",
                      },
                      {
                        "name": SHAPE_ENV_MEILI_MASTER_KEY,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "meili-master-key",
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_S3_ACCESS_KEY,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "s3-access-key",
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_S3_SECRET_KEY,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "s3-secret-key",
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_GITHUB_OAUTH_CLIENT_ID,
                        "value": "Ov23liz35yGbAC5vO0OP",
                      },
                      {
                        "name": cog_core::env::ENV_GITEE_OAUTH_REDIRECT_URI,
                        "value": "https://hcipengm.github.io/cogneva/oauth-callback.html",
                      },
                      {
                        "name": cog_core::env::ENV_GITOPS_ENABLED,
                        "value": "false",
                      },
                      {
                        "name": cog_core::env::GITOPS_REPO_URL,
                        "value": cog_core::paths::TREE_REPO,
                      },
                      {
                        "name": cog_core::env::ENV_CLUSTER_NAME,
                        "value": "main",
                      },
                      {
                        "name": cog_core::env::ENV_GITOPS_METRICS_URL,
                        "value": "http://localhost:8080/metrics",
                      },
                      {
                        "name": cog_core::claim_footprint::CLAIM_ENV,
                        "value": "cogneva-data-pvc",
                      },
                      {
                        "name": cog_core::env::ENV_SELF_EVOLUTION_EXECUTOR_ENABLED,
                        "value": "false",
                      },
                      {
                        "name": SHAPE_ENV_FASTEMBED_CACHE_DIR,
                        "value": "/srv/cogneva/models/fastembed",
                      },
                      {
                        "name": cog_core::env::ENV_MEMORY_LOAD_EMBEDDING_MODEL,
                        "value": "true",
                      },
                    ],
                    "startupProbe": {
                      "httpGet": {
                        "path": "/health/live",
                        "port": "http",
                      },
                      "failureThreshold": number("startupProbe_failureThreshold_1022").expect("known shape number"),
                      "periodSeconds": number("startupProbe_periodSeconds_5").expect("known shape number"),
                      "timeoutSeconds": number("startupProbe_timeoutSeconds_5").expect("known shape number"),
                    },
                    "livenessProbe": {
                      "httpGet": {
                        "path": "/health/live",
                        "port": "http",
                      },
                      "failureThreshold": number("livenessProbe_failureThreshold_6").expect("known shape number"),
                      "periodSeconds": number("livenessProbe_periodSeconds_20").expect("known shape number"),
                      "timeoutSeconds": number("livenessProbe_timeoutSeconds_10").expect("known shape number"),
                    },
                    "readinessProbe": {
                      "httpGet": {
                        "path": "/health/ready",
                        "port": "http",
                      },
                      "failureThreshold": number("readinessProbe_failureThreshold_6").expect("known shape number"),
                      "periodSeconds": number("readinessProbe_periodSeconds_10").expect("known shape number"),
                      "timeoutSeconds": number("readinessProbe_timeoutSeconds_10").expect("known shape number"),
                    },
                    "volumeMounts": [
                      {
                        "name": "data",
                        "mountPath": "/var/lib/sf-data",
                      },
                      {
                        "name": "app-data",
                        "mountPath": cog_core::paths::DATA_DIR,
                      },
                      {
                        "name": cog_core::topology::CONFIG_CONFIGMAP,
                        "mountPath": cog_core::paths::CONFIG_DIR,
                        "readOnly": true,
                      },
                      {
                        "name": "prompts",
                        "mountPath": format!("{}/prompts", cog_core::paths::CONFIG_DIR),
                        "readOnly": true,
                      },
                      {
                        "name": "git-remote",
                        "mountPath": cog_core::paths::TREE_REPO,
                        "readOnly": true,
                      },
                      {
                        "name": "model-weights",
                        "mountPath": "/srv/cogneva/models/fastembed",
                        "readOnly": true,
                      },
                      {
                        "name": "build-gate",
                        "mountPath": cog_core::paths::BUILD_GATE_LOCK_DIR,
                        "readOnly": true,
                      },
                    ],
                  },
                ],
                "volumes": [
                  {
                    "name": "data",
                    "emptyDir": {
                    },
                  },
                  {
                    "name": "app-data",
                    "persistentVolumeClaim": {
                      "claimName": "cogneva-data-pvc",
                    },
                  },
                  {
                    "name": cog_core::topology::CONFIG_CONFIGMAP,
                    "configMap": {
                      "name": cog_core::topology::CONFIG_CONFIGMAP,
                      "optional": true,
                    },
                  },
                  {
                    "name": "prompts",
                    "configMap": {
                      "name": cog_core::topology::PROMPTS_CONFIGMAP,
                      "optional": true,
                    },
                  },
                  {
                    "name": "git-remote",
                    "persistentVolumeClaim": {
                      "claimName": "cogneva-git-remote-pvc",
                    },
                  },
                  {
                    "name": "model-weights",
                    "hostPath": {
                      "path": "/srv/cogneva/models/fastembed",
                      "type": "DirectoryOrCreate",
                    },
                  },
                  {
                    "name": "build-gate",
                    "hostPath": {
                      "path": cog_core::paths::BUILD_GATE_LOCK_DIR,
                      "type": "DirectoryOrCreate",
                    },
                  },
                ],
                "securityContext": {
                  "runAsNonRoot": true,
                  "runAsUser": number("security_runAsUser_1001").expect("known shape number"),
                  "fsGroup": number("security_fsGroup_1001").expect("known shape number"),
                },
              },
            },
          },
        })),
        ("cogneva", Profile::Multi) => Some(json!({
          "apiVersion": "apps/v1",
          "kind": "Deployment",
          "metadata": {
            "name": "cogneva",
            "namespace": namespace,
            "labels": {
              (cog_core::topology::LABEL_NAME): "cogneva",
              (cog_core::topology::K8S_INSTANCE_LABEL): "cogneva",
              (cog_core::topology::MANAGED_BY_LABEL): "Helm",
              (cog_core::topology::K8S_VERSION_LABEL): env!("CARGO_PKG_VERSION"),
              (cog_core::topology::LABEL_COMPONENT): "gateway",
            },
            "annotations": {
              "cogneva.io/replica-policy": "hpa",
              "cogneva.io/startup-policy": "measured",
            },
          },
          "spec": {
            "strategy": {
              "type": "RollingUpdate",
              "rollingUpdate": {
                "maxSurge": number("rolling_maxSurge_1").expect("known shape number"),
                "maxUnavailable": number("rolling_maxUnavailable_0").expect("known shape number"),
              },
            },
            "selector": {
              "matchLabels": {
                (cog_core::topology::LABEL_NAME): "cogneva",
                (cog_core::topology::LABEL_COMPONENT): "gateway",
              },
            },
            "template": {
              "metadata": {
                "annotations": {
                  "checksum/config": "placeholder",
                },
                "labels": {
                  (cog_core::topology::LABEL_NAME): "cogneva",
                  (cog_core::topology::LABEL_COMPONENT): "gateway",
                  (cog_core::topology::LOGS_LABEL): "self",
                  (cog_core::topology::K8S_VERSION_LABEL): env!("CARGO_PKG_VERSION"),
                },
              },
              "spec": {
                "nodeSelector": {
                  "cogneva.site": "server",
                },
                "serviceAccountName": "cogneva",
                "terminationGracePeriodSeconds": number("termination_grace_45").expect("known shape number"),
                "affinity": {
                  "podAntiAffinity": {
                    "preferredDuringSchedulingIgnoredDuringExecution": [
                      {
                        "weight": number("affinity_weight_100").expect("known shape number"),
                        "podAffinityTerm": {
                          "labelSelector": {
                            "matchExpressions": [
                              {
                                "key": cog_core::topology::LABEL_NAME,
                                "operator": "In",
                                "values": [
                                  "cogneva",
                                ],
                              },
                            ],
                          },
                          "topologyKey": "kubernetes.io/hostname",
                        },
                      },
                    ],
                  },
                },
                "containers": [
                  {
                    "name": "cogneva",
                    "image": image,
                    "imagePullPolicy": "Always",
                    "ports": [
                      {
                        "name": "http",
                        "containerPort": number("port_http_8080").expect("known shape number"),
                        "protocol": "TCP",
                      },
                      {
                        "name": "webhook",
                        "containerPort": number("port_webhook_9091").expect("known shape number"),
                        "protocol": "TCP",
                      },
                      {
                        "name": "internal",
                        "containerPort": number("port_internal_8085").expect("known shape number"),
                        "protocol": "TCP",
                      },
                    ],
                    "envFrom": [
                      {
                        "configMapRef": {
                          "name": cog_core::topology::ENV_CONFIGMAP,
                        },
                      },
                    ],
                    "env": [
                      {
                        "name": SHAPE_ENV_TZ,
                        "value": "Asia/Shanghai",
                      },
                      {
                        "name": SHAPE_ENV_COGNEVA_SHUTDOWN_TIMEOUT_MS,
                        "value": super::defaults::SHUTDOWN_BUDGET_MS.to_string(),
                      },
                      {
                        "name": cog_core::paths::BUILD_GATE_LOCK_DIR_ENV,
                        "value": cog_core::paths::BUILD_GATE_LOCK_DIR,
                      },
                      {
                        "name": SHAPE_ENV_APP_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "app-password",
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_REDIS_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "redis-password",
                          },
                        },
                      },
                      {
                        "name": cog_core::env::DATABASE_URL,
                        "value": format!("postgres://cog_app:$(APP_PASSWORD)@postgres.{}.{}:5432/cogneva", namespace, cog_core::topology::CLUSTER_DOMAIN),
                      },
                      {
                        "name": cog_core::env::ENV_ADMIN_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "admin-password",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::DEPLOYMENT_NAME_ENV,
                        "value": "cogneva",
                      },
                      {
                        "name": cog_core::retention::DATABASE_STORAGE_ENV,
                        "value": "10Gi",
                      },
                      {
                        "name": cog_core::env::LLM_ORIGIN,
                        "value": "gateway_pool",
                      },
                      {
                        "name": cog_core::env::ENV_ALERTMANAGER_EMAIL_SMTP_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "smtp-password",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_GRAFANA_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "grafana-admin-password",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::contract::ci::GITHUB_API_BASE_ENV,
                        "value": format!("http://{}:8081/github", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::contract::ci::GITEE_API_BASE_ENV,
                        "value": format!("http://{}:8081/gitee", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::contract::platform_sign::SIGN_BASE_ENV,
                        "value": format!("http://{}:8081", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::env::GIT_PROXY_BASE,
                        "value": format!("http://{}:8081/git", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::env::NATS_STREAM_REPLICAS,
                        "value": "3",
                      },
                      {
                        "name": cog_core::env::ENV_TASK_FACE_SOURCES,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "task-face-sources",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::contract::memory::MEMORY_API_BASE_ENV,
                        "value": "http://127.0.0.1:8085",
                      },
                      {
                        "name": cog_core::env::ENV_PROCESS_REPORT_URL,
                        "value": crate::process_report::DEFAULT_REPORT_URL,
                      },
                      {
                        "name": cog_core::contract::tool::WEB_SEARCH_BASE_ENV,
                        "value": "http://searxng:8080",
                      },
                      {
                        "name": cog_core::env::ENV_WEB_SEARCH_FALLBACK_BASE,
                        "value": format!("http://{}:8081/search-fallback", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::env::ENV_WEB_FETCH_BASE,
                        "value": "http://crawl4ai:11235",
                      },
                      {
                        "name": cog_core::env::ENV_GATEWAY_GIT_IDENTITY_REPO,
                        "value": "hcipengm/cogneva",
                      },
                      {
                        "name": cog_core::env::WEBHOOK_INTERNAL_SECRET,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "webhook-internal",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_JWT_SECRET,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "jwt-secret",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::INSTANCE_FINGERPRINT,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "instance-fingerprint",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_AGENT_GROUP,
                        "value": "main",
                      },
                      {
                        "name": SHAPE_ENV_MEILI_MASTER_KEY,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "meili-master-key",
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_S3_ACCESS_KEY,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "s3-access-key",
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_S3_SECRET_KEY,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "s3-secret-key",
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_GITHUB_OAUTH_CLIENT_ID,
                        "value": "Ov23liz35yGbAC5vO0OP",
                      },
                      {
                        "name": cog_core::env::ENV_GITEE_OAUTH_REDIRECT_URI,
                        "value": "https://hcipengm.github.io/cogneva/oauth-callback.html",
                      },
                      {
                        "name": cog_core::env::ENV_GITOPS_ENABLED,
                        "value": "true",
                      },
                      {
                        "name": cog_core::env::GITOPS_REPO_URL,
                        "value": cog_core::paths::TREE_REPO,
                      },
                      {
                        "name": cog_core::env::ENV_CLUSTER_NAME,
                        "value": "main",
                      },
                      {
                        "name": cog_core::env::ENV_GITOPS_METRICS_URL,
                        "value": "http://localhost:8080/metrics",
                      },
                      {
                        "name": cog_core::claim_footprint::CLAIM_ENV,
                        "value": "app-data-new",
                      },
                      {
                        "name": cog_core::env::ENV_SELF_EVOLUTION_EXECUTOR_ENABLED,
                        "value": "false",
                      },
                      {
                        "name": SHAPE_ENV_FASTEMBED_CACHE_DIR,
                        "value": "/srv/cogneva/models/fastembed",
                      },
                      {
                        "name": cog_core::env::ENV_MEMORY_LOAD_EMBEDDING_MODEL,
                        "value": "true",
                      },
                    ],
                    "startupProbe": {
                      "httpGet": {
                        "path": "/health/live",
                        "port": "http",
                      },
                      "failureThreshold": number("startupProbe_failureThreshold_1022").expect("known shape number"),
                      "periodSeconds": number("startupProbe_periodSeconds_5").expect("known shape number"),
                      "timeoutSeconds": number("startupProbe_timeoutSeconds_5").expect("known shape number"),
                    },
                    "livenessProbe": {
                      "httpGet": {
                        "path": "/health/live",
                        "port": "http",
                      },
                      "failureThreshold": number("livenessProbe_failureThreshold_6").expect("known shape number"),
                      "periodSeconds": number("livenessProbe_periodSeconds_20").expect("known shape number"),
                      "timeoutSeconds": number("livenessProbe_timeoutSeconds_10").expect("known shape number"),
                    },
                    "readinessProbe": {
                      "httpGet": {
                        "path": "/health/ready",
                        "port": "http",
                      },
                      "failureThreshold": number("readinessProbe_failureThreshold_6").expect("known shape number"),
                      "periodSeconds": number("readinessProbe_periodSeconds_10").expect("known shape number"),
                      "timeoutSeconds": number("readinessProbe_timeoutSeconds_10").expect("known shape number"),
                    },
                    "volumeMounts": [
                      {
                        "name": "data",
                        "mountPath": "/var/lib/sf-data",
                      },
                      {
                        "name": "app-data",
                        "mountPath": cog_core::paths::DATA_DIR,
                      },
                      {
                        "name": cog_core::topology::CONFIG_CONFIGMAP,
                        "mountPath": cog_core::paths::CONFIG_DIR,
                        "readOnly": true,
                      },
                      {
                        "name": "prompts",
                        "mountPath": format!("{}/prompts", cog_core::paths::CONFIG_DIR),
                        "readOnly": true,
                      },
                      {
                        "name": "git-remote",
                        "mountPath": cog_core::paths::TREE_REPO,
                        "readOnly": true,
                      },
                      {
                        "name": "kubectl-bin",
                        "mountPath": "/usr/local/bin/kubectl",
                        "readOnly": true,
                      },
                      {
                        "name": "model-weights",
                        "mountPath": "/srv/cogneva/models/fastembed",
                        "readOnly": true,
                      },
                      {
                        "name": "build-gate",
                        "mountPath": cog_core::paths::BUILD_GATE_LOCK_DIR,
                        "readOnly": true,
                      },
                    ],
                  },
                ],
                "volumes": [
                  {
                    "name": "data",
                    "emptyDir": {
                    },
                  },
                  {
                    "name": "app-data",
                    "persistentVolumeClaim": {
                      "claimName": "app-data-new",
                    },
                  },
                  {
                    "name": cog_core::topology::CONFIG_CONFIGMAP,
                    "configMap": {
                      "name": cog_core::topology::CONFIG_CONFIGMAP,
                      "optional": true,
                    },
                  },
                  {
                    "name": "prompts",
                    "configMap": {
                      "name": cog_core::topology::PROMPTS_CONFIGMAP,
                      "optional": true,
                    },
                  },
                  {
                    "name": "git-remote",
                    "persistentVolumeClaim": {
                      "claimName": "app-git-remote-new",
                    },
                  },
                  {
                    "name": "model-weights",
                    "hostPath": {
                      "path": "/srv/cogneva/models/fastembed",
                      "type": "DirectoryOrCreate",
                    },
                  },
                  {
                    "name": "kubectl-bin",
                    "hostPath": {
                      "path": "/usr/local/bin/k3s",
                      "type": "File",
                    },
                  },
                  {
                    "name": "build-gate",
                    "hostPath": {
                      "path": cog_core::paths::BUILD_GATE_LOCK_DIR,
                      "type": "DirectoryOrCreate",
                    },
                  },
                ],
                "securityContext": {
                  "runAsNonRoot": true,
                  "runAsUser": number("security_runAsUser_1001").expect("known shape number"),
                  "fsGroup": number("security_fsGroup_1001").expect("known shape number"),
                },
              },
            },
          },
        })),
        ("cogneva-edge", Profile::Multi) => Some(json!({
          "apiVersion": "apps/v1",
          "kind": "Deployment",
          "metadata": {
            "name": "cogneva-edge",
            "namespace": namespace,
            "labels": {
              (cog_core::topology::LABEL_NAME): "cogneva",
              (cog_core::topology::K8S_INSTANCE_LABEL): "cogneva",
              (cog_core::topology::MANAGED_BY_LABEL): "Helm",
              (cog_core::topology::K8S_VERSION_LABEL): env!("CARGO_PKG_VERSION"),
              (cog_core::topology::LABEL_COMPONENT): "edge",
            },
            "annotations": {
              "cogneva.io/startup-policy": "measured",
              "cogneva.io/rollout-settle": "non-blocking",
            },
          },
          "spec": {
            "replicas": number("replicas_1").expect("known shape number"),
            "strategy": {
              "type": "RollingUpdate",
              "rollingUpdate": {
                "maxSurge": number("rolling_maxSurge_1").expect("known shape number"),
                "maxUnavailable": number("rolling_maxUnavailable_0").expect("known shape number"),
              },
            },
            "selector": {
              "matchLabels": {
                (cog_core::topology::LABEL_NAME): "cogneva",
                (cog_core::topology::LABEL_COMPONENT): "edge",
              },
            },
            "template": {
              "metadata": {
                "annotations": {
                  "checksum/config": "placeholder",
                },
                "labels": {
                  (cog_core::topology::LABEL_NAME): "cogneva",
                  (cog_core::topology::LABEL_COMPONENT): "edge",
                  (cog_core::topology::LOGS_LABEL): "self",
                  (cog_core::topology::K8S_VERSION_LABEL): env!("CARGO_PKG_VERSION"),
                },
              },
              "spec": {
                "serviceAccountName": "cogneva",
                "terminationGracePeriodSeconds": number("termination_grace_45").expect("known shape number"),
                "affinity": {
                  "nodeAffinity": {
                    "requiredDuringSchedulingIgnoredDuringExecution": {
                      "nodeSelectorTerms": [
                        {
                          "matchExpressions": [
                            {
                              "key": "cogneva.site",
                              "operator": "In",
                              "values": [
                                "worker",
                              ],
                            },
                          ],
                        },
                      ],
                    },
                  },
                  "podAntiAffinity": {
                    "preferredDuringSchedulingIgnoredDuringExecution": [
                      {
                        "weight": number("affinity_weight_100").expect("known shape number"),
                        "podAffinityTerm": {
                          "labelSelector": {
                            "matchExpressions": [
                              {
                                "key": cog_core::topology::LABEL_NAME,
                                "operator": "In",
                                "values": [
                                  "cogneva",
                                ],
                              },
                            ],
                          },
                          "topologyKey": "kubernetes.io/hostname",
                        },
                      },
                    ],
                  },
                },
                "containers": [
                  {
                    "name": "cogneva",
                    "image": image,
                    "imagePullPolicy": "Always",
                    "ports": [
                      {
                        "name": "http",
                        "containerPort": number("port_http_8080").expect("known shape number"),
                        "protocol": "TCP",
                      },
                      {
                        "name": "webhook",
                        "containerPort": number("port_webhook_9091").expect("known shape number"),
                        "protocol": "TCP",
                      },
                      {
                        "name": "internal",
                        "containerPort": number("port_internal_8085").expect("known shape number"),
                        "protocol": "TCP",
                      },
                    ],
                    "envFrom": [
                      {
                        "configMapRef": {
                          "name": cog_core::topology::ENV_CONFIGMAP,
                        },
                      },
                    ],
                    "env": [
                      {
                        "name": SHAPE_ENV_TZ,
                        "value": "Asia/Shanghai",
                      },
                      {
                        "name": SHAPE_ENV_COGNEVA_SHUTDOWN_TIMEOUT_MS,
                        "value": super::defaults::SHUTDOWN_BUDGET_MS.to_string(),
                      },
                      {
                        "name": cog_core::paths::BUILD_GATE_LOCK_DIR_ENV,
                        "value": cog_core::paths::BUILD_GATE_LOCK_DIR,
                      },
                      {
                        "name": SHAPE_ENV_APP_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "app-password",
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_REDIS_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "redis-password",
                          },
                        },
                      },
                      {
                        "name": cog_core::env::DATABASE_URL,
                        "value": format!("postgres://cog_app:$(APP_PASSWORD)@postgres.{}.{}:5432/cogneva", namespace, cog_core::topology::CLUSTER_DOMAIN),
                      },
                      {
                        "name": cog_core::env::ENV_ADMIN_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "admin-password",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::DEPLOYMENT_NAME_ENV,
                        "value": "cogneva-edge",
                      },
                      {
                        "name": cog_core::retention::DATABASE_STORAGE_ENV,
                        "value": "10Gi",
                      },
                      {
                        "name": cog_core::env::LLM_ORIGIN,
                        "value": "gateway_pool",
                      },
                      {
                        "name": cog_core::env::ENV_ALERTMANAGER_EMAIL_SMTP_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "smtp-password",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_GRAFANA_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "grafana-admin-password",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::contract::ci::GITHUB_API_BASE_ENV,
                        "value": format!("http://{}:8081/github", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::contract::ci::GITEE_API_BASE_ENV,
                        "value": format!("http://{}:8081/gitee", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::contract::platform_sign::SIGN_BASE_ENV,
                        "value": format!("http://{}:8081", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::env::GIT_PROXY_BASE,
                        "value": format!("http://{}:8081/git", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::env::NATS_STREAM_REPLICAS,
                        "value": "3",
                      },
                      {
                        "name": cog_core::env::ENV_TASK_FACE_SOURCES,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "task-face-sources",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::contract::memory::MEMORY_API_BASE_ENV,
                        "value": "http://127.0.0.1:8085",
                      },
                      {
                        "name": cog_core::env::ENV_PROCESS_REPORT_URL,
                        "value": crate::process_report::DEFAULT_REPORT_URL,
                      },
                      {
                        "name": cog_core::contract::tool::WEB_SEARCH_BASE_ENV,
                        "value": "http://searxng:8080",
                      },
                      {
                        "name": cog_core::env::ENV_WEB_SEARCH_FALLBACK_BASE,
                        "value": format!("http://{}:8081/search-fallback", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::env::ENV_WEB_FETCH_BASE,
                        "value": "http://crawl4ai:11235",
                      },
                      {
                        "name": cog_core::env::ENV_GATEWAY_GIT_IDENTITY_REPO,
                        "value": "hcipengm/cogneva",
                      },
                      {
                        "name": cog_core::env::WEBHOOK_INTERNAL_SECRET,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "webhook-internal",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_JWT_SECRET,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "jwt-secret",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::INSTANCE_FINGERPRINT,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "instance-fingerprint",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_AGENT_GROUP,
                        "value": "main",
                      },
                      {
                        "name": SHAPE_ENV_MEILI_MASTER_KEY,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "meili-master-key",
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_S3_ACCESS_KEY,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "s3-access-key",
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_S3_SECRET_KEY,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "s3-secret-key",
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_GITHUB_OAUTH_CLIENT_ID,
                        "value": "Ov23liz35yGbAC5vO0OP",
                      },
                      {
                        "name": cog_core::env::ENV_GITEE_OAUTH_REDIRECT_URI,
                        "value": "https://hcipengm.github.io/cogneva/oauth-callback.html",
                      },
                      {
                        "name": cog_core::env::ENV_GITOPS_ENABLED,
                        "value": "false",
                      },
                      {
                        "name": cog_core::env::GITOPS_REPO_URL,
                        "value": cog_core::paths::TREE_REPO,
                      },
                      {
                        "name": cog_core::env::ENV_CLUSTER_NAME,
                        "value": "main",
                      },
                      {
                        "name": cog_core::env::ENV_GITOPS_METRICS_URL,
                        "value": "http://localhost:8080/metrics",
                      },
                      {
                        "name": cog_core::env::ENV_SELF_EVOLUTION_EXECUTOR_ENABLED,
                        "value": "false",
                      },
                      {
                        "name": SHAPE_ENV_MEMORY_ENABLED,
                        "value": "false",
                      },
                      {
                        "name": SHAPE_ENV_GIT_CONFIG_COUNT,
                        "value": "1",
                      },
                      {
                        "name": SHAPE_ENV_GIT_CONFIG_KEY_0,
                        "value": "safe.directory",
                      },
                      {
                        "name": SHAPE_ENV_GIT_CONFIG_VALUE_0,
                        "value": "*",
                      },
                    ],
                    "startupProbe": {
                      "httpGet": {
                        "path": "/health/live",
                        "port": "http",
                      },
                      "failureThreshold": number("startupProbe_failureThreshold_1022").expect("known shape number"),
                      "periodSeconds": number("startupProbe_periodSeconds_5").expect("known shape number"),
                      "timeoutSeconds": number("startupProbe_timeoutSeconds_5").expect("known shape number"),
                    },
                    "livenessProbe": {
                      "httpGet": {
                        "path": "/health/live",
                        "port": "http",
                      },
                      "failureThreshold": number("livenessProbe_failureThreshold_6").expect("known shape number"),
                      "periodSeconds": number("livenessProbe_periodSeconds_20").expect("known shape number"),
                      "timeoutSeconds": number("livenessProbe_timeoutSeconds_10").expect("known shape number"),
                    },
                    "readinessProbe": {
                      "httpGet": {
                        "path": "/health/ready",
                        "port": "http",
                      },
                      "failureThreshold": number("readinessProbe_failureThreshold_6").expect("known shape number"),
                      "periodSeconds": number("readinessProbe_periodSeconds_10").expect("known shape number"),
                      "timeoutSeconds": number("readinessProbe_timeoutSeconds_10").expect("known shape number"),
                    },
                    "volumeMounts": [
                      {
                        "name": "data",
                        "mountPath": "/var/lib/sf-data",
                      },
                      {
                        "name": "app-data",
                        "mountPath": cog_core::paths::DATA_DIR,
                      },
                      {
                        "name": cog_core::topology::CONFIG_CONFIGMAP,
                        "mountPath": cog_core::paths::CONFIG_DIR,
                        "readOnly": true,
                      },
                      {
                        "name": "prompts",
                        "mountPath": format!("{}/prompts", cog_core::paths::CONFIG_DIR),
                        "readOnly": true,
                      },
                      {
                        "name": "kubectl-bin",
                        "mountPath": "/usr/local/bin/kubectl",
                        "readOnly": true,
                      },
                      {
                        "name": "build-gate",
                        "mountPath": cog_core::paths::BUILD_GATE_LOCK_DIR,
                        "readOnly": true,
                      },
                      {
                        "name": "git-remote",
                        "mountPath": cog_core::paths::TREE_REPO,
                        "readOnly": true,
                      },
                    ],
                  },
                ],
                "volumes": [
                  {
                    "name": "data",
                    "emptyDir": {
                    },
                  },
                  {
                    "name": "app-data",
                    "emptyDir": {
                    },
                  },
                  {
                    "name": cog_core::topology::CONFIG_CONFIGMAP,
                    "configMap": {
                      "name": cog_core::topology::CONFIG_CONFIGMAP,
                      "optional": true,
                    },
                  },
                  {
                    "name": "prompts",
                    "configMap": {
                      "name": cog_core::topology::PROMPTS_CONFIGMAP,
                      "optional": true,
                    },
                  },
                  {
                    "name": "kubectl-bin",
                    "hostPath": {
                      "path": "/usr/local/bin/k3s",
                      "type": "File",
                    },
                  },
                  {
                    "name": "build-gate",
                    "hostPath": {
                      "path": cog_core::paths::BUILD_GATE_LOCK_DIR,
                      "type": "DirectoryOrCreate",
                    },
                  },
                  {
                    "name": "git-remote",
                    "hostPath": {
                      "path": format!("{}/git-remote", cog_core::paths::DATA_DIR),
                      "type": "DirectoryOrCreate",
                    },
                  },
                ],
                "securityContext": {
                  "runAsNonRoot": true,
                  "runAsUser": number("security_runAsUser_1001").expect("known shape number"),
                  "fsGroup": number("security_fsGroup_1001").expect("known shape number"),
                },
              },
            },
          },
        })),
        (EVOLUTION, Profile::Single) => Some(json!({
          "apiVersion": "apps/v1",
          "kind": "Deployment",
          "metadata": {
            "name": cog_core::topology::EVOLUTION,
            "namespace": namespace,
            "labels": {
              (cog_core::topology::LABEL_NAME): "cogneva",
              (cog_core::topology::K8S_INSTANCE_LABEL): "cogneva",
              (cog_core::topology::MANAGED_BY_LABEL): "Helm",
              (cog_core::topology::K8S_VERSION_LABEL): env!("CARGO_PKG_VERSION"),
              (cog_core::topology::LABEL_COMPONENT): "evolution",
            },
          },
          "spec": {
            "strategy": {
              "type": "Recreate",
            },
            "selector": {
              "matchLabels": {
                (cog_core::topology::LABEL_NAME): cog_core::topology::EVOLUTION,
                (cog_core::topology::LABEL_COMPONENT): "evolution",
              },
            },
            "template": {
              "metadata": {
                "annotations": {
                  "checksum/config": "placeholder",
                },
                "labels": {
                  (cog_core::topology::LABEL_NAME): cog_core::topology::EVOLUTION,
                  (cog_core::topology::LABEL_COMPONENT): "evolution",
                  (cog_core::topology::LOGS_LABEL): "self",
                  (cog_core::topology::K8S_VERSION_LABEL): env!("CARGO_PKG_VERSION"),
                },
              },
              "spec": {
                "serviceAccountName": cog_core::topology::EVOLUTION,
                "terminationGracePeriodSeconds": number("termination_grace_45").expect("known shape number"),
                "securityContext": {
                  "runAsUser": number("security_runAsUser_0").expect("known shape number"),
                  "runAsGroup": number("security_runAsGroup_0").expect("known shape number"),
                  "fsGroup": number("security_fsGroup_0").expect("known shape number"),
                },
                "initContainers": [
                  {
                    "name": "seed-source",
                    "image": image,
                    "imagePullPolicy": "Always",
                    "command": [
                      "sh",
                      "-c",
                      format!("set -e\ngit config --global --add safe.directory {}\ngit config --global --add safe.directory {}/sandbox/workspaces\n# 镜像按序尝试，第一个可达的胜出：可达性按主机不对称（实测本集群\n# github 间歇黑洞、gitee 秒级应答），只配一个地址时该主机不可达期间\n# 既 seed 不出空卷、也刷不到新 release tag。\n# 这里的界全是「网络还在不在动」：`http.connectTimeout` 管镜像根本\n# 不答，`http.lowSpeedLimit/lowSpeedTime` 管传输速率掉到\n# `workspaceFetch.lowSpeedLimitBytesPerSec` 以下、并一直持续到\n# `workspaceFetch.lowSpeedSecs`。没有一道按「跑了多久」收尾的钟——实测\n# 一次 fetch 在很慢但仍在推进的链路上一度跑到十四分钟，按挂钟砍掉它只是\n# 把已经传过的字节作废、下一轮从零再来。真死的传输由 git 自己那两条界判。\nmirrors=\"https://github.com/hcipengm/cogneva.git,https://gitee.com/hcipengm/cogneva.git\"\n# gitRemote.mode=pvc 时首挂是空卷，从公开仓库 seed；\n# hostPath 模式宿主已预 seed，本步自动跳过。\n# 全部镜像失败不阻塞启动：离线集群用本地已有状态，下次重启 init 再试。\nif [ ! -f {}/HEAD ]; then\n  for m in $(echo \"$mirrors\" | tr ',' ' '); do\n    echo \"git-remote is empty; seeding bare repo from $m ...\"\n    rc=0\n    git -c http.connectTimeout=15 -c http.lowSpeedLimit=1000 -c http.lowSpeedTime=20 clone --bare \"$m\" /tmp/seed.git || rc=$?\n    if [ \"$rc\" = 0 ]; then\n      cp -a /tmp/seed.git/. {}/\n      rm -rf /tmp/seed.git\n      break\n    fi\n    echo \"WARN: git-remote seed from $m failed (rc=$rc)\"\n    rm -rf /tmp/seed.git\n  done\n  [ -f {}/HEAD ] || echo \"WARN: git-remote seed failed on every mirror (no mirror answered); starting without a seeded baseline\"\nfi\nif [ -f {}/HEAD ]; then\n  # bare 保持一个指向上游的 upstream remote，启动时拉最新 main 与\n  # release tag；首选不可达就换下一个，全部失败只告警——离线时用\n  # seed 已带的 tag（当前部署版本的 tag 在 seed 时就存在）。\n  for m in $(echo \"$mirrors\" | tr ',' ' '); do\n    git --git-dir={} remote remove upstream 2>/dev/null || true\n    git --git-dir={} remote add upstream \"$m\"\n    rc=0\n    git --git-dir={} -c http.connectTimeout=15 -c http.lowSpeedLimit=1000 -c http.lowSpeedTime=20 fetch upstream --tags --force || rc=$?\n    if [ \"$rc\" = 0 ]; then\n      break\n    fi\n    echo \"WARN: fetch upstream tags from $m failed (rc=$rc); trying the next mirror\"\n  done\nfi\n# 工作树由分配器按需从裸仓库切出（零克隆、共享对象库），这里只清掉\n# 崩溃留下的孤儿登记，并备好工作树根目录（app 容器的 workingDir）。\ngit --git-dir={} worktree prune\nmkdir -p {}/sandbox/workspaces\n", cog_core::paths::TREE_REPO, cog_core::paths::APP_DIR, cog_core::paths::TREE_REPO, cog_core::paths::TREE_REPO, cog_core::paths::TREE_REPO, cog_core::paths::TREE_REPO, cog_core::paths::TREE_REPO, cog_core::paths::TREE_REPO, cog_core::paths::TREE_REPO, cog_core::paths::TREE_REPO, cog_core::paths::APP_DIR),
                    ],
                    "volumeMounts": [
                      {
                        "name": "source",
                        "mountPath": format!("{}/sandbox/src", cog_core::paths::APP_DIR),
                      },
                      {
                        "name": "sandbox-data",
                        "mountPath": format!("{}/sandbox", cog_core::paths::APP_DIR),
                      },
                      {
                        "name": "git-remote",
                        "mountPath": cog_core::paths::TREE_REPO,
                      },
                    ],
                  },
                ],
                "containers": [
                  {
                    "name": "cogneva",
                    "image": image,
                    "imagePullPolicy": "Always",
                    "workingDir": format!("{}/sandbox/workspaces", cog_core::paths::APP_DIR),
                    "securityContext": {
                      "privileged": true,
                      "allowPrivilegeEscalation": true,
                      "readOnlyRootFilesystem": false,
                      "runAsUser": number("security_runAsUser_0").expect("known shape number"),
                    },
                    "envFrom": [
                      {
                        "configMapRef": {
                          "name": cog_core::topology::ENV_CONFIGMAP,
                        },
                      },
                      {
                        "configMapRef": {
                          "name": cog_core::topology::EVOLUTION_CONFIG_CONFIGMAP,
                        },
                      },
                    ],
                    "env": [
                      {
                        "name": SHAPE_ENV_TZ,
                        "value": "Asia/Shanghai",
                      },
                      {
                        "name": SHAPE_ENV_COGNEVA_SHUTDOWN_TIMEOUT_MS,
                        "value": super::defaults::SHUTDOWN_BUDGET_MS.to_string(),
                      },
                      {
                        "name": cog_core::paths::CONFIG_PATH_ENV,
                        "value": format!("{}/cogneva.json", cog_core::paths::CONFIG_DIR),
                      },
                      {
                        "name": cog_core::env::POD_NAME,
                        "valueFrom": {
                          "fieldRef": {
                            "fieldPath": "metadata.name",
                          },
                        },
                      },
                      {
                        "name": cog_core::env::DEPLOYMENT_NAME_ENV,
                        "value": cog_core::topology::EVOLUTION,
                      },
                      {
                        "name": cog_core::env::ENV_NPM_REGISTRY,
                        "value": "https://mirrors.cloud.tencent.com/npm/",
                      },
                      {
                        "name": cog_core::env::LLM_ORIGIN,
                        "value": "gateway_pool",
                      },
                      {
                        "name": cog_core::env::ENV_ALERTMANAGER_EMAIL_SMTP_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "smtp-password",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_COGNEVA_REQUIRE_TOOL_IDENTITY,
                        "value": "true",
                      },
                      {
                        "name": cog_core::env::ENV_DECOMPOSITION_ORPHAN_WATCH_ENABLED,
                        "value": "false",
                      },
                      {
                        "name": cog_core::claim_footprint::CLAIM_ENV,
                        "value": cog_core::topology::EVOLUTION_DATA_CLAIM,
                      },
                      {
                        "name": cog_core::claim_footprint::MOUNTS_ENV,
                        "value": format!("{}={}\n{}={}/sandbox\n{}={}/sandbox/src\n", cog_core::topology::EVOLUTION_DATA_CLAIM, cog_core::paths::DATA_DIR, cog_core::topology::EVOLUTION_CLAIM, cog_core::paths::APP_DIR, cog_core::topology::EVOLUTION_SOURCE_CLAIM, cog_core::paths::APP_DIR),
                      },
                      {
                        "name": cog_core::env::ENV_CLAIM_STORE_METRICS_URL,
                        "value": "http://cogneva-claim-store.cogneva.svc:9100/metrics",
                      },
                      {
                        "name": cog_reflection::registry_footprint::CLAIM_ENV,
                        "value": cog_core::topology::REGISTRY_CLAIM,
                      },
                      {
                        "name": cog_core::env::ENV_JWT_SECRET,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "evolution-jwt-secret",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_APP_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "app-password",
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_REDIS_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "redis-password",
                          },
                        },
                      },
                      {
                        "name": cog_core::env::DATABASE_URL,
                        "value": format!("postgres://cog_app:$(APP_PASSWORD)@postgres.{}.{}:5432/cogneva", namespace, cog_core::topology::CLUSTER_DOMAIN),
                      },
                      {
                        "name": SHAPE_ENV_TEST_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "test-password",
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_TEST_DATABASE_URL,
                        "value": format!("postgres://cog_test:$(TEST_PASSWORD)@postgres.{}.{}:5432/cogneva_test", namespace, cog_core::topology::CLUSTER_DOMAIN),
                      },
                      {
                        "name": cog_core::env::ENV_TEST_REDIS_URL,
                        "value": format!("redis://:$(REDIS_PASSWORD)@redis-0.redis.{}.{}:6379/15", namespace, cog_core::topology::CLUSTER_DOMAIN),
                      },
                      {
                        "name": cog_core::contract::ci::GITHUB_API_BASE_ENV,
                        "value": format!("http://{}:8081/github", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::contract::ci::GITEE_API_BASE_ENV,
                        "value": format!("http://{}:8081/gitee", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::contract::platform_sign::SIGN_BASE_ENV,
                        "value": format!("http://{}:8081", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::env::GIT_PROXY_BASE,
                        "value": format!("http://{}:8081/git", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::contract::memory::MEMORY_API_BASE_ENV,
                        "value": "http://cogneva:8085",
                      },
                      {
                        "name": cog_core::contract::tool::WEB_SEARCH_BASE_ENV,
                        "value": "http://searxng:8080",
                      },
                      {
                        "name": cog_core::env::ENV_WEB_SEARCH_FALLBACK_BASE,
                        "value": format!("http://{}:8081/search-fallback", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::env::ENV_WEB_FETCH_BASE,
                        "value": "http://crawl4ai:11235",
                      },
                      {
                        "name": cog_core::env::INSTANCE_FINGERPRINT,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "instance-fingerprint",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_AGENT_GROUP,
                        "value": "evolution",
                      },
                      {
                        "name": SHAPE_ENV_MEILI_MASTER_KEY,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "meili-master-key",
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_S3_ACCESS_KEY,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "s3-access-key",
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_S3_SECRET_KEY,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "s3-secret-key",
                          },
                        },
                      },
                    ],
                    "lifecycle": {
                      "postStart": {
                        "exec": {
                          "command": [
                            "sh",
                            "-c",
                            format!("git config --global --add safe.directory {}\ngit config --global --add safe.directory {}/sandbox/workspaces\n", cog_core::paths::TREE_REPO, cog_core::paths::APP_DIR),
                          ],
                        },
                      },
                    },
                    "ports": [
                      {
                        "name": "http",
                        "containerPort": number("port_http_8080").expect("known shape number"),
                        "protocol": "TCP",
                      },
                    ],
                    "volumeMounts": [
                      {
                        "name": "sandbox-data",
                        "mountPath": format!("{}/sandbox", cog_core::paths::APP_DIR),
                      },
                      {
                        "name": "source",
                        "mountPath": format!("{}/sandbox/src", cog_core::paths::APP_DIR),
                      },
                      {
                        "name": "app-data",
                        "mountPath": cog_core::paths::DATA_DIR,
                      },
                      {
                        "name": "git-remote",
                        "mountPath": cog_core::paths::TREE_REPO,
                        "readOnly": false,
                      },
                      {
                        "name": "build-gate",
                        "mountPath": cog_core::paths::BUILD_GATE_LOCK_DIR,
                      },
                      {
                        "name": cog_core::topology::CONFIG_CONFIGMAP,
                        "mountPath": cog_core::paths::CONFIG_DIR,
                        "readOnly": true,
                      },
                      {
                        "name": "prompts",
                        "mountPath": format!("{}/prompts", cog_core::paths::CONFIG_DIR),
                        "readOnly": true,
                      },
                      {
                        "name": "kubectl-bin",
                        "mountPath": "/usr/local/bin/kubectl",
                        "readOnly": true,
                      },
                    ],
                  },
                ],
                "volumes": [
                  {
                    "name": "sandbox-data",
                    "persistentVolumeClaim": {
                      "claimName": cog_core::topology::EVOLUTION_CLAIM,
                    },
                  },
                  {
                    "name": "source",
                    "persistentVolumeClaim": {
                      "claimName": cog_core::topology::EVOLUTION_SOURCE_CLAIM,
                    },
                  },
                  {
                    "name": "app-data",
                    "persistentVolumeClaim": {
                      "claimName": cog_core::topology::EVOLUTION_DATA_CLAIM,
                    },
                  },
                  {
                    "name": "build-gate",
                    "hostPath": {
                      "path": cog_core::paths::BUILD_GATE_LOCK_DIR,
                      "type": "DirectoryOrCreate",
                    },
                  },
                  {
                    "name": "git-remote",
                    "hostPath": {
                      "path": format!("{}/git-remote", cog_core::paths::DATA_DIR),
                      "type": "Directory",
                    },
                  },
                  {
                    "name": cog_core::topology::CONFIG_CONFIGMAP,
                    "configMap": {
                      "name": cog_core::topology::CONFIG_CONFIGMAP,
                    },
                  },
                  {
                    "name": "prompts",
                    "configMap": {
                      "name": cog_core::topology::PROMPTS_CONFIGMAP,
                    },
                  },
                  {
                    "name": "kubectl-bin",
                    "hostPath": {
                      "path": "/usr/local/bin/k3s",
                      "type": "File",
                    },
                  },
                ],
              },
            },
          },
        })),
        (EVOLUTION, Profile::Standard) => Some(json!({
          "apiVersion": "apps/v1",
          "kind": "Deployment",
          "metadata": {
            "name": cog_core::topology::EVOLUTION,
            "namespace": namespace,
            "labels": {
              (cog_core::topology::LABEL_NAME): "cogneva",
              (cog_core::topology::K8S_INSTANCE_LABEL): "cogneva",
              (cog_core::topology::MANAGED_BY_LABEL): "Helm",
              (cog_core::topology::K8S_VERSION_LABEL): env!("CARGO_PKG_VERSION"),
              (cog_core::topology::LABEL_COMPONENT): "evolution",
            },
          },
          "spec": {
            "strategy": {
              "type": "Recreate",
            },
            "selector": {
              "matchLabels": {
                (cog_core::topology::LABEL_NAME): cog_core::topology::EVOLUTION,
                (cog_core::topology::LABEL_COMPONENT): "evolution",
              },
            },
            "template": {
              "metadata": {
                "annotations": {
                  "checksum/config": "placeholder",
                },
                "labels": {
                  (cog_core::topology::LABEL_NAME): cog_core::topology::EVOLUTION,
                  (cog_core::topology::LABEL_COMPONENT): "evolution",
                  (cog_core::topology::LOGS_LABEL): "self",
                  (cog_core::topology::K8S_VERSION_LABEL): env!("CARGO_PKG_VERSION"),
                },
              },
              "spec": {
                "serviceAccountName": cog_core::topology::EVOLUTION,
                "terminationGracePeriodSeconds": number("termination_grace_45").expect("known shape number"),
                "securityContext": {
                  "runAsUser": number("security_runAsUser_0").expect("known shape number"),
                  "runAsGroup": number("security_runAsGroup_0").expect("known shape number"),
                  "fsGroup": number("security_fsGroup_0").expect("known shape number"),
                },
                "initContainers": [
                  {
                    "name": "seed-source",
                    "image": image,
                    "imagePullPolicy": "Always",
                    "command": [
                      "sh",
                      "-c",
                      format!("set -e\ngit config --global --add safe.directory {}\ngit config --global --add safe.directory {}/sandbox/workspaces\n# 镜像按序尝试，第一个可达的胜出：可达性按主机不对称（实测本集群\n# github 间歇黑洞、gitee 秒级应答），只配一个地址时该主机不可达期间\n# 既 seed 不出空卷、也刷不到新 release tag。\n# 这里的界全是「网络还在不在动」：`http.connectTimeout` 管镜像根本\n# 不答，`http.lowSpeedLimit/lowSpeedTime` 管传输速率掉到\n# `workspaceFetch.lowSpeedLimitBytesPerSec` 以下、并一直持续到\n# `workspaceFetch.lowSpeedSecs`。没有一道按「跑了多久」收尾的钟——实测\n# 一次 fetch 在很慢但仍在推进的链路上一度跑到十四分钟，按挂钟砍掉它只是\n# 把已经传过的字节作废、下一轮从零再来。真死的传输由 git 自己那两条界判。\nmirrors=\"https://github.com/hcipengm/cogneva.git,https://gitee.com/hcipengm/cogneva.git\"\n# gitRemote.mode=pvc 时首挂是空卷，从公开仓库 seed；\n# hostPath 模式宿主已预 seed，本步自动跳过。\n# 全部镜像失败不阻塞启动：离线集群用本地已有状态，下次重启 init 再试。\nif [ ! -f {}/HEAD ]; then\n  for m in $(echo \"$mirrors\" | tr ',' ' '); do\n    echo \"git-remote is empty; seeding bare repo from $m ...\"\n    rc=0\n    git -c http.connectTimeout=15 -c http.lowSpeedLimit=1000 -c http.lowSpeedTime=20 clone --bare \"$m\" /tmp/seed.git || rc=$?\n    if [ \"$rc\" = 0 ]; then\n      cp -a /tmp/seed.git/. {}/\n      rm -rf /tmp/seed.git\n      break\n    fi\n    echo \"WARN: git-remote seed from $m failed (rc=$rc)\"\n    rm -rf /tmp/seed.git\n  done\n  [ -f {}/HEAD ] || echo \"WARN: git-remote seed failed on every mirror (no mirror answered); starting without a seeded baseline\"\nfi\nif [ -f {}/HEAD ]; then\n  # bare 保持一个指向上游的 upstream remote，启动时拉最新 main 与\n  # release tag；首选不可达就换下一个，全部失败只告警——离线时用\n  # seed 已带的 tag（当前部署版本的 tag 在 seed 时就存在）。\n  for m in $(echo \"$mirrors\" | tr ',' ' '); do\n    git --git-dir={} remote remove upstream 2>/dev/null || true\n    git --git-dir={} remote add upstream \"$m\"\n    rc=0\n    git --git-dir={} -c http.connectTimeout=15 -c http.lowSpeedLimit=1000 -c http.lowSpeedTime=20 fetch upstream --tags --force || rc=$?\n    if [ \"$rc\" = 0 ]; then\n      break\n    fi\n    echo \"WARN: fetch upstream tags from $m failed (rc=$rc); trying the next mirror\"\n  done\nfi\n# 工作树由分配器按需从裸仓库切出（零克隆、共享对象库），这里只清掉\n# 崩溃留下的孤儿登记，并备好工作树根目录（app 容器的 workingDir）。\ngit --git-dir={} worktree prune\nmkdir -p {}/sandbox/workspaces\n", cog_core::paths::TREE_REPO, cog_core::paths::APP_DIR, cog_core::paths::TREE_REPO, cog_core::paths::TREE_REPO, cog_core::paths::TREE_REPO, cog_core::paths::TREE_REPO, cog_core::paths::TREE_REPO, cog_core::paths::TREE_REPO, cog_core::paths::TREE_REPO, cog_core::paths::TREE_REPO, cog_core::paths::APP_DIR),
                    ],
                    "volumeMounts": [
                      {
                        "name": "source",
                        "mountPath": format!("{}/sandbox/src", cog_core::paths::APP_DIR),
                      },
                      {
                        "name": "sandbox-data",
                        "mountPath": format!("{}/sandbox", cog_core::paths::APP_DIR),
                      },
                      {
                        "name": "git-remote",
                        "mountPath": cog_core::paths::TREE_REPO,
                      },
                    ],
                  },
                ],
                "containers": [
                  {
                    "name": "cogneva",
                    "image": image,
                    "imagePullPolicy": "Always",
                    "workingDir": format!("{}/sandbox/workspaces", cog_core::paths::APP_DIR),
                    "securityContext": {
                      "privileged": true,
                      "allowPrivilegeEscalation": true,
                      "readOnlyRootFilesystem": false,
                      "runAsUser": number("security_runAsUser_0").expect("known shape number"),
                    },
                    "envFrom": [
                      {
                        "configMapRef": {
                          "name": cog_core::topology::ENV_CONFIGMAP,
                        },
                      },
                      {
                        "configMapRef": {
                          "name": cog_core::topology::EVOLUTION_CONFIG_CONFIGMAP,
                        },
                      },
                    ],
                    "env": [
                      {
                        "name": SHAPE_ENV_TZ,
                        "value": "Asia/Shanghai",
                      },
                      {
                        "name": SHAPE_ENV_COGNEVA_SHUTDOWN_TIMEOUT_MS,
                        "value": super::defaults::SHUTDOWN_BUDGET_MS.to_string(),
                      },
                      {
                        "name": cog_core::paths::CONFIG_PATH_ENV,
                        "value": format!("{}/cogneva.json", cog_core::paths::CONFIG_DIR),
                      },
                      {
                        "name": cog_core::env::POD_NAME,
                        "valueFrom": {
                          "fieldRef": {
                            "fieldPath": "metadata.name",
                          },
                        },
                      },
                      {
                        "name": cog_core::env::DEPLOYMENT_NAME_ENV,
                        "value": cog_core::topology::EVOLUTION,
                      },
                      {
                        "name": cog_core::env::ENV_NPM_REGISTRY,
                        "value": "https://mirrors.cloud.tencent.com/npm/",
                      },
                      {
                        "name": cog_core::env::LLM_ORIGIN,
                        "value": "gateway_pool",
                      },
                      {
                        "name": cog_core::env::ENV_ALERTMANAGER_EMAIL_SMTP_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "smtp-password",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_COGNEVA_REQUIRE_TOOL_IDENTITY,
                        "value": "true",
                      },
                      {
                        "name": cog_core::env::ENV_DECOMPOSITION_ORPHAN_WATCH_ENABLED,
                        "value": "false",
                      },
                      {
                        "name": cog_core::claim_footprint::CLAIM_ENV,
                        "value": cog_core::topology::EVOLUTION_DATA_CLAIM,
                      },
                      {
                        "name": cog_core::claim_footprint::MOUNTS_ENV,
                        "value": format!("{}={}\n{}={}/sandbox\n{}={}/sandbox/src\n", cog_core::topology::EVOLUTION_DATA_CLAIM, cog_core::paths::DATA_DIR, cog_core::topology::EVOLUTION_CLAIM, cog_core::paths::APP_DIR, cog_core::topology::EVOLUTION_SOURCE_CLAIM, cog_core::paths::APP_DIR),
                      },
                      {
                        "name": cog_reflection::registry_footprint::CLAIM_ENV,
                        "value": cog_core::topology::REGISTRY_CLAIM,
                      },
                      {
                        "name": cog_core::env::ENV_JWT_SECRET,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "evolution-jwt-secret",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_APP_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "app-password",
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_REDIS_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "redis-password",
                          },
                        },
                      },
                      {
                        "name": cog_core::env::DATABASE_URL,
                        "value": format!("postgres://cog_app:$(APP_PASSWORD)@postgres.{}.{}:5432/cogneva", namespace, cog_core::topology::CLUSTER_DOMAIN),
                      },
                      {
                        "name": SHAPE_ENV_TEST_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "test-password",
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_TEST_DATABASE_URL,
                        "value": format!("postgres://cog_test:$(TEST_PASSWORD)@postgres.{}.{}:5432/cogneva_test", namespace, cog_core::topology::CLUSTER_DOMAIN),
                      },
                      {
                        "name": cog_core::env::ENV_TEST_REDIS_URL,
                        "value": format!("redis://:$(REDIS_PASSWORD)@redis-0.redis.{}.{}:6379/15", namespace, cog_core::topology::CLUSTER_DOMAIN),
                      },
                      {
                        "name": cog_core::contract::ci::GITHUB_API_BASE_ENV,
                        "value": format!("http://{}:8081/github", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::contract::ci::GITEE_API_BASE_ENV,
                        "value": format!("http://{}:8081/gitee", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::contract::platform_sign::SIGN_BASE_ENV,
                        "value": format!("http://{}:8081", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::env::GIT_PROXY_BASE,
                        "value": format!("http://{}:8081/git", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::contract::memory::MEMORY_API_BASE_ENV,
                        "value": "http://cogneva:8085",
                      },
                      {
                        "name": cog_core::contract::tool::WEB_SEARCH_BASE_ENV,
                        "value": "http://searxng:8080",
                      },
                      {
                        "name": cog_core::env::ENV_WEB_SEARCH_FALLBACK_BASE,
                        "value": format!("http://{}:8081/search-fallback", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::env::ENV_WEB_FETCH_BASE,
                        "value": "http://crawl4ai:11235",
                      },
                      {
                        "name": cog_core::env::INSTANCE_FINGERPRINT,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "instance-fingerprint",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_AGENT_GROUP,
                        "value": "evolution",
                      },
                      {
                        "name": SHAPE_ENV_MEILI_MASTER_KEY,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "meili-master-key",
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_S3_ACCESS_KEY,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "s3-access-key",
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_S3_SECRET_KEY,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "s3-secret-key",
                          },
                        },
                      },
                    ],
                    "lifecycle": {
                      "postStart": {
                        "exec": {
                          "command": [
                            "sh",
                            "-c",
                            format!("git config --global --add safe.directory {}\ngit config --global --add safe.directory {}/sandbox/workspaces\n", cog_core::paths::TREE_REPO, cog_core::paths::APP_DIR),
                          ],
                        },
                      },
                    },
                    "ports": [
                      {
                        "name": "http",
                        "containerPort": number("port_http_8080").expect("known shape number"),
                        "protocol": "TCP",
                      },
                    ],
                    "volumeMounts": [
                      {
                        "name": "sandbox-data",
                        "mountPath": format!("{}/sandbox", cog_core::paths::APP_DIR),
                      },
                      {
                        "name": "source",
                        "mountPath": format!("{}/sandbox/src", cog_core::paths::APP_DIR),
                      },
                      {
                        "name": "app-data",
                        "mountPath": cog_core::paths::DATA_DIR,
                      },
                      {
                        "name": "git-remote",
                        "mountPath": cog_core::paths::TREE_REPO,
                        "readOnly": false,
                      },
                      {
                        "name": "build-gate",
                        "mountPath": cog_core::paths::BUILD_GATE_LOCK_DIR,
                      },
                      {
                        "name": cog_core::topology::CONFIG_CONFIGMAP,
                        "mountPath": cog_core::paths::CONFIG_DIR,
                        "readOnly": true,
                      },
                      {
                        "name": "prompts",
                        "mountPath": format!("{}/prompts", cog_core::paths::CONFIG_DIR),
                        "readOnly": true,
                      },
                    ],
                  },
                ],
                "volumes": [
                  {
                    "name": "sandbox-data",
                    "persistentVolumeClaim": {
                      "claimName": cog_core::topology::EVOLUTION_CLAIM,
                    },
                  },
                  {
                    "name": "source",
                    "persistentVolumeClaim": {
                      "claimName": cog_core::topology::EVOLUTION_SOURCE_CLAIM,
                    },
                  },
                  {
                    "name": "app-data",
                    "persistentVolumeClaim": {
                      "claimName": cog_core::topology::EVOLUTION_DATA_CLAIM,
                    },
                  },
                  {
                    "name": "build-gate",
                    "hostPath": {
                      "path": cog_core::paths::BUILD_GATE_LOCK_DIR,
                      "type": "DirectoryOrCreate",
                    },
                  },
                  {
                    "name": "git-remote",
                    "persistentVolumeClaim": {
                      "claimName": "cogneva-git-remote-pvc",
                    },
                  },
                  {
                    "name": cog_core::topology::CONFIG_CONFIGMAP,
                    "configMap": {
                      "name": cog_core::topology::CONFIG_CONFIGMAP,
                    },
                  },
                  {
                    "name": "prompts",
                    "configMap": {
                      "name": cog_core::topology::PROMPTS_CONFIGMAP,
                    },
                  },
                ],
              },
            },
          },
        })),
        (EVOLUTION, Profile::Multi) => Some(json!({
          "apiVersion": "apps/v1",
          "kind": "Deployment",
          "metadata": {
            "name": cog_core::topology::EVOLUTION,
            "namespace": namespace,
            "labels": {
              (cog_core::topology::LABEL_NAME): "cogneva",
              (cog_core::topology::K8S_INSTANCE_LABEL): "cogneva",
              (cog_core::topology::MANAGED_BY_LABEL): "Helm",
              (cog_core::topology::K8S_VERSION_LABEL): env!("CARGO_PKG_VERSION"),
              (cog_core::topology::LABEL_COMPONENT): "evolution",
            },
          },
          "spec": {
            "strategy": {
              "type": "Recreate",
            },
            "selector": {
              "matchLabels": {
                (cog_core::topology::LABEL_NAME): cog_core::topology::EVOLUTION,
                (cog_core::topology::LABEL_COMPONENT): "evolution",
              },
            },
            "template": {
              "metadata": {
                "annotations": {
                  "checksum/config": "placeholder",
                },
                "labels": {
                  (cog_core::topology::LABEL_NAME): cog_core::topology::EVOLUTION,
                  (cog_core::topology::LABEL_COMPONENT): "evolution",
                  (cog_core::topology::LOGS_LABEL): "self",
                  (cog_core::topology::K8S_VERSION_LABEL): env!("CARGO_PKG_VERSION"),
                },
              },
              "spec": {
                "serviceAccountName": cog_core::topology::EVOLUTION,
                "terminationGracePeriodSeconds": number("termination_grace_45").expect("known shape number"),
                "hostNetwork": true,
                "dnsPolicy": "ClusterFirstWithHostNet",
                "nodeSelector": {
                  "cogneva.site": "server",
                },
                "securityContext": {
                  "runAsUser": number("security_runAsUser_0").expect("known shape number"),
                  "runAsGroup": number("security_runAsGroup_0").expect("known shape number"),
                  "fsGroup": number("security_fsGroup_0").expect("known shape number"),
                },
                "initContainers": [
                  {
                    "name": "seed-source",
                    "image": image,
                    "imagePullPolicy": "Always",
                    "command": [
                      "sh",
                      "-c",
                      format!("set -e\ngit config --global --add safe.directory {}\ngit config --global --add safe.directory {}/sandbox/workspaces\n# 镜像按序尝试，第一个可达的胜出：可达性按主机不对称（实测本集群\n# github 间歇黑洞、gitee 秒级应答），只配一个地址时该主机不可达期间\n# 既 seed 不出空卷、也刷不到新 release tag。\n# 这里的界全是「网络还在不在动」：`http.connectTimeout` 管镜像根本\n# 不答，`http.lowSpeedLimit/lowSpeedTime` 管传输速率掉到\n# `workspaceFetch.lowSpeedLimitBytesPerSec` 以下、并一直持续到\n# `workspaceFetch.lowSpeedSecs`。没有一道按「跑了多久」收尾的钟——实测\n# 一次 fetch 在很慢但仍在推进的链路上一度跑到十四分钟，按挂钟砍掉它只是\n# 把已经传过的字节作废、下一轮从零再来。真死的传输由 git 自己那两条界判。\nmirrors=\"https://github.com/hcipengm/cogneva.git,https://gitee.com/hcipengm/cogneva.git\"\n# gitRemote.mode=pvc 时首挂是空卷，从公开仓库 seed；\n# hostPath 模式宿主已预 seed，本步自动跳过。\n# 全部镜像失败不阻塞启动：离线集群用本地已有状态，下次重启 init 再试。\nif [ ! -f {}/HEAD ]; then\n  for m in $(echo \"$mirrors\" | tr ',' ' '); do\n    echo \"git-remote is empty; seeding bare repo from $m ...\"\n    rc=0\n    git -c http.connectTimeout=15 -c http.lowSpeedLimit=1000 -c http.lowSpeedTime=20 clone --bare \"$m\" /tmp/seed.git || rc=$?\n    if [ \"$rc\" = 0 ]; then\n      cp -a /tmp/seed.git/. {}/\n      rm -rf /tmp/seed.git\n      break\n    fi\n    echo \"WARN: git-remote seed from $m failed (rc=$rc)\"\n    rm -rf /tmp/seed.git\n  done\n  [ -f {}/HEAD ] || echo \"WARN: git-remote seed failed on every mirror (no mirror answered); starting without a seeded baseline\"\nfi\nif [ -f {}/HEAD ]; then\n  # bare 保持一个指向上游的 upstream remote，启动时拉最新 main 与\n  # release tag；首选不可达就换下一个，全部失败只告警——离线时用\n  # seed 已带的 tag（当前部署版本的 tag 在 seed 时就存在）。\n  for m in $(echo \"$mirrors\" | tr ',' ' '); do\n    git --git-dir={} remote remove upstream 2>/dev/null || true\n    git --git-dir={} remote add upstream \"$m\"\n    rc=0\n    git --git-dir={} -c http.connectTimeout=15 -c http.lowSpeedLimit=1000 -c http.lowSpeedTime=20 fetch upstream --tags --force || rc=$?\n    if [ \"$rc\" = 0 ]; then\n      break\n    fi\n    echo \"WARN: fetch upstream tags from $m failed (rc=$rc); trying the next mirror\"\n  done\nfi\n# 工作树由分配器按需从裸仓库切出（零克隆、共享对象库），这里只清掉\n# 崩溃留下的孤儿登记，并备好工作树根目录（app 容器的 workingDir）。\ngit --git-dir={} worktree prune\nmkdir -p {}/sandbox/workspaces\n", cog_core::paths::TREE_REPO, cog_core::paths::APP_DIR, cog_core::paths::TREE_REPO, cog_core::paths::TREE_REPO, cog_core::paths::TREE_REPO, cog_core::paths::TREE_REPO, cog_core::paths::TREE_REPO, cog_core::paths::TREE_REPO, cog_core::paths::TREE_REPO, cog_core::paths::TREE_REPO, cog_core::paths::APP_DIR),
                    ],
                    "volumeMounts": [
                      {
                        "name": "sandbox-data",
                        "mountPath": format!("{}/sandbox", cog_core::paths::APP_DIR),
                      },
                      {
                        "name": "git-remote",
                        "mountPath": cog_core::paths::TREE_REPO,
                      },
                    ],
                  },
                ],
                "containers": [
                  {
                    "name": "cogneva",
                    "image": image,
                    "imagePullPolicy": "Always",
                    "workingDir": format!("{}/sandbox/workspaces", cog_core::paths::APP_DIR),
                    "securityContext": {
                      "privileged": true,
                      "allowPrivilegeEscalation": true,
                      "readOnlyRootFilesystem": false,
                      "runAsUser": number("security_runAsUser_0").expect("known shape number"),
                    },
                    "envFrom": [
                      {
                        "configMapRef": {
                          "name": cog_core::topology::ENV_CONFIGMAP,
                        },
                      },
                      {
                        "configMapRef": {
                          "name": cog_core::topology::EVOLUTION_CONFIG_CONFIGMAP,
                        },
                      },
                    ],
                    "env": [
                      {
                        "name": SHAPE_ENV_TZ,
                        "value": "Asia/Shanghai",
                      },
                      {
                        "name": SHAPE_ENV_COGNEVA_SHUTDOWN_TIMEOUT_MS,
                        "value": super::defaults::SHUTDOWN_BUDGET_MS.to_string(),
                      },
                      {
                        "name": cog_core::paths::CONFIG_PATH_ENV,
                        "value": format!("{}/cogneva.json", cog_core::paths::CONFIG_DIR),
                      },
                      {
                        "name": cog_core::env::EVOLUTION_LEASE_MODE,
                        "value": "hold",
                      },
                      {
                        "name": cog_core::env::POD_NAME,
                        "valueFrom": {
                          "fieldRef": {
                            "fieldPath": "metadata.name",
                          },
                        },
                      },
                      {
                        "name": cog_core::env::DEPLOYMENT_NAME_ENV,
                        "value": cog_core::topology::EVOLUTION,
                      },
                      {
                        "name": cog_core::env::NATS_STREAM_REPLICAS,
                        "value": "3",
                      },
                      {
                        "name": cog_core::env::ENV_NPM_REGISTRY,
                        "value": "https://mirrors.cloud.tencent.com/npm/",
                      },
                      {
                        "name": cog_core::env::LLM_ORIGIN,
                        "value": "gateway_pool",
                      },
                      {
                        "name": cog_core::env::ENV_ALERTMANAGER_EMAIL_SMTP_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "smtp-password",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_COGNEVA_REQUIRE_TOOL_IDENTITY,
                        "value": "true",
                      },
                      {
                        "name": cog_core::env::ENV_DECOMPOSITION_ORPHAN_WATCH_ENABLED,
                        "value": "false",
                      },
                      {
                        "name": cog_core::claim_footprint::CLAIM_ENV,
                        "value": cog_core::topology::EVOLUTION_V2_DATA_CLAIM,
                      },
                      {
                        "name": cog_core::claim_footprint::MOUNTS_ENV,
                        "value": format!("{}={}\n{}={}/sandbox\n", cog_core::topology::EVOLUTION_V2_DATA_CLAIM, cog_core::paths::DATA_DIR, cog_core::topology::EVOLUTION_V2_SANDBOX_CLAIM, cog_core::paths::APP_DIR),
                      },
                      {
                        "name": cog_core::env::ENV_CLAIM_STORE_METRICS_URL,
                        "value": "http://cogneva-claim-store.cogneva.svc:9100/metrics",
                      },
                      {
                        "name": cog_reflection::registry_footprint::CLAIM_ENV,
                        "value": cog_core::topology::REGISTRY_CLAIM,
                      },
                      {
                        "name": cog_core::env::ENV_REGISTRY_SITE_CONTROLLER,
                        "value": "true",
                      },
                      {
                        "name": cog_core::env::ENV_REGISTRY_SITE_LABEL,
                        "value": "cogneva.io/site",
                      },
                      {
                        "name": cog_core::env::ENV_REGISTRY_SITE_WRITER,
                        "value": "server",
                      },
                      {
                        "name": cog_core::env::ENV_REGISTRY_SITE_NODEPORT_RANGE,
                        "value": "30510-30599",
                      },
                      {
                        "name": cog_core::env::ENV_REGISTRY_SITE_CACHE_IMAGE,
                        "value": "registry:2",
                      },
                      {
                        "name": cog_core::env::ENV_REGISTRY_SITE_WALKER_IMAGE,
                        "value": image,
                      },
                      {
                        "name": cog_core::env::ENV_REGISTRY_SITE_STORAGE_CLASS,
                        "value": "",
                      },
                      {
                        "name": cog_core::env::ENV_REGISTRY_SITE_STORAGE,
                        "value": "12Gi",
                      },
                      {
                        "name": cog_core::env::ENV_REGISTRY_SITE_ROOT_DIR,
                        "value": cog_core::paths::REGISTRY_ROOT,
                      },
                      {
                        "name": cog_core::env::ENV_REGISTRY_SITE_PORT,
                        "value": "5000",
                      },
                      {
                        "name": cog_core::env::ENV_REGISTRY_SITE_WALKER_PORT,
                        "value": "9100",
                      },
                      {
                        "name": cog_core::env::ENV_REGISTRY_SITE_RESOURCES_JSON,
                        "value": "{\"limits\":{\"cpu\":\"200m\",\"memory\":\"256Mi\"},\"requests\":{\"cpu\":\"20m\",\"memory\":\"32Mi\"}}",
                      },
                      {
                        "name": cog_core::env::ENV_REGISTRY_SITE_GC_RESOURCES_JSON,
                        "value": "{\"limits\":{\"cpu\":\"100m\",\"memory\":\"256Mi\"},\"requests\":{\"cpu\":\"10m\",\"memory\":\"32Mi\"}}",
                      },
                      {
                        "name": cog_core::env::ENV_REGISTRY_SITE_WALKER_RESOURCES_JSON,
                        "value": "null",
                      },
                      {
                        "name": cog_core::env::ENV_JWT_SECRET,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "evolution-jwt-secret",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_APP_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "app-password",
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_REDIS_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "redis-password",
                          },
                        },
                      },
                      {
                        "name": cog_core::env::DATABASE_URL,
                        "value": format!("postgres://cog_app:$(APP_PASSWORD)@postgres.{}.{}:5432/cogneva", namespace, cog_core::topology::CLUSTER_DOMAIN),
                      },
                      {
                        "name": SHAPE_ENV_TEST_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "test-password",
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_TEST_DATABASE_URL,
                        "value": format!("postgres://cog_test:$(TEST_PASSWORD)@postgres.{}.{}:5432/cogneva_test", namespace, cog_core::topology::CLUSTER_DOMAIN),
                      },
                      {
                        "name": cog_core::env::ENV_TEST_REDIS_URL,
                        "value": format!("redis://:$(REDIS_PASSWORD)@redis-0.redis.{}.{}:6379/15", namespace, cog_core::topology::CLUSTER_DOMAIN),
                      },
                      {
                        "name": cog_core::contract::ci::GITHUB_API_BASE_ENV,
                        "value": format!("http://{}:8081/github", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::contract::ci::GITEE_API_BASE_ENV,
                        "value": format!("http://{}:8081/gitee", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::contract::platform_sign::SIGN_BASE_ENV,
                        "value": format!("http://{}:8081", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::env::GIT_PROXY_BASE,
                        "value": format!("http://{}:8081/git", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::contract::memory::MEMORY_API_BASE_ENV,
                        "value": "http://cogneva:8085",
                      },
                      {
                        "name": cog_core::contract::tool::WEB_SEARCH_BASE_ENV,
                        "value": "http://searxng:8080",
                      },
                      {
                        "name": cog_core::env::ENV_WEB_SEARCH_FALLBACK_BASE,
                        "value": format!("http://{}:8081/search-fallback", cog_core::topology::SECURITY_GATEWAY),
                      },
                      {
                        "name": cog_core::env::ENV_WEB_FETCH_BASE,
                        "value": "http://crawl4ai:11235",
                      },
                      {
                        "name": cog_core::env::INSTANCE_FINGERPRINT,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "instance-fingerprint",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_AGENT_GROUP,
                        "value": "evolution",
                      },
                      {
                        "name": SHAPE_ENV_MEILI_MASTER_KEY,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "meili-master-key",
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_S3_ACCESS_KEY,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "s3-access-key",
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_S3_SECRET_KEY,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "s3-secret-key",
                          },
                        },
                      },
                    ],
                    "lifecycle": {
                      "postStart": {
                        "exec": {
                          "command": [
                            "sh",
                            "-c",
                            format!("git config --global --add safe.directory {}\ngit config --global --add safe.directory {}/sandbox/workspaces\n", cog_core::paths::TREE_REPO, cog_core::paths::APP_DIR),
                          ],
                        },
                      },
                    },
                    "ports": [
                      {
                        "name": "http",
                        "containerPort": number("port_http_8080").expect("known shape number"),
                        "protocol": "TCP",
                      },
                    ],
                    "volumeMounts": [
                      {
                        "name": "sandbox-data",
                        "mountPath": format!("{}/sandbox", cog_core::paths::APP_DIR),
                      },
                      {
                        "name": "app-data",
                        "mountPath": cog_core::paths::DATA_DIR,
                      },
                      {
                        "name": "git-remote",
                        "mountPath": cog_core::paths::TREE_REPO,
                        "readOnly": false,
                      },
                      {
                        "name": "build-gate",
                        "mountPath": cog_core::paths::BUILD_GATE_LOCK_DIR,
                      },
                      {
                        "name": cog_core::topology::CONFIG_CONFIGMAP,
                        "mountPath": cog_core::paths::CONFIG_DIR,
                        "readOnly": true,
                      },
                      {
                        "name": "prompts",
                        "mountPath": format!("{}/prompts", cog_core::paths::CONFIG_DIR),
                        "readOnly": true,
                      },
                      {
                        "name": "kubectl-bin",
                        "mountPath": "/usr/local/bin/kubectl",
                        "readOnly": true,
                      },
                    ],
                  },
                ],
                "volumes": [
                  {
                    "name": "sandbox-data",
                    "persistentVolumeClaim": {
                      "claimName": cog_core::topology::EVOLUTION_V2_SANDBOX_CLAIM,
                    },
                  },
                  {
                    "name": "app-data",
                    "persistentVolumeClaim": {
                      "claimName": cog_core::topology::EVOLUTION_V2_DATA_CLAIM,
                    },
                  },
                  {
                    "name": "build-gate",
                    "hostPath": {
                      "path": cog_core::paths::BUILD_GATE_LOCK_DIR,
                      "type": "DirectoryOrCreate",
                    },
                  },
                  {
                    "name": "git-remote",
                    "persistentVolumeClaim": {
                      "claimName": cog_core::topology::GIT_REMOTE_V2_CLAIM,
                    },
                  },
                  {
                    "name": cog_core::topology::CONFIG_CONFIGMAP,
                    "configMap": {
                      "name": cog_core::topology::CONFIG_CONFIGMAP,
                    },
                  },
                  {
                    "name": "prompts",
                    "configMap": {
                      "name": cog_core::topology::PROMPTS_CONFIGMAP,
                    },
                  },
                  {
                    "name": "kubectl-bin",
                    "hostPath": {
                      "path": "/usr/local/bin/k3s",
                      "type": "File",
                    },
                  },
                ],
              },
            },
          },
        })),
        (SECURITY_GATEWAY, Profile::Single) => Some(json!({
          "apiVersion": "apps/v1",
          "kind": "Deployment",
          "metadata": {
            "name": cog_core::topology::SECURITY_GATEWAY,
            "namespace": namespace,
            "labels": {
              (cog_core::topology::LABEL_NAME): "cogneva",
              (cog_core::topology::K8S_INSTANCE_LABEL): "cogneva",
              (cog_core::topology::MANAGED_BY_LABEL): "Helm",
              (cog_core::topology::K8S_VERSION_LABEL): env!("CARGO_PKG_VERSION"),
              (cog_core::topology::LABEL_COMPONENT): cog_core::topology::COMPONENT_SECURITY_GATEWAY,
            },
            "annotations": {
              "cogneva.io/replica-policy": "hpa",
            },
          },
          "spec": {
            "strategy": {
              "type": "RollingUpdate",
              "rollingUpdate": {
                "maxSurge": number("rolling_maxSurge_0").expect("known shape number"),
                "maxUnavailable": number("rolling_maxUnavailable_1").expect("known shape number"),
              },
            },
            "selector": {
              "matchLabels": {
                (cog_core::topology::LABEL_NAME): "cogneva",
                (cog_core::topology::LABEL_COMPONENT): cog_core::topology::COMPONENT_SECURITY_GATEWAY,
              },
            },
            "template": {
              "metadata": {
                "annotations": {
                  "checksum/config": "placeholder",
                },
                "labels": {
                  (cog_core::topology::LABEL_NAME): "cogneva",
                  (cog_core::topology::LABEL_COMPONENT): cog_core::topology::COMPONENT_SECURITY_GATEWAY,
                  (cog_core::topology::LOGS_LABEL): "self",
                  (cog_core::topology::K8S_VERSION_LABEL): env!("CARGO_PKG_VERSION"),
                },
              },
              "spec": {
                "serviceAccountName": cog_core::topology::SECURITY_GATEWAY,
                "containers": [
                  {
                    "name": cog_core::topology::COMPONENT_SECURITY_GATEWAY,
                    "image": image,
                    "imagePullPolicy": "Always",
                    "command": [
                      format!("{}/cogneva", cog_core::paths::APP_DIR),
                    ],
                    "args": [
                      cog_core::topology::COMPONENT_SECURITY_GATEWAY,
                    ],
                    "ports": [
                      {
                        "name": "egress-proxy",
                        "containerPort": number("port_egress-proxy_8080").expect("known shape number"),
                        "protocol": "TCP",
                      },
                      {
                        "name": "llm-proxy",
                        "containerPort": number("port_llm-proxy_8081").expect("known shape number"),
                        "protocol": "TCP",
                      },
                      {
                        "name": "webhook",
                        "containerPort": number("port_webhook_8082").expect("known shape number"),
                        "protocol": "TCP",
                      },
                      {
                        "name": "metrics",
                        "containerPort": number("port_metrics_9090").expect("known shape number"),
                        "protocol": "TCP",
                      },
                      {
                        "name": "audited-llm",
                        "containerPort": number("port_audited-llm_8083").expect("known shape number"),
                        "protocol": "TCP",
                      },
                    ],
                    "envFrom": [
                      {
                        "configMapRef": {
                          "name": cog_core::topology::ENV_CONFIGMAP,
                        },
                      },
                    ],
                    "env": [
                      {
                        "name": SHAPE_ENV_TZ,
                        "value": "Asia/Shanghai",
                      },
                      {
                        "name": cog_core::env::ENV_LLM_UPSTREAMS,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "llm-upstreams",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_LLM_POOL_MIN_HEALTHY,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "llm-pool-min-healthy",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_SG_SEARCH_FALLBACK_UPSTREAMS,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "search-fallback-upstreams",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::contract::memory::MEMORY_API_BASE_ENV,
                        "value": "http://cogneva:8085",
                      },
                      {
                        "name": cog_core::env::ENV_GITHUB_TOKEN,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "github-token",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_GITHUB_APP_ID,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "github-app-id",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_GITHUB_APP_INSTALLATION_ID,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "github-app-installation-id",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_GITHUB_APP_KEY,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "github-app-private-key",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_GITEE_TOKEN,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "gitee-token",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_GATEWAY_GIT_MIRROR_ROOT,
                        "value": cog_core::paths::GIT_MIRROR_ROOT,
                      },
                      {
                        "name": cog_core::env::ENV_GATEWAY_GIT_MIRROR_ENABLED,
                        "value": "true",
                      },
                      {
                        "name": cog_core::claim_footprint::MOUNTS_ENV,
                        "value": format!("cogneva-git-mirror-pvc={}\n", cog_core::paths::GIT_MIRROR_ROOT),
                      },
                      {
                        "name": cog_core::env::ENV_GATEWAY_GIT_SSH_KEY,
                        "value": format!("{}/git-ssh/id_ed25519", cog_core::paths::CONFIG_DIR),
                      },
                      {
                        "name": cog_core::env::ENV_GATEWAY_GIT_IDENTITY_REPO,
                        "value": "hcipengm/cogneva",
                      },
                      {
                        "name": cog_core::env::ENV_CREDENTIAL_LOOP_OWNER,
                        "value": "true",
                      },
                      {
                        "name": cog_core::contract::transport::NET_PROFILE_ENV,
                        "value": "",
                      },
                      {
                        "name": cog_core::env::ENV_GITEE_OAUTH_CLIENT_ID,
                        "value": "52f5294997d7a9f7046ca0bc7bf7f05da7a293a01800b5df6565be88539e2ea6",
                      },
                      {
                        "name": cog_core::env::ENV_GITEE_OAUTH_CLIENT_SECRET,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "gitee-oauth-client-secret",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_GITHUB_OAUTH_CLIENT_ID,
                        "value": "Ov23liz35yGbAC5vO0OP",
                      },
                      {
                        "name": cog_core::env::ENV_GITHUB_OAUTH_CLIENT_SECRET,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "github-oauth-client-secret",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::GITHUB_WEBHOOK_SECRET,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "github-webhook-secret",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_GITEE_WEBHOOK_TOKEN,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "gitee-webhook-token",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::contract::platform_sign::DINGTALK_SECRET_ENV,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "notification-dingtalk-secret",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::contract::platform_sign::FEISHU_SECRET_ENV,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "notification-feishu-secret",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::WEBHOOK_INTERNAL_SECRET,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "webhook-internal",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_APP_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "app-password",
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_REDIS_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "redis-password",
                          },
                        },
                      },
                      {
                        "name": cog_core::env::DATABASE_URL,
                        "value": format!("postgres://cog_app:$(APP_PASSWORD)@postgres.{}.{}:5432/cogneva", namespace, cog_core::topology::CLUSTER_DOMAIN),
                      },
                      {
                        "name": cog_core::env::REDIS_URL,
                        "value": format!("redis://:$(REDIS_PASSWORD)@redis-0.redis.{}.{}:6379", namespace, cog_core::topology::CLUSTER_DOMAIN),
                      },
                      {
                        "name": cog_core::env::LOKI_ENABLED_ENV,
                        "value": "true",
                      },
                      {
                        "name": cog_core::env::LOKI_ENDPOINT_ENV,
                        "value": format!("http://loki.monitoring.{}:3100", cog_core::topology::CLUSTER_DOMAIN),
                      },
                      {
                        "name": cog_core::env::ENV_CLICKHOUSE_ENABLED,
                        "value": "true",
                      },
                      {
                        "name": cog_core::env::ENV_CLICKHOUSE_BASE_URL,
                        "value": format!("http://clickhouse.monitoring.{}:8123", cog_core::topology::CLUSTER_DOMAIN),
                      },
                      {
                        "name": cog_core::env::ENV_CLICKHOUSE_DATABASE,
                        "value": "cogneva",
                      },
                      {
                        "name": cog_core::env::ENV_CLICKHOUSE_TABLE,
                        "value": "llm_events",
                      },
                      {
                        "name": cog_core::env::ENV_CLICKHOUSE_USERNAME,
                        "value": "cogneva",
                      },
                      {
                        "name": cog_core::env::ENV_CLICKHOUSE_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "clickhouse-password",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_SG_EGRESS_PORT,
                        "value": "8080",
                      },
                      {
                        "name": cog_core::env::ENV_SG_LLM_PORT,
                        "value": "8081",
                      },
                      {
                        "name": cog_core::env::ENV_SG_WEBHOOK_PORT,
                        "value": "8082",
                      },
                      {
                        "name": cog_core::env::ENV_WEBHOOK_FORWARD_URL,
                        "value": "http://cogneva:9091",
                      },
                      {
                        "name": cog_core::env::ENV_SG_METRICS_PORT,
                        "value": "9090",
                      },
                      {
                        "name": cog_core::env::ENV_SG_AUDITED_LLM_PORT,
                        "value": "8083",
                      },
                      {
                        "name": cog_core::env::ENV_SG_AUDITED_MAX_BODY_BYTES,
                        "value": "8388608",
                      },
                      {
                        "name": cog_core::contract::host_documents::BODY_EGRESS_ENV,
                        "value": "false",
                      },
                    ],
                    "startupProbe": {
                      "httpGet": {
                        "path": "/health/live",
                        "port": "egress-proxy",
                      },
                      "failureThreshold": number("startupProbe_failureThreshold_60").expect("known shape number"),
                      "periodSeconds": number("startupProbe_periodSeconds_5").expect("known shape number"),
                      "timeoutSeconds": number("startupProbe_timeoutSeconds_5").expect("known shape number"),
                    },
                    "livenessProbe": {
                      "httpGet": {
                        "path": "/health/live",
                        "port": "egress-proxy",
                      },
                      "failureThreshold": number("livenessProbe_failureThreshold_6").expect("known shape number"),
                      "periodSeconds": number("livenessProbe_periodSeconds_20").expect("known shape number"),
                      "timeoutSeconds": number("livenessProbe_timeoutSeconds_10").expect("known shape number"),
                    },
                    "readinessProbe": {
                      "httpGet": {
                        "path": "/health/ready",
                        "port": "egress-proxy",
                      },
                      "failureThreshold": number("readinessProbe_failureThreshold_6").expect("known shape number"),
                      "periodSeconds": number("readinessProbe_periodSeconds_10").expect("known shape number"),
                      "timeoutSeconds": number("readinessProbe_timeoutSeconds_10").expect("known shape number"),
                    },
                    "volumeMounts": [
                      {
                        "name": "git-mirror",
                        "mountPath": cog_core::paths::GIT_MIRROR_ROOT,
                      },
                      {
                        "name": "git-ssh-key",
                        "mountPath": format!("{}/git-ssh", cog_core::paths::CONFIG_DIR),
                        "readOnly": true,
                      },
                    ],
                  },
                ],
                "volumes": [
                  {
                    "name": "git-mirror",
                    "persistentVolumeClaim": {
                      "claimName": "cogneva-git-mirror-pvc",
                    },
                  },
                  {
                    "name": "git-ssh-key",
                    "secret": {
                      "secretName": cog_core::topology::SECRET_OOB,
                      "optional": true,
                      "defaultMode": number("secret_default_mode_256").expect("known shape number"),
                      "items": [
                        {
                          "key": "git-ssh-private-key",
                          "path": "id_ed25519",
                        },
                      ],
                    },
                  },
                ],
                "securityContext": {
                  "runAsNonRoot": true,
                  "runAsUser": number("security_runAsUser_1001").expect("known shape number"),
                  "fsGroup": number("security_fsGroup_1001").expect("known shape number"),
                },
              },
            },
          },
        })),
        (SECURITY_GATEWAY, Profile::Standard) => Some(json!({
          "apiVersion": "apps/v1",
          "kind": "Deployment",
          "metadata": {
            "name": cog_core::topology::SECURITY_GATEWAY,
            "namespace": namespace,
            "labels": {
              (cog_core::topology::LABEL_NAME): "cogneva",
              (cog_core::topology::K8S_INSTANCE_LABEL): "cogneva",
              (cog_core::topology::MANAGED_BY_LABEL): "Helm",
              (cog_core::topology::K8S_VERSION_LABEL): env!("CARGO_PKG_VERSION"),
              (cog_core::topology::LABEL_COMPONENT): cog_core::topology::COMPONENT_SECURITY_GATEWAY,
            },
            "annotations": {
              "cogneva.io/replica-policy": "topology",
            },
          },
          "spec": {
            "replicas": number("replicas_1").expect("known shape number"),
            "strategy": {
              "type": "RollingUpdate",
              "rollingUpdate": {
                "maxSurge": number("rolling_maxSurge_0").expect("known shape number"),
                "maxUnavailable": number("rolling_maxUnavailable_1").expect("known shape number"),
              },
            },
            "selector": {
              "matchLabels": {
                (cog_core::topology::LABEL_NAME): "cogneva",
                (cog_core::topology::LABEL_COMPONENT): cog_core::topology::COMPONENT_SECURITY_GATEWAY,
              },
            },
            "template": {
              "metadata": {
                "annotations": {
                  "checksum/config": "placeholder",
                },
                "labels": {
                  (cog_core::topology::LABEL_NAME): "cogneva",
                  (cog_core::topology::LABEL_COMPONENT): cog_core::topology::COMPONENT_SECURITY_GATEWAY,
                  (cog_core::topology::LOGS_LABEL): "self",
                  (cog_core::topology::K8S_VERSION_LABEL): env!("CARGO_PKG_VERSION"),
                },
              },
              "spec": {
                "serviceAccountName": cog_core::topology::SECURITY_GATEWAY,
                "containers": [
                  {
                    "name": cog_core::topology::COMPONENT_SECURITY_GATEWAY,
                    "image": image,
                    "imagePullPolicy": "Always",
                    "command": [
                      format!("{}/cogneva", cog_core::paths::APP_DIR),
                    ],
                    "args": [
                      cog_core::topology::COMPONENT_SECURITY_GATEWAY,
                    ],
                    "ports": [
                      {
                        "name": "egress-proxy",
                        "containerPort": number("port_egress-proxy_8080").expect("known shape number"),
                        "protocol": "TCP",
                      },
                      {
                        "name": "llm-proxy",
                        "containerPort": number("port_llm-proxy_8081").expect("known shape number"),
                        "protocol": "TCP",
                      },
                      {
                        "name": "webhook",
                        "containerPort": number("port_webhook_8082").expect("known shape number"),
                        "protocol": "TCP",
                      },
                      {
                        "name": "metrics",
                        "containerPort": number("port_metrics_9090").expect("known shape number"),
                        "protocol": "TCP",
                      },
                      {
                        "name": "audited-llm",
                        "containerPort": number("port_audited-llm_8083").expect("known shape number"),
                        "protocol": "TCP",
                      },
                    ],
                    "envFrom": [
                      {
                        "configMapRef": {
                          "name": cog_core::topology::ENV_CONFIGMAP,
                        },
                      },
                    ],
                    "env": [
                      {
                        "name": SHAPE_ENV_TZ,
                        "value": "Asia/Shanghai",
                      },
                      {
                        "name": cog_core::env::ENV_LLM_UPSTREAMS,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "llm-upstreams",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_LLM_POOL_MIN_HEALTHY,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "llm-pool-min-healthy",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_SG_SEARCH_FALLBACK_UPSTREAMS,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "search-fallback-upstreams",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::contract::memory::MEMORY_API_BASE_ENV,
                        "value": "http://cogneva:8085",
                      },
                      {
                        "name": cog_core::env::ENV_GITHUB_TOKEN,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "github-token",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_GITHUB_APP_ID,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "github-app-id",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_GITHUB_APP_INSTALLATION_ID,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "github-app-installation-id",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_GITHUB_APP_KEY,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "github-app-private-key",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_GITEE_TOKEN,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "gitee-token",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_GATEWAY_GIT_MIRROR_ROOT,
                        "value": cog_core::paths::GIT_MIRROR_ROOT,
                      },
                      {
                        "name": cog_core::env::ENV_GATEWAY_GIT_MIRROR_ENABLED,
                        "value": "true",
                      },
                      {
                        "name": cog_core::claim_footprint::MOUNTS_ENV,
                        "value": format!("cogneva-git-mirror-pvc={}\n", cog_core::paths::GIT_MIRROR_ROOT),
                      },
                      {
                        "name": cog_core::env::ENV_GATEWAY_GIT_SSH_KEY,
                        "value": format!("{}/git-ssh/id_ed25519", cog_core::paths::CONFIG_DIR),
                      },
                      {
                        "name": cog_core::env::ENV_GATEWAY_GIT_IDENTITY_REPO,
                        "value": "hcipengm/cogneva",
                      },
                      {
                        "name": cog_core::env::ENV_CREDENTIAL_LOOP_OWNER,
                        "value": "true",
                      },
                      {
                        "name": cog_core::contract::transport::NET_PROFILE_ENV,
                        "value": "",
                      },
                      {
                        "name": cog_core::env::ENV_GITEE_OAUTH_CLIENT_ID,
                        "value": "52f5294997d7a9f7046ca0bc7bf7f05da7a293a01800b5df6565be88539e2ea6",
                      },
                      {
                        "name": cog_core::env::ENV_GITEE_OAUTH_CLIENT_SECRET,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "gitee-oauth-client-secret",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_GITHUB_OAUTH_CLIENT_ID,
                        "value": "Ov23liz35yGbAC5vO0OP",
                      },
                      {
                        "name": cog_core::env::ENV_GITHUB_OAUTH_CLIENT_SECRET,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "github-oauth-client-secret",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::GITHUB_WEBHOOK_SECRET,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "github-webhook-secret",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_GITEE_WEBHOOK_TOKEN,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "gitee-webhook-token",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::contract::platform_sign::DINGTALK_SECRET_ENV,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "notification-dingtalk-secret",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::contract::platform_sign::FEISHU_SECRET_ENV,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "notification-feishu-secret",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::WEBHOOK_INTERNAL_SECRET,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "webhook-internal",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_APP_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "app-password",
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_REDIS_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "redis-password",
                          },
                        },
                      },
                      {
                        "name": cog_core::env::DATABASE_URL,
                        "value": format!("postgres://cog_app:$(APP_PASSWORD)@postgres.{}.{}:5432/cogneva", namespace, cog_core::topology::CLUSTER_DOMAIN),
                      },
                      {
                        "name": cog_core::env::REDIS_URL,
                        "value": format!("redis://:$(REDIS_PASSWORD)@redis-0.redis.{}.{}:6379", namespace, cog_core::topology::CLUSTER_DOMAIN),
                      },
                      {
                        "name": cog_core::env::LOKI_ENABLED_ENV,
                        "value": "true",
                      },
                      {
                        "name": cog_core::env::LOKI_ENDPOINT_ENV,
                        "value": format!("http://loki.monitoring.{}:3100", cog_core::topology::CLUSTER_DOMAIN),
                      },
                      {
                        "name": cog_core::env::ENV_CLICKHOUSE_ENABLED,
                        "value": "true",
                      },
                      {
                        "name": cog_core::env::ENV_CLICKHOUSE_BASE_URL,
                        "value": format!("http://clickhouse.monitoring.{}:8123", cog_core::topology::CLUSTER_DOMAIN),
                      },
                      {
                        "name": cog_core::env::ENV_CLICKHOUSE_DATABASE,
                        "value": "cogneva",
                      },
                      {
                        "name": cog_core::env::ENV_CLICKHOUSE_TABLE,
                        "value": "llm_events",
                      },
                      {
                        "name": cog_core::env::ENV_CLICKHOUSE_USERNAME,
                        "value": "cogneva",
                      },
                      {
                        "name": cog_core::env::ENV_CLICKHOUSE_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "clickhouse-password",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_SG_EGRESS_PORT,
                        "value": "8080",
                      },
                      {
                        "name": cog_core::env::ENV_SG_LLM_PORT,
                        "value": "8081",
                      },
                      {
                        "name": cog_core::env::ENV_SG_WEBHOOK_PORT,
                        "value": "8082",
                      },
                      {
                        "name": cog_core::env::ENV_WEBHOOK_FORWARD_URL,
                        "value": "http://cogneva:9091",
                      },
                      {
                        "name": cog_core::env::ENV_SG_METRICS_PORT,
                        "value": "9090",
                      },
                      {
                        "name": cog_core::env::ENV_SG_AUDITED_LLM_PORT,
                        "value": "8083",
                      },
                      {
                        "name": cog_core::env::ENV_SG_AUDITED_MAX_BODY_BYTES,
                        "value": "8388608",
                      },
                      {
                        "name": cog_core::contract::host_documents::BODY_EGRESS_ENV,
                        "value": "false",
                      },
                    ],
                    "startupProbe": {
                      "httpGet": {
                        "path": "/health/live",
                        "port": "egress-proxy",
                      },
                      "failureThreshold": number("startupProbe_failureThreshold_60").expect("known shape number"),
                      "periodSeconds": number("startupProbe_periodSeconds_5").expect("known shape number"),
                      "timeoutSeconds": number("startupProbe_timeoutSeconds_5").expect("known shape number"),
                    },
                    "livenessProbe": {
                      "httpGet": {
                        "path": "/health/live",
                        "port": "egress-proxy",
                      },
                      "failureThreshold": number("livenessProbe_failureThreshold_6").expect("known shape number"),
                      "periodSeconds": number("livenessProbe_periodSeconds_20").expect("known shape number"),
                      "timeoutSeconds": number("livenessProbe_timeoutSeconds_10").expect("known shape number"),
                    },
                    "readinessProbe": {
                      "httpGet": {
                        "path": "/health/ready",
                        "port": "egress-proxy",
                      },
                      "failureThreshold": number("readinessProbe_failureThreshold_6").expect("known shape number"),
                      "periodSeconds": number("readinessProbe_periodSeconds_10").expect("known shape number"),
                      "timeoutSeconds": number("readinessProbe_timeoutSeconds_10").expect("known shape number"),
                    },
                    "volumeMounts": [
                      {
                        "name": "git-mirror",
                        "mountPath": cog_core::paths::GIT_MIRROR_ROOT,
                      },
                      {
                        "name": "git-ssh-key",
                        "mountPath": format!("{}/git-ssh", cog_core::paths::CONFIG_DIR),
                        "readOnly": true,
                      },
                    ],
                  },
                ],
                "volumes": [
                  {
                    "name": "git-mirror",
                    "persistentVolumeClaim": {
                      "claimName": "cogneva-git-mirror-pvc",
                    },
                  },
                  {
                    "name": "git-ssh-key",
                    "secret": {
                      "secretName": cog_core::topology::SECRET_OOB,
                      "optional": true,
                      "defaultMode": number("secret_default_mode_256").expect("known shape number"),
                      "items": [
                        {
                          "key": "git-ssh-private-key",
                          "path": "id_ed25519",
                        },
                      ],
                    },
                  },
                ],
                "securityContext": {
                  "runAsNonRoot": true,
                  "runAsUser": number("security_runAsUser_1001").expect("known shape number"),
                  "fsGroup": number("security_fsGroup_1001").expect("known shape number"),
                },
              },
            },
          },
        })),
        (SECURITY_GATEWAY, Profile::Multi) => Some(json!({
          "apiVersion": "apps/v1",
          "kind": "Deployment",
          "metadata": {
            "name": cog_core::topology::SECURITY_GATEWAY,
            "namespace": namespace,
            "labels": {
              (cog_core::topology::LABEL_NAME): "cogneva",
              (cog_core::topology::K8S_INSTANCE_LABEL): "cogneva",
              (cog_core::topology::MANAGED_BY_LABEL): "Helm",
              (cog_core::topology::K8S_VERSION_LABEL): env!("CARGO_PKG_VERSION"),
              (cog_core::topology::LABEL_COMPONENT): cog_core::topology::COMPONENT_SECURITY_GATEWAY,
            },
            "annotations": {
              "cogneva.io/replica-policy": "hpa",
            },
          },
          "spec": {
            "strategy": {
              "type": "RollingUpdate",
              "rollingUpdate": {
                "maxSurge": number("rolling_maxSurge_0").expect("known shape number"),
                "maxUnavailable": number("rolling_maxUnavailable_1").expect("known shape number"),
              },
            },
            "selector": {
              "matchLabels": {
                (cog_core::topology::LABEL_NAME): "cogneva",
                (cog_core::topology::LABEL_COMPONENT): cog_core::topology::COMPONENT_SECURITY_GATEWAY,
              },
            },
            "template": {
              "metadata": {
                "annotations": {
                  "checksum/config": "placeholder",
                },
                "labels": {
                  (cog_core::topology::LABEL_NAME): "cogneva",
                  (cog_core::topology::LABEL_COMPONENT): cog_core::topology::COMPONENT_SECURITY_GATEWAY,
                  (cog_core::topology::LOGS_LABEL): "self",
                  (cog_core::topology::K8S_VERSION_LABEL): env!("CARGO_PKG_VERSION"),
                },
              },
              "spec": {
                "nodeSelector": {
                  "cogneva.site": "server",
                },
                "serviceAccountName": cog_core::topology::SECURITY_GATEWAY,
                "containers": [
                  {
                    "name": cog_core::topology::COMPONENT_SECURITY_GATEWAY,
                    "image": image,
                    "imagePullPolicy": "Always",
                    "command": [
                      format!("{}/cogneva", cog_core::paths::APP_DIR),
                    ],
                    "args": [
                      cog_core::topology::COMPONENT_SECURITY_GATEWAY,
                    ],
                    "ports": [
                      {
                        "name": "egress-proxy",
                        "containerPort": number("port_egress-proxy_8080").expect("known shape number"),
                        "protocol": "TCP",
                      },
                      {
                        "name": "llm-proxy",
                        "containerPort": number("port_llm-proxy_8081").expect("known shape number"),
                        "protocol": "TCP",
                      },
                      {
                        "name": "webhook",
                        "containerPort": number("port_webhook_8082").expect("known shape number"),
                        "protocol": "TCP",
                      },
                      {
                        "name": "metrics",
                        "containerPort": number("port_metrics_9090").expect("known shape number"),
                        "protocol": "TCP",
                      },
                      {
                        "name": "audited-llm",
                        "containerPort": number("port_audited-llm_8083").expect("known shape number"),
                        "protocol": "TCP",
                      },
                    ],
                    "envFrom": [
                      {
                        "configMapRef": {
                          "name": cog_core::topology::ENV_CONFIGMAP,
                        },
                      },
                    ],
                    "env": [
                      {
                        "name": SHAPE_ENV_TZ,
                        "value": "Asia/Shanghai",
                      },
                      {
                        "name": cog_core::env::ENV_LLM_UPSTREAMS,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "llm-upstreams",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_LLM_POOL_MIN_HEALTHY,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "llm-pool-min-healthy",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_SG_SEARCH_FALLBACK_UPSTREAMS,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "search-fallback-upstreams",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::contract::memory::MEMORY_API_BASE_ENV,
                        "value": "http://cogneva:8085",
                      },
                      {
                        "name": cog_core::env::ENV_GITHUB_TOKEN,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "github-token",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_GITHUB_APP_ID,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "github-app-id",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_GITHUB_APP_INSTALLATION_ID,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "github-app-installation-id",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_GITHUB_APP_KEY,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "github-app-private-key",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_GITEE_TOKEN,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "gitee-token",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_GATEWAY_GIT_MIRROR_ROOT,
                        "value": cog_core::paths::GIT_MIRROR_ROOT,
                      },
                      {
                        "name": cog_core::env::ENV_GATEWAY_GIT_MIRROR_ENABLED,
                        "value": "true",
                      },
                      {
                        "name": cog_core::claim_footprint::MOUNTS_ENV,
                        "value": format!("cogneva-git-mirror-pvc={}\n", cog_core::paths::GIT_MIRROR_ROOT),
                      },
                      {
                        "name": cog_core::env::ENV_GATEWAY_GIT_SSH_KEY,
                        "value": format!("{}/git-ssh/id_ed25519", cog_core::paths::CONFIG_DIR),
                      },
                      {
                        "name": cog_core::env::ENV_GATEWAY_GIT_IDENTITY_REPO,
                        "value": "hcipengm/cogneva",
                      },
                      {
                        "name": cog_core::env::ENV_CREDENTIAL_LOOP_OWNER,
                        "value": "true",
                      },
                      {
                        "name": cog_core::contract::transport::NET_PROFILE_ENV,
                        "value": "",
                      },
                      {
                        "name": cog_core::env::ENV_GITEE_OAUTH_CLIENT_ID,
                        "value": "52f5294997d7a9f7046ca0bc7bf7f05da7a293a01800b5df6565be88539e2ea6",
                      },
                      {
                        "name": cog_core::env::ENV_GITEE_OAUTH_CLIENT_SECRET,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "gitee-oauth-client-secret",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_GITHUB_OAUTH_CLIENT_ID,
                        "value": "Ov23liz35yGbAC5vO0OP",
                      },
                      {
                        "name": cog_core::env::ENV_GITHUB_OAUTH_CLIENT_SECRET,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "github-oauth-client-secret",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::GITHUB_WEBHOOK_SECRET,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "github-webhook-secret",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_GITEE_WEBHOOK_TOKEN,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "gitee-webhook-token",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::contract::platform_sign::DINGTALK_SECRET_ENV,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "notification-dingtalk-secret",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::contract::platform_sign::FEISHU_SECRET_ENV,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "notification-feishu-secret",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::WEBHOOK_INTERNAL_SECRET,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "webhook-internal",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_APP_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "app-password",
                          },
                        },
                      },
                      {
                        "name": SHAPE_ENV_REDIS_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_INTERNAL,
                            "key": "redis-password",
                          },
                        },
                      },
                      {
                        "name": cog_core::env::DATABASE_URL,
                        "value": format!("postgres://cog_app:$(APP_PASSWORD)@postgres.{}.{}:5432/cogneva", namespace, cog_core::topology::CLUSTER_DOMAIN),
                      },
                      {
                        "name": cog_core::env::REDIS_URL,
                        "value": format!("redis://:$(REDIS_PASSWORD)@redis-0.redis.{}.{}:6379", namespace, cog_core::topology::CLUSTER_DOMAIN),
                      },
                      {
                        "name": cog_core::env::LOKI_ENABLED_ENV,
                        "value": "true",
                      },
                      {
                        "name": cog_core::env::LOKI_ENDPOINT_ENV,
                        "value": format!("http://loki.monitoring.{}:3100", cog_core::topology::CLUSTER_DOMAIN),
                      },
                      {
                        "name": cog_core::env::ENV_CLICKHOUSE_ENABLED,
                        "value": "true",
                      },
                      {
                        "name": cog_core::env::ENV_CLICKHOUSE_BASE_URL,
                        "value": format!("http://clickhouse.monitoring.{}:8123", cog_core::topology::CLUSTER_DOMAIN),
                      },
                      {
                        "name": cog_core::env::ENV_CLICKHOUSE_DATABASE,
                        "value": "cogneva",
                      },
                      {
                        "name": cog_core::env::ENV_CLICKHOUSE_TABLE,
                        "value": "llm_events",
                      },
                      {
                        "name": cog_core::env::ENV_CLICKHOUSE_USERNAME,
                        "value": "cogneva",
                      },
                      {
                        "name": cog_core::env::ENV_CLICKHOUSE_PASSWORD,
                        "valueFrom": {
                          "secretKeyRef": {
                            "name": cog_core::topology::SECRET_OOB,
                            "key": "clickhouse-password",
                            "optional": true,
                          },
                        },
                      },
                      {
                        "name": cog_core::env::ENV_SG_EGRESS_PORT,
                        "value": "8080",
                      },
                      {
                        "name": cog_core::env::ENV_SG_LLM_PORT,
                        "value": "8081",
                      },
                      {
                        "name": cog_core::env::ENV_SG_WEBHOOK_PORT,
                        "value": "8082",
                      },
                      {
                        "name": cog_core::env::ENV_WEBHOOK_FORWARD_URL,
                        "value": "http://cogneva:9091",
                      },
                      {
                        "name": cog_core::env::ENV_SG_METRICS_PORT,
                        "value": "9090",
                      },
                      {
                        "name": cog_core::env::ENV_SG_AUDITED_LLM_PORT,
                        "value": "8083",
                      },
                      {
                        "name": cog_core::env::ENV_SG_AUDITED_MAX_BODY_BYTES,
                        "value": "8388608",
                      },
                      {
                        "name": cog_core::contract::host_documents::BODY_EGRESS_ENV,
                        "value": "false",
                      },
                    ],
                    "startupProbe": {
                      "httpGet": {
                        "path": "/health/live",
                        "port": "egress-proxy",
                      },
                      "failureThreshold": number("startupProbe_failureThreshold_60").expect("known shape number"),
                      "periodSeconds": number("startupProbe_periodSeconds_5").expect("known shape number"),
                      "timeoutSeconds": number("startupProbe_timeoutSeconds_5").expect("known shape number"),
                    },
                    "livenessProbe": {
                      "httpGet": {
                        "path": "/health/live",
                        "port": "egress-proxy",
                      },
                      "failureThreshold": number("livenessProbe_failureThreshold_6").expect("known shape number"),
                      "periodSeconds": number("livenessProbe_periodSeconds_20").expect("known shape number"),
                      "timeoutSeconds": number("livenessProbe_timeoutSeconds_10").expect("known shape number"),
                    },
                    "readinessProbe": {
                      "httpGet": {
                        "path": "/health/ready",
                        "port": "egress-proxy",
                      },
                      "failureThreshold": number("readinessProbe_failureThreshold_6").expect("known shape number"),
                      "periodSeconds": number("readinessProbe_periodSeconds_10").expect("known shape number"),
                      "timeoutSeconds": number("readinessProbe_timeoutSeconds_10").expect("known shape number"),
                    },
                    "volumeMounts": [
                      {
                        "name": "git-mirror",
                        "mountPath": cog_core::paths::GIT_MIRROR_ROOT,
                      },
                      {
                        "name": "git-ssh-key",
                        "mountPath": format!("{}/git-ssh", cog_core::paths::CONFIG_DIR),
                        "readOnly": true,
                      },
                    ],
                  },
                ],
                "volumes": [
                  {
                    "name": "git-mirror",
                    "persistentVolumeClaim": {
                      "claimName": "cogneva-git-mirror-pvc",
                    },
                  },
                  {
                    "name": "git-ssh-key",
                    "secret": {
                      "secretName": cog_core::topology::SECRET_OOB,
                      "optional": true,
                      "defaultMode": number("secret_default_mode_256").expect("known shape number"),
                      "items": [
                        {
                          "key": "git-ssh-private-key",
                          "path": "id_ed25519",
                        },
                      ],
                    },
                  },
                ],
                "securityContext": {
                  "runAsNonRoot": true,
                  "runAsUser": number("security_runAsUser_1001").expect("known shape number"),
                  "fsGroup": number("security_fsGroup_1001").expect("known shape number"),
                },
              },
            },
          },
        })),
        _ => None,
    };
    doc
}
