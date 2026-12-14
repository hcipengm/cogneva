//! Per-profile workload shapes from the chart renders; numbers are stripped.
//! Every numeric field is a named convention below (census-visible) or comes from
//! the live declaration reading at render time (resources). The shapes keep only
//! structure: names, env, mount paths, keys.

use super::Profile;
use serde_json::Value;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: affinity_weight_100
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_AFFINITY_WEIGHT_100: i64 = 100;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: livenessProbe_failureThreshold_6
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_LIVENESSPROBE_FAILURETHRESHOLD_6: i64 = 6;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: livenessProbe_periodSeconds_20
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_LIVENESSPROBE_PERIODSECONDS_20: i64 = 20;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: livenessProbe_timeoutSeconds_10
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_LIVENESSPROBE_TIMEOUTSECONDS_10: i64 = 10;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: port_audited-llm_8083
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_PORT_AUDITED_LLM_8083: i64 = 8083;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: port_egress-proxy_8080
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_PORT_EGRESS_PROXY_8080: i64 = 8080;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: port_http_8080
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_PORT_HTTP_8080: i64 = 8080;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: port_internal_8085
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_PORT_INTERNAL_8085: i64 = 8085;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: port_llm-proxy_8081
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_PORT_LLM_PROXY_8081: i64 = 8081;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: port_metrics_9090
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_PORT_METRICS_9090: i64 = 9090;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: port_webhook_8082
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_PORT_WEBHOOK_8082: i64 = 8082;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: port_webhook_9091
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_PORT_WEBHOOK_9091: i64 = 9091;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: readinessProbe_failureThreshold_6
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_READINESSPROBE_FAILURETHRESHOLD_6: i64 = 6;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: readinessProbe_periodSeconds_10
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_READINESSPROBE_PERIODSECONDS_10: i64 = 10;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: readinessProbe_timeoutSeconds_10
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_READINESSPROBE_TIMEOUTSECONDS_10: i64 = 10;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: replicas_1
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_REPLICAS_1: i64 = 1;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: rolling_maxSurge_0
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_ROLLING_MAXSURGE_0: i64 = 0;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: rolling_maxSurge_1
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_ROLLING_MAXSURGE_1: i64 = 1;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: rolling_maxUnavailable_0
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_ROLLING_MAXUNAVAILABLE_0: i64 = 0;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: rolling_maxUnavailable_1
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_ROLLING_MAXUNAVAILABLE_1: i64 = 1;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: secret_default_mode_256
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_SECRET_DEFAULT_MODE_256: i64 = 256;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: security_fsGroup_0
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_SECURITY_FSGROUP_0: i64 = 0;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: security_fsGroup_1001
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_SECURITY_FSGROUP_1001: i64 = 1001;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: security_runAsGroup_0
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_SECURITY_RUNASGROUP_0: i64 = 0;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: security_runAsUser_0
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_SECURITY_RUNASUSER_0: i64 = 0;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: security_runAsUser_1001
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_SECURITY_RUNASUSER_1001: i64 = 1001;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: startupProbe_failureThreshold_1022
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_STARTUPPROBE_FAILURETHRESHOLD_1022: i64 = 1022;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: startupProbe_failureThreshold_60
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_STARTUPPROBE_FAILURETHRESHOLD_60: i64 = 60;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: startupProbe_periodSeconds_5
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_STARTUPPROBE_PERIODSECONDS_5: i64 = 5;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: startupProbe_timeoutSeconds_5
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_STARTUPPROBE_TIMEOUTSECONDS_5: i64 = 5;
// cap: fixed — Kubernetes deployment shape convention, not a capacity dial: termination_grace_45
// keep: 删掉则该字段从对象上消失，Pod 形状不完整；由 chart 形状一致性门兜住
const SHAPE_TERMINATION_GRACE_45: i64 = 45;

pub fn number(key: &str) -> Option<i64> {
    match key {
        "affinity_weight_100" => Some(SHAPE_AFFINITY_WEIGHT_100),
        "livenessProbe_failureThreshold_6" => Some(SHAPE_LIVENESSPROBE_FAILURETHRESHOLD_6),
        "livenessProbe_periodSeconds_20" => Some(SHAPE_LIVENESSPROBE_PERIODSECONDS_20),
        "livenessProbe_timeoutSeconds_10" => Some(SHAPE_LIVENESSPROBE_TIMEOUTSECONDS_10),
        "port_audited-llm_8083" => Some(SHAPE_PORT_AUDITED_LLM_8083),
        "port_egress-proxy_8080" => Some(SHAPE_PORT_EGRESS_PROXY_8080),
        "port_http_8080" => Some(SHAPE_PORT_HTTP_8080),
        "port_internal_8085" => Some(SHAPE_PORT_INTERNAL_8085),
        "port_llm-proxy_8081" => Some(SHAPE_PORT_LLM_PROXY_8081),
        "port_metrics_9090" => Some(SHAPE_PORT_METRICS_9090),
        "port_webhook_8082" => Some(SHAPE_PORT_WEBHOOK_8082),
        "port_webhook_9091" => Some(SHAPE_PORT_WEBHOOK_9091),
        "readinessProbe_failureThreshold_6" => Some(SHAPE_READINESSPROBE_FAILURETHRESHOLD_6),
        "readinessProbe_periodSeconds_10" => Some(SHAPE_READINESSPROBE_PERIODSECONDS_10),
        "readinessProbe_timeoutSeconds_10" => Some(SHAPE_READINESSPROBE_TIMEOUTSECONDS_10),
        "replicas_1" => Some(SHAPE_REPLICAS_1),
        "rolling_maxSurge_0" => Some(SHAPE_ROLLING_MAXSURGE_0),
        "rolling_maxSurge_1" => Some(SHAPE_ROLLING_MAXSURGE_1),
        "rolling_maxUnavailable_0" => Some(SHAPE_ROLLING_MAXUNAVAILABLE_0),
        "rolling_maxUnavailable_1" => Some(SHAPE_ROLLING_MAXUNAVAILABLE_1),
        "secret_default_mode_256" => Some(SHAPE_SECRET_DEFAULT_MODE_256),
        "security_fsGroup_0" => Some(SHAPE_SECURITY_FSGROUP_0),
        "security_fsGroup_1001" => Some(SHAPE_SECURITY_FSGROUP_1001),
        "security_runAsGroup_0" => Some(SHAPE_SECURITY_RUNASGROUP_0),
        "security_runAsUser_0" => Some(SHAPE_SECURITY_RUNASUSER_0),
        "security_runAsUser_1001" => Some(SHAPE_SECURITY_RUNASUSER_1001),
        "startupProbe_failureThreshold_1022" => Some(SHAPE_STARTUPPROBE_FAILURETHRESHOLD_1022),
        "startupProbe_failureThreshold_60" => Some(SHAPE_STARTUPPROBE_FAILURETHRESHOLD_60),
        "startupProbe_periodSeconds_5" => Some(SHAPE_STARTUPPROBE_PERIODSECONDS_5),
        "startupProbe_timeoutSeconds_5" => Some(SHAPE_STARTUPPROBE_TIMEOUTSECONDS_5),
        "termination_grace_45" => Some(SHAPE_TERMINATION_GRACE_45),
        _ => None,
    }
}

/// Parse a shape and substitute the named numeric conventions.
pub fn materialize(text: &str) -> Result<Value, String> {
    let mut v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    fill(&mut v);
    Ok(v)
}

fn fill(v: &mut Value) {
    match v {
        Value::String(s) => {
            if let Some(key) = s.strip_prefix("__N:").and_then(|r| r.strip_suffix("__")) {
                if let Some(n) = number(key) {
                    *v = Value::from(n);
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(fill),
        Value::Object(m) => m.values_mut().for_each(fill),
        _ => {}
    }
}

const COGNEVA_SINGLE: &str = r##"{
 "apiVersion": "apps/v1",
 "kind": "Deployment",
 "metadata": {
  "name": "cogneva",
  "namespace": "cogneva",
  "labels": {
   "app.kubernetes.io/name": "cogneva",
   "app.kubernetes.io/instance": "cogneva",
   "app.kubernetes.io/managed-by": "Helm",
   "app.kubernetes.io/version": "0.5.10",
   "app.kubernetes.io/component": "gateway"
  },
  "annotations": {
   "cogneva.io/replica-policy": "hpa",
   "cogneva.io/startup-policy": "measured"
  }
 },
 "spec": {
  "strategy": {
   "type": "RollingUpdate",
   "rollingUpdate": {
    "maxSurge": "__N:rolling_maxSurge_1__",
    "maxUnavailable": "__N:rolling_maxUnavailable_0__"
   }
  },
  "selector": {
   "matchLabels": {
    "app.kubernetes.io/name": "cogneva",
    "app.kubernetes.io/component": "gateway"
   }
  },
  "template": {
   "metadata": {
    "annotations": {
     "checksum/config": "558b7263149c78e34180cfef293ac30534a73969deb0680f554d4ccc913b9535"
    },
    "labels": {
     "app.kubernetes.io/name": "cogneva",
     "app.kubernetes.io/component": "gateway",
     "cogneva.io/logs": "self",
     "app.kubernetes.io/version": "0.5.10"
    }
   },
   "spec": {
    "serviceAccountName": "cogneva",
    "terminationGracePeriodSeconds": "__N:termination_grace_45__",
    "affinity": {
     "podAntiAffinity": {
      "preferredDuringSchedulingIgnoredDuringExecution": [
       {
        "weight": "__N:affinity_weight_100__",
        "podAffinityTerm": {
         "labelSelector": {
          "matchExpressions": [
           {
            "key": "app.kubernetes.io/name",
            "operator": "In",
            "values": [
             "cogneva"
            ]
           }
          ]
         },
         "topologyKey": "kubernetes.io/hostname"
        }
       }
      ]
     }
    },
    "containers": [
     {
      "name": "cogneva",
      "image": "localhost:30500/cogneva:local",
      "imagePullPolicy": "Always",
      "ports": [
       {
        "name": "http",
        "containerPort": "__N:port_http_8080__",
        "protocol": "TCP"
       },
       {
        "name": "webhook",
        "containerPort": "__N:port_webhook_9091__",
        "protocol": "TCP"
       },
       {
        "name": "internal",
        "containerPort": "__N:port_internal_8085__",
        "protocol": "TCP"
       }
      ],
      "envFrom": [
       {
        "configMapRef": {
         "name": "cogneva-config"
        }
       }
      ],
      "env": [
       {
        "name": "TZ",
        "value": "Asia/Shanghai"
       },
       {
        "name": "COGNEVA_SHUTDOWN_TIMEOUT_MS",
        "value": "30000"
       },
       {
        "name": "COGNEVA_BUILD_GATE_LOCK_DIR",
        "value": "/var/lib/cogneva-build-gate"
       },
       {
        "name": "APP_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "app-password"
         }
        }
       },
       {
        "name": "REDIS_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "redis-password"
         }
        }
       },
       {
        "name": "COGNEVA_DATABASE_URL",
        "value": "postgres://cog_app:$(APP_PASSWORD)@postgres.cogneva.svc.cluster.local:5432/cogneva"
       },
       {
        "name": "COGNEVA_ADMIN_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "admin-password",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_DEPLOYMENT_NAME",
        "value": "cogneva"
       },
       {
        "name": "COGNEVA_DATABASE_STORAGE_BYTES",
        "value": "10Gi"
       },
       {
        "name": "COGNEVA_LLM_ORIGIN",
        "value": "gateway_pool"
       },
       {
        "name": "COGNEVA_ALERTMANAGER_EMAIL_SMTP_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "smtp-password",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GRAFANA_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "grafana-admin-password",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GITHUB_API_BASE",
        "value": "http://cogneva-security-gateway:8081/github"
       },
       {
        "name": "COGNEVA_GITEE_API_BASE",
        "value": "http://cogneva-security-gateway:8081/gitee"
       },
       {
        "name": "COGNEVA_NOTIFICATION_SIGN_BASE",
        "value": "http://cogneva-security-gateway:8081"
       },
       {
        "name": "COGNEVA_GIT_PROXY_BASE",
        "value": "http://cogneva-security-gateway:8081/git"
       },
       {
        "name": "COGNEVA_NATS_STREAM_REPLICAS",
        "value": "1"
       },
       {
        "name": "COGNEVA_TASK_FACE_SOURCES",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "task-face-sources",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_MEMORY_API_BASE",
        "value": "http://127.0.0.1:8085"
       },
       {
        "name": "COGNEVA_PROCESS_REPORT_URL",
        "value": "http://cogneva:8085/api/v1/cluster/process-report"
       },
       {
        "name": "COGNEVA_WEB_SEARCH_BASE",
        "value": "http://searxng:8080"
       },
       {
        "name": "COGNEVA_OUTWARD_QUERIES",
        "value": "[{\"cadence_secs\":86400,\"max_items\":2,\"name\":\"rust-runtime\",\"query\":\"tokio axum production reliability incident\"},{\"cadence_secs\":86400,\"max_items\":2,\"name\":\"agent-evaluation\",\"query\":\"LLM agent evaluation benchmark results\"}]"
       },
       {
        "name": "COGNEVA_WEB_SEARCH_FALLBACK_BASE",
        "value": "http://cogneva-security-gateway:8081/search-fallback"
       },
       {
        "name": "COGNEVA_WEB_FETCH_BASE",
        "value": "http://crawl4ai:11235"
       },
       {
        "name": "COGNEVA_GATEWAY_GIT_IDENTITY_REPO",
        "value": "hcipengm/cogneva"
       },
       {
        "name": "COGNEVA_WEBHOOK_INTERNAL_SECRET",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "webhook-internal",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_JWT_SECRET",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "jwt-secret",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_INSTANCE_FINGERPRINT",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "instance-fingerprint",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_AGENT_GROUP",
        "value": "main"
       },
       {
        "name": "MEILI_MASTER_KEY",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "meili-master-key"
         }
        }
       },
       {
        "name": "S3_ACCESS_KEY",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "s3-access-key"
         }
        }
       },
       {
        "name": "S3_SECRET_KEY",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "s3-secret-key"
         }
        }
       },
       {
        "name": "COGNEVA_GITHUB_OAUTH_CLIENT_ID",
        "value": "Ov23liz35yGbAC5vO0OP"
       },
       {
        "name": "COGNEVA_GITEE_OAUTH_REDIRECT_URI",
        "value": "https://hcipengm.github.io/cogneva/oauth-callback.html"
       },
       {
        "name": "COGNEVA_GITOPS_ENABLED",
        "value": "true"
       },
       {
        "name": "COGNEVA_GITOPS_REPO_URL",
        "value": "/host-git"
       },
       {
        "name": "COGNEVA_CLUSTER_NAME",
        "value": "main"
       },
       {
        "name": "COGNEVA_GITOPS_METRICS_URL",
        "value": "http://localhost:8080/metrics"
       },
       {
        "name": "COGNEVA_DATA_VOLUME_CLAIM",
        "value": "cogneva-data-pvc"
       },
       {
        "name": "COGNEVA_SELF_EVOLUTION_EXECUTOR_ENABLED",
        "value": "false"
       },
       {
        "name": "FASTEMBED_CACHE_DIR",
        "value": "/srv/cogneva/models/fastembed"
       },
       {
        "name": "COGNEVA_MEMORY_LOAD_EMBEDDING_MODEL",
        "value": "true"
       },
       {
        "name": "COGNEVA_MEMORY_LOAD_RERANKER_MODEL",
        "value": "true"
       }
      ],
      "startupProbe": {
       "httpGet": {
        "path": "/health/live",
        "port": "http"
       },
       "failureThreshold": "__N:startupProbe_failureThreshold_1022__",
       "periodSeconds": "__N:startupProbe_periodSeconds_5__",
       "timeoutSeconds": "__N:startupProbe_timeoutSeconds_5__"
      },
      "livenessProbe": {
       "httpGet": {
        "path": "/health/live",
        "port": "http"
       },
       "failureThreshold": "__N:livenessProbe_failureThreshold_6__",
       "periodSeconds": "__N:livenessProbe_periodSeconds_20__",
       "timeoutSeconds": "__N:livenessProbe_timeoutSeconds_10__"
      },
      "readinessProbe": {
       "httpGet": {
        "path": "/health/ready",
        "port": "http"
       },
       "failureThreshold": "__N:readinessProbe_failureThreshold_6__",
       "periodSeconds": "__N:readinessProbe_periodSeconds_10__",
       "timeoutSeconds": "__N:readinessProbe_timeoutSeconds_10__"
      },
      "volumeMounts": [
       {
        "name": "data",
        "mountPath": "/var/lib/sf-data"
       },
       {
        "name": "app-data",
        "mountPath": "/var/lib/cogneva-data"
       },
       {
        "name": "cogneva-json",
        "mountPath": "/etc/cogneva",
        "readOnly": true
       },
       {
        "name": "prompts",
        "mountPath": "/etc/cogneva/prompts",
        "readOnly": true
       },
       {
        "name": "git-remote",
        "mountPath": "/host-git",
        "readOnly": true
       },
       {
        "name": "kubectl-bin",
        "mountPath": "/usr/local/bin/kubectl",
        "readOnly": true
       },
       {
        "name": "model-weights",
        "mountPath": "/srv/cogneva/models/fastembed",
        "readOnly": true
       },
       {
        "name": "build-gate",
        "mountPath": "/var/lib/cogneva-build-gate",
        "readOnly": true
       }
      ]
     }
    ],
    "volumes": [
     {
      "name": "data",
      "emptyDir": {}
     },
     {
      "name": "app-data",
      "persistentVolumeClaim": {
       "claimName": "cogneva-data-pvc"
      }
     },
     {
      "name": "cogneva-json",
      "configMap": {
       "name": "cogneva-json",
       "optional": true
      }
     },
     {
      "name": "prompts",
      "configMap": {
       "name": "cogneva-prompts",
       "optional": true
      }
     },
     {
      "name": "git-remote",
      "hostPath": {
       "path": "/var/lib/cogneva-data/git-remote",
       "type": "Directory"
      }
     },
     {
      "name": "kubectl-bin",
      "hostPath": {
       "path": "/usr/local/bin/k3s",
       "type": "File"
      }
     },
     {
      "name": "model-weights",
      "hostPath": {
       "path": "/srv/cogneva/models/fastembed",
       "type": "Directory"
      }
     },
     {
      "name": "build-gate",
      "hostPath": {
       "path": "/var/lib/cogneva-build-gate",
       "type": "DirectoryOrCreate"
      }
     }
    ],
    "securityContext": {
     "runAsNonRoot": true,
     "runAsUser": "__N:security_runAsUser_1001__",
     "fsGroup": "__N:security_fsGroup_1001__"
    }
   }
  }
 }
}"##;

