# Plinth 人机控制台前端功能需求规格说明书（FRS）

> **版本**：v1.0-ui-frs
> **基底形态**：Discord 双轨空间框架 + 上下左右四面操控 + 底部可拖拽三分区抽屉
> **对齐契约**：[CONTEXT.md](../CONTEXT.md) · [api-v1.schema.json](./api-v1.schema.json) · [v1.0-spec.md](./v1.0-spec.md)

---

## 1. 产品定位与设计意图

Plinth 的 Web 控制台不是传统的“CRUD 配置后台”，也不是演示性质的 3D 场景，而是一套**面向本机开发者的双受众（Dual-Audience）人机环境控制面**：

- **对新手**：30 秒内完成本机已有宿主配置的安全接管，所改即所见（写入前可见 Diff），且每步都有显式快照兜底，彻底消除“怕改坏 `~/.claude.json`”的心理门槛。
- **对高频用户**：通过固定空间肌肉记忆（左选域、中操纵、右检视、顶提交、底验证与回滚）与键盘加速，秒级管理 100+ 项能力、多宿主投影、漂移熔断与 Agent 协同审批。

---

## 2. 空间架构与五区语义边界（严禁跨区功能重复）

屏幕采用 **3-Stop Surface Elevation** 深浅灰阶分层（由外到内逐步提亮，减少粗边框视觉噪音），划分为 5 个正交控制区域：

| 区域 | 物理位置与默认尺寸 | 唯一认知语义 | 对应核心对象 |
| :--- | :--- | :--- | :--- |
| **Zone L1 · 最左宿主轨** | 最左固定 `60px`（最深层） | **Scope（操控谁）** | `ALL` 全局母盘 + 各 `Harness`（Claude / Codex / AGY / OMP / Pi）+ `+` 接入入口 |
| **Zone L2 · 次左导航与守护 Pod** | 紧邻 L1，`224px`（可折叠） | **Navigate & Safety（找什么 + 硬控保命）** | `Profile` 切换头、能力分组目录（待办/MCP/Skill/Rules/Market）、底部固定 **Guard/Gateway 硬控卡** |
| **Zone T · 顶面指挥条** | 顶部固定 `48px` | **Telemetry & Commit（健康度 + 提交）** | 作用域面包屑、视图切换（卡片/矩阵）、`Budget` 心跳条、`⌘K` 命令面板、`Apply 写入`（带自动快照护盾） |
| **Zone C · 中央主画布** | 中央弹性区（默认占比 ≥ 70%） | **Manipulate（直接操纵）** | 新手 3 步冷启动脚手架 / 精工卡片架 / 高密度投影矩阵、批量操作栏 |
| **Zone R · 右面检视与协同栏** | 右侧 `280–300px`（默认可收起，`>=1440px` 可常驻） | **Inspect & Co-op（属性与在线协同体）** | 未选中能力时：活跃 `Session Lease` + 待批 `Proposal` + 宿主健康卡；选中能力时：单能力参数、探针与 `env.toml` 片段 |
| **Zone B · 底部分区抽屉** | 底部停靠 `34px` 底座条；展开后 `220–320px` 可拖拽调高 | **Verify, Stream & Time（后果、机器流与时间）** | **三分区并行槽位**：左（Desired vs Live Diff）｜中（WS 实时事件流 & 提案快批）｜右（Snapshot 时间胶囊） |

---

## 3. 功能需求清单（FR-01 ~ FR-12）

### FR-01：最左宿主作用域轨（Discord Server Rail 模式）
- 展示 `ALL`（全局视图）与已注册的全部 `Harness`（区分 Tier-1 Official 与 Tier-2 Community）。
- 交互反馈：Hover 显示半高左侧胶囊指示条，Active 显示全高指示条；宿主存在 `drifted` 或 `open_breakers` 时自动显示红色脉冲角标。
- 点击任意宿主立即将中央画布与底部 Diff 分区收敛到该宿主作用域；点击底部 `+` 触发本地宿主扫描/导入向导。

### FR-02：次左能力目录与 Profile 切换
- 顶部固定 **Profile 切换头**，支持下拉或一键切换已有 `Profile`（显示每个 Profile 的 Token 预估差值）。
- 中部为可折叠导航分组：`协同待办`（汇总待批 Proposal + 活跃 Lease + 异常项计数）、`MCP 服务`、`Skill 芯片`、`Rules & Hooks`、`仓库/市场`。
- 点击分组直接过滤中央主画布，且保持滚动位置与筛选状态同步。

