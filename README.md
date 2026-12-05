# lazysop

lazygit 的皮，sops 的芯。

一个独立的 sops 密钥管理 TUI：面板结构 / 键位 / 弹窗 / 命令日志基本一比一复刻
[lazygit](https://github.com/jesseduffield/lazygit)，把面板背后的 git 逻辑换成
sops + age 的逻辑（查看、增删改、激活检测、24 词恢复）。

源码：<https://github.com/dudujerry452/lazysop>（public，`nix` 可直接 `github:` 引用）

## 文档

- **[REQUIREMENTS.md](./REQUIREMENTS.md)** —— 需求书 v0.1（唯一权威文档）
- 参考实现源码：`~/lazygit`（Go，参考版 `68d3699`）

## 开发环境（flake + git）

环境全部由 `flake.nix` 定义，任何人拿到仓库 `nix develop` 即得同一套工具链：

```bash
nix develop                 # 进入开发 shell（rust 工具链 + sops/age/ssh-to-age/wl-clipboard/just）
direnv allow                # 或者用 .envrc 自动进入
just --list                 # 常用任务
just run                    # 构建并跑 TUI
nix build .#                # 打包（rustPlatform.buildRustPackage，见 package.nix）
nix flake check             # 构建 + clippy + treefmt 三项验收
nix fmt                     # nixfmt / rustfmt / taplo
```

仓库维护约定：

- `flake.nix` 用 flake-parts 组装：`packages.default`、`devShells.default`、`checks.{build,clippy}`、
  `formatter`（treefmt-nix）、`overlays.default`；`default.nix` / `shell.nix` 是 flake-compat 兼容层，
  给没有 flakes 的旧 Nix 用。
- 打包逻辑独立成 `package.nix`，可被任何 flake `callPackage`（需求书 §10）；
  本项目**不**把自己的打包写进 `~/nixos`，`~/nixos` 只按 C2 生成 `~/.config/lazysop/config.toml`。
- `.githooks/pre-commit` 在提交前用 treefmt 校验被修改的 `.rs/.nix/.toml`；
  启用一次即可（`just hooks`，只写本地 `core.hooksPath`）。
- 依赖锁在 `flake.lock` + `Cargo.lock`；升级分别是 `just update` 与 `just update-cargo`。
- 配置样例见 `config/example.toml`（需求书 §6）；真实配置由外部生成，TUI 只读。

外部命令（`sops`、`ssh-to-age`、`wl-copy`、`git`）在启动时探测、缺失即降级（需求书 §10），
所以打包时**不**用 `wrapProgram` 固定 PATH —— 开发 shell 里的版本只为方便手测。

## 三条最容易被违反的约束

1. **零仓库耦合**：TUI 只认「一个 sops 文件 + 一份配置」，不认识 `~/nixos` / flake / NixOS。
   依赖方向是反的——由 Nix 侧生成 `~/.config/lazysop/config.toml`。
2. **明文永不落盘**：只在内存与 `/dev/shm`；值/词永不进 argv；命令日志强制打码。
3. **重活全交子进程**：`sops` / `age` / `ssh-to-age` 干所有密码学，本项目不重新实现。

## 状态

M1–M6 已实现（不是骨架，能对真实 secrets 文件跑）：

| 里程碑 | 内容 | 状态 |
|---|---|---|
| M1 | 三态判定（content 级）、5 面板、主面板明细、命令行日志、搜索/区间选择、帮助弹窗 | ✅ |
| M2 | 编辑 / 新建 / 删除 / 复制 / 声明片段 / 失败弹窗 | ✅ |
| M3 | 收件人（头部 ∪ 别名）、历史（只提取键名）、rotate / updatekeys | ✅ |
| M4 | 激活（挂起 TUI、流式输出、结束后重算 + 残留告警） | ✅ |
| M5 | 恢复向导（BIP39 → bech32 → 试解 → 比对 → 写回），导出 24 词到 /dev/shm | ✅ |
| M6 | 配置热重载（`R`）、`custom_commands`、漂移摘要（`!N 未声明`） | ✅ |

### 与原需求书的实测偏差

需求书里的事实基线都以本机实测为准，实现时又发现三处需要修正：

1. **`wl-copy --paste-once` 在本机不可用**（F16 的补充）：常驻的 `wl-clip-persist`
   会立刻把空内容重新服务出去，粘到的是空串。因此复制改成**普通 `wl-copy` +
   `ui.clipboard_clear_sec` 后清空**；清空做两步（`--clear` 后再写空串），否则
   persist 会把 "Nothing is copied" 重新播出去。
2. **`sops set` 会让 `git diff` 多出三行**（F2 的实际边界）：目标键那一行之外，
   `lastmodified` 和 `mac` 也会变。收件人数量确实不变（这条 F2 是对的）。
3. **sops 3.12 重写文件头时把 `- enc:` 放在 `- recipient:` 前面**：解析器两种顺序都认，
   否则 `sops set` 之后 stanza 数会变 0。
4. **F4 只对 `updatekeys` 成立**：实测 sops 3.12 / 3.13 的 `set` 和 `rotate` 都**不需要**
   `.sops.yaml` 在 cwd 旁边（只用文件里已有的收件人 / data key）；而 `sops updatekeys`
   只在 **cwd** 里找 `.sops.yaml`（cwd 不对就 `config file not found`，退出码 1，
   哪怕文件路径是绝对的、文件所在目录里也有 `.sops.yaml`）。
   `workdir` 因此仍然必须是仓库根：`updatekeys`、`git`（status/diff/log/show）、
   `audit.command`（脚本自己跑 `git rev-parse` 和 `nix eval .#…`）、`history.command`、
   `activate.command`、`:` shell 都以它为 cwd。

### 审计怎么判「声明」和「引用」

TUI 自己不理解 Nix。它只做两件事：跑 `audit.command`、把 stdout 解析成条目。

**声明**（`audit.rs::parse` 里的 `declared`）来自审计脚本里的这一行：

```bash
nix eval --json ".#nixosConfigurations.$HOST.config.sops.secrets" --apply 'builtins.attrNames'
```

也就是把 **NixOS 侧 `sops.secrets` 这个 attrset 的键名**当"声明清单"，再和密文的顶层键
（`grep -E '^[a-z0-9_]+:'`）做集合差：只在一侧出现的就分别报"孤儿 / 悬空声明"。

**引用**是纯文本 grep，没有语义分析：

```bash
# 仓库内：.nix 文件里出现 /run/secrets/<k> 或 sops.secrets.<k>（注释也算）
grep -rn --include=*.nix -oE '/run/secrets/[A-Za-z0-9_.-]+|sops\.secrets\."?[A-Za-z0-9_-]+' .
# 仓库外：脚本里写死的一份路径清单
outside=("$HOME/.zshrc_ext" "$HOME/.zshenv" "$HOME/.zprofile" "$HOME/.profile" "$HOME/.bashrc")
outside+=("$HOME/.config/systemd/user")
```

所以 `.zshrc_ext` 之所以出现在"引用方"那一列，是因为它就在上面这个数组里，而且文件里
确实有一行 `export ANTHROPIC_API_KEY=$(cat /run/secrets/anthropic_api_key)`。想让别的地方
也算"引用"，把路径加进这个数组（或改成扫描整个 `~/.config`）。

### 声明不是必需的（严重性怎么分）

`~/nixos` 侧已经把 `sops.secrets` 改成**从密文自动派生**（`common/sops/default.nix` 里读文件
列顶层键），所以：

- 密文里新增一个键 → 只要文件是被 git 跟踪的（新建文件要先 `git add`），rebuild 就会把它解到
  `/run/secrets/<key>`，**不需要再改任何 Nix 代码**，也不需要"声明"这一步；
- 因此"未声明"只是**提示**（黄色 `!` / 状态区 `audit ⚠N`），不是错误：不声明也能 `sops -d` 解出来；
- 真正的**错误**只有三种：② 悬空声明（声明了但密文没有 → 激活会失败）、
  ④ 悬空引用（代码引用了但密文没有 → 运行期缺文件）、⑤ 明文泄漏。

对应地，审计脚本的退出码是 0=一致 / 1=有发现 / 2=环境错误，TUI 会把 1 当"有发现"照常解析，
并按小节 ①→提示、②④⑤→错误来上色。

### 已知取舍（对应需求书 §11 的开放问题）

- Q1：值一律按字符串 `set`（多行值会被写成单行字符串）。
- Q2：`.sops.yaml` **不程序化改写**，只生成片段/预览（保守方案）。
- Q3/Q4：v1 单文件、只支持 YAML。
- Q5：不做 secret 级 undo —— 用 git 兜底（`git diff` 是唯一的"撤销"）。

## 键位

TUI 里按 `?`。键位表只有一份（`src/keymap.rs`），帮助弹窗和提示条都从它生成。

## 测试

```bash
cargo test                     # 82 个：60 单测 + 15 渲染 + 7 端到端（缺 sops 时自动跳过）
cargo test --test ui_render    # 只跑渲染层（TestBackend，不需要终端/密钥）
just e2e                       # 真的调 sops：在 /dev/shm 建临时仓库跑 set/unset/rotate/三态
```

| 层 | 覆盖 |
|---|---|
| 单测 | 状态判定四态 + existence 模式、JSON 值归一化、配置解析/校验、audit 解析（声明反推）、BIP39/bech32（与 `age-mnemonic.py` 交叉验证）、masking、shm 0600/shred、proc 环境白名单/超时、gitx（真 git 临时仓库）、命令日志滚动 |
| 渲染 | 五面板、状态区三行、弹窗（帮助/确认/菜单/输入/消息）、屏幕模式、@ 切日志、窄终端不崩、状态行不超宽、**明文未按显示键时不出现在屏幕上** |
| 端到端 | 身份探测 → 解密、`set` 只动目标键且 argv 无值、`unset`、`rotate` 不动收件人、content 级三态（多一个换行也算 STALE）、App 启动到刷新 |

## UI

- 三行状态区：`[屏幕模式] file · workdir` / `identity … 激活 N● N◐ N○`（右侧键数·收件人数）/ `git … activate … clipboard Ns 后清空`
- 列表面板：行首状态符号 + 满宽反显选中条、右对齐滚动位置 `3/10`、标记 `✻`
- 主面板：键名标题 + 分隔线 + 标签列（状态/声明/副本/密文/文件）→ 明文区；滚动显示百分比
- 命令日志：`✓/✗` + 时间 + 标题 + 状态·耗时，失败行额外带 stderr 首行
- 弹窗：确认（y/n 高亮）、菜单（满宽高亮 + 数字直选）、输入（助记词显示 `n/24 词`、不回显）、消息（可滚动、可复制）
- 配色集中在 `src/theme.rs`，一处改全局变
