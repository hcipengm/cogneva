# 在这棵树里，任务事实与设计文档落在哪里

`SKILL.md` 是通用规程；这一份只写 cogneva 仓库与协作现场的落点，避免把“任务事实”读成某一份手写索引。

## 任务事实的来源

- 任务行：任务图 `task_defined` / `task_current` 的五格（终态 `terminal`、现在 `now`、差距 `gap` 等），以及导出快照 `coordination/task-graph-ledger-items.tsv`。
- 集群 A 项：`specs/multi-site-deployment.md` A1–A45 与 `coordination/tasks/A*.md`、`coordination/tasks/*-runbook.md`。
- 流程账本：`specs/work-ledger-*.md` 的活跃未落行，以及 `specs/ledger/BACKLOG.md` / 其台账行。
- 协作流程与队列入口：`coordination/WORKFLOW.md`、`coordination/two-family-coverage-index.md`（只作索引与状态镜像，**不是终态正本**；以任务行/源账行为的终态原文为准）。

## 终态设计文档在哪里

- 任务行/账行里链接的规格在 `specs/`，设计稿与现场读数在 另一棵文档树的 `internal-docs/`（cogneva 仓库本身不签入 internal-docs；读不到时按任务里的文档名到另一棵文档树找，仍找不到就写清“设计文档不可达”，不要用代码字面量代当设计）。
- 集群终态设计：`internal-docs/2026-12-11_自治集群终态_测量推导chart与动态建卷.md` §10/§11 与 `specs/multi-site-deployment.md` A1–A45。
- 流程终态设计：五本 `specs/work-ledger-*.md` 及其链接的存储终态、无硬编码、事件流、任务/变更账、执行压力等规格。

## 代码落点与边界

- 功能/性能代码主要在 `crates/`；交付渲染在 `crates/cogneva/src/render/`；部署输入/资产在 `deploy/assets/` 与 `deploy/scripts/`；随镜像发布的技能在 `skills/`。
- 先看现有入口与已存在的契约/实现，再决定改哪里。不要为了绕开现有结构另开脚本、临时表或第二套渲染/账本路径。
- 新数值界遵守仓库的无硬编码规则：由实测→调整导出（`derived`）或点名协议/地址/结构约定（`fixed`）；答不出由哪条实测导出的界先不要加。
- 改完按硬顺序：编辑 → 独立只读完成判 → 编译/必要验收 → 独立 verifier；不把新增测试门/台账映射/小读数当成果。