### FR-03：左下角固定「守护与网关硬控 Pod」（Discord Voice Card 模式）
- 永久固定在 Zone L2 最底部，保证在任何页面都能一秒触达核心安全控制：
  - 显示 WebSocket 连接状态（`LIVE` / `RECONNECTING`）、Drift Guard 状态（守护中 / 已暂停 / 熔断开启）与当前 `revision`。
  - 提供 3 个固定实体图标按钮（带清晰中文 tooltip）：
    1. **暂停 / 恢复 Drift Guard**（`POST /api/v1/guard/pause|resume`）
    2. **切换 Gateway 热插拔模式**（`POST /api/v1/gateway`）
    3. **紧急回滚至最近快照**（触发二次确认后调用 `POST /api/v1/rollback`）

### FR-04：顶部全局预算与安全提交面
- 展示 **Budget 心跳条**：实时计算 `used_tokens / max_startup_tokens` 与 `estimated_tools / max_mcp_tools_warn`，三段色标（轻载绿 / 警告琥珀 / 超载红），Hover 列出 Token 占用 Top 3 能力。
- 提供显式安全承诺标签（`🛡 写入前自动创建 Snapshot`）。
- 当存在未落盘修改或漂移时，`Apply 写入` 按钮自动高亮并展示受影响文件数（如 `Apply · 2 文件`），点击自动携带 `expected_revision` 执行写入。

### FR-05：新手冷启动空状态脚手架（Empty-State Scaffolding）
- 当 `equipment.length === 0` 时，中央画布不展示空表，而展示 3 步引导工作流：
  1. **扫描并导入本机宿主配置**（主 CTA，自动识别 `~/.claude.json` / `~/.codex/config.toml` 并脱敏）
  2. **选择初始 Profile 预设**（精简日常 / 全栈研发 / 严格审批）
  3. **预览首份 Diff 并安全接管**
- 冷启动期间自动弱化非必要高级控件，降低首屏认知负荷。

### FR-06：中央画布双视图（精工卡片架 <-> 高密度投影矩阵）
- **卡片架视图（新手默认）**：每张卡片包含能力名称、1 句白话功能说明、Token 占用、宿主状态胶囊与主开关，适合 <= 20 项能力时的直观浏览。
- **高密度投影矩阵（老手/多工具一键切换）**：全宽紧致表格（行高 36–40px），列依次为勾选框、名称与异常徽章、摘要、预算、`CLAUDE / CODEX / AGY / OMP` 可点击投影格、热栏星标与启停操作。
- **Direct Manipulation**：在矩阵中直接点击某行某列的宿主状态格即可切换该能力对该宿主的投影，并即时刷新底部 Diff 预览。
- 异常项（`DRIFTED`、`SEALED`、`CORRUPTED`、`MISSING_ENV`）与活跃 `LEASE` 自动置顶排序。

### FR-07：右侧双态检视与协同栏（Progressive Disclosure）
- **协同概览态（未选中单项能力时）**：列出当前活跃的 `Session Lease`（含 Agent 名称、原因、实时倒计时 TTL、一键「转正」与「撤销」按钮）以及待审批 `Proposal`（含 Token 增量、一键「批准」与「拒绝」）。
- **单项检视态（点击任意能力时）**：展示该能力的传输协议、环境变量检测状态（缺变量时高亮变量名）、各宿主独立开关、热栏固定开关、一键**实时健康探针**按钮，以及默认折叠的 `env.toml` 源码片段。
- 支持一键收起以最大化中央画布（`1280×800` 下默认收起，选中后滑出）。

### FR-08：底部可拖拽三分区抽屉（Partitioned Bottom Drawer）
- **停靠态（默认，34px）**：贴底窄条，展示 3 个分区的实时状态摘要（例如 `Diff: 2 文件待同步` · `WS: 刚收到 codex 提案` · `Snapshot: #42 HEAD`），点击任意区标题、拖动上边缘把手或按 `⌘J` 即可展开。
- **展开态（默认 `240px`，支持鼠标拖拽调整高度至 `160px–420px`）**，内部横向分为 3 个可独立最大化的分区槽位：
  - **分区 A · Desired vs Live Diff**：实时对比 `env.toml` 期望态与磁盘实态，以绿 `+` / 红 `-` 预览即将写入的具体宿主文件行（接入 `GET /api/v1/plan`）。
  - **分区 B · 实时事件与 Agent 协同流**：实时滚动展示 `/ws/events` 推送（`agent_propose`、`agent_session_lease`、`drift_healed`、`apply`），支持在事件行内直接点击「批准 / 拒绝 / 转正」。
  - **分区 C · Snapshot 时间胶囊**：展示最近不可变快照列表，点击可预览该快照与当前态差异，提供一键无损回滚按钮。
- **意图触发自动提示**：当用户修改开关产生 Dirty Diff、或 WS 推来新 Proposal/Drift 时，对应停靠标签高亮脉冲（但不强行遮挡用户当前操作）。

