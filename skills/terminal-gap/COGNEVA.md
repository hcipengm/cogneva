# 在这棵树里，任务事实与设计文档落在哪里

`SKILL.md` 是通用规程；这一份只写 cogneva 仓库与协作现场的落点，避免把“任务事实”读成某一份手写索引。

## 任务事实正本与来源

- **正本**：事件流 `task_defined` 的五格任务（终态 `terminal`、现在 `now`、差距 `gap`、状态等），`task_current` 是它的只读投影。取任务从正本取；`coordination/task-graph-ledger-items.tsv` 只是某一刻的导出快照，不是第二本正本。
- **五类来源已全部导入正本**（`imported_from` 指回来源文件）：五本 `specs/work-ledger-*.md`（223 行）、`specs/multi-site-deployment.md` A1–A45（45 行）、`specs/ledger/BACKLOG.md`（213 行）、已退役 `specs/work-ledger-next.md`（169 行及后来 N110–N129），以及 board/`coordination/tasks/A*.md` 的任务行。来源文档只是离线输入、交接与证据，不再充当执行状态；需要原文时按 `imported_from` 读原文件。见 `specs/work-ledger-index.md` 的入流与完成态复核。
- 设计文档与队列：`coordination/WORKFLOW.md` 是协作流程，`coordination/two-family-coverage-index.md` 是索引/队列投影，均不是终态正本；终态以任务行的 `terminal` 原文为准。

## 终态设计文档在哪里

- 任务行/账行里链接的规格在 `specs/`，设计稿与现场读数在 另一棵文档树的 `internal-docs/`（cogneva 仓库本身不签入 internal-docs；读不到时按任务里的文档名到另一棵文档树找，仍找不到就写清“设计文档不可达”，不要用代码字面量代当设计）。
- 集群终态设计：`internal-docs/2026-12-11_自治集群终态_测量推导chart与动态建卷.md` §10/§11 与 `specs/multi-site-deployment.md` A1–A45。
- 流程终态设计：五本 `specs/work-ledger-*.md` 及其链接的存储终态、无硬编码、事件流、任务/变更账、执行压力等规格。

## 代码落点与边界

- 功能/性能代码主要在 `crates/`；交付渲染在 `crates/cogneva/src/render/`；部署输入/资产在 `deploy/assets/` 与 `deploy/scripts/`；随镜像发布的技能在 `skills/`。
- 先看现有入口与已存在的契约/实现，再决定改哪里。不要为了绕开现有结构另开脚本、临时表或第二套渲染/账本路径。
- 新数值界遵守仓库的无硬编码规则：由实测→调整导出（`derived`）或点名协议/地址/结构约定（`fixed`）；答不出由哪条实测导出的界先不要加。
- 改完按硬顺序：编辑 → 独立只读完成判 → 编译/必要验收 → 独立 verifier；不把新增测试门/台账映射/小读数当成果。
