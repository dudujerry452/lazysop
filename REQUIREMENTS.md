# lazysop · 需求书 v0.1

> 一句话：**lazygit 的皮，sops 的芯。** 面板结构、键位、弹窗、命令日志、搜索、区间选择基本一比一复刻
> lazygit（`~/lazygit`，参考版 `68d3699`），**只把面板背后的 git 逻辑换成 sops/age 逻辑**。

- 目标产物：一个独立的 TUI 二进制 `lazysop`，可脱离任何具体仓库运行。
- 使用者：本项目作者（单用户、单机、NixOS + sops-nix），但代码不假设这一点。
- 参考实现：`~/lazygit`（Go）。**抄交互，不抄代码**；实现语言建议 Rust + ratatui。

---

## 1. 非目标（写死，避免范围蔓延）

| # | 不做 | 理由 |
|---|---|---|
| N1 | 不认识 `~/nixos`、flake、NixOS、`nixos-rebuild` | 解耦硬要求，见 §3 |
| N2 | 不编辑任何 `.nix` 文件 | 声明层是 Nix 的事；TUI 只**生成片段**供人粘贴（FR-23） |
| N3 | 不自己实现密码学（除 BIP39/bech32 用于恢复向导） | 加解密永远通过 `sops` / `age` / `ssh-to-age` 子进程 |
| N4 | 不做 git 提交、不解析 git 内部结构 | 历史面板只调 `git log`（可选功能，见 FR-31） |
| N5 | 不做常驻 daemon / 后台同步 / 远程密钥托管 | 单次前台进程，退出即忘 |
| N6 | 不管理 `~/nixos` 之外的密钥体系（GPG 收件人等） | 只支持 age 收件人（含 ssh 转 age） |
| N7 | 不复刻 lazygit 的 commit graph 绘制、patch staging、merge conflict、worktree、bisect | 无 git 对象概念 |

---

## 2. 领域模型

| 概念 | 定义 | 数据来源 |
|---|---|---|
| **Secret（键）** | sops 文件里的一个顶层键，如 `deepseek_api_key` | 密文 YAML 的顶层键名（**明文可读**，无需解密） |
| **Value（值）** | 该键对应的明文 | `sops -d` 后得到 |
| **Recipient（收件人）** | age 公钥 `age1…`，以及人给它的别名（dudux1c/wsl/personal/master） | 密文头部 `sops.age[].recipient` + 配置文件映射 |
| **Identity（身份）** | 能解密的 age 私钥（文件或命令产出） | 配置里按顺序尝试的候选列表 |
| **Materialized（已激活副本）** | 激活流程写出的明文文件，如 `/run/secrets/<key>` | 文件系统 |
| **Declaration（声明）** | 「这个键应该被安装」的外部声明（本项目里是 Nix） | 不在 TUI 视野内；只用 audit 钩子间接感知 |
| **State（状态）** | 每个键的四态之一，见 §5 | 由 TUI 计算 |

---

## 3. 硬约束

**C1 — 零仓库耦合。** TUI 的输入只有一个 sops 文件路径 + 一份配置；输出只有对文件的修改、对子进程的调用、对剪贴板的写入。
判据：如果删掉 `~/nixos` 这个目录，`lazysop` 仍能对任意 sops YAML 完成列表/查看/编辑/复制/恢复（激活与审计钩子会失败，但那只是"命令不存在"的普通错误）。

**C2 — 依赖方向反转。** 由外部（独立 secrets 仓库 / 手写）生成 `manifest.toml`，TUI 只读不写；
Nix 侧只负责装包，不再生成或持有配置。
Nix 认识 TUI，TUI 不认识 Nix。

**C3 — 四个不透明接口。** TUI 与外界只有四个接触面，全部由配置定义：
`sops.file`、`sops.identity[]`、`activate.command`、`audit.command`。
TUI 可以不知道这些命令是干什么的，只需要：执行、拿退出码、拿 stdout/stderr。

**C4 — 明文永不落盘。** 见 §8 安全不变量。

**C5 — 与 lazygit 的键位兼容。** lazygit 里同一个物理键，在语义可对应的场景下必须映射到等价操作（§7）。

---

## 4. 技术事实基线（已在本机实测，实现时不要重新猜）