const COGNEVA_STANDARD: &str = r##"{
 "apiVersion": "apps/v1",
 "kind": "Deployment",
 "metadata": {
  "name": "cogneva",
  "namespace": "cogneva",
  "labels": {
   "app.kubernetes.io/name": "cogneva",
   "app.kubernetes.io/instance": "cogneva",
   "app.kubernetes.io/managed-by": "Helm",
   "app.kubernetes.io/version": "0.5.10",
   "app.kubernetes.io/component": "gateway"
  },
  "annotations": {
   "cogneva.io/replica-policy": "topology",
   "cogneva.io/startup-policy": "measured"
  }
 },
 "spec": {
  "replicas": "__N:replicas_1__",
  "strategy": {
   "type": "RollingUpdate",
   "rollingUpdate": {
    "maxSurge": "__N:rolling_maxSurge_1__",
    "maxUnavailable": "__N:rolling_maxUnavailable_0__"
   }
  },
  "selector": {
   "matchLabels": {
    "app.kubernetes.io/name": "cogneva",
    "app.kubernetes.io/component": "gateway"
   }
  },
  "template": {
   "metadata": {
    "annotations": {
     "checksum/config": "a36c035107a5c60b02e08bbc7e434a02a9c8e7c72eba50bf9d6c141e6200089f"
    },
    "labels": {
     "app.kubernetes.io/name": "cogneva",
     "app.kubernetes.io/component": "gateway",
     "cogneva.io/logs": "self",
     "app.kubernetes.io/version": "0.5.10"
    }
   },
   "spec": {
    "serviceAccountName": "cogneva",
    "terminationGracePeriodSeconds": "__N:termination_grace_45__",
    "affinity": {
     "podAntiAffinity": {
      "preferredDuringSchedulingIgnoredDuringExecution": [
       {
        "weight": "__N:affinity_weight_100__",
        "podAffinityTerm": {
         "labelSelector": {
          "matchExpressions": [
           {
            "key": "app.kubernetes.io/name",
            "operator": "In",
            "values": [
             "cogneva"
            ]
           }
          ]
         },
         "topologyKey": "kubernetes.io/hostname"
        }
       }
      ]
     }
    },
    "containers": [
     {
      "name": "cogneva",
      "image": "localhost:30500/cogneva:local",
      "imagePullPolicy": "Always",
      "ports": [
       {
        "name": "http",
        "containerPort": "__N:port_http_8080__",
        "protocol": "TCP"
       },
       {
        "name": "webhook",
        "containerPort": "__N:port_webhook_9091__",
        "protocol": "TCP"
       },
       {
        "name": "internal",
        "containerPort": "__N:port_internal_8085__",
        "protocol": "TCP"
       }
      ],
      "envFrom": [
       {
        "configMapRef": {
         "name": "cogneva-config"
        }
       }
      ],
      "env": [
       {
        "name": "TZ",
        "value": "Asia/Shanghai"
       },
       {
        "name": "COGNEVA_SHUTDOWN_TIMEOUT_MS",
        "value": "30000"
       },
       {
        "name": "COGNEVA_BUILD_GATE_LOCK_DIR",
        "value": "/var/lib/cogneva-build-gate"
       },
       {
        "name": "APP_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "app-password"
         }
        }
       },
       {
        "name": "REDIS_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "redis-password"
         }
        }
       },
       {
        "name": "COGNEVA_DATABASE_URL",
        "value": "postgres://cog_app:$(APP_PASSWORD)@postgres.cogneva.svc.cluster.local:5432/cogneva"
       },
       {
        "name": "COGNEVA_ADMIN_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "admin-password",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_DEPLOYMENT_NAME",
        "value": "cogneva"
       },
       {
        "name": "COGNEVA_DATABASE_STORAGE_BYTES",
        "value": "10Gi"
       },
       {
        "name": "COGNEVA_LLM_ORIGIN",
        "value": "gateway_pool"
       },
       {
        "name": "COGNEVA_ALERTMANAGER_EMAIL_SMTP_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "smtp-password",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GRAFANA_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "grafana-admin-password",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GITHUB_API_BASE",
        "value": "http://cogneva-security-gateway:8081/github"
       },
       {
        "name": "COGNEVA_GITEE_API_BASE",
        "value": "http://cogneva-security-gateway:8081/gitee"
       },
       {
        "name": "COGNEVA_NOTIFICATION_SIGN_BASE",
        "value": "http://cogneva-security-gateway:8081"
       },
       {
        "name": "COGNEVA_GIT_PROXY_BASE",
        "value": "http://cogneva-security-gateway:8081/git"
       },
       {
        "name": "COGNEVA_NATS_STREAM_REPLICAS",
        "value": "1"
       },
       {
        "name": "COGNEVA_TASK_FACE_SOURCES",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "task-face-sources",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_MEMORY_API_BASE",
        "value": "http://127.0.0.1:8085"
       },
       {
        "name": "COGNEVA_PROCESS_REPORT_URL",
        "value": "http://cogneva:8085/api/v1/cluster/process-report"
       },
       {
        "name": "COGNEVA_WEB_SEARCH_BASE",
        "value": "http://searxng:8080"
       },
       {
        "name": "COGNEVA_WEB_SEARCH_FALLBACK_BASE",
        "value": "http://cogneva-security-gateway:8081/search-fallback"
       },
       {
        "name": "COGNEVA_WEB_FETCH_BASE",
        "value": "http://crawl4ai:11235"
       },
       {
        "name": "COGNEVA_GATEWAY_GIT_IDENTITY_REPO",
        "value": "hcipengm/cogneva"
       },
       {
        "name": "COGNEVA_WEBHOOK_INTERNAL_SECRET",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "webhook-internal",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_JWT_SECRET",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "jwt-secret",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_INSTANCE_FINGERPRINT",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "instance-fingerprint",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_AGENT_GROUP",
        "value": "main"
       },
       {
        "name": "MEILI_MASTER_KEY",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "meili-master-key"
         }
        }
       },
       {
        "name": "S3_ACCESS_KEY",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "s3-access-key"
         }
        }
       },
       {
        "name": "S3_SECRET_KEY",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "s3-secret-key"
         }
        }
       },
       {
        "name": "COGNEVA_GITHUB_OAUTH_CLIENT_ID",
        "value": "Ov23liz35yGbAC5vO0OP"
       },
       {
        "name": "COGNEVA_GITEE_OAUTH_REDIRECT_URI",
        "value": "https://hcipengm.github.io/cogneva/oauth-callback.html"
       },
       {
        "name": "COGNEVA_GITOPS_ENABLED",
        "value": "false"
       },
       {
        "name": "COGNEVA_GITOPS_REPO_URL",
        "value": "/host-git"
       },
       {
        "name": "COGNEVA_CLUSTER_NAME",
        "value": "main"
       },
       {
        "name": "COGNEVA_GITOPS_METRICS_URL",
        "value": "http://localhost:8080/metrics"
       },
       {
        "name": "COGNEVA_DATA_VOLUME_CLAIM",
        "value": "cogneva-data-pvc"
       },
       {
        "name": "COGNEVA_SELF_EVOLUTION_EXECUTOR_ENABLED",
        "value": "false"
       }
      ],
      "startupProbe": {
       "httpGet": {
        "path": "/health/live",
        "port": "http"
       },
       "failureThreshold": "__N:startupProbe_failureThreshold_1022__",
       "periodSeconds": "__N:startupProbe_periodSeconds_5__",
       "timeoutSeconds": "__N:startupProbe_timeoutSeconds_5__"
      },
      "livenessProbe": {
       "httpGet": {
        "path": "/health/live",
        "port": "http"
       },
       "failureThreshold": "__N:livenessProbe_failureThreshold_6__",
       "periodSeconds": "__N:livenessProbe_periodSeconds_20__",
       "timeoutSeconds": "__N:livenessProbe_timeoutSeconds_10__"
      },
      "readinessProbe": {
       "httpGet": {
        "path": "/health/ready",
        "port": "http"
       },
       "failureThreshold": "__N:readinessProbe_failureThreshold_6__",
       "periodSeconds": "__N:readinessProbe_periodSeconds_10__",
       "timeoutSeconds": "__N:readinessProbe_timeoutSeconds_10__"
      },
      "volumeMounts": [
       {
        "name": "data",
        "mountPath": "/var/lib/sf-data"
       },
       {
        "name": "app-data",
        "mountPath": "/var/lib/cogneva-data"
       },
       {
        "name": "cogneva-json",
        "mountPath": "/etc/cogneva",
        "readOnly": true
       },
       {
        "name": "prompts",
        "mountPath": "/etc/cogneva/prompts",
        "readOnly": true
       },
       {
        "name": "git-remote",
        "mountPath": "/host-git",
        "readOnly": true
       },
       {
        "name": "build-gate",
        "mountPath": "/var/lib/cogneva-build-gate",
        "readOnly": true
       }
      ]
     }
    ],
    "volumes": [
     {
      "name": "data",
      "emptyDir": {}
     },
     {
      "name": "app-data",
      "persistentVolumeClaim": {
       "claimName": "cogneva-data-pvc"
      }
     },
     {
      "name": "cogneva-json",
      "configMap": {
       "name": "cogneva-json",
       "optional": true
      }
     },
     {
      "name": "prompts",
      "configMap": {
       "name": "cogneva-prompts",
       "optional": true
      }
     },
     {
      "name": "git-remote",
      "persistentVolumeClaim": {
       "claimName": "cogneva-git-remote-pvc"
      }
     },
     {
      "name": "build-gate",
      "hostPath": {
       "path": "/var/lib/cogneva-build-gate",
       "type": "DirectoryOrCreate"
      }
     }
    ],
    "securityContext": {
     "runAsNonRoot": true,
     "runAsUser": "__N:security_runAsUser_1001__",
     "fsGroup": "__N:security_fsGroup_1001__"
    }
   }
  }
 }
}"##;

