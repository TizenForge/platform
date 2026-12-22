# tizenforge-sys

The crate `tizenforge-sys` has the raw declarations of the native libraries of Samsung Tizen TVs, which bindgen makes from the Tizen headers. The DALi and TV resource modules use headers that are not public, in `xtask/headers`. Each library has one module and one feature, and no feature is on by default. The crate links no Tizen library at build time. Each module loads its library with `libloading` at the first call of one of its functions. A missing library or function gives `Error` with the library and the name of the function, and not a crash.

A function gives `Returned`, with the name of the function and the value. `ErrorKind` gives the meaning of the common Tizen error codes. The C types are the types of `core::ffi`. The documentation of each function tells the Tizen version that added it and the privileges that it needs. A function that a TV version after Tizen 4.0 added needs the feature `tizen-N` of that version, and each feature `tizen-N` turns on the features of the older versions. The submodule `removed` of a module has the functions that the newer headers removed. It has a constant or a type of the older headers only when a removed function uses it. The `tizen-N` features gate only functions: constants and enum values of a newer version have no gate.

The safe API is the crate `tizenforge-app`, which gives this crate as `tizenforge_app::ffi`.

## License

The crate is under the GNU General Public License v3.0 (GPL-3.0-only), see `LICENSE` and `NOTICE`.
