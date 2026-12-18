//! Generated deployment asset group — owned by the typed renderer.

use super::ObservabilityFile;

pub(super) const FILES: &[ObservabilityFile] = &[
    ObservabilityFile {
        path: r#"secret-keys-internal.yaml"#,
        contents: r#"apiVersion: v1
kind: Secret
metadata:
  name: cogneva-secrets
stringData:
  # readers: StatefulSet/postgres, Job/cogneva-db-role-bootstrap — 数据库自己与一次性的角色引导。业务进程不再读它；备份演练也不再读它——演练连库用的是 backup-password 那一份，cog_backup 自带 CREATEDB，够建它的一次性演练库，不必为此握超级用户位
  pg-password: ""
  # readers: Deployment/cogneva, Deployment/cogneva-edge, Deployment/cogneva-evolution, Deployment/evolution-standby, Deployment/cogneva-security-gateway, CronJob/cogneva-backup, CronJob/evolution-standby-reconcile, Job/cogneva-db-role-bootstrap, Job/cogneva-patroni-role-bootstrap — 业务进程连库；引导 Job 把它写进角色
  app-password: ""
  # readers: Job/cogneva-db-role-bootstrap, Job/cogneva-patroni-role-bootstrap, CronJob/cogneva-backup, CronJob/cogneva-backup-drill — 引导 Job 把它写进角色，备份演练连库
  backup-password: ""
  # readers: Job/cogneva-db-role-bootstrap, Job/cogneva-patroni-role-bootstrap, Deployment/cogneva-evolution, Deployment/evolution-standby, CronJob/cogneva-backup — 引导 Job 把它写进角色，变更验证连测试库
  test-password: ""
  # readers: Deployment/cogneva, Deployment/cogneva-edge, Deployment/cogneva-evolution, Deployment/evolution-standby, Deployment/cogneva-security-gateway, StatefulSet/redis, StatefulSet/redis-replica, Deployment/redis-sentinel, CronJob/cogneva-backup — 业务进程连缓存；网关的池状态跨进程信号走 Redis；redis 自用
  redis-password: ""
  # readers: Deployment/cogneva-security-gateway, Deployment/cogneva, Deployment/cogneva-edge, CronJob/cogneva-backup — 网关验完平台签名后附上内部 HMAC，主应用与边缘副本都验它
  webhook-internal: ""
  # readers: Deployment/cogneva, Deployment/cogneva-edge, CronJob/cogneva-backup — 主应用与边缘副本共用一个会话签名域，令牌在两侧互认
  jwt-secret: ""
  # readers: Deployment/cogneva-evolution, Deployment/evolution-standby, CronJob/cogneva-backup — 进化 Pod 自己的签名域，与主应用那份刻意不同源
  evolution-jwt-secret: ""
  # readers: Deployment/cogneva, Deployment/cogneva-edge, Deployment/cogneva-evolution, Deployment/evolution-standby, CronJob/cogneva-backup — 实例身份的规范来源；备份只取这一个键，不挂整片
  instance-fingerprint: ""
  # readers: Deployment/cogneva, Deployment/cogneva-edge, CronJob/cogneva-backup — 引导管理员登录的定长比对口令，装机唯一入口
  admin-password: ""
  # readers: Deployment/cogneva, Deployment/cogneva-edge, Deployment/cogneva-evolution, Deployment/evolution-standby, Deployment/meilisearch, CronJob/cogneva-backup — wiki 检索；meilisearch 自己启动要用
  meili-master-key: ""
  # readers: Deployment/cogneva, Deployment/cogneva-edge, Deployment/cogneva-evolution, Deployment/evolution-standby, StatefulSet/patroni, CronJob/cogneva-backup, CronJob/cogneva-backup-drill, CronJob/cogneva-registry-backup, CronJob/cogneva-pg-basebackup, CronJob/cogneva-backup-worker-copy, CronJob/cogneva-object-replicator — 对象存储 SigV4 签名
  s3-access-key: ""
  # readers: Deployment/cogneva, Deployment/cogneva-edge, Deployment/cogneva-evolution, Deployment/evolution-standby, StatefulSet/patroni, CronJob/cogneva-backup, CronJob/cogneva-backup-drill, CronJob/cogneva-registry-backup, CronJob/cogneva-pg-basebackup, CronJob/cogneva-backup-worker-copy, CronJob/cogneva-object-replicator — 对象存储 SigV4 签名
  s3-secret-key: ""
  # readers: CronJob/cogneva-backup, CronJob/cogneva-backup-drill — 备份包级加密口令；备份与演练用它加密/解密包
  backup-package-key: ""
  # readers: Deployment/seaweedfs, CronJob/cogneva-backup — 身份文件：唯一能同时携带 accessKey 与 secretKey 的形态，运行期挂成文件读
  seaweedfs-s3.json: ""
"#,
    },
    ObservabilityFile {
        path: r#"secret-keys-oob.yaml"#,
        contents: r#"apiVersion: v1
kind: Secret
metadata:
  name: cogneva-secrets-oob
stringData:
  # readers: Deployment/cogneva-security-gateway — LLM 通道唯一配置来源
  llm-upstreams: ""
  # readers: Deployment/cogneva-security-gateway — 与上游池同一次写入的第二个键；只被网关读
  llm-pool-min-healthy: ""
  # readers: Deployment/cogneva-security-gateway — /github/* 出口注入
  github-token: ""
  # readers: Deployment/cogneva-security-gateway — /gitee/* 出口注入
  gitee-token: ""
  # readers: Deployment/cogneva-security-gateway — 8082 验签
  github-webhook-secret: ""
  # readers: Deployment/cogneva-security-gateway — 8082 验签
  gitee-webhook-token: ""
  # readers: Deployment/cogneva-security-gateway — 授权码兑换只在网关进程内完成
  gitee-oauth-client-secret: ""
  # readers: Deployment/cogneva-security-gateway — 授权码兑换只在网关进程内完成
  github-oauth-client-secret: ""
  # readers: Deployment/cogneva-security-gateway — 出口签名（/v1/notification/sign）
  notification-dingtalk-secret: ""
  # readers: Deployment/cogneva-security-gateway — 出口签名（/v1/notification/sign）
  notification-feishu-secret: ""
  # readers: Deployment/cogneva-security-gateway — App bot 身份，缺则回退静态 token
  github-app-id: ""
  # readers: Deployment/cogneva-security-gateway — App bot 身份，缺则回退静态 token
  github-app-installation-id: ""
  # readers: Deployment/cogneva-security-gateway — App bot 身份，缺则回退静态 token
  github-app-private-key: ""
  # readers: Deployment/cogneva-security-gateway — SSH 兜底镜像，卷 items 映射成固定文件名
  git-ssh-private-key: ""
  # readers: Deployment/cogneva-security-gateway (api: crates/cog-gateway/src/git_identity.rs) — 自举把新公钥对应的私钥先落到这个待生效键，登记成功后再转正
  git-ssh-private-key-pending: ""
  # readers: Deployment/cogneva-security-gateway (api: crates/cog-gateway/src/contribution_admin.rs) — 续期循环跟着 Secret 的读权搬进了网关进程
  gitee-refresh-token: ""
  # readers: Deployment/cogneva-security-gateway — 只此一处读；放带外份是为了不让持内部份的每个业务 Pod 都能整体 get
  clickhouse-password: ""
  # readers: Deployment/cogneva-security-gateway — 检索/抓取后备池整份注入，未配置即空池
  search-fallback-upstreams: ""
"#,
    },
];