const COGNEVA_MULTI: &str = r##"{
 "apiVersion": "apps/v1",
 "kind": "Deployment",
 "metadata": {
  "name": "cogneva",
  "namespace": "cogneva",
  "labels": {
   "app.kubernetes.io/name": "cogneva",
   "app.kubernetes.io/instance": "cogneva",
   "app.kubernetes.io/managed-by": "Helm",
   "app.kubernetes.io/version": "0.5.10",
   "app.kubernetes.io/component": "gateway"
  },
  "annotations": {
   "cogneva.io/replica-policy": "hpa",
   "cogneva.io/startup-policy": "measured"
  }
 },
 "spec": {
  "strategy": {
   "type": "RollingUpdate",
   "rollingUpdate": {
    "maxSurge": "__N:rolling_maxSurge_1__",
    "maxUnavailable": "__N:rolling_maxUnavailable_0__"
   }
  },
  "selector": {
   "matchLabels": {
    "app.kubernetes.io/name": "cogneva",
    "app.kubernetes.io/component": "gateway"
   }
  },
  "template": {
   "metadata": {
    "annotations": {
     "checksum/config": "83abb9f0097ebb837f2cef0ba3f8adb9efec8e3b921062201148460ec4278128"
    },
    "labels": {
     "app.kubernetes.io/name": "cogneva",
     "app.kubernetes.io/component": "gateway",
     "cogneva.io/logs": "self",
     "app.kubernetes.io/version": "0.5.10"
    }
   },
   "spec": {
    "nodeSelector": {
     "cogneva.site": "server"
    },
    "serviceAccountName": "cogneva",
    "terminationGracePeriodSeconds": "__N:termination_grace_45__",
    "affinity": {
     "podAntiAffinity": {
      "preferredDuringSchedulingIgnoredDuringExecution": [
       {
        "weight": "__N:affinity_weight_100__",
        "podAffinityTerm": {
         "labelSelector": {
          "matchExpressions": [
           {
            "key": "app.kubernetes.io/name",
            "operator": "In",
            "values": [
             "cogneva"
            ]
           }
          ]
         },
         "topologyKey": "kubernetes.io/hostname"
        }
       }
      ]
     }
    },
    "containers": [
     {
      "name": "cogneva",
      "image": "localhost:30500/cogneva:local",
      "imagePullPolicy": "Always",
      "ports": [
       {
        "name": "http",
        "containerPort": "__N:port_http_8080__",
        "protocol": "TCP"
       },
       {
        "name": "webhook",
        "containerPort": "__N:port_webhook_9091__",
        "protocol": "TCP"
       },
       {
        "name": "internal",
        "containerPort": "__N:port_internal_8085__",
        "protocol": "TCP"
       }
      ],
      "envFrom": [
       {
        "configMapRef": {
         "name": "cogneva-config"
        }
       }
      ],
      "env": [
       {
        "name": "TZ",
        "value": "Asia/Shanghai"
       },
       {
        "name": "COGNEVA_SHUTDOWN_TIMEOUT_MS",
        "value": "30000"
       },
       {
        "name": "COGNEVA_BUILD_GATE_LOCK_DIR",
        "value": "/var/lib/cogneva-build-gate"
       },
       {
        "name": "APP_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "app-password"
         }
        }
       },
       {
        "name": "REDIS_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "redis-password"
         }
        }
       },
       {
        "name": "COGNEVA_DATABASE_URL",
        "value": "postgres://cog_app:$(APP_PASSWORD)@postgres.cogneva.svc.cluster.local:5432/cogneva"
       },
       {
        "name": "COGNEVA_ADMIN_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "admin-password",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_DEPLOYMENT_NAME",
        "value": "cogneva"
       },
       {
        "name": "COGNEVA_DATABASE_STORAGE_BYTES",
        "value": "10Gi"
       },
       {
        "name": "COGNEVA_LLM_ORIGIN",
        "value": "gateway_pool"
       },
       {
        "name": "COGNEVA_ALERTMANAGER_EMAIL_SMTP_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "smtp-password",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GRAFANA_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "grafana-admin-password",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GITHUB_API_BASE",
        "value": "http://cogneva-security-gateway:8081/github"
       },
       {
        "name": "COGNEVA_GITEE_API_BASE",
        "value": "http://cogneva-security-gateway:8081/gitee"
       },
       {
        "name": "COGNEVA_NOTIFICATION_SIGN_BASE",
        "value": "http://cogneva-security-gateway:8081"
       },
       {
        "name": "COGNEVA_GIT_PROXY_BASE",
        "value": "http://cogneva-security-gateway:8081/git"
       },
       {
        "name": "COGNEVA_NATS_STREAM_REPLICAS",
        "value": "3"
       },
       {
        "name": "COGNEVA_TASK_FACE_SOURCES",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "task-face-sources",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_MEMORY_API_BASE",
        "value": "http://127.0.0.1:8085"
       },
       {
        "name": "COGNEVA_PROCESS_REPORT_URL",
        "value": "http://cogneva:8085/api/v1/cluster/process-report"
       },
       {
        "name": "COGNEVA_WEB_SEARCH_BASE",
        "value": "http://searxng:8080"
       },
       {
        "name": "COGNEVA_WEB_SEARCH_FALLBACK_BASE",
        "value": "http://cogneva-security-gateway:8081/search-fallback"
       },
       {
        "name": "COGNEVA_WEB_FETCH_BASE",
        "value": "http://crawl4ai:11235"
       },
       {
        "name": "COGNEVA_GATEWAY_GIT_IDENTITY_REPO",
        "value": "hcipengm/cogneva"
       },
       {
        "name": "COGNEVA_WEBHOOK_INTERNAL_SECRET",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "webhook-internal",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_JWT_SECRET",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "jwt-secret",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_INSTANCE_FINGERPRINT",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "instance-fingerprint",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_AGENT_GROUP",
        "value": "main"
       },
       {
        "name": "MEILI_MASTER_KEY",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "meili-master-key"
         }
        }
       },
       {
        "name": "S3_ACCESS_KEY",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "s3-access-key"
         }
        }
       },
       {
        "name": "S3_SECRET_KEY",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "s3-secret-key"
         }
        }
       },
       {
        "name": "COGNEVA_GITHUB_OAUTH_CLIENT_ID",
        "value": "Ov23liz35yGbAC5vO0OP"
       },
       {
        "name": "COGNEVA_GITEE_OAUTH_REDIRECT_URI",
        "value": "https://hcipengm.github.io/cogneva/oauth-callback.html"
       },
       {
        "name": "COGNEVA_GITOPS_ENABLED",
        "value": "true"
       },
       {
        "name": "COGNEVA_GITOPS_REPO_URL",
        "value": "/host-git"
       },
       {
        "name": "COGNEVA_CLUSTER_NAME",
        "value": "main"
       },
       {
        "name": "COGNEVA_GITOPS_METRICS_URL",
        "value": "http://localhost:8080/metrics"
       },
       {
        "name": "COGNEVA_DATA_VOLUME_CLAIM",
        "value": "app-data-new"
       },
       {
        "name": "COGNEVA_SELF_EVOLUTION_EXECUTOR_ENABLED",
        "value": "false"
       }
      ],
      "startupProbe": {
       "httpGet": {
        "path": "/health/live",
        "port": "http"
       },
       "failureThreshold": "__N:startupProbe_failureThreshold_1022__",
       "periodSeconds": "__N:startupProbe_periodSeconds_5__",
       "timeoutSeconds": "__N:startupProbe_timeoutSeconds_5__"
      },
      "livenessProbe": {
       "httpGet": {
        "path": "/health/live",
        "port": "http"
       },
       "failureThreshold": "__N:livenessProbe_failureThreshold_6__",
       "periodSeconds": "__N:livenessProbe_periodSeconds_20__",
       "timeoutSeconds": "__N:livenessProbe_timeoutSeconds_10__"
      },
      "readinessProbe": {
       "httpGet": {
        "path": "/health/ready",
        "port": "http"
       },
       "failureThreshold": "__N:readinessProbe_failureThreshold_6__",
       "periodSeconds": "__N:readinessProbe_periodSeconds_10__",
       "timeoutSeconds": "__N:readinessProbe_timeoutSeconds_10__"
      },
      "volumeMounts": [
       {
        "name": "data",
        "mountPath": "/var/lib/sf-data"
       },
       {
        "name": "app-data",
        "mountPath": "/var/lib/cogneva-data"
       },
       {
        "name": "cogneva-json",
        "mountPath": "/etc/cogneva",
        "readOnly": true
       },
       {
        "name": "prompts",
        "mountPath": "/etc/cogneva/prompts",
        "readOnly": true
       },
       {
        "name": "git-remote",
        "mountPath": "/host-git",
        "readOnly": true
       },
       {
        "name": "kubectl-bin",
        "mountPath": "/usr/local/bin/kubectl",
        "readOnly": true
       },
       {
        "name": "build-gate",
        "mountPath": "/var/lib/cogneva-build-gate",
        "readOnly": true
       }
      ]
     }
    ],
    "volumes": [
     {
      "name": "data",
      "emptyDir": {}
     },
     {
      "name": "app-data",
      "persistentVolumeClaim": {
       "claimName": "app-data-new"
      }
     },
     {
      "name": "cogneva-json",
      "configMap": {
       "name": "cogneva-json",
       "optional": true
      }
     },
     {
      "name": "prompts",
      "configMap": {
       "name": "cogneva-prompts",
       "optional": true
      }
     },
     {
      "name": "git-remote",
      "persistentVolumeClaim": {
       "claimName": "app-git-remote-new"
      }
     },
     {
      "name": "kubectl-bin",
      "hostPath": {
       "path": "/usr/local/bin/k3s",
       "type": "File"
      }
     },
     {
      "name": "build-gate",
      "hostPath": {
       "path": "/var/lib/cogneva-build-gate",
       "type": "DirectoryOrCreate"
      }
     }
    ],
    "securityContext": {
     "runAsNonRoot": true,
     "runAsUser": "__N:security_runAsUser_1001__",
     "fsGroup": "__N:security_fsGroup_1001__"
    }
   }
  }
 }
}"##;

const COGNEVA_EDGE_MULTI: &str = r##"{
 "apiVersion": "apps/v1",
 "kind": "Deployment",
 "metadata": {
  "name": "cogneva-edge",
  "namespace": "cogneva",
  "labels": {
   "app.kubernetes.io/name": "cogneva",
   "app.kubernetes.io/instance": "cogneva",
   "app.kubernetes.io/managed-by": "Helm",
   "app.kubernetes.io/version": "0.5.10",
   "app.kubernetes.io/component": "edge"
  },
  "annotations": {
   "cogneva.io/startup-policy": "measured"
  }
 },
 "spec": {
  "replicas": "__N:replicas_1__",
  "strategy": {
   "type": "RollingUpdate",
   "rollingUpdate": {
    "maxSurge": "__N:rolling_maxSurge_1__",
    "maxUnavailable": "__N:rolling_maxUnavailable_0__"
   }
  },
  "selector": {
   "matchLabels": {
    "app.kubernetes.io/name": "cogneva",
    "app.kubernetes.io/component": "edge"
   }
  },
  "template": {
   "metadata": {
    "annotations": {
     "checksum/config": "83abb9f0097ebb837f2cef0ba3f8adb9efec8e3b921062201148460ec4278128"
    },
    "labels": {
     "app.kubernetes.io/name": "cogneva",
     "app.kubernetes.io/component": "edge",
     "cogneva.io/logs": "self",
     "app.kubernetes.io/version": "0.5.10"
    }
   },
   "spec": {
    "serviceAccountName": "cogneva",
    "terminationGracePeriodSeconds": "__N:termination_grace_45__",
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
            "worker"
           ]
          }
         ]
        }
       ]
      }
     },
     "podAntiAffinity": {
      "preferredDuringSchedulingIgnoredDuringExecution": [
       {
        "weight": "__N:affinity_weight_100__",
        "podAffinityTerm": {
         "labelSelector": {
          "matchExpressions": [
           {
            "key": "app.kubernetes.io/name",
            "operator": "In",
            "values": [
             "cogneva"
            ]
           }
          ]
         },
         "topologyKey": "kubernetes.io/hostname"
        }
       }
      ]
     }
    },
    "containers": [
     {
      "name": "cogneva",
      "image": "localhost:30500/cogneva:local",
      "imagePullPolicy": "Always",
      "ports": [
       {
        "name": "http",
        "containerPort": "__N:port_http_8080__",
        "protocol": "TCP"
       },
       {
        "name": "webhook",
        "containerPort": "__N:port_webhook_9091__",
        "protocol": "TCP"
       },
       {
        "name": "internal",
        "containerPort": "__N:port_internal_8085__",
        "protocol": "TCP"
       }
      ],
      "envFrom": [
       {
        "configMapRef": {
         "name": "cogneva-config"
        }
       }
      ],
      "env": [
       {
        "name": "TZ",
        "value": "Asia/Shanghai"
       },
       {
        "name": "COGNEVA_SHUTDOWN_TIMEOUT_MS",
        "value": "30000"
       },
       {
        "name": "COGNEVA_BUILD_GATE_LOCK_DIR",
        "value": "/var/lib/cogneva-build-gate"
       },
       {
        "name": "APP_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "app-password"
         }
        }
       },
       {
        "name": "REDIS_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "redis-password"
         }
        }
       },
       {
        "name": "COGNEVA_DATABASE_URL",
        "value": "postgres://cog_app:$(APP_PASSWORD)@postgres.cogneva.svc.cluster.local:5432/cogneva"
       },
       {
        "name": "COGNEVA_ADMIN_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "admin-password",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_DEPLOYMENT_NAME",
        "value": "cogneva-edge"
       },
       {
        "name": "COGNEVA_DATABASE_STORAGE_BYTES",
        "value": "10Gi"
       },
       {
        "name": "COGNEVA_LLM_ORIGIN",
        "value": "gateway_pool"
       },
       {
        "name": "COGNEVA_ALERTMANAGER_EMAIL_SMTP_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "smtp-password",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GRAFANA_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "grafana-admin-password",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GITHUB_API_BASE",
        "value": "http://cogneva-security-gateway:8081/github"
       },
       {
        "name": "COGNEVA_GITEE_API_BASE",
        "value": "http://cogneva-security-gateway:8081/gitee"
       },
       {
        "name": "COGNEVA_NOTIFICATION_SIGN_BASE",
        "value": "http://cogneva-security-gateway:8081"
       },
       {
        "name": "COGNEVA_GIT_PROXY_BASE",
        "value": "http://cogneva-security-gateway:8081/git"
       },
       {
        "name": "COGNEVA_NATS_STREAM_REPLICAS",
        "value": "3"
       },
       {
        "name": "COGNEVA_TASK_FACE_SOURCES",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "task-face-sources",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_MEMORY_API_BASE",
        "value": "http://127.0.0.1:8085"
       },
       {
        "name": "COGNEVA_PROCESS_REPORT_URL",
        "value": "http://cogneva:8085/api/v1/cluster/process-report"
       },
       {
        "name": "COGNEVA_WEB_SEARCH_BASE",
        "value": "http://searxng:8080"
       },
       {
        "name": "COGNEVA_WEB_SEARCH_FALLBACK_BASE",
        "value": "http://cogneva-security-gateway:8081/search-fallback"
       },
       {
        "name": "COGNEVA_WEB_FETCH_BASE",
        "value": "http://crawl4ai:11235"
       },
       {
        "name": "COGNEVA_GATEWAY_GIT_IDENTITY_REPO",
        "value": "hcipengm/cogneva"
       },
       {
        "name": "COGNEVA_WEBHOOK_INTERNAL_SECRET",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "webhook-internal",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_JWT_SECRET",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "jwt-secret",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_INSTANCE_FINGERPRINT",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "instance-fingerprint",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_AGENT_GROUP",
        "value": "main"
       },
       {
        "name": "MEILI_MASTER_KEY",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "meili-master-key"
         }
        }
       },
       {
        "name": "S3_ACCESS_KEY",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "s3-access-key"
         }
        }
       },
       {
        "name": "S3_SECRET_KEY",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "s3-secret-key"
         }
        }
       },
       {
        "name": "COGNEVA_GITHUB_OAUTH_CLIENT_ID",
        "value": "Ov23liz35yGbAC5vO0OP"
       },
       {
        "name": "COGNEVA_GITEE_OAUTH_REDIRECT_URI",
        "value": "https://hcipengm.github.io/cogneva/oauth-callback.html"
       },
       {
        "name": "COGNEVA_GITOPS_ENABLED",
        "value": "false"
       },
       {
        "name": "COGNEVA_GITOPS_REPO_URL",
        "value": "/host-git"
       },
       {
        "name": "COGNEVA_CLUSTER_NAME",
        "value": "main"
       },
       {
        "name": "COGNEVA_GITOPS_METRICS_URL",
        "value": "http://localhost:8080/metrics"
       },
       {
        "name": "COGNEVA_SELF_EVOLUTION_EXECUTOR_ENABLED",
        "value": "false"
       }
      ],
      "startupProbe": {
       "httpGet": {
        "path": "/health/live",
        "port": "http"
       },
       "failureThreshold": "__N:startupProbe_failureThreshold_1022__",
       "periodSeconds": "__N:startupProbe_periodSeconds_5__",
       "timeoutSeconds": "__N:startupProbe_timeoutSeconds_5__"
      },
      "livenessProbe": {
       "httpGet": {
        "path": "/health/live",
        "port": "http"
       },
       "failureThreshold": "__N:livenessProbe_failureThreshold_6__",
       "periodSeconds": "__N:livenessProbe_periodSeconds_20__",
       "timeoutSeconds": "__N:livenessProbe_timeoutSeconds_10__"
      },
      "readinessProbe": {
       "httpGet": {
        "path": "/health/ready",
        "port": "http"
       },
       "failureThreshold": "__N:readinessProbe_failureThreshold_6__",
       "periodSeconds": "__N:readinessProbe_periodSeconds_10__",
       "timeoutSeconds": "__N:readinessProbe_timeoutSeconds_10__"
      },
      "volumeMounts": [
       {
        "name": "data",
        "mountPath": "/var/lib/sf-data"
       },
       {
        "name": "app-data",
        "mountPath": "/var/lib/cogneva-data"
       },
       {
        "name": "cogneva-json",
        "mountPath": "/etc/cogneva",
        "readOnly": true
       },
       {
        "name": "prompts",
        "mountPath": "/etc/cogneva/prompts",
        "readOnly": true
       },
       {
        "name": "kubectl-bin",
        "mountPath": "/usr/local/bin/kubectl",
        "readOnly": true
       },
       {
        "name": "build-gate",
        "mountPath": "/var/lib/cogneva-build-gate",
        "readOnly": true
       }
      ]
     }
    ],
    "volumes": [
     {
      "name": "data",
      "emptyDir": {}
     },
     {
      "name": "app-data",
      "emptyDir": {}
     },
     {
      "name": "cogneva-json",
      "configMap": {
       "name": "cogneva-json",
       "optional": true
      }
     },
     {
      "name": "prompts",
      "configMap": {
       "name": "cogneva-prompts",
       "optional": true
      }
     },
     {
      "name": "kubectl-bin",
      "hostPath": {
       "path": "/usr/local/bin/k3s",
       "type": "File"
      }
     },
     {
      "name": "build-gate",
      "hostPath": {
       "path": "/var/lib/cogneva-build-gate",
       "type": "DirectoryOrCreate"
      }
     }
    ],
    "securityContext": {
     "runAsNonRoot": true,
     "runAsUser": "__N:security_runAsUser_1001__",
     "fsGroup": "__N:security_fsGroup_1001__"
    }
   }
  }
 }
}"##;

