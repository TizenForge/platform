# TV card benchmark

This benchmark measures a card scene on the TV: the first render, the time from a key to the next frame, the frame gaps and the RSS. The scene has a title, eight cards in a row and a text prompt. It runs with EFL, with the GLES and Slint reference apps, with native DALi and NUI, and as DOM and WebGL web widgets. EFL variants add one layer at a time. The runner also does functional checks of the DALi and EFL crates.

This is a development TV test for the S90C on Tizen 7. EFL needs the installed `org.example.checks` host. The GLES and Slint reference apps are not in this repository, and they need the old `org.example.gles` host. Each invocation locks the TV, replaces the library of the host app and restores the original library on exit. Leave the TV alone during the key sequence.

From the platform repository root, build EFL in the dev shell and run it:

```sh
nix develop -c cargo build --manifest-path tests/ui-bench/Cargo.toml --release --locked --features cards
tests/ui-bench/cards/run.sh efl tests/ui-bench/target/armv5te-unknown-linux-gnueabi/release/libui_bench.so
```

To compare with the reference apps, give the path of their saved library as the second argument:

```sh
tests/ui-bench/cards/run.sh gles <path>/libgles_cards.so
tests/ui-bench/cards/run.sh slint <path>/libslint_cards.so
```

Set `STARTS=0` for the key test alone. The output directory under `/tmp` contains the logs and a copy of the tested library. Run `python3 tests/ui-bench/cards/summary.py DIRECTORY` to process a run again. [s90c.json](s90c.json) keeps the results of the S90C.

More information:

- [ui-bench.md](../../../docs/ui-bench.md#card-benchmark) describes the runner and gives the library hashes, the steps for NUI, web, DALi and the EFL layers, and the recovery of an interrupted run.
- [ui-bench.md](../../../docs/ui-bench.md#calling-dali-from-rust) gives the functional checks of the DALi and EFL crates.
- [ui-toolkits.md](../../../docs/ui-toolkits.md#card-scene-with-elementary-and-evas) gives the results.
