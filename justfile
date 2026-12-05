# lazysop 开发任务（与 ~/lazygit 的 justfile 对齐）
default:
    just --list

# 在 flake 提供的开发环境里干活（等价于 `nix develop`）
dev:
    nix develop

# 调试构建（优化全关，便于断点）
build:
    cargo build

# 直接跑 TUI
run: build
    ./target/debug/lazysop

test:
    cargo test

# 端到端测试：真的调 sops（需要 sops + age 身份 + git）
#   just e2e ~/.config/age/master.key
e2e identity="~/.config/age/master.key":
    LAZYSOP_E2E=1 LAZYSOP_E2E_IDENTITY={{identity}} cargo test --test e2e_sops -- --nocapture

# 只跑渲染层测试（不需要 sops / 密钥）
ui-test:
    cargo test --test ui_render

fmt:
    nix fmt

lint:
    cargo clippy --all-targets -- -D warnings

# 本地全套：格式 + lint + 测试 + 打包
ci: fmt lint test
    nix flake check

# 只验证能否构建（不 switch，不需要 sudo）
build-nix:
    nix build .# --no-link --print-out-paths

# NixOS 侧引用本项目的用法（不会写进 ~/nixos，见需求书 C2）
#   inputs.lazysop.url = "path:/home/dudujerry/lazysop";
#   environment.systemPackages = [ inputs.lazysop.packages.${system}.default ];

# 安装 git 钩子（只写本地 config，不入库）
hooks:
    git config core.hooksPath .githooks
    @echo "git hooks 已启用：.githooks/pre-commit（treefmt 校验被提交文件）"

# 更新 flake 输入
update:
    nix flake update

# 更新 Rust 依赖
update-cargo:
    cargo update