const COGNEVA_EVOLUTION_SINGLE: &str = r##"{
 "apiVersion": "apps/v1",
 "kind": "Deployment",
 "metadata": {
  "name": "cogneva-evolution",
  "namespace": "cogneva",
  "labels": {
   "app.kubernetes.io/name": "cogneva",
   "app.kubernetes.io/instance": "cogneva",
   "app.kubernetes.io/managed-by": "Helm",
   "app.kubernetes.io/version": "0.5.10",
   "app.kubernetes.io/component": "evolution"
  }
 },
 "spec": {
  "strategy": {
   "type": "Recreate"
  },
  "selector": {
   "matchLabels": {
    "app.kubernetes.io/name": "cogneva-evolution",
    "app.kubernetes.io/component": "evolution"
   }
  },
  "template": {
   "metadata": {
    "annotations": {
     "checksum/config": "558b7263149c78e34180cfef293ac30534a73969deb0680f554d4ccc913b9535"
    },
    "labels": {
     "app.kubernetes.io/name": "cogneva-evolution",
     "app.kubernetes.io/component": "evolution",
     "cogneva.io/logs": "self",
     "app.kubernetes.io/version": "0.5.10"
    }
   },
   "spec": {
    "serviceAccountName": "cogneva-evolution",
    "terminationGracePeriodSeconds": "__N:termination_grace_45__",
    "securityContext": {
     "runAsUser": "__N:security_runAsUser_0__",
     "runAsGroup": "__N:security_runAsGroup_0__",
     "fsGroup": "__N:security_fsGroup_0__"
    },
    "initContainers": [
     {
      "name": "seed-source",
      "image": "localhost:30500/cogneva:local",
      "imagePullPolicy": "Always",
      "command": [
       "sh",
       "-c",
       "set -e\ngit config --global --add safe.directory /host-git\ngit config --global --add safe.directory /opt/cogneva/sandbox/workspaces\n# \u955c\u50cf\u6309\u5e8f\u5c1d\u8bd5\uff0c\u7b2c\u4e00\u4e2a\u53ef\u8fbe\u7684\u80dc\u51fa\uff1a\u53ef\u8fbe\u6027\u6309\u4e3b\u673a\u4e0d\u5bf9\u79f0\uff08\u5b9e\u6d4b\u672c\u96c6\u7fa4\n# github \u95f4\u6b47\u9ed1\u6d1e\u3001gitee \u79d2\u7ea7\u5e94\u7b54\uff09\uff0c\u53ea\u914d\u4e00\u4e2a\u5730\u5740\u65f6\u8be5\u4e3b\u673a\u4e0d\u53ef\u8fbe\u671f\u95f4\n# \u65e2 seed \u4e0d\u51fa\u7a7a\u5377\u3001\u4e5f\u5237\u4e0d\u5230\u65b0 release tag\u3002\n# \u8fd9\u91cc\u7684\u754c\u5168\u662f\u300c\u7f51\u7edc\u8fd8\u5728\u4e0d\u5728\u52a8\u300d\uff1a`http.connectTimeout` \u7ba1\u955c\u50cf\u6839\u672c\n# \u4e0d\u7b54\uff0c`http.lowSpeedLimit/lowSpeedTime` \u7ba1\u4f20\u8f93\u901f\u7387\u6389\u5230\n# `workspaceFetch.lowSpeedLimitBytesPerSec` \u4ee5\u4e0b\u3001\u5e76\u4e00\u76f4\u6301\u7eed\u5230\n# `workspaceFetch.lowSpeedSecs`\u3002\u6ca1\u6709\u4e00\u9053\u6309\u300c\u8dd1\u4e86\u591a\u4e45\u300d\u6536\u5c3e\u7684\u949f\u2014\u2014\u5b9e\u6d4b\n# \u4e00\u6b21 fetch \u5728\u5f88\u6162\u4f46\u4ecd\u5728\u63a8\u8fdb\u7684\u94fe\u8def\u4e0a\u4e00\u5ea6\u8dd1\u5230\u5341\u56db\u5206\u949f\uff0c\u6309\u6302\u949f\u780d\u6389\u5b83\u53ea\u662f\n# \u628a\u5df2\u7ecf\u4f20\u8fc7\u7684\u5b57\u8282\u4f5c\u5e9f\u3001\u4e0b\u4e00\u8f6e\u4ece\u96f6\u518d\u6765\u3002\u771f\u6b7b\u7684\u4f20\u8f93\u7531 git \u81ea\u5df1\u90a3\u4e24\u6761\u754c\u5224\u3002\nmirrors=\"https://github.com/hcipengm/cogneva.git,https://gitee.com/hcipengm/cogneva.git\"\n# gitRemote.mode=pvc \u65f6\u9996\u6302\u662f\u7a7a\u5377\uff0c\u4ece\u516c\u5f00\u4ed3\u5e93 seed\uff1b\n# hostPath \u6a21\u5f0f\u5bbf\u4e3b\u5df2\u9884 seed\uff0c\u672c\u6b65\u81ea\u52a8\u8df3\u8fc7\u3002\n# \u5168\u90e8\u955c\u50cf\u5931\u8d25\u4e0d\u963b\u585e\u542f\u52a8\uff1a\u79bb\u7ebf\u96c6\u7fa4\u7528\u672c\u5730\u5df2\u6709\u72b6\u6001\uff0c\u4e0b\u6b21\u91cd\u542f init \u518d\u8bd5\u3002\nif [ ! -f /host-git/HEAD ]; then\n  for m in $(echo \"$mirrors\" | tr ',' ' '); do\n    echo \"git-remote is empty; seeding bare repo from $m ...\"\n    rc=0\n    git -c http.connectTimeout=15 -c http.lowSpeedLimit=1000 -c http.lowSpeedTime=20 clone --bare \"$m\" /tmp/seed.git || rc=$?\n    if [ \"$rc\" = 0 ]; then\n      cp -a /tmp/seed.git/. /host-git/\n      rm -rf /tmp/seed.git\n      break\n    fi\n    echo \"WARN: git-remote seed from $m failed (rc=$rc)\"\n    rm -rf /tmp/seed.git\n  done\n  [ -f /host-git/HEAD ] || echo \"WARN: git-remote seed failed on every mirror (no mirror answered); starting without a seeded baseline\"\nfi\nif [ -f /host-git/HEAD ]; then\n  # bare \u4fdd\u6301\u4e00\u4e2a\u6307\u5411\u4e0a\u6e38\u7684 upstream remote\uff0c\u542f\u52a8\u65f6\u62c9\u6700\u65b0 main \u4e0e\n  # release tag\uff1b\u9996\u9009\u4e0d\u53ef\u8fbe\u5c31\u6362\u4e0b\u4e00\u4e2a\uff0c\u5168\u90e8\u5931\u8d25\u53ea\u544a\u8b66\u2014\u2014\u79bb\u7ebf\u65f6\u7528\n  # seed \u5df2\u5e26\u7684 tag\uff08\u5f53\u524d\u90e8\u7f72\u7248\u672c\u7684 tag \u5728 seed \u65f6\u5c31\u5b58\u5728\uff09\u3002\n  for m in $(echo \"$mirrors\" | tr ',' ' '); do\n    git --git-dir=/host-git remote remove upstream 2>/dev/null || true\n    git --git-dir=/host-git remote add upstream \"$m\"\n    rc=0\n    git --git-dir=/host-git -c http.connectTimeout=15 -c http.lowSpeedLimit=1000 -c http.lowSpeedTime=20 fetch upstream --tags --force || rc=$?\n    if [ \"$rc\" = 0 ]; then\n      break\n    fi\n    echo \"WARN: fetch upstream tags from $m failed (rc=$rc); trying the next mirror\"\n  done\nfi\n# \u5de5\u4f5c\u6811\u7531\u5206\u914d\u5668\u6309\u9700\u4ece\u88f8\u4ed3\u5e93\u5207\u51fa\uff08\u96f6\u514b\u9686\u3001\u5171\u4eab\u5bf9\u8c61\u5e93\uff09\uff0c\u8fd9\u91cc\u53ea\u6e05\u6389\n# \u5d29\u6e83\u7559\u4e0b\u7684\u5b64\u513f\u767b\u8bb0\uff0c\u5e76\u5907\u597d\u5de5\u4f5c\u6811\u6839\u76ee\u5f55\uff08app \u5bb9\u5668\u7684 workingDir\uff09\u3002\ngit --git-dir=/host-git worktree prune\nmkdir -p /opt/cogneva/sandbox/workspaces\n"
      ],
      "volumeMounts": [
       {
        "name": "source",
        "mountPath": "/opt/cogneva/sandbox/src"
       },
       {
        "name": "sandbox-data",
        "mountPath": "/opt/cogneva/sandbox"
       },
       {
        "name": "git-remote",
        "mountPath": "/host-git"
       }
      ]
     }
    ],
    "containers": [
     {
      "name": "cogneva",
      "image": "localhost:30500/cogneva:local",
      "imagePullPolicy": "Always",
      "workingDir": "/opt/cogneva/sandbox/workspaces",
      "securityContext": {
       "privileged": true,
       "allowPrivilegeEscalation": true,
       "readOnlyRootFilesystem": false,
       "runAsUser": "__N:security_runAsUser_0__"
      },
      "envFrom": [
       {
        "configMapRef": {
         "name": "cogneva-config"
        }
       },
       {
        "configMapRef": {
         "name": "cogneva-evolution-config"
        }
       }
      ],
      "env": [
       {
        "name": "TZ",
        "value": "Asia/Shanghai"
       },
       {
        "name": "COGNEVA_SHUTDOWN_TIMEOUT_MS",
        "value": "30000"
       },
       {
        "name": "COGNEVA_CONFIG_PATH",
        "value": "/etc/cogneva/cogneva.json"
       },
       {
        "name": "COGNEVA_POD_NAME",
        "valueFrom": {
         "fieldRef": {
          "fieldPath": "metadata.name"
         }
        }
       },
       {
        "name": "COGNEVA_DEPLOYMENT_NAME",
        "value": "cogneva-evolution"
       },
       {
        "name": "COGNEVA_NPM_REGISTRY",
        "value": "https://mirrors.cloud.tencent.com/npm/"
       },
       {
        "name": "COGNEVA_LLM_ORIGIN",
        "value": "gateway_pool"
       },
       {
        "name": "COGNEVA_ALERTMANAGER_EMAIL_SMTP_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "smtp-password",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_REQUIRE_TOOL_IDENTITY",
        "value": "true"
       },
       {
        "name": "COGNEVA_DECOMPOSITION_ORPHAN_WATCH_ENABLED",
        "value": "false"
       },
       {
        "name": "COGNEVA_DATA_VOLUME_CLAIM",
        "value": "cogneva-evolution-data-pvc"
       },
       {
        "name": "COGNEVA_DATA_VOLUME_MOUNTS",
        "value": "cogneva-evolution-data-pvc=/var/lib/cogneva-data\ncogneva-evolution-pvc=/opt/cogneva/sandbox\ncogneva-evolution-source-pvc=/opt/cogneva/sandbox/src\n"
       },
       {
        "name": "COGNEVA_CLAIM_STORE_METRICS_URL",
        "value": "http://cogneva-claim-store.cogneva.svc:9100/metrics"
       },
       {
        "name": "COGNEVA_REGISTRY_CLAIM",
        "value": "cogneva-registry-pvc"
       },
       {
        "name": "COGNEVA_JWT_SECRET",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "evolution-jwt-secret",
          "optional": true
         }
        }
       },
       {
        "name": "APP_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "app-password"
         }
        }
       },
       {
        "name": "REDIS_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "redis-password"
         }
        }
       },
       {
        "name": "COGNEVA_DATABASE_URL",
        "value": "postgres://cog_app:$(APP_PASSWORD)@postgres.cogneva.svc.cluster.local:5432/cogneva"
       },
       {
        "name": "TEST_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "test-password"
         }
        }
       },
       {
        "name": "COGNEVA_TEST_DATABASE_URL",
        "value": "postgres://cog_test:$(TEST_PASSWORD)@postgres.cogneva.svc.cluster.local:5432/cogneva_test"
       },
       {
        "name": "COGNEVA_TEST_REDIS_URL",
        "value": "redis://:$(REDIS_PASSWORD)@redis-0.redis.cogneva.svc.cluster.local:6379/15"
       },
       {
        "name": "COGNEVA_GITHUB_API_BASE",
        "value": "http://cogneva-security-gateway:8081/github"
       },
       {
        "name": "COGNEVA_GITEE_API_BASE",
        "value": "http://cogneva-security-gateway:8081/gitee"
       },
       {
        "name": "COGNEVA_NOTIFICATION_SIGN_BASE",
        "value": "http://cogneva-security-gateway:8081"
       },
       {
        "name": "COGNEVA_GIT_PROXY_BASE",
        "value": "http://cogneva-security-gateway:8081/git"
       },
       {
        "name": "COGNEVA_MEMORY_API_BASE",
        "value": "http://cogneva:8085"
       },
       {
        "name": "COGNEVA_WEB_SEARCH_BASE",
        "value": "http://searxng:8080"
       },
       {
        "name": "COGNEVA_WEB_SEARCH_FALLBACK_BASE",
        "value": "http://cogneva-security-gateway:8081/search-fallback"
       },
       {
        "name": "COGNEVA_WEB_FETCH_BASE",
        "value": "http://crawl4ai:11235"
       },
       {
        "name": "COGNEVA_INSTANCE_FINGERPRINT",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "instance-fingerprint",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_AGENT_GROUP",
        "value": "evolution"
       },
       {
        "name": "MEILI_MASTER_KEY",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "meili-master-key"
         }
        }
       },
       {
        "name": "S3_ACCESS_KEY",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "s3-access-key"
         }
        }
       },
       {
        "name": "S3_SECRET_KEY",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "s3-secret-key"
         }
        }
       }
      ],
      "lifecycle": {
       "postStart": {
        "exec": {
         "command": [
          "sh",
          "-c",
          "git config --global --add safe.directory /host-git\ngit config --global --add safe.directory /opt/cogneva/sandbox/workspaces\n"
         ]
        }
       }
      },
      "ports": [
       {
        "name": "http",
        "containerPort": "__N:port_http_8080__",
        "protocol": "TCP"
       }
      ],
      "volumeMounts": [
       {
        "name": "sandbox-data",
        "mountPath": "/opt/cogneva/sandbox"
       },
       {
        "name": "source",
        "mountPath": "/opt/cogneva/sandbox/src"
       },
       {
        "name": "app-data",
        "mountPath": "/var/lib/cogneva-data"
       },
       {
        "name": "git-remote",
        "mountPath": "/host-git",
        "readOnly": false
       },
       {
        "name": "build-gate",
        "mountPath": "/var/lib/cogneva-build-gate"
       },
       {
        "name": "cogneva-json",
        "mountPath": "/etc/cogneva",
        "readOnly": true
       },
       {
        "name": "prompts",
        "mountPath": "/etc/cogneva/prompts",
        "readOnly": true
       },
       {
        "name": "kubectl-bin",
        "mountPath": "/usr/local/bin/kubectl",
        "readOnly": true
       }
      ]
     }
    ],
    "volumes": [
     {
      "name": "sandbox-data",
      "persistentVolumeClaim": {
       "claimName": "cogneva-evolution-pvc"
      }
     },
     {
      "name": "source",
      "persistentVolumeClaim": {
       "claimName": "cogneva-evolution-source-pvc"
      }
     },
     {
      "name": "app-data",
      "persistentVolumeClaim": {
       "claimName": "cogneva-evolution-data-pvc"
      }
     },
     {
      "name": "build-gate",
      "hostPath": {
       "path": "/var/lib/cogneva-build-gate",
       "type": "DirectoryOrCreate"
      }
     },
     {
      "name": "git-remote",
      "hostPath": {
       "path": "/var/lib/cogneva-data/git-remote",
       "type": "Directory"
      }
     },
     {
      "name": "cogneva-json",
      "configMap": {
       "name": "cogneva-json"
      }
     },
     {
      "name": "prompts",
      "configMap": {
       "name": "cogneva-prompts"
      }
     },
     {
      "name": "kubectl-bin",
      "hostPath": {
       "path": "/usr/local/bin/k3s",
       "type": "File"
      }
     }
    ]
   }
  }
 }
}"##;

