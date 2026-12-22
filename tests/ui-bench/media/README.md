# Orbit media browser

This benchmark runs the same media browser scene with each UI backend on the TV: `gles`, `efl`, `elementary`, `dali` and `slint`. The scene has a catalogue of 50 rails, 120 distinct JPEG posters and matching full-screen backdrops. A fixed trace moves through the rails for five circuits. The runner records launch time, CPU time, RSS, GPU memory and display events. `build.sh` also builds variants that remove one cost at a time. A decode microbenchmark and probes for the Samsung JPEG decoder, PNG decoding and the firmware codecs use the same fixtures.

The benchmark needs ImageMagick 7, fontconfig, Python 3, the TV dev shell and the installed development app `org.example.checks`. Keep the TV free of overlays and other users.

Run the commands from the platform root. Use a fresh output directory, so that the fixture archive contains only these JPEG and PNG files. The preview launches are separate from the measured launches.

```sh
work=$(mktemp -d)
bench=tests/ui-bench/media
"$bench/assets.sh" "$work/images"
nix develop -c "$bench/build.sh" "$work/bin"
PREVIEW=1 "$bench/run.sh" "$work/images/media.tar" "$work/bin"
"$bench/run.sh" "$work/images/media.tar" "$work/bin"
```

The runner prints a directory under `/tmp/ui-media.*` with links to the individual runs. Supply backend names after the build directory to run a subset. Use the measured directory as `out` below.

```sh
python3 "$bench/summary.py" "$out"/{gles,efl,elementary,dali,slint} --csv "$work/results.csv"
python3 "$bench/summary.py" "$bench/s90c.csv"
(cd tests/ui-bench && cargo test --locked --example media_efl --features media-efl)
```

The `s90c*.csv` and `s90c*.txt` files keep the results of the S90C.

More information:

- [ui-bench.md](../../../docs/ui-bench.md#media-benchmark) describes the runner, the variants, the workload, the counters and the steps of the decoder and codec probes.
- [ui-toolkits.md](../../../docs/ui-toolkits.md#media-browser) gives the results of the backends.
- [image-processing.md](../../../docs/image-processing.md) gives the results of the variants and the decode microbenchmark.
- [hardware-jpeg.md](../../../docs/hardware-jpeg.md) gives the results of the Samsung JPEG decoder.