| # | 事实 | 影响 |
|---|---|---|
| F1 | `sops` 3.12 有 `set / unset / updatekeys / rotate / filestatus / edit / exec-env / decrypt / encrypt` | 全部功能都能靠子进程实现 |
| F2 | `sops set FILE '["k"]' '"v"'` 只重写那一个值，**保留原收件人与 data key**（diff 干净） | 编辑走 set/unset，不走"整体重新加密" |
| F3 | `--value-stdin` 读 stdin，但**值必须是 JSON 编码**（`"sk-xxx"` 带引号）；`--value-file` 读文件 | 值不走 argv（F7） |
| F4 | `sops set` 依赖 `.sops.yaml` 的 creation rules；cwd 不对会报 `no matching creation rules found` | 配置里必须有 `workdir` |
| F5 | **`SOPS_AGE_SSH_PRIVATE_KEY_FILE` 在 3.12 是坏的**（错误信息里列了它但实际不работа） | 必须用 `ssh-to-age -private-key` 转成 age 身份 |
| F6 | `SOPS_AGE_KEY_FILE` / `SOPS_AGE_KEY` / `~/.config/sops/age/keys.txt` 三条路可用 | 身份候选取这三个形态 |
| F7 | argv 会出现在 `/proc/<pid>/cmdline`（同机可读） | 值/词永不走 argv |
| F8 | `/run/secrets/<key>` 权限 `0400 属主本人` → **普通用户可读明文** | 无需 sudo 即可"显示明文" |
| F9 | `/run/secrets.d/` 是 `0751 root:keys` → **不能列目录**（`ls` 拒绝） | 不要靠遍历目录；键名一律来自 sops 文件 |
| F10 | 该目录挂的是 **ramfs**（`useTmpfs=false` 默认），`nodev,nosuid,noexec` | "内存中、不落盘"成立 |
| F11 | `/run/secrets.d/age-keys.txt`（0600 root:root）存活到关机，是 host key 的 age 形态 | 不要读它、不要当 API |
| F12 | 本机**没有** `sops-install-secrets.service`；激活发生在 `switch-to-configuration` 的 activationScripts 里 | "激活"只能是 `activate.command`，不是 `systemctl` |
| F13 | 激活解的是 **`/nix/store/<hash>-secrets.yaml`**（密文的 store 副本），不是工作区文件 | 改完不激活 → 副本仍旧；这正是"三态"要表达的 |
| F14 | 本机 `sudo` 为 `NOPASSWD: ALL` | `sudo -n` 可直接用；但**不能假设**（要检测并降级） |
| F15 | **实测：10/10 个键的 `/run/secrets/<key>` 与解密值逐字节相同，无尾换行** | `content` 比较可以做严格相等 |
| F16 | `wl-copy` 支持 `--paste-once` / `--clear`；系统常驻 `wl-clip-persist` | 复制后必须主动清空（FR-13） |
| F17 | 24 词 = 256 bit 熵 + 8 bit BIP39 校验；`age-secret-key-*` 是 bech32 | 恢复向导的算法边界 |
| F18 | `sops -d --output-type json` 可把整个文件一次解成 JSON | 刷新时**一次解密**拿全部值，不要每键一个进程 |

---

## 5. 状态模型（三态判定，已决策：content 级）

每个键计算一个状态：

| 状态 | 判据 | 显示 |
|---|---|---|
| `MISSING` | `materialized` 路径不存在 | `○ 未激活` |
| `FRESH` | 存在 **且** 字节内容 == 解密值 | `● 已激活` |
| `STALE` | 存在但内容不等（含"解出来的是上一代密文"与"有人手改过"两种情况） | `◐ 过期` |
| `UNKNOWN` | 存在，但当前没有可用身份，无法解密比对 | `? 未知` |

判定算法（每次刷新）：

```
1. 计算 materialized 路径集合（键名来自 sops 文件 → 套用 state.materialized 模板）
2. 若 state.compare == "content" 且存在可用身份：
     sops -d --output-type json <file>     # 一次进程，全部值
     逐键比较字节（严格相等，不做换行归一化 —— F15 已证）
3. 否则降级为 existence：只判断文件是否存在（状态只有 MISSING / 未知已存在）
```

