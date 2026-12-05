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

开发环境已就位（flake + git + 可构建的骨架），功能实现尚未开工。
建议从 M1（只读：三态 + 主面板 + 复制 + 命令日志）开始。
