{
  description = "TizenForge Platform: Rust libraries for TV windows, graphics, audio, input and video playback";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.11";
    loader = {
      url = "git+https://github.com/TizenForge/loader.git";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      loader,
    }:
    let
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
      inherit (loader.lib) tv;
      inherit (loader.packages.${system}) rustc-cross;
      version = (pkgs.lib.importTOML ./Cargo.toml).workspace.package.version;
      crateNames = builtins.attrNames (
        pkgs.lib.filterAttrs (
          name: type: type == "directory" && builtins.pathExists (./crates + "/${name}/Cargo.toml")
        ) (builtins.readDir ./crates)
      );
      crateStub =
        name:
        let
          manifest = pkgs.lib.importTOML (./crates + "/${name}/Cargo.toml");
          targetFolders = {
            test = "tests";
            example = "examples";
            bench = "benches";
            bin = "src/bin";
          };
          # cargo refuses a manifest that names a target file that does not exist.
          targetFiles = pkgs.lib.concatLists (
            pkgs.lib.mapAttrsToList (
              kind: folder: map (target: target.path or "${folder}/${target.name}.rs") (manifest.${kind} or [ ])
            ) targetFolders
          );
        in
        ''
          mkdir -p $out/crates/${name}/src
          cp ${./crates + "/${name}/Cargo.toml"} $out/crates/${name}/Cargo.toml
          touch $out/crates/${name}/src/lib.rs
        ''
        # cargo refuses a manifest with `links` and no build script.
        + pkgs.lib.optionalString (builtins.pathExists (./crates + "/${name}/build.rs")) ''
          echo 'fn main() {}' > $out/crates/${name}/build.rs
        ''
        + pkgs.lib.concatMapStrings (file: ''
          mkdir -p "$(dirname $out/crates/${name}/${file})"
          touch $out/crates/${name}/${file}
        '') targetFiles;
      src = pkgs.lib.fileset.toSource {
        root = ./.;
        fileset = pkgs.lib.fileset.unions [
          ./Cargo.toml
          ./Cargo.lock
          ./rustfmt.toml
          ./crates
          ./xtask/Cargo.toml
          ./xtask/src
        ];
      };
      cargoDeps = rustc-cross.rustPlatform.importCargoLock { lockFile = ./Cargo.lock; };
      # The dependencies build from the manifests only, so a change of the sources keeps them.
      stubs = pkgs.runCommand "tizenforge-stubs" { } (
        ''
          mkdir -p $out/xtask/src
          cp ${./Cargo.toml} $out/Cargo.toml
          cp ${./Cargo.lock} $out/Cargo.lock
          cp ${./xtask/Cargo.toml} $out/xtask/Cargo.toml
          touch $out/xtask/src/main.rs
        ''
        + pkgs.lib.concatMapStrings crateStub crateNames
      );
      # The setup hook copies the vendored crates with new times, and cargo then runs their build scripts again.
      keepVendorTimes = ''
        find $cargoDepsCopy -exec touch -h -d @1 {} +
      '';
      withDependencies =
        name: attrs:
        let
          common = attrs // {
            inherit version cargoDeps;
            sourceRoot = "source";
            nativeBuildInputs = attrs.nativeBuildInputs ++ [ pkgs.zstd ];
          };
          dependencies = pkgs.stdenv.mkDerivation (
            common
            // {
              pname = "tizenforge-${name}-dependencies";
              src = stubs;
              unpackPhase = "cp -r --no-preserve=mode ${stubs} source\nrunHook postUnpack";
              prePatch = keepVendorTimes;
              installPhase = ''
                mkdir -p $out
                tar -c target | zstd -T0 -o $out/target.tar.zst
              '';
            }
          );
        in
        pkgs.stdenv.mkDerivation (
          common
          // {
            pname = "tizenforge-${name}";
            inherit src;
            unpackPhase = "cp -r --no-preserve=mode ${src} source\nrunHook postUnpack";
            prePatch = keepVendorTimes + ''
              zstd -d < ${dependencies}/target.tar.zst | tar -x
            '';
            installPhase = attrs.finalInstall;
            buildPhase = attrs.finalBuild;
          }
        );
      hostTools = [
        rustc-cross
        rustc-cross.rustPlatform.cargoSetupHook
      ];
      cargoCross = ''
        export CARGO_TARGET_${tv.cargoEnv}_LINKER=${loader.lib.toolchain.linker}
        export CARGO_TARGET_${tv.cargoEnv}_RUSTFLAGS="${tv.rustFlags}"
      '';
      app =
        folder: name:
        (import (folder + "/${name}/flake.nix")).outputs {
          self = null;
          inherit loader;
          platform = self;
        };
      templateApps = pkgs.lib.genAttrs [ "gl" "minimal" "slint" ] (app ./templates);
      testApps = pkgs.lib.genAttrs [
        "checks"
        "peer"
        "pip"
        "settings"
      ] (app ./tests);
      # The attributes follow the folders, so .#templates.slint builds templates/slint, and .#templates builds all templates.
      # The apps only show and test the crate, so they are debug builds.
      legacyPackages = {
        templates = folderApps "templates" templateApps;
        tests = folderApps "tests" testApps // {
          # The same checks as root, for the calls that the TV refuses to an app of the owner.
          checks-root =
            (testApps.checks.lib.package {
              prefix = "org.example";
              context = "root";
            }).debug;
        };
      };
      folderApps =
        folder: flakes:
        let
          apps = pkgs.lib.mapAttrs (_: flake: flake.packages.${system}.default.debug) flakes;
        in
        pkgs.linkFarm "tizenforge-${folder}" apps // apps;
      abi = pkgs.lib.toInt (
        pkgs.lib.head (
          builtins.match ".*\npub const ABI: u32 = ([0-9]+);.*" (
            builtins.readFile ./crates/tizenforge-app/src/application.rs
          )
        )
      );
    in
    {
      lib = pkgs.lib.mapAttrs (_: flake: flake.lib.package) (templateApps // testApps);
      legacyPackages.${system} = legacyPackages;
      checks.${system} = {
        tests = withDependencies "tests" {
          nativeBuildInputs = hostTools;
          buildPhase = "cargo test --offline --workspace --exclude xtask --all-features --no-run";
          finalBuild = "set -o pipefail; cargo test --offline --workspace --exclude xtask --all-features 2>&1 | tee $TMPDIR/tests";
          finalInstall = "cp $TMPDIR/tests $out";
        };
        # clippy checks the crate for the TV, so it also covers what cargo check would.
        clippy =
          let
            clippy = flags: ''
              export CARGO_TARGET_${tv.cargoEnv}_RUSTFLAGS="${tv.rustFlags}"
              export CC_${tv.cargoEnvLower}=${loader.lib.toolchain}/bin/tv-cc
              export AR_${tv.cargoEnvLower}=${loader.lib.toolchain}/bin/tv-ar
              cargo clippy --offline --workspace --exclude xtask --target ${tv.rustTarget} --all-features --all-targets ${flags}
            '';
          in
          withDependencies "clippy" {
            nativeBuildInputs = [
              rustc-cross
              rustc-cross.rustPlatform.cargoSetupHook
            ];
            buildPhase = clippy "";
            finalBuild = clippy "-- -D warnings";
            finalInstall = "touch $out";
          };
        format = pkgs.runCommand "tizenforge-format" { nativeBuildInputs = [ rustc-cross ]; } ''
          cd ${src}
          dirs=""
          for dir in crates xtask templates tests; do
            if [ -d "$dir" ]; then dirs="$dirs $dir"; fi
          done
          find $dirs -name '*.rs' -not -path '*/target/*' -not -path 'crates/tizenforge-sys/src/*' | xargs rustfmt --check --edition 2024
          touch $out
        '';
        interface-version = pkgs.runCommand "tizenforge-interface-version" { } ''
          echo "The crate has interface ${toString abi}, loader has ${toString loader.lib.abi}." | tee $out
          test ${toString abi} = ${toString loader.lib.abi}
        '';
      };
      # bindgen of xtask loads libclang at run time.
      devShells.${system}.default = loader.devShells.${system}.default.overrideAttrs (old: {
        LIBCLANG_PATH = "${pkgs.lib.getLib pkgs.llvmPackages.libclang}/lib";
      });
      templates = {
        default = self.templates.slint;
        slint = {
          path = ./templates/slint;
          description = "A native Slint app for Samsung Tizen TVs";
        };
        gl = {
          path = ./templates/gl;
          description = "A native app that draws with OpenGL ES on Samsung Tizen TVs";
        };
      };
      formatter.${system} = pkgs.nixfmt;
    };
}