**为什么 content 而不是文件哈希**：文件哈希只能说明"激活的是不是同一代密文"；
content 还能发现"有人手工改过 `/run/secrets/x`"和"激活的副本被别的东西覆盖"。代价是一次解密。

**刷新时机**：启动、`R` 手动、`activate.command` 之后、切回前台（可选）、每 N 秒（默认关）。
禁止在每次按键时解密。

---

## 6. 配置文件

路径：`$XDG_CONFIG_HOME/lazysop/config.toml`（默认 `~/.config/lazysop/config.toml`），
或密文旁边的 `manifest.toml`（推荐 `~/secrets/manifest.toml`；`sk` 也读同一份）。
查找顺序：`-c/--config` → `$SECRETS_MANIFEST` → `$LAZYSOP_CONFIG` → `~/secrets/manifest.toml`
→ XDG（旧位置，最后）。**由外部生成或手写，TUI 只读**（C2）；缺失时用内置默认值并在状态栏提示。

`[shell.exports]` 是给 `sk --export` 的可选映射（环境变量名 → 密文键名），一次解密输出
export 语句；有系统级物化时 shell 直接 `cat /run/secrets/<key>` 更快。

`[materialize]` 是给 `sk-refresh` 的物化策略（`target` / `allow` / `identity` / `owner` / `mode`）。
Nix 只负责挂 systemd unit 并把 manifest 路径写进 wrapper，不解析这一段。

```toml
[sops]
file    = "/home/dudujerry/nixos/secrets/secrets.yaml"   # 唯一必填项
workdir = "/home/dudujerry/nixos"                        # 子进程 cwd（F4）

# 身份候选，按顺序尝试，第一个能解密的胜出；全部失败 → 只读模式
[[sops.identity]]
name    = "personal"
command = "ssh-to-age -private-key -i ~/.ssh/id_ed25519"  # stdout 即 age 身份（F5/F6）
[[sops.identity]]
name    = "master"
file    = "~/.config/age/master.key"

[state]
materialized = "/run/secrets/{key}"   # {key} 占位；不支持列目录（F9）
compare      = "content"              # content | existence
refresh_interval_sec = 0              # 0 = 只在手动/钩子后刷新

[recipients]                          # 纯展示用别名，读不到就打原始公钥
dudux1c  = "age1u5qq38jtatxq6ctgstktflu0x9n65pnnlufh6gjdfgujxr5premstm0ty3"
wsl      = "age1wg79pgw2l29rdh9cykyt46pvt2k7lkq6x4c7ylj0dumsvrxqrfss8cvceg"
personal = "age1mvwnvp5krx6txvw49hvyhfjwzx62z6xja7rhk52mgcj8lnml0d5sdfr59y"
master   = "age1m0emw3l9ndelezn6wgj9t4vf8kylt0k7ekky2rrjh8v0c7wr04qqws3ryh"

[activate]                            # 不透明命令；TUI 只会执行它（F12/F13）
command   = "sudo -n nixos-rebuild switch --flake /home/dudujerry/nixos#dudux1c"
timeout   = 1800
confirm   = true                      # 执行前二次确认

[audit]                               # 不透明命令；输出当作诊断文本渲染
command = "/home/dudujerry/nixos/scripts/sops-audit.sh"
timeout = 120

[history]                             # 历史面板（可选，N4 的边界内）
enable  = true
command = "git log --oneline -n 100 -- secrets/secrets.yaml"

[recovery]
mode     = "builtin"                  # builtin | command
command  = ""                         # mode=command 时用，stdin 传词，stdout 传身份
workdir  = "/dev/shm/lazysop"         # 临时文件唯一允许的落点（C4）

[ui]
# 与 lazygit 对齐的展示项
show_command_log   = true
confirm_on_quit    = true
clipboard_clear_sec = 30              # 0 = 不清（不推荐，F16）
reveal_requires_confirm = true        # 显示明文前二次确认
```

**配置校验**：启动时校验类型与必填项，错误以弹窗展示（不崩、不退出）。

---

## 7. 界面与键位（复刻 lazygit）

### 7.1 布局