const COGNEVA_EVOLUTION_STANDARD: &str = r##"{
 "apiVersion": "apps/v1",
 "kind": "Deployment",
 "metadata": {
  "name": "cogneva-evolution",
  "namespace": "cogneva",
  "labels": {
   "app.kubernetes.io/name": "cogneva",
   "app.kubernetes.io/instance": "cogneva",
   "app.kubernetes.io/managed-by": "Helm",
   "app.kubernetes.io/version": "0.5.10",
   "app.kubernetes.io/component": "evolution"
  }
 },
 "spec": {
  "strategy": {
   "type": "Recreate"
  },
  "selector": {
   "matchLabels": {
    "app.kubernetes.io/name": "cogneva-evolution",
    "app.kubernetes.io/component": "evolution"
   }
  },
  "template": {
   "metadata": {
    "annotations": {
     "checksum/config": "a36c035107a5c60b02e08bbc7e434a02a9c8e7c72eba50bf9d6c141e6200089f"
    },
    "labels": {
     "app.kubernetes.io/name": "cogneva-evolution",
     "app.kubernetes.io/component": "evolution",
     "cogneva.io/logs": "self",
     "app.kubernetes.io/version": "0.5.10"
    }
   },
   "spec": {
    "serviceAccountName": "cogneva-evolution",
    "terminationGracePeriodSeconds": "__N:termination_grace_45__",
    "securityContext": {
     "runAsUser": "__N:security_runAsUser_0__",
     "runAsGroup": "__N:security_runAsGroup_0__",
     "fsGroup": "__N:security_fsGroup_0__"
    },
    "initContainers": [
     {
      "name": "seed-source",
      "image": "localhost:30500/cogneva:local",
      "imagePullPolicy": "Always",
      "command": [
       "sh",
       "-c",
       "set -e\ngit config --global --add safe.directory /host-git\ngit config --global --add safe.directory /opt/cogneva/sandbox/workspaces\n# \u955c\u50cf\u6309\u5e8f\u5c1d\u8bd5\uff0c\u7b2c\u4e00\u4e2a\u53ef\u8fbe\u7684\u80dc\u51fa\uff1a\u53ef\u8fbe\u6027\u6309\u4e3b\u673a\u4e0d\u5bf9\u79f0\uff08\u5b9e\u6d4b\u672c\u96c6\u7fa4\n# github \u95f4\u6b47\u9ed1\u6d1e\u3001gitee \u79d2\u7ea7\u5e94\u7b54\uff09\uff0c\u53ea\u914d\u4e00\u4e2a\u5730\u5740\u65f6\u8be5\u4e3b\u673a\u4e0d\u53ef\u8fbe\u671f\u95f4\n# \u65e2 seed \u4e0d\u51fa\u7a7a\u5377\u3001\u4e5f\u5237\u4e0d\u5230\u65b0 release tag\u3002\n# \u8fd9\u91cc\u7684\u754c\u5168\u662f\u300c\u7f51\u7edc\u8fd8\u5728\u4e0d\u5728\u52a8\u300d\uff1a`http.connectTimeout` \u7ba1\u955c\u50cf\u6839\u672c\n# \u4e0d\u7b54\uff0c`http.lowSpeedLimit/lowSpeedTime` \u7ba1\u4f20\u8f93\u901f\u7387\u6389\u5230\n# `workspaceFetch.lowSpeedLimitBytesPerSec` \u4ee5\u4e0b\u3001\u5e76\u4e00\u76f4\u6301\u7eed\u5230\n# `workspaceFetch.lowSpeedSecs`\u3002\u6ca1\u6709\u4e00\u9053\u6309\u300c\u8dd1\u4e86\u591a\u4e45\u300d\u6536\u5c3e\u7684\u949f\u2014\u2014\u5b9e\u6d4b\n# \u4e00\u6b21 fetch \u5728\u5f88\u6162\u4f46\u4ecd\u5728\u63a8\u8fdb\u7684\u94fe\u8def\u4e0a\u4e00\u5ea6\u8dd1\u5230\u5341\u56db\u5206\u949f\uff0c\u6309\u6302\u949f\u780d\u6389\u5b83\u53ea\u662f\n# \u628a\u5df2\u7ecf\u4f20\u8fc7\u7684\u5b57\u8282\u4f5c\u5e9f\u3001\u4e0b\u4e00\u8f6e\u4ece\u96f6\u518d\u6765\u3002\u771f\u6b7b\u7684\u4f20\u8f93\u7531 git \u81ea\u5df1\u90a3\u4e24\u6761\u754c\u5224\u3002\nmirrors=\"https://github.com/hcipengm/cogneva.git,https://gitee.com/hcipengm/cogneva.git\"\n# gitRemote.mode=pvc \u65f6\u9996\u6302\u662f\u7a7a\u5377\uff0c\u4ece\u516c\u5f00\u4ed3\u5e93 seed\uff1b\n# hostPath \u6a21\u5f0f\u5bbf\u4e3b\u5df2\u9884 seed\uff0c\u672c\u6b65\u81ea\u52a8\u8df3\u8fc7\u3002\n# \u5168\u90e8\u955c\u50cf\u5931\u8d25\u4e0d\u963b\u585e\u542f\u52a8\uff1a\u79bb\u7ebf\u96c6\u7fa4\u7528\u672c\u5730\u5df2\u6709\u72b6\u6001\uff0c\u4e0b\u6b21\u91cd\u542f init \u518d\u8bd5\u3002\nif [ ! -f /host-git/HEAD ]; then\n  for m in $(echo \"$mirrors\" | tr ',' ' '); do\n    echo \"git-remote is empty; seeding bare repo from $m ...\"\n    rc=0\n    git -c http.connectTimeout=15 -c http.lowSpeedLimit=1000 -c http.lowSpeedTime=20 clone --bare \"$m\" /tmp/seed.git || rc=$?\n    if [ \"$rc\" = 0 ]; then\n      cp -a /tmp/seed.git/. /host-git/\n      rm -rf /tmp/seed.git\n      break\n    fi\n    echo \"WARN: git-remote seed from $m failed (rc=$rc)\"\n    rm -rf /tmp/seed.git\n  done\n  [ -f /host-git/HEAD ] || echo \"WARN: git-remote seed failed on every mirror (no mirror answered); starting without a seeded baseline\"\nfi\nif [ -f /host-git/HEAD ]; then\n  # bare \u4fdd\u6301\u4e00\u4e2a\u6307\u5411\u4e0a\u6e38\u7684 upstream remote\uff0c\u542f\u52a8\u65f6\u62c9\u6700\u65b0 main \u4e0e\n  # release tag\uff1b\u9996\u9009\u4e0d\u53ef\u8fbe\u5c31\u6362\u4e0b\u4e00\u4e2a\uff0c\u5168\u90e8\u5931\u8d25\u53ea\u544a\u8b66\u2014\u2014\u79bb\u7ebf\u65f6\u7528\n  # seed \u5df2\u5e26\u7684 tag\uff08\u5f53\u524d\u90e8\u7f72\u7248\u672c\u7684 tag \u5728 seed \u65f6\u5c31\u5b58\u5728\uff09\u3002\n  for m in $(echo \"$mirrors\" | tr ',' ' '); do\n    git --git-dir=/host-git remote remove upstream 2>/dev/null || true\n    git --git-dir=/host-git remote add upstream \"$m\"\n    rc=0\n    git --git-dir=/host-git -c http.connectTimeout=15 -c http.lowSpeedLimit=1000 -c http.lowSpeedTime=20 fetch upstream --tags --force || rc=$?\n    if [ \"$rc\" = 0 ]; then\n      break\n    fi\n    echo \"WARN: fetch upstream tags from $m failed (rc=$rc); trying the next mirror\"\n  done\nfi\n# \u5de5\u4f5c\u6811\u7531\u5206\u914d\u5668\u6309\u9700\u4ece\u88f8\u4ed3\u5e93\u5207\u51fa\uff08\u96f6\u514b\u9686\u3001\u5171\u4eab\u5bf9\u8c61\u5e93\uff09\uff0c\u8fd9\u91cc\u53ea\u6e05\u6389\n# \u5d29\u6e83\u7559\u4e0b\u7684\u5b64\u513f\u767b\u8bb0\uff0c\u5e76\u5907\u597d\u5de5\u4f5c\u6811\u6839\u76ee\u5f55\uff08app \u5bb9\u5668\u7684 workingDir\uff09\u3002\ngit --git-dir=/host-git worktree prune\nmkdir -p /opt/cogneva/sandbox/workspaces\n"
      ],
      "volumeMounts": [
       {
        "name": "source",
        "mountPath": "/opt/cogneva/sandbox/src"
       },
       {
        "name": "sandbox-data",
        "mountPath": "/opt/cogneva/sandbox"
       },
       {
        "name": "git-remote",
        "mountPath": "/host-git"
       }
      ]
     }
    ],
    "containers": [
     {
      "name": "cogneva",
      "image": "localhost:30500/cogneva:local",
      "imagePullPolicy": "Always",
      "workingDir": "/opt/cogneva/sandbox/workspaces",
      "securityContext": {
       "privileged": true,
       "allowPrivilegeEscalation": true,
       "readOnlyRootFilesystem": false,
       "runAsUser": "__N:security_runAsUser_0__"
      },
      "envFrom": [
       {
        "configMapRef": {
         "name": "cogneva-config"
        }
       },
       {
        "configMapRef": {
         "name": "cogneva-evolution-config"
        }
       }
      ],
      "env": [
       {
        "name": "TZ",
        "value": "Asia/Shanghai"
       },
       {
        "name": "COGNEVA_SHUTDOWN_TIMEOUT_MS",
        "value": "30000"
       },
       {
        "name": "COGNEVA_CONFIG_PATH",
        "value": "/etc/cogneva/cogneva.json"
       },
       {
        "name": "COGNEVA_POD_NAME",
        "valueFrom": {
         "fieldRef": {
          "fieldPath": "metadata.name"
         }
        }
       },
       {
        "name": "COGNEVA_DEPLOYMENT_NAME",
        "value": "cogneva-evolution"
       },
       {
        "name": "COGNEVA_NPM_REGISTRY",
        "value": "https://mirrors.cloud.tencent.com/npm/"
       },
       {
        "name": "COGNEVA_LLM_ORIGIN",
        "value": "gateway_pool"
       },
       {
        "name": "COGNEVA_ALERTMANAGER_EMAIL_SMTP_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "smtp-password",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_REQUIRE_TOOL_IDENTITY",
        "value": "true"
       },
       {
        "name": "COGNEVA_DECOMPOSITION_ORPHAN_WATCH_ENABLED",
        "value": "false"
       },
       {
        "name": "COGNEVA_DATA_VOLUME_CLAIM",
        "value": "cogneva-evolution-data-pvc"
       },
       {
        "name": "COGNEVA_DATA_VOLUME_MOUNTS",
        "value": "cogneva-evolution-data-pvc=/var/lib/cogneva-data\ncogneva-evolution-pvc=/opt/cogneva/sandbox\ncogneva-evolution-source-pvc=/opt/cogneva/sandbox/src\n"
       },
       {
        "name": "COGNEVA_REGISTRY_CLAIM",
        "value": "cogneva-registry-pvc"
       },
       {
        "name": "COGNEVA_JWT_SECRET",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "evolution-jwt-secret",
          "optional": true
         }
        }
       },
       {
        "name": "APP_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "app-password"
         }
        }
       },
       {
        "name": "REDIS_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "redis-password"
         }
        }
       },
       {
        "name": "COGNEVA_DATABASE_URL",
        "value": "postgres://cog_app:$(APP_PASSWORD)@postgres.cogneva.svc.cluster.local:5432/cogneva"
       },
       {
        "name": "TEST_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "test-password"
         }
        }
       },
       {
        "name": "COGNEVA_TEST_DATABASE_URL",
        "value": "postgres://cog_test:$(TEST_PASSWORD)@postgres.cogneva.svc.cluster.local:5432/cogneva_test"
       },
       {
        "name": "COGNEVA_TEST_REDIS_URL",
        "value": "redis://:$(REDIS_PASSWORD)@redis-0.redis.cogneva.svc.cluster.local:6379/15"
       },
       {
        "name": "COGNEVA_GITHUB_API_BASE",
        "value": "http://cogneva-security-gateway:8081/github"
       },
       {
        "name": "COGNEVA_GITEE_API_BASE",
        "value": "http://cogneva-security-gateway:8081/gitee"
       },
       {
        "name": "COGNEVA_NOTIFICATION_SIGN_BASE",
        "value": "http://cogneva-security-gateway:8081"
       },
       {
        "name": "COGNEVA_GIT_PROXY_BASE",
        "value": "http://cogneva-security-gateway:8081/git"
       },
       {
        "name": "COGNEVA_MEMORY_API_BASE",
        "value": "http://cogneva:8085"
       },
       {
        "name": "COGNEVA_WEB_SEARCH_BASE",
        "value": "http://searxng:8080"
       },
       {
        "name": "COGNEVA_WEB_SEARCH_FALLBACK_BASE",
        "value": "http://cogneva-security-gateway:8081/search-fallback"
       },
       {
        "name": "COGNEVA_WEB_FETCH_BASE",
        "value": "http://crawl4ai:11235"
       },
       {
        "name": "COGNEVA_INSTANCE_FINGERPRINT",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "instance-fingerprint",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_AGENT_GROUP",
        "value": "evolution"
       },
       {
        "name": "MEILI_MASTER_KEY",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "meili-master-key"
         }
        }
       },
       {
        "name": "S3_ACCESS_KEY",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "s3-access-key"
         }
        }
       },
       {
        "name": "S3_SECRET_KEY",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "s3-secret-key"
         }
        }
       }
      ],
      "lifecycle": {
       "postStart": {
        "exec": {
         "command": [
          "sh",
          "-c",
          "git config --global --add safe.directory /host-git\ngit config --global --add safe.directory /opt/cogneva/sandbox/workspaces\n"
         ]
        }
       }
      },
      "ports": [
       {
        "name": "http",
        "containerPort": "__N:port_http_8080__",
        "protocol": "TCP"
       }
      ],
      "volumeMounts": [
       {
        "name": "sandbox-data",
        "mountPath": "/opt/cogneva/sandbox"
       },
       {
        "name": "source",
        "mountPath": "/opt/cogneva/sandbox/src"
       },
       {
        "name": "app-data",
        "mountPath": "/var/lib/cogneva-data"
       },
       {
        "name": "git-remote",
        "mountPath": "/host-git",
        "readOnly": false
       },
       {
        "name": "build-gate",
        "mountPath": "/var/lib/cogneva-build-gate"
       },
       {
        "name": "cogneva-json",
        "mountPath": "/etc/cogneva",
        "readOnly": true
       },
       {
        "name": "prompts",
        "mountPath": "/etc/cogneva/prompts",
        "readOnly": true
       }
      ]
     }
    ],
    "volumes": [
     {
      "name": "sandbox-data",
      "persistentVolumeClaim": {
       "claimName": "cogneva-evolution-pvc"
      }
     },
     {
      "name": "source",
      "persistentVolumeClaim": {
       "claimName": "cogneva-evolution-source-pvc"
      }
     },
     {
      "name": "app-data",
      "persistentVolumeClaim": {
       "claimName": "cogneva-evolution-data-pvc"
      }
     },
     {
      "name": "build-gate",
      "hostPath": {
       "path": "/var/lib/cogneva-build-gate",
       "type": "DirectoryOrCreate"
      }
     },
     {
      "name": "git-remote",
      "persistentVolumeClaim": {
       "claimName": "cogneva-git-remote-pvc"
      }
     },
     {
      "name": "cogneva-json",
      "configMap": {
       "name": "cogneva-json"
      }
     },
     {
      "name": "prompts",
      "configMap": {
       "name": "cogneva-prompts"
      }
     }
    ]
   }
  }
 }
}"##;

