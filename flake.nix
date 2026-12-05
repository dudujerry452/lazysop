{
  description = "lazysop — lazygit 的皮，sops 的芯（sops + age 的 TUI）";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    systems.url = "github:nix-systems/default";
    flake-parts.url = "github:hercules-ci/flake-parts";
    flake-compat.url = "https://flakehub.com/f/edolstra/flake-compat/1.tar.gz";
    treefmt-nix = {
      url = "github:numtide/treefmt-nix";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    inputs@{ flake-parts, systems, ... }:
    flake-parts.lib.mkFlake { inherit inputs; } {
      systems = import systems;
      imports = [ inputs.treefmt-nix.flakeModule ];

      perSystem =
        {
          pkgs,
          self',
          ...
        }:
        let
          lazysop = pkgs.callPackage ./package.nix { };
        in
        {
          packages = {
            default = lazysop;
            inherit lazysop;
          };

          apps.default = {
            type = "app";
            program = "${self'.packages.default}/bin/lazysop";
            meta.description = "lazysop TUI";
          };

          devShells.default = pkgs.mkShell {
            name = "lazysop-dev";

            packages = with pkgs; [
              # Rust 工具链
              cargo
              rustc
              rustfmt
              clippy
              rust-analyzer

              # Nix / 仓库维护
              just
              nixfmt

              # 运行时被调用的外部命令（需求书 §10）
              sops
              age
              ssh-to-age
              wl-clipboard
              git
              jq
            ];

            env = {
              RUST_BACKTRACE = "1";
              # 需求书 C1：TUI 只认一个 sops 文件 + 一份配置，
              # 这里只放一个"示例配置"路径方便手测，不影响运行逻辑。
              LAZYSOP_DEV_CONFIG = "${toString ./.}/config/example.toml";
            };

            shellHook = ''
              echo "lazysop dev shell"
              echo "  cargo / rustc : $(cargo --version)"
              echo "  sops          : $(sops --version 2>/dev/null | head -1)"
              echo "  just --list   : 可用的开发任务"
            '';
          };

          treefmt = {
            projectRootFile = "flake.nix";
            programs.nixfmt.enable = true;
            programs.rustfmt.enable = true;
            programs.taplo.enable = true;
          };

          checks = {
            build = self'.packages.default;
            # 只是把 clippy 当断言跑一遍：不产出可安装的东西。
            clippy = lazysop.overrideAttrs (_: {
              pname = "lazysop-clippy";
              nativeCheckInputs = [ pkgs.clippy ];
              checkPhase = ''
                cargo clippy --all-targets -- -D warnings
              '';
              installPhase = ''
                mkdir -p $out
              '';
            });
          };
        };

      flake = {
        overlays.default = final: _prev: {
          lazysop = final.callPackage ./package.nix { };
        };
      };
    };
}