```
┌─ 状态区 ────────────────────────────────────────────────┐
│ file: ~/nixos/secrets/secrets.yaml   workdir: …          │
│ identity: personal ✓  master ✗     激活: 8● 1◐ 1○        │
│ git: dirty   last activate: 12:03 (ok)                   │
├──────────────┬──────────────────────────────────────────┤
│ 1 Secrets 12 │                                          │
│ 2 收件人   4 │            主面板（main view）            │
│ 3 历史   100 │                                          │
│ 4 审计      ─│   选中键的明细 / 明文 / 密文块 / diff     │
│ 5 恢复       │                                          │
│              │                                          │
├──────────────┴──────────────────────────────────────────┤
│ 命令日志（可隐藏，@ 切换）                                │
├─────────────────────────────────────────────────────────┤
│ 快捷键提示条（随当前面板变化）                             │
└─────────────────────────────────────────────────────────┘
```

### 7.2 面板 → 数据映射（对应 lazygit 的 5 个 tab）

| # | lazygit | lazysop | 内容 |
|---|---|---|---|
| 1 | Files | **Secrets** | 键名 + 四态标记 + `!` 表示"audit 报未声明" |
| 2 | Branches | **收件人** | 密文头部 ∪ 配置别名，标注 `两边都有 / 仅头部 / 仅配置` |
| 3 | Commits | **历史** | `history.command` 结果；`enter` 看该次提交改了哪些**键名**（不显示值） |
| 4 | Stash | **审计** | `audit.command` 输出解析成条目（✓/✗/警告） |
| 5 | Submodules | **恢复** | 24 词 → 身份的恢复向导（FR-40 起） |

### 7.3 键位表

**全局**（对应 lazygit Global keybindings）

| 键 | lazygit | lazysop |
|---|---|---|
| `1`–`5` | 切换面板 | 切换面板（同） |
| `[` / `]` | 上/下 tab | 同 |
| `?` | 键位帮助 | 同 |
| `q` / `<ctrl+c>` | 退出 | 同（有未激活修改时二次确认） |
| `R` | 刷新 | 重新执行状态判定（§5） |
| `:` | 执行 shell 命令 | 同（输出进命令日志，值自动打码） |
| `@` | 命令日志选项 | 同 |
| `+` / `_` | 屏幕模式 normal/half/full | 同 |
| `0` | 聚焦主面板 | 同 |
| `<esc>` | 取消/返回 | 同 |
| `<ctrl+z>` | 挂起 | 同 |
| `/` | 搜索当前面板 | 同 |
| `,` `.` `<` `>` | 翻页 / 顶 / 底 | 同 |
| `v` + `<shift+↑/↓>` | 区间选择 | 同（用于批量 `y`/`d`） |
| `<pgup>` `K` / `<pgdown>` `J` | 主面板滚动 | 同 |

**Secrets 面板**（对应 lazygit Files）

| 键 | lazygit | lazysop |
|---|---|---|
| `j`/`k`、`↑`/`↓` | 移动 | 同 |
| `<space>` | Stage | **标记**（批量操作集） |
| `a` | Stage all | 全选/全不选 |
| `y` | Copy to clipboard | **复制明文**（`--paste-once` + 定时 `--clear`） |
| `Y` | — | 复制键名 |
| `<enter>` | 看 diff / 折叠 | 聚焦主面板显示明细；**再按一次 `enter` 显示明文**（需确认） |
| `e` | Edit（外部编辑器） | **编辑值**（TUI 内输入框，`--value-stdin`，F3/F7） |
| `n` | — | **新建键**（键名 → 值 → 写密文 + 生成声明片段） |
| `d` | Discard（选项菜单） | **删除键**（`sops unset`；有 `!` 标记时提示同步删声明） |
| `r` | Refresh files | 只刷新选中键的 state |
| `f` | — | 过滤菜单：全部 / 已激活 / 过期 / 未激活 / 未声明 |
| `i` | Ignore | 查看该键在文件里的**原始密文块**（只读） |
| `o` | Open file | 用 `$EDITOR` 打开 sops 文件（挂起 TUI，退出后刷新） |
| `s` | Stash | **生成声明片段**（可复制，供粘贴进 `.nix`，N2） |
| `D` | Reset（危险菜单） | 危险区：`rotate`（换 data key）/ 重新加密 / 移除收件人 |
| `g` | — | 显示/隐藏 主面板里的"解密值为空/超长"提示（辅助） |