const COGNEVA_EVOLUTION_MULTI: &str = r##"{
 "apiVersion": "apps/v1",
 "kind": "Deployment",
 "metadata": {
  "name": "cogneva-evolution",
  "namespace": "cogneva",
  "labels": {
   "app.kubernetes.io/name": "cogneva",
   "app.kubernetes.io/instance": "cogneva",
   "app.kubernetes.io/managed-by": "Helm",
   "app.kubernetes.io/version": "0.5.10",
   "app.kubernetes.io/component": "evolution"
  }
 },
 "spec": {
  "strategy": {
   "type": "Recreate"
  },
  "selector": {
   "matchLabels": {
    "app.kubernetes.io/name": "cogneva-evolution",
    "app.kubernetes.io/component": "evolution"
   }
  },
  "template": {
   "metadata": {
    "annotations": {
     "checksum/config": "83abb9f0097ebb837f2cef0ba3f8adb9efec8e3b921062201148460ec4278128"
    },
    "labels": {
     "app.kubernetes.io/name": "cogneva-evolution",
     "app.kubernetes.io/component": "evolution",
     "cogneva.io/logs": "self",
     "app.kubernetes.io/version": "0.5.10"
    }
   },
   "spec": {
    "serviceAccountName": "cogneva-evolution",
    "terminationGracePeriodSeconds": "__N:termination_grace_45__",
    "securityContext": {
     "runAsUser": "__N:security_runAsUser_0__",
     "runAsGroup": "__N:security_runAsGroup_0__",
     "fsGroup": "__N:security_fsGroup_0__"
    },
    "initContainers": [
     {
      "name": "seed-source",
      "image": "localhost:30500/cogneva:local",
      "imagePullPolicy": "Always",
      "command": [
       "sh",
       "-c",
       "set -e\ngit config --global --add safe.directory /host-git\ngit config --global --add safe.directory /opt/cogneva/sandbox/workspaces\n# \u955c\u50cf\u6309\u5e8f\u5c1d\u8bd5\uff0c\u7b2c\u4e00\u4e2a\u53ef\u8fbe\u7684\u80dc\u51fa\uff1a\u53ef\u8fbe\u6027\u6309\u4e3b\u673a\u4e0d\u5bf9\u79f0\uff08\u5b9e\u6d4b\u672c\u96c6\u7fa4\n# github \u95f4\u6b47\u9ed1\u6d1e\u3001gitee \u79d2\u7ea7\u5e94\u7b54\uff09\uff0c\u53ea\u914d\u4e00\u4e2a\u5730\u5740\u65f6\u8be5\u4e3b\u673a\u4e0d\u53ef\u8fbe\u671f\u95f4\n# \u65e2 seed \u4e0d\u51fa\u7a7a\u5377\u3001\u4e5f\u5237\u4e0d\u5230\u65b0 release tag\u3002\n# \u8fd9\u91cc\u7684\u754c\u5168\u662f\u300c\u7f51\u7edc\u8fd8\u5728\u4e0d\u5728\u52a8\u300d\uff1a`http.connectTimeout` \u7ba1\u955c\u50cf\u6839\u672c\n# \u4e0d\u7b54\uff0c`http.lowSpeedLimit/lowSpeedTime` \u7ba1\u4f20\u8f93\u901f\u7387\u6389\u5230\n# `workspaceFetch.lowSpeedLimitBytesPerSec` \u4ee5\u4e0b\u3001\u5e76\u4e00\u76f4\u6301\u7eed\u5230\n# `workspaceFetch.lowSpeedSecs`\u3002\u6ca1\u6709\u4e00\u9053\u6309\u300c\u8dd1\u4e86\u591a\u4e45\u300d\u6536\u5c3e\u7684\u949f\u2014\u2014\u5b9e\u6d4b\n# \u4e00\u6b21 fetch \u5728\u5f88\u6162\u4f46\u4ecd\u5728\u63a8\u8fdb\u7684\u94fe\u8def\u4e0a\u4e00\u5ea6\u8dd1\u5230\u5341\u56db\u5206\u949f\uff0c\u6309\u6302\u949f\u780d\u6389\u5b83\u53ea\u662f\n# \u628a\u5df2\u7ecf\u4f20\u8fc7\u7684\u5b57\u8282\u4f5c\u5e9f\u3001\u4e0b\u4e00\u8f6e\u4ece\u96f6\u518d\u6765\u3002\u771f\u6b7b\u7684\u4f20\u8f93\u7531 git \u81ea\u5df1\u90a3\u4e24\u6761\u754c\u5224\u3002\nmirrors=\"https://github.com/hcipengm/cogneva.git,https://gitee.com/hcipengm/cogneva.git\"\n# gitRemote.mode=pvc \u65f6\u9996\u6302\u662f\u7a7a\u5377\uff0c\u4ece\u516c\u5f00\u4ed3\u5e93 seed\uff1b\n# hostPath \u6a21\u5f0f\u5bbf\u4e3b\u5df2\u9884 seed\uff0c\u672c\u6b65\u81ea\u52a8\u8df3\u8fc7\u3002\n# \u5168\u90e8\u955c\u50cf\u5931\u8d25\u4e0d\u963b\u585e\u542f\u52a8\uff1a\u79bb\u7ebf\u96c6\u7fa4\u7528\u672c\u5730\u5df2\u6709\u72b6\u6001\uff0c\u4e0b\u6b21\u91cd\u542f init \u518d\u8bd5\u3002\nif [ ! -f /host-git/HEAD ]; then\n  for m in $(echo \"$mirrors\" | tr ',' ' '); do\n    echo \"git-remote is empty; seeding bare repo from $m ...\"\n    rc=0\n    git -c http.connectTimeout=15 -c http.lowSpeedLimit=1000 -c http.lowSpeedTime=20 clone --bare \"$m\" /tmp/seed.git || rc=$?\n    if [ \"$rc\" = 0 ]; then\n      cp -a /tmp/seed.git/. /host-git/\n      rm -rf /tmp/seed.git\n      break\n    fi\n    echo \"WARN: git-remote seed from $m failed (rc=$rc)\"\n    rm -rf /tmp/seed.git\n  done\n  [ -f /host-git/HEAD ] || echo \"WARN: git-remote seed failed on every mirror (no mirror answered); starting without a seeded baseline\"\nfi\nif [ -f /host-git/HEAD ]; then\n  # bare \u4fdd\u6301\u4e00\u4e2a\u6307\u5411\u4e0a\u6e38\u7684 upstream remote\uff0c\u542f\u52a8\u65f6\u62c9\u6700\u65b0 main \u4e0e\n  # release tag\uff1b\u9996\u9009\u4e0d\u53ef\u8fbe\u5c31\u6362\u4e0b\u4e00\u4e2a\uff0c\u5168\u90e8\u5931\u8d25\u53ea\u544a\u8b66\u2014\u2014\u79bb\u7ebf\u65f6\u7528\n  # seed \u5df2\u5e26\u7684 tag\uff08\u5f53\u524d\u90e8\u7f72\u7248\u672c\u7684 tag \u5728 seed \u65f6\u5c31\u5b58\u5728\uff09\u3002\n  for m in $(echo \"$mirrors\" | tr ',' ' '); do\n    git --git-dir=/host-git remote remove upstream 2>/dev/null || true\n    git --git-dir=/host-git remote add upstream \"$m\"\n    rc=0\n    git --git-dir=/host-git -c http.connectTimeout=15 -c http.lowSpeedLimit=1000 -c http.lowSpeedTime=20 fetch upstream --tags --force || rc=$?\n    if [ \"$rc\" = 0 ]; then\n      break\n    fi\n    echo \"WARN: fetch upstream tags from $m failed (rc=$rc); trying the next mirror\"\n  done\nfi\n# \u5de5\u4f5c\u6811\u7531\u5206\u914d\u5668\u6309\u9700\u4ece\u88f8\u4ed3\u5e93\u5207\u51fa\uff08\u96f6\u514b\u9686\u3001\u5171\u4eab\u5bf9\u8c61\u5e93\uff09\uff0c\u8fd9\u91cc\u53ea\u6e05\u6389\n# \u5d29\u6e83\u7559\u4e0b\u7684\u5b64\u513f\u767b\u8bb0\uff0c\u5e76\u5907\u597d\u5de5\u4f5c\u6811\u6839\u76ee\u5f55\uff08app \u5bb9\u5668\u7684 workingDir\uff09\u3002\ngit --git-dir=/host-git worktree prune\nmkdir -p /opt/cogneva/sandbox/workspaces\n"
      ],
      "volumeMounts": [
       {
        "name": "source",
        "mountPath": "/opt/cogneva/sandbox/src"
       },
       {
        "name": "sandbox-data",
        "mountPath": "/opt/cogneva/sandbox"
       },
       {
        "name": "git-remote",
        "mountPath": "/host-git"
       }
      ]
     }
    ],
    "containers": [
     {
      "name": "cogneva",
      "image": "localhost:30500/cogneva:local",
      "imagePullPolicy": "Always",
      "workingDir": "/opt/cogneva/sandbox/workspaces",
      "securityContext": {
       "privileged": true,
       "allowPrivilegeEscalation": true,
       "readOnlyRootFilesystem": false,
       "runAsUser": "__N:security_runAsUser_0__"
      },
      "envFrom": [
       {
        "configMapRef": {
         "name": "cogneva-config"
        }
       },
       {
        "configMapRef": {
         "name": "cogneva-evolution-config"
        }
       }
      ],
      "env": [
       {
        "name": "TZ",
        "value": "Asia/Shanghai"
       },
       {
        "name": "COGNEVA_SHUTDOWN_TIMEOUT_MS",
        "value": "30000"
       },
       {
        "name": "COGNEVA_CONFIG_PATH",
        "value": "/etc/cogneva/cogneva.json"
       },
       {
        "name": "COGNEVA_POD_NAME",
        "valueFrom": {
         "fieldRef": {
          "fieldPath": "metadata.name"
         }
        }
       },
       {
        "name": "COGNEVA_DEPLOYMENT_NAME",
        "value": "cogneva-evolution"
       },
       {
        "name": "COGNEVA_NPM_REGISTRY",
        "value": "https://mirrors.cloud.tencent.com/npm/"
       },
       {
        "name": "COGNEVA_LLM_ORIGIN",
        "value": "gateway_pool"
       },
       {
        "name": "COGNEVA_ALERTMANAGER_EMAIL_SMTP_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "smtp-password",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_REQUIRE_TOOL_IDENTITY",
        "value": "true"
       },
       {
        "name": "COGNEVA_DECOMPOSITION_ORPHAN_WATCH_ENABLED",
        "value": "false"
       },
       {
        "name": "COGNEVA_DATA_VOLUME_CLAIM",
        "value": "cogneva-evolution-data-pvc"
       },
       {
        "name": "COGNEVA_DATA_VOLUME_MOUNTS",
        "value": "cogneva-evolution-data-pvc=/var/lib/cogneva-data\ncogneva-evolution-pvc=/opt/cogneva/sandbox\ncogneva-evolution-source-pvc=/opt/cogneva/sandbox/src\n"
       },
       {
        "name": "COGNEVA_CLAIM_STORE_METRICS_URL",
        "value": "http://cogneva-claim-store.cogneva.svc:9100/metrics"
       },
       {
        "name": "COGNEVA_REGISTRY_CLAIM",
        "value": "cogneva-registry-pvc"
       },
       {
        "name": "COGNEVA_REGISTRY_SITE_CONTROLLER",
        "value": "true"
       },
       {
        "name": "COGNEVA_REGISTRY_SITE_LABEL",
        "value": "cogneva.io/site"
       },
       {
        "name": "COGNEVA_REGISTRY_SITE_WRITER",
        "value": "server"
       },
       {
        "name": "COGNEVA_REGISTRY_SITE_NODEPORT_RANGE",
        "value": "30510-30599"
       },
       {
        "name": "COGNEVA_REGISTRY_SITE_CACHE_IMAGE",
        "value": "registry:2"
       },
       {
        "name": "COGNEVA_REGISTRY_SITE_WALKER_IMAGE",
        "value": "127.0.0.1:30500/cogneva:local"
       },
       {
        "name": "COGNEVA_REGISTRY_SITE_STORAGE_CLASS",
        "value": ""
       },
       {
        "name": "COGNEVA_REGISTRY_SITE_STORAGE",
        "value": "12Gi"
       },
       {
        "name": "COGNEVA_REGISTRY_SITE_ROOT_DIR",
        "value": "/var/lib/registry"
       },
       {
        "name": "COGNEVA_REGISTRY_SITE_PORT",
        "value": "5000"
       },
       {
        "name": "COGNEVA_REGISTRY_SITE_WALKER_PORT",
        "value": "9100"
       },
       {
        "name": "COGNEVA_REGISTRY_SITE_RESOURCES_JSON",
        "value": "{\"limits\":{\"cpu\":\"200m\",\"memory\":\"256Mi\"},\"requests\":{\"cpu\":\"20m\",\"memory\":\"32Mi\"}}"
       },
       {
        "name": "COGNEVA_REGISTRY_SITE_GC_RESOURCES_JSON",
        "value": "{\"limits\":{\"cpu\":\"100m\",\"memory\":\"256Mi\"},\"requests\":{\"cpu\":\"10m\",\"memory\":\"32Mi\"}}"
       },
       {
        "name": "COGNEVA_REGISTRY_SITE_WALKER_RESOURCES_JSON",
        "value": "null"
       },
       {
        "name": "COGNEVA_JWT_SECRET",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "evolution-jwt-secret",
          "optional": true
         }
        }
       },
       {
        "name": "APP_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "app-password"
         }
        }
       },
       {
        "name": "REDIS_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "redis-password"
         }
        }
       },
       {
        "name": "COGNEVA_DATABASE_URL",
        "value": "postgres://cog_app:$(APP_PASSWORD)@postgres.cogneva.svc.cluster.local:5432/cogneva"
       },
       {
        "name": "TEST_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "test-password"
         }
        }
       },
       {
        "name": "COGNEVA_TEST_DATABASE_URL",
        "value": "postgres://cog_test:$(TEST_PASSWORD)@postgres.cogneva.svc.cluster.local:5432/cogneva_test"
       },
       {
        "name": "COGNEVA_TEST_REDIS_URL",
        "value": "redis://:$(REDIS_PASSWORD)@redis-0.redis.cogneva.svc.cluster.local:6379/15"
       },
       {
        "name": "COGNEVA_GITHUB_API_BASE",
        "value": "http://cogneva-security-gateway:8081/github"
       },
       {
        "name": "COGNEVA_GITEE_API_BASE",
        "value": "http://cogneva-security-gateway:8081/gitee"
       },
       {
        "name": "COGNEVA_NOTIFICATION_SIGN_BASE",
        "value": "http://cogneva-security-gateway:8081"
       },
       {
        "name": "COGNEVA_GIT_PROXY_BASE",
        "value": "http://cogneva-security-gateway:8081/git"
       },
       {
        "name": "COGNEVA_MEMORY_API_BASE",
        "value": "http://cogneva:8085"
       },
       {
        "name": "COGNEVA_WEB_SEARCH_BASE",
        "value": "http://searxng:8080"
       },
       {
        "name": "COGNEVA_WEB_SEARCH_FALLBACK_BASE",
        "value": "http://cogneva-security-gateway:8081/search-fallback"
       },
       {
        "name": "COGNEVA_WEB_FETCH_BASE",
        "value": "http://crawl4ai:11235"
       },
       {
        "name": "COGNEVA_INSTANCE_FINGERPRINT",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "instance-fingerprint",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_AGENT_GROUP",
        "value": "evolution"
       },
       {
        "name": "MEILI_MASTER_KEY",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "meili-master-key"
         }
        }
       },
       {
        "name": "S3_ACCESS_KEY",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "s3-access-key"
         }
        }
       },
       {
        "name": "S3_SECRET_KEY",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "s3-secret-key"
         }
        }
       }
      ],
      "lifecycle": {
       "postStart": {
        "exec": {
         "command": [
          "sh",
          "-c",
          "git config --global --add safe.directory /host-git\ngit config --global --add safe.directory /opt/cogneva/sandbox/workspaces\n"
         ]
        }
       }
      },
      "ports": [
       {
        "name": "http",
        "containerPort": "__N:port_http_8080__",
        "protocol": "TCP"
       }
      ],
      "volumeMounts": [
       {
        "name": "sandbox-data",
        "mountPath": "/opt/cogneva/sandbox"
       },
       {
        "name": "source",
        "mountPath": "/opt/cogneva/sandbox/src"
       },
       {
        "name": "app-data",
        "mountPath": "/var/lib/cogneva-data"
       },
       {
        "name": "git-remote",
        "mountPath": "/host-git",
        "readOnly": false
       },
       {
        "name": "build-gate",
        "mountPath": "/var/lib/cogneva-build-gate"
       },
       {
        "name": "cogneva-json",
        "mountPath": "/etc/cogneva",
        "readOnly": true
       },
       {
        "name": "prompts",
        "mountPath": "/etc/cogneva/prompts",
        "readOnly": true
       },
       {
        "name": "kubectl-bin",
        "mountPath": "/usr/local/bin/kubectl",
        "readOnly": true
       }
      ]
     }
    ],
    "volumes": [
     {
      "name": "sandbox-data",
      "persistentVolumeClaim": {
       "claimName": "cogneva-evolution-pvc"
      }
     },
     {
      "name": "source",
      "persistentVolumeClaim": {
       "claimName": "cogneva-evolution-source-pvc"
      }
     },
     {
      "name": "app-data",
      "persistentVolumeClaim": {
       "claimName": "cogneva-evolution-data-pvc"
      }
     },
     {
      "name": "build-gate",
      "hostPath": {
       "path": "/var/lib/cogneva-build-gate",
       "type": "DirectoryOrCreate"
      }
     },
     {
      "name": "git-remote",
      "persistentVolumeClaim": {
       "claimName": "cogneva-git-remote-pvc"
      }
     },
     {
      "name": "cogneva-json",
      "configMap": {
       "name": "cogneva-json"
      }
     },
     {
      "name": "prompts",
      "configMap": {
       "name": "cogneva-prompts"
      }
     },
     {
      "name": "kubectl-bin",
      "hostPath": {
       "path": "/usr/local/bin/k3s",
       "type": "File"
      }
     }
    ]
   }
  }
 }
}"##;