### FR-09：Mixed-Initiative 并发冲突与协同闭环
- 所有写操作必须附带当前 `revision` 作为 `expected_revision`。
- 当后端返回 `409 REVISION_CONFLICT`（例如 CLI 或 Agent 刚改过 `env.toml`）时，弹出非阻塞冲突提示条，清晰列出当前远端 `current_revision` 并提供「刷新合并」操作，严禁静默覆盖。

### FR-10：危机熔断接管流（Drift & Breaker Crisis）
- 当任意宿主漂移或 `guard.open_breakers` 非空时：
  - Zone L1 对应宿主图标亮红脉冲；
  - Zone C 顶部弹出紧凑红色危机条，标明漂移宿主与熔断路径；
  - 提供两个无歧义 1-Click 恢复动作：「重置熔断并恢复对齐」与「一键回滚最近健康快照」。

### FR-11：键盘加速与全局命令面板（Accelerators & Command Palette）
- `Cmd/Ctrl + K` 打开全局 Command Palette，支持模糊搜索：任意能力（跳转并打开右侧检视）、切换 Profile、执行 `Apply`、`Rollback`、`Reset Breakers`、切换卡片/矩阵视图、展开/收起底部分区抽屉。
- 快捷键：`/` 聚焦搜索、`⌘J` 切换底部分区抽屉、`⌘\` 切换右侧检视栏、`Esc` 关闭浮层或取消选中。

### FR-12：批量操作能力
- 矩阵视图支持多选勾选（含全选当前筛选结果），选中 >= 1 项时在 Zone C 底部浮出轻量批量条：批量启用、批量停用、批量切换目标宿主，并在执行前实时更新预算预览。

---

## 4. 非功能性需求与门禁（NFR）

| 维度 | 量化指标与硬性要求 |
| :--- | :--- |
| **分辨率适配** | `1280×800` 与 `1440×900` 均零横向滚动条（`scrollWidth <= clientWidth`）；`1280` 宽度下右侧栏默认折叠、底部抽屉默认停靠 `34px`，保证中央主画布宽度 >= `960px`。 |
| **实时同步延迟** | CLI / Agent MCP 变更经 `/ws/events` 刷新至 UI（含底部事件流与矩阵状态）延迟 `< 500ms`。 |
| **极端体量性能** | 在 `40 MCP + 80 Skill`（120 项）压测夹具下筛选、切换宿主格、拖拽底部抽屉高度保持 60fps 无卡顿。 |
| **包体积与纯净度** | 零 3D / Three.js 依赖，生产构建 gzip 总 JS 体积 `< 120 kB`，严格 `tsc --noEmit` 零错误。 |
| **契约锁定** | 仅调用 `/api/v1/*` 与 `/ws/events`，类型与 [api-v1.schema.json](./api-v1.schema.json) 100% 机检一致。 |

---

## 5. 与现有后端接口映射表

| UI 区域 / 能力 | 后端端点 |
| :--- | :--- |
| 全量状态水合（宿主、能力、Profile、预算、租约、提案、revision） | `GET /api/v1/workbench` |
| 底部左分区 Desired vs Live Diff 预览 | `GET /api/v1/plan` |
| 单能力开关 / 宿主投影切换 / 批量修改（带乐观锁） | `POST /api/v1/equipment/{id}` |
| Profile 切换 | `POST /api/v1/sets/activate` |
| 右栏 & 底部协同批复（提案审批 / 租约转正与撤销） | `POST /api/v1/proposals/{id}/approve|reject`、`POST /api/v1/leases/{id}/promote`、`DELETE /api/v1/leases/{id}` |
| 左下角守护硬控 Pod（暂停/恢复/熔断重置/Gateway） | `POST /api/v1/guard/pause|resume|reset_breakers`、`POST /api/v1/gateway` |
| Apply 写入与底部右分区 Snapshot 回滚 | `POST /api/v1/apply`、`GET /api/v1/diagnostics`、`POST /api/v1/rollback` |
| 底部中分区实时事件流与状态灯 | `WS /ws/events` |

---

## 6. 验收标准（Acceptance Criteria）

1. **5 组极端夹具双分辨率视觉验收**：`empty_bare`、`healthy_daily`、`bloat_40x80`、`drift_breaker_crisis`、`agent_coop_leases` 在 `1280×800` 与 `1440×900` 下无遮挡、无截断、无溢出。
2. **核心任务点击步数**：
   - 新手从空态导入本机配置：<= 2 步；
   - 切换某能力在某宿主的投影并查看 Diff：1 次点击（底部即时刷新 Diff）；
   - 审批一条 Agent 提案或转正租约：1 次点击；
   - 漂移熔断恢复或快照回档：<= 2 步。
3. **工程门禁**：`tsc --noEmit` 零错误、`bun run build` 零 3D 残留、`cargo test --workspace` 全绿、实测 WS 同步 `< 500ms`。
