# tizenforge-dav1d

The crate `tizenforge-dav1d` builds the AV1 decoder dav1d 1.5.4 from source and decodes one picture of AV1 data. The crate `tizenforge-image` uses it for AVIF files, because the firmware of the TV has no library for AV1 that an app can call.

The C source comes from the crate `hwcodec-dav1d-src`, which holds the files of the official release. The build uses the ARMv7 NEON assembler code of dav1d when the target has the feature `neon`. The development host uses the C code. The build needs a C compiler for the target, and the dev shell of this repository has one.

The crate always compiles dav1d with optimization, also in a debug build of an app. dav1d has the BSD 2-clause license, and an app that contains it must include the copyright notice of dav1d.