**收件人面板**

| 键 | 行为 |
|---|---|
| `j`/`k` | 移动 |
| `<enter>` | 主面板显示该收件人对应的密文 stanza 与别名来源 |
| `y` | 复制公钥 |
| `n` | 新增收件人（输入 `age1…` 或 ssh 公钥 → 写入……见 FR-33 的限制：**不写文件**，生成片段） |
| `d` | 生成"移除该收件人 + updatekeys"的操作预览（确认后才执行） |
| `r` | 重读密文头部 |

**审计面板**：`r` 重跑、`<enter>` 详情、`y` 复制条目文本、`f` 只看失败。

**恢复面板（向导）**：见 FR-40。

**命令日志**：`j`/`k` 滚动、`y` 复制命令文本、`<enter>` 看完整 stdout/stderr（**值打码**）。

---

## 8. 安全不变量（每条都要有测试）

| # | 不变量 | 验证方式 |
|---|---|---|
| INV-1 | 明文只存在于进程内存与 `/dev/shm` | `strace -f -e trace=openat,write` 跑 M1 场景，断言没有任何 `<非 /dev/shm 的路径>` 写入含明文 |
| INV-2 | 值/词永不进 argv | 同上，断言 `execve` 参数里不含任何键值 |
| INV-3 | 命令日志打码：任何值、任何词都被替换为 `***` | 单测：给定含值/词的命令行与输出，断言输出无原文 |
| INV-4 | 退出/panic 后屏幕无残留明文 | panic hook + 退出时清 alternatescreen 全屏（`\e[2J\e[3J`） |
| INV-5 | 剪贴板在 `clipboard_clear_sec` 后被清空 | 集成测：复制 → 等 N 秒 → `wl-paste` 为空 |
| INV-6 | 临时文件（值编辑、恢复生成的 key）权限 0600、位于 `/dev/shm`、用后 `shred -u` | 单测：文件路径前缀与 mode 断言 |
| INV-7 | 不允许关闭 core dump 以外的"内存保护"假设；启动时检测 `RLIMIT_CORE` 并 set 0 | 启动日志 + 单测 |
| INV-8 | "显示明文"默认需要二次确认（`reveal_requires_confirm`） | 手测 |
| INV-9 | 不读取 `/run/secrets.d/age-keys.txt`（F11） | 代码审查 + strace 断言 |
| INV-10 | 子进程环境不泄漏多余变量：只白名单传递（`SOPS_AGE_KEY_FILE` 等） | 单测：dump 子进程 env |

---

## 9. 功能需求（带验收标准）

### M1 · 只读（第一版必须完整可用）

- **FR-01** 启动：读配置 → 解析 sops 文件顶层键名（不解密）→ 计算状态 → 渲染三栏布局。
  验收：10 个键全部列出，顺序与文件一致，状态与 `§5` 一致。
- **FR-02** 身份探测：按配置顺序尝试，状态区显示每个候选 ✓/✗；全失败 → 进入只读模式（禁用 e/n/d，`UNKNOWN` 态）。
  验收：临时把两个身份都改名 → 界面标红但**不崩溃**，仍可浏览。
- **FR-03** 主面板明细：键名、状态、materialized 路径与字节数、密文头部的加解密元数据（`lastmodified`）、该键的 stanza 数。
- **FR-04** 显示明文：`enter`→`enter`（二次确认）→ 主面板显示值；`y` 复制。
  验收：与 `cat /run/secrets/<k>` 一致；复制内容与值一致。
- **FR-05** 命令日志：记录每条子进程的 argv（打码）、退出码、耗时、stderr 尾 20 行。
- **FR-06** 搜索与区间选择（对齐 lazygit）。
- **FR-07** 帮助弹窗：由键位表自动生成（不允许手写维护两份）。

### M2 · CRUD

- **FR-10** 编辑值：`e` 打开输入框 → `sops set --value-stdin`（F3/F7）→ 自动刷新 → 标记"未激活"。
  验收：`git diff` 只多出该键的一行变化；收件人数量不变（F2）。
