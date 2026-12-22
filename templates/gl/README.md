# GL app

A native Rust app for Samsung Tizen TVs that draws with OpenGL ES, made with [TizenForge](https://github.com/TizenForge/platform). `src/lib.rs` opens the window, draws with `glow` and handles pause, resume and the Back key. `flake.nix` has the app ID, the name and the icon. Add the privileges of the app to `privileges` in `flake.nix`.

Before the first build, change `id`, `name` and the prefix `org.example` in `flake.nix`, and change `name` in `Cargo.toml`. The package ID is `<prefix>.<id>`.

## Build

You need Linux on `x86_64` and [Nix](https://nixos.org/download/) with flakes. Nix reads only the files that git knows, so run `git add -A` after you add a file.

```sh
nix build            # release package: result/<package ID>.tpk
nix build .#debug    # debug package
nix flake check      # debug build, clippy and rustfmt
```

`nix build` builds the crate `tizenforge-app` and the app crate again after each change. The shell keeps the cargo cache and builds without LTO, so use it while you change code:

```sh
nix develop          # shell with the TV toolchain
cargo build --release
nix run .#pack       # packs the library of cargo into <package ID>.tpk
```

## Install on a TV

Put the TV in Developer Mode with the address of your PC.

[tizenforge](https://github.com/TizenForge/tizenforge) builds, signs, installs and starts the app in one command:

```sh
tizenforge run --root .
```

tizenforge stops the app after 5 seconds. `--seconds` changes the time, and `--keep` lets the app run. When tizenforge gets root on the TV, it also prints the log of the app and its screenshots. [Run and install apps](https://github.com/TizenForge/tizenforge/blob/main/docs/run.md) describes the run steps, keys and result fields. [TV access](https://github.com/TizenForge/tizenforge/blob/main/docs/tv-access.md) describes the TV lock.

The TV installs only signed packages. `nix run .#sign` signs the release package into the current folder. `nix run .#sign -- <file> <output>` signs another package, for example the one of `nix run .#pack`. The output must not be the same file as the package. Without settings, it signs with the public development certificates. To sign with your own certificates, set `TV_SIGN_DIR` to a folder with `author.p12`, `distributor.p12` and the file `password`. [Package signing](https://github.com/TizenForge/loader/blob/main/docs/signing.md#certificates) of loader describes the certificates.

With [Tizen Studio](https://developer.samsung.com/smarttv/develop/getting-started/setting-up-sdk/installing-tv-sdk.html), sign the package, then install it and start it with `sdb` and the `tizen` command:

```sh
nix run .#sign
sdb connect <TV address>
tizen install -s <TV address>:26101 --name <package ID>.tpk -- .
tizen run -s <TV address>:26101 -p <package ID>
```

## Publish

1. Increase `version` in `Cargo.toml`. The TV installs an update only with a higher version.
2. Push the tag `v<version>`, for example `v1.2.0`. The workflow `Release` checks that the tag and the version agree, builds the package, signs it with the public development certificates and attaches `<package ID>.tpk` to a GitHub release. A tag with a suffix, for example `v1.3.0-beta.1`, makes a pre-release.

[Apps2Samsung](https://github.com/Apps2Samsung/Apps2Samsung) signs the package again with the certificate of each user when it installs the app. To list the app in Apps2Samsung, add it to the [community catalog](https://github.com/Apps2Samsung/tizen-community-packages) or to your own repository made from [repository-template](https://github.com/Apps2Samsung/repository-template). `packages/README.md` of the community catalog describes the catalog fields.