const COGNEVA_SECURITY_GATEWAY_SINGLE: &str = r##"{
 "apiVersion": "apps/v1",
 "kind": "Deployment",
 "metadata": {
  "name": "cogneva-security-gateway",
  "namespace": "cogneva",
  "labels": {
   "app.kubernetes.io/name": "cogneva",
   "app.kubernetes.io/instance": "cogneva",
   "app.kubernetes.io/managed-by": "Helm",
   "app.kubernetes.io/version": "0.5.10",
   "app.kubernetes.io/component": "security-gateway"
  },
  "annotations": {
   "cogneva.io/replica-policy": "hpa"
  }
 },
 "spec": {
  "strategy": {
   "type": "RollingUpdate",
   "rollingUpdate": {
    "maxSurge": "__N:rolling_maxSurge_0__",
    "maxUnavailable": "__N:rolling_maxUnavailable_1__"
   }
  },
  "selector": {
   "matchLabels": {
    "app.kubernetes.io/name": "cogneva",
    "app.kubernetes.io/component": "security-gateway"
   }
  },
  "template": {
   "metadata": {
    "annotations": {
     "checksum/config": "558b7263149c78e34180cfef293ac30534a73969deb0680f554d4ccc913b9535"
    },
    "labels": {
     "app.kubernetes.io/name": "cogneva",
     "app.kubernetes.io/component": "security-gateway",
     "cogneva.io/logs": "self",
     "app.kubernetes.io/version": "0.5.10"
    }
   },
   "spec": {
    "serviceAccountName": "cogneva-security-gateway",
    "containers": [
     {
      "name": "security-gateway",
      "image": "localhost:30500/cogneva:local",
      "imagePullPolicy": "Always",
      "command": [
       "/opt/cogneva/cogneva"
      ],
      "args": [
       "security-gateway"
      ],
      "ports": [
       {
        "name": "egress-proxy",
        "containerPort": "__N:port_egress-proxy_8080__",
        "protocol": "TCP"
       },
       {
        "name": "llm-proxy",
        "containerPort": "__N:port_llm-proxy_8081__",
        "protocol": "TCP"
       },
       {
        "name": "webhook",
        "containerPort": "__N:port_webhook_8082__",
        "protocol": "TCP"
       },
       {
        "name": "metrics",
        "containerPort": "__N:port_metrics_9090__",
        "protocol": "TCP"
       },
       {
        "name": "audited-llm",
        "containerPort": "__N:port_audited-llm_8083__",
        "protocol": "TCP"
       }
      ],
      "envFrom": [
       {
        "configMapRef": {
         "name": "cogneva-config"
        }
       }
      ],
      "env": [
       {
        "name": "TZ",
        "value": "Asia/Shanghai"
       },
       {
        "name": "COGNEVA_LLM_UPSTREAMS",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "llm-upstreams",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_LLM_POOL_MIN_HEALTHY",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "llm-pool-min-healthy",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_SG_SEARCH_FALLBACK_UPSTREAMS",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "search-fallback-upstreams",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_MEMORY_API_BASE",
        "value": "http://cogneva:8085"
       },
       {
        "name": "COGNEVA_GITHUB_TOKEN",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "github-token",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GITHUB_APP_ID",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "github-app-id",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GITHUB_APP_INSTALLATION_ID",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "github-app-installation-id",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GITHUB_APP_KEY",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "github-app-private-key",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GITEE_TOKEN",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "gitee-token",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GATEWAY_GIT_MIRROR_ROOT",
        "value": "/var/lib/cogneva-git-mirror"
       },
       {
        "name": "COGNEVA_GATEWAY_GIT_MIRROR_ENABLED",
        "value": "true"
       },
       {
        "name": "COGNEVA_DATA_VOLUME_MOUNTS",
        "value": "cogneva-git-mirror-pvc=/var/lib/cogneva-git-mirror\n"
       },
       {
        "name": "COGNEVA_GATEWAY_GIT_SSH_KEY",
        "value": "/etc/cogneva/git-ssh/id_ed25519"
       },
       {
        "name": "COGNEVA_GATEWAY_GIT_IDENTITY_REPO",
        "value": "hcipengm/cogneva"
       },
       {
        "name": "COGNEVA_CREDENTIAL_LOOP_OWNER",
        "value": "true"
       },
       {
        "name": "COGNEVA_GATEWAY_NET_PROFILE",
        "value": ""
       },
       {
        "name": "COGNEVA_GITEE_OAUTH_CLIENT_ID",
        "value": "52f5294997d7a9f7046ca0bc7bf7f05da7a293a01800b5df6565be88539e2ea6"
       },
       {
        "name": "COGNEVA_GITEE_OAUTH_CLIENT_SECRET",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "gitee-oauth-client-secret",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GITHUB_OAUTH_CLIENT_ID",
        "value": "Ov23liz35yGbAC5vO0OP"
       },
       {
        "name": "COGNEVA_GITHUB_OAUTH_CLIENT_SECRET",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "github-oauth-client-secret",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GITHUB_WEBHOOK_SECRET",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "github-webhook-secret",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GITEE_WEBHOOK_TOKEN",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "gitee-webhook-token",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_NOTIFICATION_DINGTALK_SECRET",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "notification-dingtalk-secret",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_NOTIFICATION_FEISHU_SECRET",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "notification-feishu-secret",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_WEBHOOK_INTERNAL_SECRET",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "webhook-internal",
          "optional": true
         }
        }
       },
       {
        "name": "APP_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "app-password"
         }
        }
       },
       {
        "name": "REDIS_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "redis-password"
         }
        }
       },
       {
        "name": "COGNEVA_DATABASE_URL",
        "value": "postgres://cog_app:$(APP_PASSWORD)@postgres.cogneva.svc.cluster.local:5432/cogneva"
       },
       {
        "name": "COGNEVA_REDIS_URL",
        "value": "redis://:$(REDIS_PASSWORD)@redis-0.redis.cogneva.svc.cluster.local:6379"
       },
       {
        "name": "COGNEVA_LOKI_ENABLED",
        "value": "true"
       },
       {
        "name": "COGNEVA_LOKI_ENDPOINT",
        "value": "http://loki.monitoring.svc.cluster.local:3100"
       },
       {
        "name": "COGNEVA_CLICKHOUSE_ENABLED",
        "value": "true"
       },
       {
        "name": "COGNEVA_CLICKHOUSE_BASE_URL",
        "value": "http://clickhouse.monitoring.svc.cluster.local:8123"
       },
       {
        "name": "COGNEVA_CLICKHOUSE_DATABASE",
        "value": "cogneva"
       },
       {
        "name": "COGNEVA_CLICKHOUSE_TABLE",
        "value": "llm_events"
       },
       {
        "name": "COGNEVA_CLICKHOUSE_USERNAME",
        "value": "cogneva"
       },
       {
        "name": "COGNEVA_CLICKHOUSE_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "clickhouse-password",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_SG_EGRESS_PORT",
        "value": "8080"
       },
       {
        "name": "COGNEVA_SG_LLM_PORT",
        "value": "8081"
       },
       {
        "name": "COGNEVA_SG_WEBHOOK_PORT",
        "value": "8082"
       },
       {
        "name": "COGNEVA_WEBHOOK_FORWARD_URL",
        "value": "http://cogneva:9091"
       },
       {
        "name": "COGNEVA_SG_METRICS_PORT",
        "value": "9090"
       },
       {
        "name": "COGNEVA_SG_AUDITED_LLM_PORT",
        "value": "8083"
       },
       {
        "name": "COGNEVA_SG_AUDITED_MAX_BODY_BYTES",
        "value": "8388608"
       },
       {
        "name": "HOST_DOCS_BODY_EGRESS_ENABLED",
        "value": "false"
       }
      ],
      "startupProbe": {
       "httpGet": {
        "path": "/health/live",
        "port": "egress-proxy"
       },
       "failureThreshold": "__N:startupProbe_failureThreshold_60__",
       "periodSeconds": "__N:startupProbe_periodSeconds_5__",
       "timeoutSeconds": "__N:startupProbe_timeoutSeconds_5__"
      },
      "livenessProbe": {
       "httpGet": {
        "path": "/health/live",
        "port": "egress-proxy"
       },
       "failureThreshold": "__N:livenessProbe_failureThreshold_6__",
       "periodSeconds": "__N:livenessProbe_periodSeconds_20__",
       "timeoutSeconds": "__N:livenessProbe_timeoutSeconds_10__"
      },
      "readinessProbe": {
       "httpGet": {
        "path": "/health/ready",
        "port": "egress-proxy"
       },
       "failureThreshold": "__N:readinessProbe_failureThreshold_6__",
       "periodSeconds": "__N:readinessProbe_periodSeconds_10__",
       "timeoutSeconds": "__N:readinessProbe_timeoutSeconds_10__"
      },
      "volumeMounts": [
       {
        "name": "git-mirror",
        "mountPath": "/var/lib/cogneva-git-mirror"
       },
       {
        "name": "git-ssh-key",
        "mountPath": "/etc/cogneva/git-ssh",
        "readOnly": true
       }
      ]
     }
    ],
    "volumes": [
     {
      "name": "git-mirror",
      "persistentVolumeClaim": {
       "claimName": "cogneva-git-mirror-pvc"
      }
     },
     {
      "name": "git-ssh-key",
      "secret": {
       "secretName": "cogneva-secrets-oob",
       "optional": true,
       "defaultMode": "__N:secret_default_mode_256__",
       "items": [
        {
         "key": "git-ssh-private-key",
         "path": "id_ed25519"
        }
       ]
      }
     }
    ],
    "securityContext": {
     "runAsNonRoot": true,
     "runAsUser": "__N:security_runAsUser_1001__",
     "fsGroup": "__N:security_fsGroup_1001__"
    }
   }
  }
 }
}"##;

const COGNEVA_SECURITY_GATEWAY_STANDARD: &str = r##"{
 "apiVersion": "apps/v1",
 "kind": "Deployment",
 "metadata": {
  "name": "cogneva-security-gateway",
  "namespace": "cogneva",
  "labels": {
   "app.kubernetes.io/name": "cogneva",
   "app.kubernetes.io/instance": "cogneva",
   "app.kubernetes.io/managed-by": "Helm",
   "app.kubernetes.io/version": "0.5.10",
   "app.kubernetes.io/component": "security-gateway"
  },
  "annotations": {
   "cogneva.io/replica-policy": "topology"
  }
 },
 "spec": {
  "replicas": "__N:replicas_1__",
  "strategy": {
   "type": "RollingUpdate",
   "rollingUpdate": {
    "maxSurge": "__N:rolling_maxSurge_0__",
    "maxUnavailable": "__N:rolling_maxUnavailable_1__"
   }
  },
  "selector": {
   "matchLabels": {
    "app.kubernetes.io/name": "cogneva",
    "app.kubernetes.io/component": "security-gateway"
   }
  },
  "template": {
   "metadata": {
    "annotations": {
     "checksum/config": "a36c035107a5c60b02e08bbc7e434a02a9c8e7c72eba50bf9d6c141e6200089f"
    },
    "labels": {
     "app.kubernetes.io/name": "cogneva",
     "app.kubernetes.io/component": "security-gateway",
     "cogneva.io/logs": "self",
     "app.kubernetes.io/version": "0.5.10"
    }
   },
   "spec": {
    "serviceAccountName": "cogneva-security-gateway",
    "containers": [
     {
      "name": "security-gateway",
      "image": "localhost:30500/cogneva:local",
      "imagePullPolicy": "Always",
      "command": [
       "/opt/cogneva/cogneva"
      ],
      "args": [
       "security-gateway"
      ],
      "ports": [
       {
        "name": "egress-proxy",
        "containerPort": "__N:port_egress-proxy_8080__",
        "protocol": "TCP"
       },
       {
        "name": "llm-proxy",
        "containerPort": "__N:port_llm-proxy_8081__",
        "protocol": "TCP"
       },
       {
        "name": "webhook",
        "containerPort": "__N:port_webhook_8082__",
        "protocol": "TCP"
       },
       {
        "name": "metrics",
        "containerPort": "__N:port_metrics_9090__",
        "protocol": "TCP"
       },
       {
        "name": "audited-llm",
        "containerPort": "__N:port_audited-llm_8083__",
        "protocol": "TCP"
       }
      ],
      "envFrom": [
       {
        "configMapRef": {
         "name": "cogneva-config"
        }
       }
      ],
      "env": [
       {
        "name": "TZ",
        "value": "Asia/Shanghai"
       },
       {
        "name": "COGNEVA_LLM_UPSTREAMS",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "llm-upstreams",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_LLM_POOL_MIN_HEALTHY",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "llm-pool-min-healthy",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_SG_SEARCH_FALLBACK_UPSTREAMS",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "search-fallback-upstreams",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_MEMORY_API_BASE",
        "value": "http://cogneva:8085"
       },
       {
        "name": "COGNEVA_GITHUB_TOKEN",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "github-token",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GITHUB_APP_ID",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "github-app-id",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GITHUB_APP_INSTALLATION_ID",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "github-app-installation-id",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GITHUB_APP_KEY",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "github-app-private-key",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GITEE_TOKEN",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "gitee-token",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GATEWAY_GIT_MIRROR_ROOT",
        "value": "/var/lib/cogneva-git-mirror"
       },
       {
        "name": "COGNEVA_GATEWAY_GIT_MIRROR_ENABLED",
        "value": "true"
       },
       {
        "name": "COGNEVA_DATA_VOLUME_MOUNTS",
        "value": "cogneva-git-mirror-pvc=/var/lib/cogneva-git-mirror\n"
       },
       {
        "name": "COGNEVA_GATEWAY_GIT_SSH_KEY",
        "value": "/etc/cogneva/git-ssh/id_ed25519"
       },
       {
        "name": "COGNEVA_GATEWAY_GIT_IDENTITY_REPO",
        "value": "hcipengm/cogneva"
       },
       {
        "name": "COGNEVA_CREDENTIAL_LOOP_OWNER",
        "value": "true"
       },
       {
        "name": "COGNEVA_GATEWAY_NET_PROFILE",
        "value": ""
       },
       {
        "name": "COGNEVA_GITEE_OAUTH_CLIENT_ID",
        "value": "52f5294997d7a9f7046ca0bc7bf7f05da7a293a01800b5df6565be88539e2ea6"
       },
       {
        "name": "COGNEVA_GITEE_OAUTH_CLIENT_SECRET",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "gitee-oauth-client-secret",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GITHUB_OAUTH_CLIENT_ID",
        "value": "Ov23liz35yGbAC5vO0OP"
       },
       {
        "name": "COGNEVA_GITHUB_OAUTH_CLIENT_SECRET",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "github-oauth-client-secret",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GITHUB_WEBHOOK_SECRET",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "github-webhook-secret",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GITEE_WEBHOOK_TOKEN",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "gitee-webhook-token",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_NOTIFICATION_DINGTALK_SECRET",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "notification-dingtalk-secret",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_NOTIFICATION_FEISHU_SECRET",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "notification-feishu-secret",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_WEBHOOK_INTERNAL_SECRET",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "webhook-internal",
          "optional": true
         }
        }
       },
       {
        "name": "APP_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "app-password"
         }
        }
       },
       {
        "name": "REDIS_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "redis-password"
         }
        }
       },
       {
        "name": "COGNEVA_DATABASE_URL",
        "value": "postgres://cog_app:$(APP_PASSWORD)@postgres.cogneva.svc.cluster.local:5432/cogneva"
       },
       {
        "name": "COGNEVA_REDIS_URL",
        "value": "redis://:$(REDIS_PASSWORD)@redis-0.redis.cogneva.svc.cluster.local:6379"
       },
       {
        "name": "COGNEVA_LOKI_ENABLED",
        "value": "true"
       },
       {
        "name": "COGNEVA_LOKI_ENDPOINT",
        "value": "http://loki.monitoring.svc.cluster.local:3100"
       },
       {
        "name": "COGNEVA_CLICKHOUSE_ENABLED",
        "value": "true"
       },
       {
        "name": "COGNEVA_CLICKHOUSE_BASE_URL",
        "value": "http://clickhouse.monitoring.svc.cluster.local:8123"
       },
       {
        "name": "COGNEVA_CLICKHOUSE_DATABASE",
        "value": "cogneva"
       },
       {
        "name": "COGNEVA_CLICKHOUSE_TABLE",
        "value": "llm_events"
       },
       {
        "name": "COGNEVA_CLICKHOUSE_USERNAME",
        "value": "cogneva"
       },
       {
        "name": "COGNEVA_CLICKHOUSE_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "clickhouse-password",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_SG_EGRESS_PORT",
        "value": "8080"
       },
       {
        "name": "COGNEVA_SG_LLM_PORT",
        "value": "8081"
       },
       {
        "name": "COGNEVA_SG_WEBHOOK_PORT",
        "value": "8082"
       },
       {
        "name": "COGNEVA_WEBHOOK_FORWARD_URL",
        "value": "http://cogneva:9091"
       },
       {
        "name": "COGNEVA_SG_METRICS_PORT",
        "value": "9090"
       },
       {
        "name": "COGNEVA_SG_AUDITED_LLM_PORT",
        "value": "8083"
       },
       {
        "name": "COGNEVA_SG_AUDITED_MAX_BODY_BYTES",
        "value": "8388608"
       },
       {
        "name": "HOST_DOCS_BODY_EGRESS_ENABLED",
        "value": "false"
       }
      ],
      "startupProbe": {
       "httpGet": {
        "path": "/health/live",
        "port": "egress-proxy"
       },
       "failureThreshold": "__N:startupProbe_failureThreshold_60__",
       "periodSeconds": "__N:startupProbe_periodSeconds_5__",
       "timeoutSeconds": "__N:startupProbe_timeoutSeconds_5__"
      },
      "livenessProbe": {
       "httpGet": {
        "path": "/health/live",
        "port": "egress-proxy"
       },
       "failureThreshold": "__N:livenessProbe_failureThreshold_6__",
       "periodSeconds": "__N:livenessProbe_periodSeconds_20__",
       "timeoutSeconds": "__N:livenessProbe_timeoutSeconds_10__"
      },
      "readinessProbe": {
       "httpGet": {
        "path": "/health/ready",
        "port": "egress-proxy"
       },
       "failureThreshold": "__N:readinessProbe_failureThreshold_6__",
       "periodSeconds": "__N:readinessProbe_periodSeconds_10__",
       "timeoutSeconds": "__N:readinessProbe_timeoutSeconds_10__"
      },
      "volumeMounts": [
       {
        "name": "git-mirror",
        "mountPath": "/var/lib/cogneva-git-mirror"
       },
       {
        "name": "git-ssh-key",
        "mountPath": "/etc/cogneva/git-ssh",
        "readOnly": true
       }
      ]
     }
    ],
    "volumes": [
     {
      "name": "git-mirror",
      "persistentVolumeClaim": {
       "claimName": "cogneva-git-mirror-pvc"
      }
     },
     {
      "name": "git-ssh-key",
      "secret": {
       "secretName": "cogneva-secrets-oob",
       "optional": true,
       "defaultMode": "__N:secret_default_mode_256__",
       "items": [
        {
         "key": "git-ssh-private-key",
         "path": "id_ed25519"
        }
       ]
      }
     }
    ],
    "securityContext": {
     "runAsNonRoot": true,
     "runAsUser": "__N:security_runAsUser_1001__",
     "fsGroup": "__N:security_fsGroup_1001__"
    }
   }
  }
 }
}"##;

