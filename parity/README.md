# Parity fixtures

`fixtures/` and `goldens/` are the corpus the Rust tests read. `cargo test` checks chunks and symbols against `goldens/fixtures.json`, and media indexing against `goldens/media.json`.

`goldens/corpora.json` pins the rich 13.9.4 and flask 3.1.0 tarballs. `bash scripts/fetch_corpora.sh` downloads them into `parity/.cache` (gitignored). Round-trip tests run when that cache is present and skip when it is not.

`goldens/extensions.json` is the 1.5.2 extension inventory. It is kept as a record. Nothing in the Rust crate imports it.

The goldens are fixed recorded answers, the results this tool has always given. They were first written by the 1.5.2 package, which is frozen and not part of this repository; no test runs it. Change a golden only on purpose, with the reason in the CHANGELOG.
