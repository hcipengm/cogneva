//! `cogneva-evolution`, ported into the renderer (A45), including its init
//! container `seed-source`. Both containers take the single image input.

use super::{security_gateway::set_images, Inputs, RenderError};
use serde_json::{json, Value};

const SHAPE: &str = r##"{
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
    "terminationGracePeriodSeconds": 45,
    "securityContext": {
     "runAsUser": 0,
     "runAsGroup": 0,
     "fsGroup": 0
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
       "runAsUser": 0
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
        "containerPort": 8080,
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
      ],
      "resources": {
       "limits": {
        "cpu": "8",
        "memory": "16Gi"
       },
       "requests": {
        "cpu": "2050m",
        "memory": "3408Mi"
       }
      }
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

pub fn render(inputs: &Inputs) -> Result<Value, RenderError> {
    let mut doc: Value = serde_json::from_str(SHAPE)
        .map_err(|e| RenderError::Stateful(format!("evolution shape: {e}")))?;
    doc["metadata"]["namespace"] = json!(inputs.namespace);
    set_images(&mut doc, &inputs.image);
    Ok(doc)
}

#[cfg(test)]
mod tests {
    use super::super::{fixture_limit_range, Inputs, Profile};
    use super::*;

    #[test]
    fn init_and_main_containers_both_take_the_single_image_input() {
        let inputs = Inputs {
            namespace: "other-ns".into(),
            profile: Profile::Multi,
            ready_servers: 2,
            image: "registry.example.invalid/cogneva:main-abc123".into(),
            secrets_create: false,
            gateway_max_replicas: 2,
            security_gateway_max_replicas: 2,
            limit_range: fixture_limit_range(),
        };
        let doc = render(&inputs).unwrap();
        let pod = &doc["spec"]["template"]["spec"];
        assert_eq!(pod["containers"][0]["name"], "cogneva");
        assert_eq!(
            pod["containers"][0]["image"],
            "registry.example.invalid/cogneva:main-abc123"
        );
        assert_eq!(pod["initContainers"][0]["name"], "seed-source");
        assert_eq!(
            pod["initContainers"][0]["image"],
            "registry.example.invalid/cogneva:main-abc123"
        );
        assert_eq!(doc["metadata"]["namespace"], "other-ns");
    }
}
