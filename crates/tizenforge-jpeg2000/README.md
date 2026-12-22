# tizenforge-jpeg2000

The crate `tizenforge-jpeg2000` is a copy of [`hayro-jpeg2000`](https://github.com/LaurenzV/hayro) 0.6.0 by Laurenz Stampfl that decodes on all processor cores. The crate `tizenforge-image` uses it for JPEG 2000 files, because the firmware of the TV has no library for this format.

The original decodes on one thread. This copy uses one thread for each processor core for large images, and the result has the same pixels. The changes are in these files:

- `src/j2c/decode.rs` and `src/j2c/bitplane.rs` decode the code blocks on the threads, because each code block is independent.
- `src/j2c/idwt.rs` does the wavelet transform for bands of rows on the threads. One sweep over a band does all steps, so the rows stay in the cache.

The copy has no features `image`, `simd` and `std`. The first is not necessary, the second has no code for ARMv7, and the threads always need the standard library.

The license is Apache-2.0 or MIT, the same as the original. The color profiles in `assets` have the license CC0.
