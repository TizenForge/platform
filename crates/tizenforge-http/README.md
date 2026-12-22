# tizenforge-http

The crate `tizenforge-http` sends HTTP requests through the libcurl of a Samsung Tizen TV. It uses the app lifecycle and the errors of the crate `tizenforge-app`. The crate is not a Samsung product.

The crate opens the libcurl 7.81.0 of the TV. That libcurl uses OpenSSL and the CA store of the TV. A Rust TLS stack would need a C cross build of `ring` in each app and its own root certificates.

A failed call gives `tizenforge_app::Error::Http` with the CURLcode. `certificate` is true when the TLS peer verification failed.

A request blocks, so an app with a UI sends it on a worker thread. The thread gives the result back through a channel and a `tizenforge_app::Waker`, which ends `Application::wait`.

## License

Copyright (C) 2026 TizenForge contributors.

The crate is under the GNU General Public License v3.0 (GPL-3.0-only), see `LICENSE`. An app that links the crate is a combined work with it, so the app must also be under GPL-3.0-only.
