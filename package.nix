# 独立可引用的打包（需求书 §10）：
#   pkgs.callPackage ./package.nix { }
# 不依赖 NixOS 模块系统，任何 flake 都能直接引用。
{
  lib,
  rustPlatform,
}:

rustPlatform.buildRustPackage {
  pname = "lazysop";
  version = "0.1.0";

  src = lib.cleanSource ./.;

  # 依赖锁定在 Cargo.lock（crates.io 上的 crate 无需 outputHashes）
  cargoLock.lockFile = ./Cargo.lock;

  # 外部命令在运行时探测、缺失即降级（需求书 §10），因此不做包装、不写死 PATH。
  doCheck = true;

  meta = {
    description = "lazygit 的皮，sops 的芯 —— sops + age 的 TUI";
    homepage = "https://github.com/dudujerry/lazysop";
    license = lib.licenses.mit;
    mainProgram = "lazysop";
    platforms = lib.platforms.unix;
  };
}
