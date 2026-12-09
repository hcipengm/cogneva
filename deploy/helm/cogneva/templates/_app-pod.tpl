{{/*
The pod template the application's front roles share (gateway and the
worker-site edge replica). One definition rather than two copies: the
edge differs only in its name, its component label and where it is
scheduled, and a second copy of this body would drift on the first env or
volume added to one side.

Parameters: `root` (the chart context) and `component` (the
`app.kubernetes.io/component` label this role is filed under). The edge
role is additionally pinned to the worker site: it serves local reads and
sends writes back over the tunnel to the stateful side.
*/}}
{{- define "cogneva.appPodTemplate" }}
{{- $ := .root }}
{{- $component := .component }}
    metadata:
      annotations:
        # 配置内容变了，Pod 模板必须跟着变，否则 Deployment 不滚动：卷里的文件会被
        # kubelet 更新，进程却还按启动时读到的那份配置跑，而 `helm upgrade` 的读数
        # 一切正常。2026-10-20 演练装实测过两个方向——升级只改 ConfigMap 时主应用
        # 一直用旧配置，回滚只改 ConfigMap 时进程仍用新配置。指纹同时覆盖 env 那份
        # cogneva-config（通知/告警出口地址在那里），只哈希卷里那份会让「配好地址但
        # 不重启」永远挂不上出口。
        checksum/config: {{ include "cogneva.configChecksum" $ }}
      labels:
        app.kubernetes.io/name: cogneva
        app.kubernetes.io/component: {{ $component }}
        cogneva.io/logs: self
        app.kubernetes.io/version: {{ $.Chart.AppVersion | quote }}
    spec:
      {{- include "cogneva.placement" (dict "root" $ "class" "stateless") | nindent 6 }}
      serviceAccountName: cogneva
      {{- /* 关停面唯一的数：kubelet 到点 SIGKILL。进程的排空预算由它减去收尾余量算出
      （见 cogneva.drainBudgetEnv），所以「宽限短于预算」不是两个值之间的约定，而是
      同一格算出来的两段——排空永远在宽限期用完之前结束。 */}}
      terminationGracePeriodSeconds: {{ $.Values.shutdown.terminationGraceSeconds }}
      affinity:
        podAntiAffinity:
          preferredDuringSchedulingIgnoredDuringExecution:
            {{- /* lit: 100 fixed — a single backend carries all the traffic, so there is no split to tune */}}
            - weight: 100
              podAffinityTerm:
                labelSelector:
                  matchExpressions:
                    - key: app.kubernetes.io/name
                      operator: In
                      values:
                        - cogneva
                topologyKey: kubernetes.io/hostname
      containers:
        - name: cogneva
          image: {{ include "cogneva.image" $ }}
          imagePullPolicy: {{ $.Values.image.pullPolicy }}
          ports:
            - name: http
              containerPort: {{ $.Values.gateway.httpPort }}
              protocol: TCP
            # 网关验签后的 webhook 转发入口（cogneva.json github_integration.webhook.port）
            - name: webhook
              containerPort: {{ $.Values.gateway.webhookPort }}
              protocol: TCP
            # 零凭证的集群内面（cogneva.json gateway.internal_port）：只挂 memory 的
            # 归档写与 Raw 读。跑 squad 的 Pod 手里没有凭证，主 API 上那几条按角色判
            # 它永远进不来，所以这几条另挂一个端口，判据交给网络策略。
            - name: internal
              containerPort: {{ $.Values.gateway.internalPort }}
              protocol: TCP
          envFrom:
            - configMapRef:
                name: cogneva-config
          env:
            {{- include "cogneva.timeEnv" $ | nindent 12 }}
            {{- include "cogneva.drainBudgetEnv" $ | nindent 12 }}
            {{- if $.Values.evolution.buildGate.enabled }}
            # 槽目录只有一处设置。这个键在 cogneva-evolution-config 里，而本 Pod 的
            # envFrom 只取 cogneva-config——不在这里给一遍，两个 Pod 就各读各的默认值，
            # 定制过路径的部署上页面读的是一个空目录。
            - name: COGNEVA_BUILD_GATE_LOCK_DIR
              value: {{ $.Values.evolution.buildGate.lockDir | quote }}
            {{- end }}
            # LLM 与代码平台凭证只注入安全网关，主应用零持有、经网关代理访问。
            # 连库用的是 cog_app，不是上面那个实例超级用户：注入到任意一条 SQL 里的
            # 东西，拿到的是 cogneva 库的读写，不是整台实例。
            - name: APP_PASSWORD
              valueFrom:
                secretKeyRef:
                  name: cogneva-secrets
                  key: app-password
            # Redis 认证：cogneva.json 的 dag_executor.redis_url 经 ${REDIS_PASSWORD} 插值
            - name: REDIS_PASSWORD
              valueFrom:
                secretKeyRef:
                  name: cogneva-secrets
                  key: redis-password
            - name: COGNEVA_DATABASE_URL
              value: {{ printf "postgres://cog_app:$(APP_PASSWORD)@postgres.%s.svc.cluster.local:%d/cogneva" (include "cogneva.namespace" $) (int $.Values.backends.postgres.port) | quote }}
            # 引导管理员（admin）的登录口令：装机时随机生成、只从 Secret 注入。
            # optional：这份清单先于 Secret 键存在时也要能起；缺键等于「没开这扇门」，
            # 登录退回用户库，而不是把 Pod 卡在 ContainerCreating。
            - name: COGNEVA_ADMIN_PASSWORD
              valueFrom:
                secretKeyRef:
                  name: cogneva-secrets
                  key: admin-password
                  optional: true
            # 本部署的名字：样本日志的容量与容量判定是**每个部署自己的声明**，
            # 而它们落在共用表里。不署名时读到的是「最后写的那家」——置 0（不清理）
            # 的部署照样报出旁边那家声明的数。取部署名而不是 Pod 名：gauge 每个
            # series 的最新一行永不回收，随滚动变化的名字等于每次滚动多一行永久地板。
            # 也不能取 Pod 标签 `app.kubernetes.io/name`：那是**应用**名，本集群上
            # 它这一个是七个工作负载共用的（安全网关、cluster-registry、沙箱执行器、
            # buildah、backup、mainline Job），拿它当部署名时那道「别家不许顶这一家
            # 的声明」的闸对它们全失效。这里的字面量必须等于本文件的 metadata.name
            # （判据 deploy/scripts/check-deployment-name-wiring.sh）。
            - name: COGNEVA_DEPLOYMENT_NAME
              value: {{ if eq $component "edge" }}cogneva-edge{{ else }}cogneva{{ end }}
            # 数据库卷的声明大小。保留回路的容量一侧：每张表按自己的实测每行
            # 字节（或每日写入字节）从这里分到的那份卷里算出目标，改卷只需改
            # 这个值；表的实测成本来自表自身的读数，二者每拍重算。
            - name: COGNEVA_DATABASE_STORAGE_BYTES
              value: {{ $.Values.backends.postgres.storage | quote }}
            # 观测事件日志的容量与读窗口。这条表只追加、且从没有过删除者，于是它的
            # 大小就是平台在线时长乘以事件速率——运维每天备份、演练每趟恢复的都是
            # 它。两个数是一对：容量是清理目标，读窗口是清理不许越过的线（历史事件
            # 读的就是最近这段，删进来等于让一个能答的查询静默缺一段）。属主由租约
            # 选举，不由这个标志钉死；置 0 = 本 Pod 不参与清理，只量大小。
            - name: COGNEVA_OBSERVABILITY_EVENT_MAX_ROWS
              value: {{ $.Values.observability.eventLog.maxRows | int | quote }}
            - name: COGNEVA_OBSERVABILITY_EVENT_READ_WINDOW_SECS
              value: {{ $.Values.observability.eventLog.readWindowSeconds | int | quote }}
            # 续跑点存储的容量。每轮巡检写一份新快照、把任务板指过去，然后才删
            # 被替下的那份——所以任务板是指针的唯一权威，其余都是残物。任务结束
            # 后最后那份没人删（任务板从不退役），于是这张表的大小是「活着的续跑点
            # 加上每个跑完过的任务的最后一份」。容量是清理目标；任务板指针是清理
            # 不许越过的那条线——删掉指针指着的那份等于让这个任务再也续不上，而
            # 指针还在。属主由租约选举；置 0 = 本 Pod 不参与清理。
            - name: COGNEVA_CHECKPOINT_MAX_ROWS
              value: {{ $.Values.checkpointStore.maxRows | int | quote }}
            # 提示词留底（gateway_llm_exchange）的保留期。保底的是「一次调用到底发了
            # 什么、回来什么」这件事后能答而不必再买一次；成本由单次正文大小决定，
            # 所以只按时间封顶。清理循环跑在主应用里而不是网关里——网关每次滚动都重启，
            # 用它启动时删一遍是把「多久删一次」绑在部署习惯上。这个数会被循环发布成
            # gateway_llm_exchange_keep_seconds，告警拿它和最老一行的年龄比，所以界跟着
            # 这里走。1 以下退回 30。
            - name: COGNEVA_LLM_EXCHANGE_KEEP_DAYS
              value: {{ $.Values.llmExchangeRetention.keepDays | int | quote }}
            # token 账（gateway_llm_usage）的逐次调用明细保留天数。这张表每次上游调用
            # 一行，每小时的折叠面把窗口汇总一次并长期保留——按时间封顶的是「哪次调用
            # 花了多少」这层明细。清理只删折叠面已覆盖到的行：折叠面是这个账的派生，删掉
            # 没被任何窗口汇总过的行等于抹掉那份花费的唯一副本，聚合会永远把那小时报成
            # 静默、也没有东西能重算。折叠面下界不够老时，清理把删不动的那部分发布成
            # cogneva_llm_usage_uncovered_rows，告警拿它和最老那行的年龄配对判。
            # 1 以下退回 30。
            - name: COGNEVA_LLM_USAGE_KEEP_DAYS
              value: {{ $.Values.llmUsageRetention.keepDays | int | quote }}
            # 本进程的花费属于哪个环境。token 账按这条轴回答「哪个环境烧的」，
            # 与 actor 轴（哪个组件烧的）正交——同一个组件在多个环境里跑，两个
            # 问题互不蕴含。控制面自己驱动平台的任务池，所以是 gateway_pool；
            # WebUI 聊天那两条路径上有人在等，由代码就地改判成 interactive。
            # 值的闭集在代码里，判据 deploy/scripts/check-llm-origin-wiring.sh。
            - name: COGNEVA_LLM_ORIGIN
              value: gateway_pool
            # 告警邮件出口的 SMTP 口令：凭证不进清单也不进 values，只认这个
            # Secret 键，缺省即不做鉴权。键由集群侧写入（与可观测栈安装脚本写
            # clickhouse-password 同形）。
            - name: COGNEVA_ALERTMANAGER_EMAIL_SMTP_PASSWORD
              valueFrom:
                secretKeyRef:
                  name: cogneva-secrets
                  key: smtp-password
                  optional: true
            # 面板推送的 Grafana 管理员口令：凭证不进清单也不进 values，只认这个
            # Secret 键。缺省即不推送——Grafana 对集群内的匿名只读仍在，但推送要
            # 管理员身份，没有口令就没有面板，而不是推一半。
            - name: COGNEVA_GRAFANA_PASSWORD
              valueFrom:
                secretKeyRef:
                  name: cogneva-secrets-oob
                  key: grafana-admin-password
                  optional: true
            # GitHub/Gitee API 与 git 传输走安全网关透传（凭证网关注入，本 Pod 零 token）。
            # 缺这三个 env 时 Provider 直连公网平台——集群仅网关在 egress 白名单内，直连必败。
            - name: COGNEVA_GITHUB_API_BASE
              value: {{ printf "http://cogneva-security-gateway:%d/github" (int $.Values.securityGateway.llmProxyPort) | quote }}
            - name: COGNEVA_GITEE_API_BASE
              value: {{ printf "http://cogneva-security-gateway:%d/gitee" (int $.Values.securityGateway.llmProxyPort) | quote }}
            # 通知机器人签名借用面：机器人报文要签名时向安全网关借一对
            # (timestamp, sign)，平台密钥不出网关。未配置＝这个部署不签名。
            - name: COGNEVA_NOTIFICATION_SIGN_BASE
              value: {{ printf "http://cogneva-security-gateway:%d" (int $.Values.securityGateway.llmProxyPort) | quote }}
            - name: COGNEVA_GIT_PROXY_BASE
              value: {{ printf "http://cogneva-security-gateway:%d/git" (int $.Values.securityGateway.llmProxyPort) | quote }}
            - name: COGNEVA_NATS_STREAM_REPLICAS
              value: {{ $.Values.backends.nats.streamReplicas | quote }}
            # 安装器实测出的更快上游（github / gitee）；landing 克隆按它排序，
            # 从本站裸仓拿不到时才回落到远端。ConfigMap 由安装器写，缺失即按
            # 主平台优先，不阻塞启动。
            - name: COGNEVA_GIT_CLONE_PREFERENCE
              valueFrom:
                configMapKeyRef:
                  name: cogneva-git-route
                  key: preferred
                  optional: true
            # 要按文档持续排产的那些面：值是一个 face 列表（id/repo/sop_path/
            # cadence_secs），它逐个说清去哪里读哪份文档。只认这个 Secret 键，值
            # 带外写入清单——面名与仓名是部署自己的事，公开树里一个都不出现。
            # 缺省即没有面要排产：loop 不启动、零出网，这段能力休眠。值解析不出来
            # 也按缺省处理，并被记为「配了但读不懂」而不是静默当作没配。
            - name: COGNEVA_TASK_FACE_SOURCES
              valueFrom:
                secretKeyRef:
                  name: cogneva-secrets
                  key: task-face-sources
                  optional: true
            # 内存 Raw 层的面：**每一次**工具调用的参数与整份结果都归档到这里
            # （不是只归档装不进窗口的那些），取引用也从这里读回（零凭证、落默认
            # 命名空间）。本进程自己那一份走**回环**进内部端口，不是主 API 的
            # 8080——8080 上那几条 memory 路由按角色判，零凭证的调用方恒吃 401。
            # 不经安全网关：那一面只代持外网凭证，与本调用无关。缺这个值＝归档
            # 未配置，记录的正文无处可存，读数里带 unconfigured 的原因。
            - name: COGNEVA_MEMORY_API_BASE
              value: {{ printf "http://127.0.0.1:%d" (int $.Values.gateway.internalPort) | quote }}
            # 容器自报的落点（`POST /api/v1/cluster/process-report`）：跑本镜像的每个
            # 容器把进程表推到这里，网关据此答「现在跑着什么」。与上一条同一个端口，
            # 走 Service 名而不是回环——多个副本各自上报自己，网关只留一份表。
            # 缺这个值，代码里的缺省把端口钉在出厂那个数上：改 values 挪
            # internalPort 之后 Service 与网络策略跟着走，上报却仍打到旧端口，而
            # 那在这条读数上与「这些容器没有进程」同形。
            - name: COGNEVA_PROCESS_REPORT_URL
              value: {{ printf "http://cogneva:%d/api/v1/cluster/process-report" (int $.Values.gateway.internalPort) | quote }}
            # 免费网页检索的后端（集群内 SearXNG）：本进程里的 agent 循环用它，
            # 与进化 Pod 同源同名，少一条就有一面的 `web_search` 用不了。
            - name: COGNEVA_WEB_SEARCH_BASE
              value: {{ include "cogneva.searxngBase" $ | quote }}
            # 出树去看的那几件事（`outward` 循环）：值是 {name, query,
            # cadence_secs?, max_items?} 的 JSON 列表。缺这个值＝不出去看，
            # 循环不启动、零出网；值读不懂同样不启动，并被记为「配了但读不懂」
            # 而不是静默当作没配。问的是上面那个 SearXNG，查询文本不出集群。
            {{- if $.Values.outward.queries }}
            - name: COGNEVA_OUTWARD_QUERIES
              value: {{ $.Values.outward.queries | toJson | quote }}
            {{- end }}
            # 检索的后备端点（安全网关的 /search-fallback 透传）：只在自建 SearXNG 一个
            # 引擎都没应答时才问。空值＝查询永不外发，这个部署选择的是「没有
            # 答案」而不是用别处冒充。
            {{- if $.Values.webSearch.fallbackBase }}
            - name: COGNEVA_WEB_SEARCH_FALLBACK_BASE
              value: {{ $.Values.webSearch.fallbackBase | quote }}
            {{- end }}
            # 网页抓取的渲染后端（集群内 Crawl4AI）：本进程里的 agent 循环用它。
            # 空值＝本进程读 HTML，客户端渲染的页面只能拿回空壳。
            {{- if $.Values.webFetch.enabled }}
            - name: COGNEVA_WEB_FETCH_BASE
              value: {{ include "cogneva.crawl4aiBase" $ | quote }}
            {{- end }}
            # git 身份自举的基线仓库（owner/name）。自举循环跑在**本进程**：
            # cogneva-secrets 的属主就是这里（WebUI 向导与贡献通道写同一份），
            # 而自举要的正是属主手里的三样东西——Secret 读写、到 GitHub 的
            # egress、以及滚安全网关的权限。少了这个值自举只剩"生成公钥挂到
            # WebUI"那一半，自动登记这一支永远不触发（值本身是共享的，见
            # values.yaml 的 gitIdentity）。业务调用仍零持有，经网关代理。
            - name: COGNEVA_GATEWAY_GIT_IDENTITY_REPO
              value: {{ $.Values.gitIdentity.repo | quote }}
            # webhook 验签在安全网关完成，本进程只验网关转发的内部 HMAC；
            # 未配置时事件入口不启动（fail-closed）。
            - name: COGNEVA_WEBHOOK_INTERNAL_SECRET
              valueFrom:
                secretKeyRef:
                  name: cogneva-secrets
                  key: webhook-internal
                  optional: true
            # JWT 签名密钥：安装时随机生成（init-secrets.sh / chart lookup）。
            # 缺失时进程生成一次性随机密钥，重启即全员登出，不会被已知弱密钥伪造。
            - name: COGNEVA_JWT_SECRET
              valueFrom:
                secretKeyRef:
                  name: cogneva-secrets
                  key: jwt-secret
                  optional: true
            # 实例身份指纹：身份的规范来源，安装期生成。缺省时进程回退到状态
            # 文件 / 机器指纹推导（单机场景行为不变）。
            - name: COGNEVA_INSTANCE_FINGERPRINT
              valueFrom:
                secretKeyRef:
                  name: cogneva-secrets
                  key: instance-fingerprint
                  optional: true
            # 数字员工的分组名：它进员工名字的哈希材料。主应用与进化两个进程
            # 在同一台机器上各跑一个 worker 池、槽位号相同，少了分组两个池会
            # 算出同名；它是清单里的字面量，所以滚动不会换名。与 evolution 那份
            # 必须不同源同值。
            - name: COGNEVA_AGENT_GROUP
              value: "main"
            # wiki 检索后端（Meilisearch）主密钥：cogneva.json 的
            # providers.wiki.options.api_key 经 ${MEILI_MASTER_KEY} 插值。必填——
            # /health 不鉴权，密钥错误只会在真正读写索引时才暴露，留空会把问题
            # 推迟到运行期，不如让 Pod 起不来。
            - name: MEILI_MASTER_KEY
              valueFrom:
                secretKeyRef:
                  name: cogneva-secrets
                  key: meili-master-key
            # 对象存储凭证：cogneva.json 的 providers.storage.options 经
            # ${S3_ACCESS_KEY} / ${S3_SECRET_KEY} 插值。必填——留空则后端拿空
            # 密钥签名，所有对象读写都是 403，且要到第一次写记忆才暴露。
            - name: S3_ACCESS_KEY
              valueFrom:
                secretKeyRef:
                  name: cogneva-secrets
                  key: s3-access-key
            - name: S3_SECRET_KEY
              valueFrom:
                secretKeyRef:
                  name: cogneva-secrets
                  key: s3-secret-key
            # 贡献通道：GitHub 设备流只用公开的 client_id（本流程无 client_secret）。
            # Gitee 授权码流程的应用凭证由安全网关代持，本进程经
            # COGNEVA_SECURITY_GATEWAY_BASE 借用（授权 URL 与授权码兑换都在网关侧），
            # 本 Pod 零持有 client_secret。那个端点与 Secret 写入的转发共用一条声明，
            # 都在共用的 cogneva-config 里（一份 env、一个来源），所以这里不再单独给。
            {{- with $.Values.contribution.githubOauthClientId }}
            - name: COGNEVA_GITHUB_OAUTH_CLIENT_ID
              value: {{ . | quote }}
            {{- end }}
            {{- with $.Values.contribution.giteeOauthRedirectUri }}
            - name: COGNEVA_GITEE_OAUTH_REDIRECT_URI
              value: {{ . | quote }}
            {{- end }}
            # GitOps 拉取端：poll 中央 bare 仓库（挂入 /host-git）的 evolution-release
            # 分支，L0 配置热更 / L1 金丝雀在本集群闭环。kubectl 不可用时关闭，避免空转报错。
            - name: COGNEVA_GITOPS_ENABLED
              value: {{ if $.Values.gitops.kubectlBin.enabled }}"true"{{ else }}"false"{{ end }}
            - name: COGNEVA_GITOPS_REPO_URL
              value: "/host-git"
            - name: COGNEVA_CLUSTER_NAME
              value: {{ $.Values.gitops.clusterName | quote }}
            - name: COGNEVA_GITOPS_METRICS_URL
              value: {{ printf "http://localhost:%d%s" (int $.Values.gateway.httpPort) $.Values.observability.metricsPath | quote }}
            # 数据卷占用只由写它的进程量得出来：目录型卷的"容量"是整个节点文件系统，
            # 声明量与实际占用之间没有任何东西对账。进程知道自己写哪个目录、不知道
            # 目录背后是哪张 PVC，所以由部署侧指名（与上面挂载的 claimName 同一个）。
            - name: COGNEVA_DATA_VOLUME_CLAIM
              value: "cogneva-data-pvc"
            {{- with $.Values.backup.packageKeySecret.name }}
            # 恢复端读的是**同一份**包级口令，来源也必须是同一个 Secret：`cogneva
            # restore` 就从这个 Pod 里跑（kubectl exec deploy/cogneva），它要解开的
            # 正是备份 Job 写出的那些包。只给写端、不给这里，配错的那一刻没有任何症状，
            # 症状要等到真的要从密文包恢复时才会出现——那是整套备份里最不该等的一刻，
            # 而且到那时已经不能回头重写今晚那份包了。三处注入（写包、演练、恢复）
            # 是同一份事实的三个读者，由一个 values 键同时打开或同时关掉。
            - name: COGNEVA_BACKUP_PACKAGE_KEY
              valueFrom:
                secretKeyRef:
                  name: {{ . | quote }}
                  key: {{ $.Values.backup.packageKeySecret.key | quote }}
            {{- end }}
            # 主应用是控制面，不是变更执行器：基础 cogneva.json 对全部 Pod 打开
            # self_evolution.enabled，若不在这里关掉执行器，本 Pod 会每轮跑进化
            # 循环 / 基线移植，与专用进化 worker 抢同一实例指纹、裸仓库与工作树
            # 根目录（"missing but already registered worktree" 永久失败）。置
            # false 后本 Pod 仍发布 admin 服务、仍跑上面这条集群侧 GitOps 拉取端。
            - name: COGNEVA_SELF_EVOLUTION_EXECUTOR_ENABLED
              value: "false"
            {{- if $.Values.modelWeights.enabled }}
            # 本地模型权重：目录本身就是下面挂进来的那个只读卷，值取自同一个
            # values 键，所以不会出现"挂了卷却还在别处找"或"要找却没有卷"。
            # 两个开关一起开：卷里放的正是这两份权重，而它们的加载都要走同一个
            # 离线目录。嵌入开启后 dense 与 sparse 两个 session 都建起来（混合
            # 检索的两半）；重排是查询侧精排那一步，它的消费者在 cog-wiki。
            # 这个 Pod **不能设 HF_HOME**：fastembed 的 hub 客户端优先它，设了就把
            # 权重目录带偏到别处，而失败读起来像"权重目录坏"，真因在环境里。
            - name: FASTEMBED_CACHE_DIR
              value: {{ $.Values.modelWeights.hostPath | quote }}
            - name: COGNEVA_MEMORY_LOAD_EMBEDDING_MODEL
              value: "true"
            - name: COGNEVA_MEMORY_LOAD_RERANKER_MODEL
              value: "true"
            {{- end }}
          startupProbe:
            httpGet:
              path: /health/live
              port: http
{{ toYaml $.Values.healthProbes.appStartup | indent 12 }}
          livenessProbe:
            httpGet:
              path: /health/live
              port: http
{{ toYaml $.Values.healthProbes.liveness | indent 12 }}
          readinessProbe:
            httpGet:
              path: /health/ready
              port: http
{{ toYaml $.Values.healthProbes.readiness | indent 12 }}
          resources:
            {{- toYaml $.Values.gateway.resources | nindent 12 }}
          volumeMounts:
            - name: data
              mountPath: /var/lib/sf-data
            # 应用数据落持久卷：identity.json 决定实例名，丢了就会随机器指纹重算，
            # 按实例命名的资源逐次遗留；数仓 / 策略 / 记忆 / 原始日志同在此目录。
            - name: app-data
              mountPath: /var/lib/cogneva-data
            - name: cogneva-json
              mountPath: /etc/cogneva
              readOnly: true
            - name: prompts
              mountPath: /etc/cogneva/prompts
              readOnly: true
            # GitOps 中央 bare 仓库（与进化部署同一 git-remote 卷）。主 Pod 只读
            # 克隆/fetch，沙盒推送端读写。
            - name: git-remote
              mountPath: /host-git
              readOnly: true
            {{- if $.Values.gitops.kubectlBin.enabled }}
            # 拉取端的 kubectl：K3s 是多调用二进制，argv[0]=kubectl 时就是 kubectl，
            # 版本与集群天然一致，零下载。
            - name: kubectl-bin
              mountPath: /usr/local/bin/kubectl
              readOnly: true
            {{- end }}
            {{- if $.Values.modelWeights.enabled }}
            # 权重只读：写出缓存目录的活由 deploy/scripts/fetch-model-weights.sh 在
            # 宿主上做，Pod 里没有任何东西需要写它。
            - name: model-weights
              mountPath: {{ $.Values.modelWeights.hostPath }}
              readOnly: true
            {{- end }}
            {{- if $.Values.evolution.buildGate.enabled }}
            # 构建槽：交付停下来时第一件要问的是「构建有没有在跑、谁占着、多堵」，
            # 而这只有槽位答得出来。这个目录是全宿主所有构建方共用的一份 flock
            # 位子，本 Pod 只**读**——位子是否被占由内核对 flock 的回答决定，
            # 所以读数不需要写权限；给它写权限只会让它成为第五个不受约束的构建方。
            - name: build-gate
              mountPath: {{ $.Values.evolution.buildGate.lockDir | quote }}
              readOnly: true
            {{- end }}
      volumes:
        - name: data
          emptyDir: {}
        - name: app-data
          persistentVolumeClaim:
            claimName: cogneva-data-pvc
        - name: cogneva-json
          configMap:
            name: cogneva-json
            optional: true
        - name: prompts
          configMap:
            name: cogneva-prompts
            # 空白机首启时 GitOps 拉取端尚未建过该 configmap，置可选避免卡 FailedMount
            optional: true
        - name: git-remote
          {{- if eq $.Values.evolution.gitRemote.mode "pvc" }}
          # 多节点/生产：hostPath 只存在于单个节点，必须走集群卷
          persistentVolumeClaim:
            claimName: cogneva-git-remote-pvc
          {{- else }}
          hostPath:
            path: {{ $.Values.evolution.gitRemote.hostPath }}
            type: Directory
          {{- end }}
        {{- if $.Values.gitops.kubectlBin.enabled }}
        - name: kubectl-bin
          hostPath:
            path: {{ $.Values.gitops.kubectlBin.hostPath }}
            type: File
        {{- end }}
        {{- if $.Values.modelWeights.enabled }}
        # type: Directory（不是 DirectoryOrCreate）：权重没落下时这里要**挂不上**，
        # 而不是给它一个空目录。空目录的后果是加载器静默退回网络、在连不上 hub 的
        # 集群里把 init 挂死——一个 Pod 起不来的 FailedMount 比那个好读得多。
        - name: model-weights
          hostPath:
            path: {{ $.Values.modelWeights.hostPath }}
            type: Directory
        {{- end }}
        {{- if $.Values.evolution.buildGate.enabled }}
        # 与进化部署同一块宿主目录，同一路径挂载：闸门的「同一块目录」在读数里
        # 以 dev:ino 认，两侧不同名时人第一眼看到的是两个目录。type 与那里一致用
        # DirectoryOrCreate——宿主上没有别的东西会先建它，用 Directory 会让新机器
        # 上主 Pod 卡在 FailedMount，而这个 Pod 正是提供读页面的那一个。
        - name: build-gate
          hostPath:
            path: {{ $.Values.evolution.buildGate.hostPath | quote }}
            type: DirectoryOrCreate
        {{- end }}
      securityContext:
        runAsNonRoot: true
        {{- /* lit: 1001 fixed — the runtime UID/GID the images are built with; every workload pins the same pair */}}
        runAsUser: 1001
        fsGroup: 1001
{{- if eq $component "edge" }}
      nodeSelector:
        cogneva.site: worker
{{- end }}
{{- end }}
