//! The application front roles: `cogneva` (gateway) and `cogneva-edge` (A45).
//!
//! Their container bodies live beside the renderer as data; the delivery
//! supplies the single image input and the namespace. The edge exists only in
//! the multi-site profile. Every cogneva-code container takes `inputs.image`.

use super::{security_gateway::set_images, Inputs, Profile, RenderError};
use serde_json::{json, Value};

const GATEWAY_SHAPE: &str = r##"{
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
    "maxSurge": 1,
    "maxUnavailable": 0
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
    "terminationGracePeriodSeconds": 45,
    "affinity": {
     "podAntiAffinity": {
      "preferredDuringSchedulingIgnoredDuringExecution": [
       {
        "weight": 100,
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
        "containerPort": 8080,
        "protocol": "TCP"
       },
       {
        "name": "webhook",
        "containerPort": 9091,
        "protocol": "TCP"
       },
       {
        "name": "internal",
        "containerPort": 8085,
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
       "failureThreshold": 1022,
       "periodSeconds": 5,
       "timeoutSeconds": 5
      },
      "livenessProbe": {
       "httpGet": {
        "path": "/health/live",
        "port": "http"
       },
       "failureThreshold": 6,
       "periodSeconds": 20,
       "timeoutSeconds": 10
      },
      "readinessProbe": {
       "httpGet": {
        "path": "/health/ready",
        "port": "http"
       },
       "failureThreshold": 6,
       "periodSeconds": 10,
       "timeoutSeconds": 10
      },
      "resources": {
       "requests": {
        "cpu": "230m",
        "memory": "1104Mi"
       },
       "limits": {
        "cpu": "4",
        "memory": "12Gi"
       }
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
     "runAsUser": 1001,
     "fsGroup": 1001
    }
   }
  }
 }
}"##;
const EDGE_SHAPE: &str = r##"{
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
  "replicas": 1,
  "strategy": {
   "type": "RollingUpdate",
   "rollingUpdate": {
    "maxSurge": 1,
    "maxUnavailable": 0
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
    "terminationGracePeriodSeconds": 45,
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
        "weight": 100,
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
        "containerPort": 8080,
        "protocol": "TCP"
       },
       {
        "name": "webhook",
        "containerPort": 9091,
        "protocol": "TCP"
       },
       {
        "name": "internal",
        "containerPort": 8085,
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
       "failureThreshold": 1022,
       "periodSeconds": 5,
       "timeoutSeconds": 5
      },
      "livenessProbe": {
       "httpGet": {
        "path": "/health/live",
        "port": "http"
       },
       "failureThreshold": 6,
       "periodSeconds": 20,
       "timeoutSeconds": 10
      },
      "readinessProbe": {
       "httpGet": {
        "path": "/health/ready",
        "port": "http"
       },
       "failureThreshold": 6,
       "periodSeconds": 10,
       "timeoutSeconds": 10
      },
      "resources": {
       "requests": {
        "cpu": "500m",
        "memory": "512Mi"
       },
       "limits": {
        "cpu": "2",
        "memory": "3Gi"
       }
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
     "runAsUser": 1001,
     "fsGroup": 1001
    }
   }
  }
 }
}"##;

fn shape(text: &str, inputs: &Inputs) -> Result<Value, RenderError> {
    let mut doc: Value = serde_json::from_str(text)
        .map_err(|e| RenderError::Stateful(format!("app workload shape: {e}")))?;
    doc["metadata"]["namespace"] = json!(inputs.namespace);
    set_images(&mut doc, &inputs.image);
    Ok(doc)
}

pub fn render(inputs: &Inputs) -> Result<Vec<Value>, RenderError> {
    let mut out = vec![shape(GATEWAY_SHAPE, inputs)?];
    if inputs.profile == Profile::Multi {
        out.push(shape(EDGE_SHAPE, inputs)?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::{fixture_limit_range, Inputs, Profile};
    use super::*;

    fn inputs(profile: Profile) -> Inputs {
        Inputs {
            namespace: "other-ns".into(),
            profile,
            ready_servers: 2,
            image: "registry.example.invalid/cogneva:main-abc123".into(),
            secrets_create: false,
            gateway_max_replicas: 2,
            security_gateway_max_replicas: 2,
            limit_range: fixture_limit_range(),
        }
    }

    #[test]
    fn the_front_roles_take_the_single_image_and_only_multi_has_the_edge() {
        let multi = render(&inputs(Profile::Multi)).unwrap();
        assert_eq!(multi.len(), 2);
        for doc in &multi {
            assert_eq!(doc["metadata"]["namespace"], "other-ns");
            for c in doc["spec"]["template"]["spec"]["containers"]
                .as_array()
                .unwrap()
            {
                assert_eq!(c["image"], "registry.example.invalid/cogneva:main-abc123");
            }
        }
        let single = render(&inputs(Profile::Single)).unwrap();
        assert_eq!(single.len(), 1);
        assert_eq!(single[0]["metadata"]["name"], "cogneva");
    }
}
