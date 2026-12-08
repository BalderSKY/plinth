<div align="center">

# PLINTH

**不可变人机 AI 环境控制面与动态 MCP 网关**

一份声明式 `env.toml` → 确定性投影至 **Claude Code**、**Codex CLI**、**Antigravity**、**OMP**、**Pi** · 零启动税 20 工具并发 MCP 网关 · 技能冷库按需检索与自主演进 · 实时防漂移自愈 · 单二进制嵌入式 2D 航电控制台。

[![CI](https://github.com/BalderSKY/plinth/actions/workflows/ci.yml/badge.svg)](https://github.com/BalderSKY/plinth/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/BalderSKY/plinth?color=E64815)](https://github.com/BalderSKY/plinth/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-16181D.svg)](./LICENSE)
[![Rust](https://img.shields.io/badge/Built%20with-Rust%20%2B%20React%2019-E64815.svg)](#工作区架构)

[English](./README.md) · **简体中文** · [30 秒快速开始](#-快速开始) · [2D 控制台展示](#-2d-航电控制台展示) · [20 工具 MCP 网关](#-20-工具自主演进-mcp-网关) · [安全模型](#-安全模型)

<br />

<img src="./docs/assets/hero-braun-light.webp" alt="Plinth 2D 航电控制台 — 博朗精密白瓷主题" width="100%" />

*Plinth Web 控制台（`02 · 博朗精密白瓷`）— 五宿主实时能力矩阵、启动上下文 Token 负重计、实时防漂移心电示波器与渐进式 L2/L3 详情抽屉，全部内嵌于单个 Rust 二进制中。*

</div>

---

## 为什么需要 Plinth？

当你同时使用 **Claude Code**、**Codex CLI**、**Antigravity**、**OMP**、**Pi** 多套 AI 编程宿主时，本地环境很快就会失控：

| 痛点 | 手工维护多套配置 | **Plinth 不可变控制面** |
| :--- | :--- | :--- |
| **启动上下文爆炸** | 同时挂 5–8 个 MCP 服务，开新窗还没说话先烧 15k–30k tokens | **KV-Cache 前缀稳定网关**：`hotbar` 保持极简，其余全部已启用 MCP **不封印、零启动税**按需直调 |
| **配置漂移与静默覆盖** | 各宿主 CLI 互相覆盖 `.claude.json` / `config.toml`，丢失规则 | **双轨确定性投影**：Class A `0444` 只读 CAS 软链防篡改 + Class B CST 无损字段级补丁 + 实时漂移熔断自愈 |
| **技能孤岛与斜杠缺失** | Skill 散落在不同目录，切换 CLI 后 `/how` 等常用斜杠指令消失 | **多宿主 Skill 冷库同步**：180+ 技能支持按需搜索与冷读，活跃斜杠技能自动软链同步至四大宿主且零重复告警 |
| **Agent 自改缺乏护栏** | Agent 直接改本机配置，出事无法精确回滚且易泄漏明文密钥 | **TTL 临时租约 + 原生护栏**：默认只读租约、exit-2 `PreToolUse` 拦截、每次变更自动快照与字节级 `plinth rollback` |
| **依赖繁重** | 为了管本地配置还要起 Docker / Node / Postgres | **单 Rust 二进制**（~17 MB），内置 SQLite WAL 与嵌入式 2D 控制台，零外部运行时依赖 |

---

## 2D 航电控制台展示

通过 `rust-embed` 直接编译进单一 `plinth` 二进制（零 Three.js、`< 10ms` `/api/v1/*` + `/ws/events` 实时同步，内置 **10 套明暗高定工业主题**）：

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="./docs/assets/cockpit-crimson-dark.webp" alt="Plinth 暗色主题 — 巴比伦绯碳与底部三分舱" width="100%" />
      <p align="center"><b>01 · 巴比伦绯碳（深色暗场航电）</b><br /><sub>底部三分舱：期望态 vs 磁盘 SHA 差异 · 实时 WebSocket 事件流 · 原子快照时光机一键回档</sub></p>
    </td>
    <td width="50%" valign="top">
      <img src="./docs/assets/launchpad-studio.webp" alt="Plinth Prompt 发射台与快捷斜杠指令库" width="100%" />
      <p align="center"><b>Prompt 发射台 &amp; 零开销 <code>/xxx</code> 指令抽屉</b><br /><sub>点选护栏芯片实时装配高信噪比 Prompt，联动多仓库治理体检，一键生成 CLI 发射指令</sub></p>
    </td>
  </tr>
</table>

---

## 系统架构

```mermaid
flowchart LR
    M["~/.plinth/env.toml<br/>唯一声明式事实源"] --> E["ProjectionEngine 投影引擎"]
    E -->|"Class A · 0444 只读 CAS 软链"| A["规则 · 钩子 · MCP JSON<br/>CLAUDE.md · AGENTS.md · settings.json"]
    E -->|"Class B · 无损 CST 字段补丁"| B["共享运行配置<br/>~/.claude.json · ~/.codex/config.toml"]
    E -->|"多宿主技能冷库投影"| V["~/.agents/skills-vault/<br/>→ Agy · Claude · Codex · OMP"]

    G["Plinth 守护进程<br/>127.0.0.1:4242"] --> W["DriftGuard 实时守卫<br/>防抖自愈 + 振荡熔断"]
    G --> UI["嵌入式 2D 控制台<br/>/api/v1/* + /ws/events<br/>严格回环 CORS 守卫"]

    MCP["plinth mcp-serve<br/>20 工具并发网关"] --> DS["下游 MCP 进程池<br/>按 (server, cwd) 隔离<br/>3s 并行探测 + 30s 失败冷却"]
    MCP --> DB["SQLite WAL StateDb<br/>快照 · 租约 · 工作集轨迹"]
```

---

## 20 工具自主演进 MCP 网关

在所有宿主中仅挂载一个入口（`plinth mcp-serve`），Agent 即可在零启动税前提下自主发现、租用并演进工具：

- **精准按需 MCP 代理**：`plinth_tool_search`（支持按 `server` 精准检索，不冷启无关重型服务）· `plinth_tool_invoke`（支持按 `(server, cwd)` 隔离进程池，对 `aoci` 自动注入 `--repo`）
- **Skill 自主发现、冷读与自演进**：`plinth_skill_search`（全库检索活跃区 + `skills-vault` 180+ 技能）· `plinth_skill_read`（0 启动税按需冷读并跨宿主记录 `StateDb` 轨迹，高频冷未命中自动生成晋升提案）· `plinth_skill_evolve`（校验 frontmatter、逐词拦截明文密钥与危险模式后原子写入冷库并可选跨宿主激活）
- **装备状态、租约与回滚**：`plinth_status` · `plinth_plan` · `plinth_mcp_list` · `plinth_mcp_probe` · `plinth_skills_list` · `plinth_profile_list` · `plinth_equip_mcp`（默认 `persist=false` 挂 `read_only` TTL 租约）· `plinth_switch_profile` · `plinth_toggle_skill` · `plinth_rollback`
- **能力市场与多仓治理**：`plinth_market_search` · `plinth_market_install` · `plinth_workspace_inspect` · `plinth_workspace_bootstrap` · `plinth_workspace_aoci`

---

## 快速开始

### 一键安装（Linux & macOS — `x86_64` / `arm64`）

```bash
curl -fsSL https://raw.githubusercontent.com/BalderSKY/plinth/main/install.sh | sh
```

或从源码构建（需 Rust stable + Bun）：

```bash
cd web && bun install --frozen-lockfile && bun run build
cd .. && cargo install --path crates/plinth-cli
```

### 初始化、投影与启动控制台

```bash
# 1. 只读导入本机现有多宿主配置至 ~/.plinth/env.toml（自动脱敏明文密钥）
plinth init --import-local

# 2. 校验、预览差分并执行事务性投影
plinth validate
plinth plan
plinth apply

# 3. 审计启动上下文预算、技能膨胀、Hook 陷阱与影子配置
plinth audit
plinth doctor

# 4. 启动防漂移守护与 2D Web 控制台（http://127.0.0.1:4242）
plinth daemon --auto-port
```

<details>
<summary><b>托管为 <code>systemd --user</code> 常驻服务（Linux / WSL2）</b></summary>

```bash
mkdir -p ~/.config/systemd/user
plinth service systemd --addr 127.0.0.1:4242 > ~/.config/systemd/user/plinth.service
systemctl --user daemon-reload && systemctl --user enable --now plinth.service
```

</details>

---

## 安全模型

- **严格回环 Web API 与防跨站写**：`plinth daemon` 默认仅监听 `127.0.0.1`，CORS 严格白名单放行回环来源（`127.0.0.1` / `localhost` / `[::1]`），写接口遇非回环 `Origin` 直接返回 `403 Forbidden`；配置 `PLINTH_WEB_TOKEN` 后强制要求 `Bearer` / `x-plinth-token` 鉴权。
- **防提权与供应链锁定**：未钉版外源 `npx`/`uvx`、`write` 租约提权及篡改 `protected_mcps` 均强制降级为人工审批提案。
- **原生 Exit-2 护栏（`plinth hook-check`）**：实时拦截破坏性文件删除、强制推送、自改配置与密钥外泄，精确返回退出码 `2`。
- **内核级只读沙箱（`plinth exec`）**：基于 Linux 无特权 `unshare -r -m` 只读绑定挂载，叠加字节级 `plinth rollback` 兜底。

---

## 工作区架构

| Crate | 核心职责 |
| :--- | :--- |
| `plinth-core` | `env.toml` v1.0 Schema 与迁移、SQLite WAL `StateDb`、`0555`/`0444` CAS 存储、零 LLM 工作集挖掘 |
| `plinth-adapters` | `HarnessAdapter` 注册表、`ProjectionEngine`、多宿主技能冷库同步/检索/冷读/自演进、Hook 巡检、体检审计与多仓治理 |
| `plinth-guard` | `notify` 实时防漂移守卫、防抖与熔断器、Linux `unshare` 只读沙箱 |
| `plinth-runtime` | 20 工具并发 MCP 服务端（`plinth mcp-serve`）与按 `(server, cwd)` 隔离的多路复用网关 |
| `plinth-server` | Axum `/api/v1/*` + `/ws/events` 服务（回环 CORS 守卫）与 `rust-embed` 嵌入式 2D 控制台 |
| `plinth-cli` | 单二进制 `plinth` 入口与 58 项端到端及对抗集成测试 |

---

## 协议

[MIT License](./LICENSE) © 2026 BalderSKY