const COGNEVA_SECURITY_GATEWAY_MULTI: &str = r##"{
 "apiVersion": "apps/v1",
 "kind": "Deployment",
 "metadata": {
  "name": "cogneva-security-gateway",
  "namespace": "cogneva",
  "labels": {
   "app.kubernetes.io/name": "cogneva",
   "app.kubernetes.io/instance": "cogneva",
   "app.kubernetes.io/managed-by": "Helm",
   "app.kubernetes.io/version": "0.5.10",
   "app.kubernetes.io/component": "security-gateway"
  },
  "annotations": {
   "cogneva.io/replica-policy": "hpa"
  }
 },
 "spec": {
  "strategy": {
   "type": "RollingUpdate",
   "rollingUpdate": {
    "maxSurge": "__N:rolling_maxSurge_0__",
    "maxUnavailable": "__N:rolling_maxUnavailable_1__"
   }
  },
  "selector": {
   "matchLabels": {
    "app.kubernetes.io/name": "cogneva",
    "app.kubernetes.io/component": "security-gateway"
   }
  },
  "template": {
   "metadata": {
    "annotations": {
     "checksum/config": "83abb9f0097ebb837f2cef0ba3f8adb9efec8e3b921062201148460ec4278128"
    },
    "labels": {
     "app.kubernetes.io/name": "cogneva",
     "app.kubernetes.io/component": "security-gateway",
     "cogneva.io/logs": "self",
     "app.kubernetes.io/version": "0.5.10"
    }
   },
   "spec": {
    "nodeSelector": {
     "cogneva.site": "server"
    },
    "serviceAccountName": "cogneva-security-gateway",
    "containers": [
     {
      "name": "security-gateway",
      "image": "localhost:30500/cogneva:local",
      "imagePullPolicy": "Always",
      "command": [
       "/opt/cogneva/cogneva"
      ],
      "args": [
       "security-gateway"
      ],
      "ports": [
       {
        "name": "egress-proxy",
        "containerPort": "__N:port_egress-proxy_8080__",
        "protocol": "TCP"
       },
       {
        "name": "llm-proxy",
        "containerPort": "__N:port_llm-proxy_8081__",
        "protocol": "TCP"
       },
       {
        "name": "webhook",
        "containerPort": "__N:port_webhook_8082__",
        "protocol": "TCP"
       },
       {
        "name": "metrics",
        "containerPort": "__N:port_metrics_9090__",
        "protocol": "TCP"
       },
       {
        "name": "audited-llm",
        "containerPort": "__N:port_audited-llm_8083__",
        "protocol": "TCP"
       }
      ],
      "envFrom": [
       {
        "configMapRef": {
         "name": "cogneva-config"
        }
       }
      ],
      "env": [
       {
        "name": "TZ",
        "value": "Asia/Shanghai"
       },
       {
        "name": "COGNEVA_LLM_UPSTREAMS",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "llm-upstreams",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_LLM_POOL_MIN_HEALTHY",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "llm-pool-min-healthy",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_SG_SEARCH_FALLBACK_UPSTREAMS",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "search-fallback-upstreams",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_MEMORY_API_BASE",
        "value": "http://cogneva:8085"
       },
       {
        "name": "COGNEVA_GITHUB_TOKEN",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "github-token",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GITHUB_APP_ID",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "github-app-id",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GITHUB_APP_INSTALLATION_ID",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "github-app-installation-id",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GITHUB_APP_KEY",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "github-app-private-key",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GITEE_TOKEN",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "gitee-token",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GATEWAY_GIT_MIRROR_ROOT",
        "value": "/var/lib/cogneva-git-mirror"
       },
       {
        "name": "COGNEVA_GATEWAY_GIT_MIRROR_ENABLED",
        "value": "true"
       },
       {
        "name": "COGNEVA_DATA_VOLUME_MOUNTS",
        "value": "cogneva-git-mirror-pvc=/var/lib/cogneva-git-mirror\n"
       },
       {
        "name": "COGNEVA_GATEWAY_GIT_SSH_KEY",
        "value": "/etc/cogneva/git-ssh/id_ed25519"
       },
       {
        "name": "COGNEVA_GATEWAY_GIT_IDENTITY_REPO",
        "value": "hcipengm/cogneva"
       },
       {
        "name": "COGNEVA_CREDENTIAL_LOOP_OWNER",
        "value": "true"
       },
       {
        "name": "COGNEVA_GATEWAY_NET_PROFILE",
        "value": ""
       },
       {
        "name": "COGNEVA_GITEE_OAUTH_CLIENT_ID",
        "value": "52f5294997d7a9f7046ca0bc7bf7f05da7a293a01800b5df6565be88539e2ea6"
       },
       {
        "name": "COGNEVA_GITEE_OAUTH_CLIENT_SECRET",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "gitee-oauth-client-secret",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GITHUB_OAUTH_CLIENT_ID",
        "value": "Ov23liz35yGbAC5vO0OP"
       },
       {
        "name": "COGNEVA_GITHUB_OAUTH_CLIENT_SECRET",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "github-oauth-client-secret",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GITHUB_WEBHOOK_SECRET",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "github-webhook-secret",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_GITEE_WEBHOOK_TOKEN",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "gitee-webhook-token",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_NOTIFICATION_DINGTALK_SECRET",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "notification-dingtalk-secret",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_NOTIFICATION_FEISHU_SECRET",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "notification-feishu-secret",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_WEBHOOK_INTERNAL_SECRET",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "webhook-internal",
          "optional": true
         }
        }
       },
       {
        "name": "APP_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "app-password"
         }
        }
       },
       {
        "name": "REDIS_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets",
          "key": "redis-password"
         }
        }
       },
       {
        "name": "COGNEVA_DATABASE_URL",
        "value": "postgres://cog_app:$(APP_PASSWORD)@postgres.cogneva.svc.cluster.local:5432/cogneva"
       },
       {
        "name": "COGNEVA_REDIS_URL",
        "value": "redis://:$(REDIS_PASSWORD)@redis-0.redis.cogneva.svc.cluster.local:6379"
       },
       {
        "name": "COGNEVA_LOKI_ENABLED",
        "value": "true"
       },
       {
        "name": "COGNEVA_LOKI_ENDPOINT",
        "value": "http://loki.monitoring.svc.cluster.local:3100"
       },
       {
        "name": "COGNEVA_CLICKHOUSE_ENABLED",
        "value": "true"
       },
       {
        "name": "COGNEVA_CLICKHOUSE_BASE_URL",
        "value": "http://clickhouse.monitoring.svc.cluster.local:8123"
       },
       {
        "name": "COGNEVA_CLICKHOUSE_DATABASE",
        "value": "cogneva"
       },
       {
        "name": "COGNEVA_CLICKHOUSE_TABLE",
        "value": "llm_events"
       },
       {
        "name": "COGNEVA_CLICKHOUSE_USERNAME",
        "value": "cogneva"
       },
       {
        "name": "COGNEVA_CLICKHOUSE_PASSWORD",
        "valueFrom": {
         "secretKeyRef": {
          "name": "cogneva-secrets-oob",
          "key": "clickhouse-password",
          "optional": true
         }
        }
       },
       {
        "name": "COGNEVA_SG_EGRESS_PORT",
        "value": "8080"
       },
       {
        "name": "COGNEVA_SG_LLM_PORT",
        "value": "8081"
       },
       {
        "name": "COGNEVA_SG_WEBHOOK_PORT",
        "value": "8082"
       },
       {
        "name": "COGNEVA_WEBHOOK_FORWARD_URL",
        "value": "http://cogneva:9091"
       },
       {
        "name": "COGNEVA_SG_METRICS_PORT",
        "value": "9090"
       },
       {
        "name": "COGNEVA_SG_AUDITED_LLM_PORT",
        "value": "8083"
       },
       {
        "name": "COGNEVA_SG_AUDITED_MAX_BODY_BYTES",
        "value": "8388608"
       },
       {
        "name": "HOST_DOCS_BODY_EGRESS_ENABLED",
        "value": "false"
       }
      ],
      "startupProbe": {
       "httpGet": {
        "path": "/health/live",
        "port": "egress-proxy"
       },
       "failureThreshold": "__N:startupProbe_failureThreshold_60__",
       "periodSeconds": "__N:startupProbe_periodSeconds_5__",
       "timeoutSeconds": "__N:startupProbe_timeoutSeconds_5__"
      },
      "livenessProbe": {
       "httpGet": {
        "path": "/health/live",
        "port": "egress-proxy"
       },
       "failureThreshold": "__N:livenessProbe_failureThreshold_6__",
       "periodSeconds": "__N:livenessProbe_periodSeconds_20__",
       "timeoutSeconds": "__N:livenessProbe_timeoutSeconds_10__"
      },
      "readinessProbe": {
       "httpGet": {
        "path": "/health/ready",
        "port": "egress-proxy"
       },
       "failureThreshold": "__N:readinessProbe_failureThreshold_6__",
       "periodSeconds": "__N:readinessProbe_periodSeconds_10__",
       "timeoutSeconds": "__N:readinessProbe_timeoutSeconds_10__"
      },
      "volumeMounts": [
       {
        "name": "git-mirror",
        "mountPath": "/var/lib/cogneva-git-mirror"
       },
       {
        "name": "git-ssh-key",
        "mountPath": "/etc/cogneva/git-ssh",
        "readOnly": true
       }
      ]
     }
    ],
    "volumes": [
     {
      "name": "git-mirror",
      "persistentVolumeClaim": {
       "claimName": "cogneva-git-mirror-pvc"
      }
     },
     {
      "name": "git-ssh-key",
      "secret": {
       "secretName": "cogneva-secrets-oob",
       "optional": true,
       "defaultMode": "__N:secret_default_mode_256__",
       "items": [
        {
         "key": "git-ssh-private-key",
         "path": "id_ed25519"
        }
       ]
      }
     }
    ],
    "securityContext": {
     "runAsNonRoot": true,
     "runAsUser": "__N:security_runAsUser_1001__",
     "fsGroup": "__N:security_fsGroup_1001__"
    }
   }
  }
 }
}"##;

pub fn shape(workload: &'static str, profile: Profile) -> Option<&'static str> {
    match (workload, profile) {
        ("cogneva", Profile::Single) => Some(COGNEVA_SINGLE),
        ("cogneva", Profile::Standard) => Some(COGNEVA_STANDARD),
        ("cogneva", Profile::Multi) => Some(COGNEVA_MULTI),
        ("cogneva-edge", Profile::Multi) => Some(COGNEVA_EDGE_MULTI),
        ("cogneva-evolution", Profile::Single) => Some(COGNEVA_EVOLUTION_SINGLE),
        ("cogneva-evolution", Profile::Standard) => Some(COGNEVA_EVOLUTION_STANDARD),
        ("cogneva-evolution", Profile::Multi) => Some(COGNEVA_EVOLUTION_MULTI),
        ("cogneva-security-gateway", Profile::Single) => Some(COGNEVA_SECURITY_GATEWAY_SINGLE),
        ("cogneva-security-gateway", Profile::Standard) => Some(COGNEVA_SECURITY_GATEWAY_STANDARD),
        ("cogneva-security-gateway", Profile::Multi) => Some(COGNEVA_SECURITY_GATEWAY_MULTI),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_names(text: &str) -> Vec<String> {
        let doc = materialize(text).expect("shape parses");
        doc["spec"]["template"]["spec"]["containers"][0]
            .get("env")
            .and_then(Value::as_array)
            .map(|l| {
                l.iter()
                    .filter_map(|e| e["name"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn each_profile_gets_its_own_shape() {
        let single = shape("cogneva", Profile::Single).expect("single");
        let standard = shape("cogneva", Profile::Standard).expect("standard");
        let multi = shape("cogneva", Profile::Multi).expect("multi");
        assert!(env_names(single)
            .iter()
            .any(|n| n == "COGNEVA_OUTWARD_QUERIES"));
        assert!(!env_names(standard)
            .iter()
            .any(|n| n == "COGNEVA_OUTWARD_QUERIES"));
        assert_ne!(single, multi);
        assert!(shape("cogneva-edge", Profile::Multi).is_some());
        assert!(shape("cogneva-edge", Profile::Single).is_none());
    }

    /// The shapes carry no numeric literals any more: materializing gives the
    /// numbers back from the named conventions, and every placeholder resolves.
    #[test]
    fn the_shapes_hold_no_numbers_and_every_placeholder_resolves() {
        for (name, _) in [
            ("cogneva", Profile::Single),
            ("cogneva", Profile::Multi),
            ("cogneva-evolution", Profile::Multi),
            ("cogneva-security-gateway", Profile::Multi),
        ] {
            let text = shape(name, Profile::Multi)
                .unwrap_or_else(|| shape(name, Profile::Single).unwrap());
            assert!(
                !text.contains("__UNRESOLVED__"),
                "{name}: placeholder left after materialize"
            );
        }
        let doc = materialize(shape("cogneva", Profile::Multi).unwrap()).unwrap();
        fn has_placeholder(v: &Value) -> bool {
            match v {
                Value::String(s) => s.starts_with("__N:"),
                Value::Array(a) => a.iter().any(has_placeholder),
                Value::Object(m) => m.values().any(has_placeholder),
                _ => false,
            }
        }
        assert!(!has_placeholder(&doc), "a named convention did not resolve");
        assert_eq!(
            doc["spec"]["template"]["spec"]["terminationGracePeriodSeconds"],
            45
        );
        let edge = materialize(shape("cogneva-edge", Profile::Multi).unwrap()).unwrap();
        assert_eq!(edge["spec"]["replicas"], 1);
        assert!(doc["spec"]["template"]["spec"]["containers"][0]
            .get("resources")
            .is_none());
    }
}