- **FR-11** 新建：`n` 输入键名（校验 `^[a-z0-9_]+$` 且不与现有重复）→ 输入值 → `set`。
- **FR-12** 删除：`d` → 二次确认 → `sops unset`；若该键在 audit 里报"已声明"，额外提示"记得删声明"（N2）。
- **FR-13** 复制：`y` 复制明文（F16：`--paste-once`，并按 `clipboard_clear_sec` 自动 `wl-copy --clear`）。
- **FR-14** 未保存语义：任何写操作**立即落盘**到 sops 文件（sops 无事务），UI 用 git-dirty 风格标"未激活"。
- **FR-15** 失败处理：`set` 失败（F4 之类）→ 弹窗显示 stderr，文件保持原样。
- **FR-16** 生成声明片段：`s` → 主面板显示可复制的 `"<key>"` 行与 `sops.secrets.<key>` 写法（N2）。

### M3 · 收件人

- **FR-30** 收件人面板列出密文头部 ∪ 配置别名，标出差异（`仅头部` 表示 `.sops.yaml` 里没有 → 下次 `updatekeys` 会把它删掉）。
- **FR-31** 历史面板：跑 `history.command`；`enter` 时对选中 commit 跑 `git show --stat` 并**只提取键名**增删（不允许显示值）。
- **FR-32** `rotate`：`D` 菜单 → 确认 → `sops rotate` → 刷新（只换 data key，不动收件人）。
- **FR-33** `.sops.yaml` 编辑**不直接写**：`n`/`d` 生成操作预览（"要加这行 / 要删这行 + 跑这条 updatekeys"），由人确认执行或手工粘贴。理由：`.sops.yaml` 带注释和锚点，程序化改写风险高（§11 开放问题）。

### M4 · 激活

- **FR-20** `a` → 确认 → 在**暂停 TUI（退出 alt-screen）**的模式下流式执行 `activate.command`，输出可见；结束后直接回到 TUI 并重新判定状态（成功不弹“激活完成”）。
  验收：`sudo -n` 可用时全程无交互；不可用时显示"命令需要交互，请手动执行"并给出命令文本（F14）。
- **FR-21** 激活后校验：逐键比较，若仍有 `STALE/MISSING` → 醒目警告 + 提示可能原因（F13：忘了激活 / 命令是回滚）。
- **FR-22** 激活失败（退出码 ≠ 0）→ 保留完整输出到最后 200 行 + 一键复制整段日志。

### M5 · 恢复 / 轮换

- **FR-40** 恢复面板（`4` 号面板）：左侧是两项列表「输入 24 词」「用私钥试解」，各对应一整块右侧面板（不是同一块面板的四个段落）。`Enter` 在右侧面板里内联编辑（不弹窗）：
  - 输入 24 词：普通单行输入栏，**非空格字符显示 `*`、空格原样**；提交后 BIP39 校验和 → age 身份 → 立刻试解。
  - 用私钥试解：读一个 age 私钥 / ssh 私钥（经 `ssh-to-age`）→ 试解，并与本机当前身份比对。
  - 校验成功后（任一路），`w` 把这份身份写进 `sops.identity[].file`（第一次按下只是提示会覆盖，再按一次才写），`e` 把**面板里这份身份**（刚输入的 24 词 / 刚读的私钥文件，而不是本机当前身份）导出成 24 词到 `/dev/shm`（屏幕只显示路径）；若来自 24 词，导出结果必须与输入逐字一致。
  - 面板级快捷键只有 `w` / `e`；左侧两项不带键位。
  验收：词错一个字母 → 明确报"校验和不符（抄写错误）"；词对但过期 → 报"是另一把 key"。
- **FR-41** `E`（恢复面板内）导出当前身份为 24 词：写到 `/dev/shm/lazysop/mnemonic-<ts>.txt`（0600），**屏幕上只显示文件路径**，并提示抄写后 `shred`。
- **FR-42** 干净收尾：向导结束（无论成败）→ `shred -u` 所有临时文件 + 清屏 + 清剪贴板。

### M6 · 打磨

- **FR-50** 键位/主题配置热重载。
- **FR-51** 自定义命令（对齐 lazygit 的 `customCommands`）。
- **FR-52** 每次刷新后计算"漂移摘要"（比如列表里出现新键但 audit 报未声明 → 状态区显示 `!1`）。
- **FR-53** `c` 把工作区全部改动 `git add -A` 后提交（自动消息，不维护暂存区）；`p` 推当前分支，没有 upstream 时 `git push -u origin HEAD`。两者成功都不弹窗，只更新状态栏；失败也只写状态栏，完整输出留在命令日志。

