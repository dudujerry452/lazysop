# lazysop

lazygit 的皮，sops 的芯。

一个独立的 sops 密钥管理 TUI：面板结构 / 键位 / 弹窗 / 命令日志基本一比一复刻
[lazygit](https://github.com/jesseduffield/lazygit)，把面板背后的 git 逻辑换成
sops + age 的逻辑（查看、增删改、激活检测、24 词恢复）。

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

### 已知取舍（对应需求书 §11 的开放问题）

- Q1：值一律按字符串 `set`（多行值会被写成单行字符串）。
- Q2：`.sops.yaml` **不程序化改写**，只生成片段/预览（保守方案）。
- Q3/Q4：v1 单文件、只支持 YAML。
- Q5：不做 secret 级 undo —— 用 git 兜底（`git diff` 是唯一的"撤销"）。

## 键位

TUI 里按 `?`。键位表只有一份（`src/keymap.rs`），帮助弹窗和提示条都从它生成。
