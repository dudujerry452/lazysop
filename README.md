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
  本项目**不**把自己的打包写进 `~/nixos`；`~/nixos` 只负责装包，配置文件在独立的
  `~/secrets/manifest.toml`（见下面「命令行取一个值」）。
- `.githooks/pre-commit` 在提交前用 treefmt 校验被修改的 `.rs/.nix/.toml`；
  启用一次即可（`just hooks`，只写本地 `core.hooksPath`）。
- 依赖锁在 `flake.lock` + `Cargo.lock`；升级分别是 `just update` 与 `just update-cargo`。
- 配置样例见 `config/example.toml`（需求书 §6）；真实配置由外部（独立 secrets 仓库或手写）生成，TUI 只读。

外部命令（`sops`、`ssh-to-age`、`wl-copy`、`git`）在启动时探测、缺失即降级（需求书 §10），
所以打包时**不**用 `wrapProgram` 固定 PATH —— 开发 shell 里的版本只为方便手测。

## 命令行取一个值（`sk`）

TUI 是交互入口；shell 里要的是 `export X="$(sk KEY)"`。`sk` 和 TUI 是同一个包里的两个
二进制，读**同一份 manifest**（就是 TUI 的配置文件，没有第二套格式）：

```bash
sk --list                 # 只列键名，不解密、不需要身份
sk anthropic_api_key      # 裸值到 stdout（无尾随换行，适合 $(...)）
```

manifest 的查找顺序：`-c/--config` → `$SECRETS_MANIFEST` → `$LAZYSOP_CONFIG` →
`~/secrets/manifest.toml` → `$XDG_CONFIG_HOME/lazysop/config.toml`（旧位置，最后）。
推荐把密文和 manifest 放在仓库外（例如 `~/secrets/`），`~/nixos` 只认识 TUI 的包，
不再生成配置、也不负责开机解密（需求书 C2 的延伸）。

shell 启动不跑 sops：manifest 里的 `[shell.exports]` 定义“环境变量 → 密文键名”，
`sk --export` 一次解出全部，`eval "$(sk --export)"` 即可。默认的 `~/.zshrc_ext`
只在第一次用到 `tccli` / `rclone` / `pi` 等命令时加载。

## 系统级物化（`sk-refresh`）

`sk-refresh` 是同一个包里的第三个二进制。它读 manifest 的 `[materialize]`，用
`sops -d` 一次解出全部值，再写 `/run/secrets/<key>`（tmpfs，临时文件 + rename、
`0400`、可 chown、按状态文件清理旧键）。密码学仍然只交给 sops。

Nix 侧只做三件事：**装包、挂 systemd unit、把 manifest 路径写进 wrapper**；
不 import sops-nix，不解析 manifest。参考接线在 `~/nixos/common/secrets/default.nix`：

```nix
systemd.services.sk-refresh = {
  wantedBy = [ "multi-user.target" ];
  after = [ "local-fs.target" "sshd-keygen.service" ];
  serviceConfig = {
    Type = "oneshot";
    RuntimeDirectory = "secrets";
    ExecStart = "${sk-refresh}/bin/sk-refresh";
  };
};
```

manifest 示例：

```toml
[materialize]
enable   = true
target   = "/run/secrets/{key}"
all      = true                # 或 false + allow = ["key", ...]
identity = "host"              # root 用 /etc/ssh/ssh_host_ed25519_key
owner    = "dudujerry"
mode     = "0400"
cleanup  = true
```

触发点：开机 `sk-refresh.service`、rebd `system.activationScripts`、手动
`sudo sk-refresh` / `sudo sk-refresh --dry-run`。以 root 运行但没给 `--root` 会直接拒绝；
system wrapper 已经写死 `--config <manifest> --root /run/secrets`。

## 三条最容易被违反的约束

1. **零仓库耦合**：TUI 只认「一个 sops 文件 + 一份 manifest」，不认识 `~/nixos` / flake / NixOS。
   依赖方向是反的——Nix 只负责装包，manifest 由独立的 `~/secrets` 维护。
2. **明文永不落盘**：只在内存与 `/dev/shm`；值/词永不进 argv；命令日志强制打码。
3. **重活全交子进程**：`sops` / `age` / `ssh-to-age` 干所有密码学，本项目不重新实现。

## 状态

M1–M6 已实现（不是骨架，能对真实 secrets 文件跑）：

| 里程碑 | 内容 | 状态 |
|---|---|---|
| M1 | 三态判定（content 级）、5 面板、主面板明细、命令行日志、搜索/区间选择、帮助弹窗 | ✅ |
| M2 | 编辑 / 新建 / 删除 / 复制 / 声明片段 / 失败弹窗 | ✅ |
| M3 | 收件人（头部 ∪ 别名）、rotate / updatekeys | ✅（历史面板已删：没用） |
| M4 | 激活（挂起 TUI、流式输出、结束后重算 + 残留告警） | ✅ |
| M5 | 恢复：左侧两项「输入 24 词」/「用私钥试解」，各自一整块右侧面板；校验成功后 `w` 存成本机身份、`e` 把面板里这份身份导出成 24 词 | ✅ |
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
   `audit.command`（脚本自己跑 `git rev-parse` 等）、
   `activate.command`、`:` shell、`c`/`p` 都以它为 cwd。

### 审计面板是什么

`audit.command` 是**你自己提供的一条外部命令**（默认指向 `~/nixos/scripts/sops-audit.sh`），
lazysop 只负责：在 `workdir` 下跑它、把 stdout 按 `✓ / ✗ / - / ==节==` 解析成条目、显示在
面板 4 里，让你能过滤、看详情、复制。它不检查任何"声明"——那是脚本自己的事。

严重性按小节决定（脚本输出里的 `== ① …`）：
- ① 类小节：提示（黄 `!`、状态区 `audit ⚠N`）
- 其他小节里的 `✗`：错误（红 `✗`、状态区 `audit ✗N`）
- 退出码 0 = 一致、1 = 有发现、2 = 环境错误；1 会照常解析，2 才当命令失败。

**声明的概念已经从 lazysop 里去掉了**：`~/nixos` 的 `sops.secrets` 现在由密文自动派生，
密文里有的键 rebuild 后都会出现在 `/run/secrets`，不需要在任何地方再写一遍名字。

### 已知取舍（对应需求书 §11 的开放问题）

- Q1：值一律按字符串 `set`（多行值会被写成单行字符串）。
- Q2：`.sops.yaml` **不程序化改写**，只生成片段/预览（保守方案）。
- Q3/Q4：v1 单文件、只支持 YAML。
- Q5：不做 secret 级 undo —— 用 git 兜底（`git diff` 是唯一的"撤销"）。

## 键位

TUI 里按 `?`。键位表只有一份（`src/keymap.rs`），帮助弹窗和提示条都从它生成。

Git：`c` 把工作区全部改动 `git add -A` 后提交（自动消息，不维护暂存区）；
`p` 推当前分支（`git push`）。命令跑的时候状态栏左侧会转圈，`p` 慢的时候能看出按到了。
两者成功都不弹窗，只更新状态栏；失败也只写状态栏，完整输出在命令日志（`@`）里。
激活命令结束时直接回到界面，不再等“按回车”。

## 测试

```bash
cargo test                     # 104 个：70 单测 + 3 sk + 7 端到端 + 24 渲染（缺 sops 时自动跳过）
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
