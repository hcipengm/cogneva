//! `cogneva-security-gateway`, ported into the renderer (A45).
//!
//! The shape lives beside the renderer as data; the delivery supplies the one
//! image input and the namespace. Every container that runs cogneva code takes
//! `inputs.image` -- the single tag the delivery gate checks.

use super::{Inputs, RenderError};
use serde_json::{json, Value};

const SHAPE: &str = r##"{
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
    "maxSurge": 0,
    "maxUnavailable": 1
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
        "containerPort": 8080,
        "protocol": "TCP"
       },
       {
        "name": "llm-proxy",
        "containerPort": 8081,
        "protocol": "TCP"
       },
       {
        "name": "webhook",
        "containerPort": 8082,
        "protocol": "TCP"
       },
       {
        "name": "metrics",
        "containerPort": 9090,
        "protocol": "TCP"
       },
       {
        "name": "audited-llm",
        "containerPort": 8083,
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
       "failureThreshold": 60,
       "periodSeconds": 5,
       "timeoutSeconds": 5
      },
      "livenessProbe": {
       "httpGet": {
        "path": "/health/live",
        "port": "egress-proxy"
       },
       "failureThreshold": 6,
       "periodSeconds": 20,
       "timeoutSeconds": 10
      },
      "readinessProbe": {
       "httpGet": {
        "path": "/health/ready",
        "port": "egress-proxy"
       },
       "failureThreshold": 6,
       "periodSeconds": 10,
       "timeoutSeconds": 10
      },
      "resources": {
       "requests": {
        "cpu": "10m",
        "memory": "32Mi"
       },
       "limits": {
        "cpu": "500m",
        "memory": "512Mi"
       }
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
       "defaultMode": 256,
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
     "runAsUser": 1001,
     "fsGroup": 1001
    }
   }
  }
 }
}"##;

/// Set every cogneva-code container (containers and initContainers) to the one
/// image input. Third-party images are left untouched.
pub(crate) fn set_images(doc: &mut Value, image: &str) {
    let Some(spec) = doc.pointer_mut("/spec/template/spec") else {
        return;
    };
    for key in ["containers", "initContainers"] {
        if let Some(list) = spec.get_mut(key).and_then(Value::as_array_mut) {
            for c in list {
                if let Some(img) = c.get("image").and_then(Value::as_str) {
                    if img
                        .rsplit('/')
                        .next()
                        .unwrap_or(img)
                        .starts_with("cogneva:")
                    {
                        c["image"] = json!(image);
                    }
                }
            }
        }
    }
}

pub fn render(inputs: &Inputs) -> Result<Value, RenderError> {
    let mut doc: Value = serde_json::from_str(SHAPE)
        .map_err(|e| RenderError::Stateful(format!("security-gateway shape: {e}")))?;
    doc["metadata"]["namespace"] = json!(inputs.namespace);
    set_images(&mut doc, &inputs.image);
    Ok(doc)
}

#[cfg(test)]
mod tests {
    use super::super::{fixture_limit_range, Inputs, Profile};
    use super::*;

    fn inputs() -> Inputs {
        Inputs {
            namespace: "other-ns".into(),
            profile: Profile::Multi,
            ready_servers: 2,
            image: "registry.example.invalid/cogneva:main-abc123".into(),
            secrets_create: false,
            gateway_max_replicas: 2,
            security_gateway_max_replicas: 2,
            limit_range: fixture_limit_range(),
        }
    }

    #[test]
    fn the_container_takes_the_single_image_input_and_the_namespace() {
        let doc = render(&inputs()).unwrap();
        assert_eq!(doc["kind"], "Deployment");
        assert_eq!(doc["metadata"]["name"], "cogneva-security-gateway");
        assert_eq!(doc["metadata"]["namespace"], "other-ns");
        let c = &doc["spec"]["template"]["spec"]["containers"][0];
        assert_eq!(c["image"], "registry.example.invalid/cogneva:main-abc123");
        let mut again = doc.clone();
        set_images(&mut again, "registry.example.invalid/cogneva:main-abc123");
        assert_eq!(again, doc, "setting the same image is idempotent");
    }
}