---

## 10. 打包与分发

- 独立 Rust 项目：`cargo build` 即可用，不依赖 Nix。
- 同时提供 `package.nix`（`rustPlatform.buildRustPackage`），可被任何 flake 引用；本项目**不**把自己的打包写进 `~/nixos`（C2 的一部分：仓库侧只生成配置，不收录代码）。
- 依赖外部命令：`sops`、`ssh-to-age`、`wl-copy`（可选）、`git`（可选）。启动时探测并降级。
- BIP39 词表（2048 词，13 KB）编译进二进制（`include_str!`）。

---

## 11. 开放问题（实现前需拍板）

| # | 问题 | 候选 |
|---|---|---|
| Q1 | 值编辑器对多行/特殊字符/YAML 类型的保真 | (a) 全部按字符串 `set`（可能改变 `type: str`）(b) 读出原值的 YAML 类型并原样回写（需 `--input-type yaml` 配合） |
| Q2 | `.sops.yaml` 是否允许程序化改写（FR-33） | (a) 只生成片段（保守，推荐）(b) 精确文本插入（需解析注释/锚点） |
| Q3 | 多文件支持（未来 `secrets/*.yaml`） | (a) v1 单文件 (b) 配置里列多个文件，Secrets 面板按文件分组 |
| Q4 | `dotenv`/`json`/`binary` 格式 | (a) v1 只 yaml（本仓库现状）(b) 跟随 sops 的 `--input-type` |
| Q5 | 是否需要"secret 级 undo"（lazygit 的 `z`） | (a) 不做 (b) 每次写前备份到 `/dev/shm` 环形缓冲 |
| Q6 | 激活是否允许在 TUI 内跑长任务（几分钟的 rebuild） | (a) 挂起 TUI 流式看输出（推荐）(b) 后台跑 + 状态栏进度 |

---

## 12. 里程碑与验收门

| 里程碑 | 内容 | 完成判据 |
|---|---|---|
| **M1** | 只读：三态、主面板、复制、命令日志 | FR-01~07 全过 + INV-1/2/3/4 通过 |
| **M2** | CRUD | FR-10~16 全过 + `git diff` 干净（只改目标行） |
| **M3** | 收件人 + 历史 + rotate | FR-30~33 |
| **M4** | 激活 | FR-20~22，含"无身份/无 sudo/命令失败"三条降级路径 |
| **M5** | 恢复向导 | FR-40~42 + INV-5~7 |
| **M6** | 打磨 | FR-50~52 |

**建议不要跳 M1**：M1 单独就已经比现状（编辑 YAML + 记环境变量 + 手动核对 /run/secrets）好用，而且它是验证"抽象对不对"的最便宜方式。

---

## 13. lazygit 源码参考点（`~/lazygit`）

| 想抄什么 | 看哪里 |
|---|---|
| 面板布局与尺寸算法 | `pkg/gui/layout.go`、`pkg/gui/views.go` |
| 键位表结构与生成帮助 | `pkg/gui/keybindings.go`、`pkg/config/user_config.go`、`docs/keybindings/Keybindings_en.md`（自动生成） |
| 主面板渲染/换行/滚动 | `pkg/gui/main_view_render.go`、`pkg/gui/view_helpers.go` |
| 面板控制器分层 | `pkg/gui/controllers/`（每个面板一个 controller） |
| 上下文/焦点模型 | `pkg/gui/context/`、`pkg/gui/context.go` |
| 弹窗/菜单/Prompt 三种交互 | `pkg/gui/popup/`、`pkg/gui/menu_panel.go` |
| 命令日志面板 | `pkg/gui/command_log_panel.go` |
| 后台任务与进度 | `pkg/gui/tasks_adapter.go`、`pkg/gui/background.go` |

**原则**：lazygit 的 `Context`（哪个面板有焦点）+ `Controller`（该面板的按键处理）+ `Presentation`（如何渲染）三层分离，值得一比一照搬，因为它正是"面板背后的逻辑可替换"的关键结构 —— 把 git service 换成 sops service，其它层几乎不用动。
