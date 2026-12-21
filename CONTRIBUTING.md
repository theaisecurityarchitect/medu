# Contributing

Medu is meant to become a project of its community. Issues, ideas and pull
requests are welcome: a document that comes out wrong, an element that is
missing, a message that did not help you or your agent. A vulnerability goes
to the private report described in [SECURITY.md](SECURITY.md), not to an
issue.

Before you send a change, check it:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
cargo deny check
```

To look for input that breaks Medu, there is a fuzzer written in Rust alone
(see the top of `crates/medu/examples/fuzz.rs`):

```sh
LLVM_PROFILE_FILE=/dev/null RUSTFLAGS="-C instrument-coverage" \
CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS=true CARGO_PROFILE_RELEASE_OVERFLOW_CHECKS=true \
    cargo build --release --example fuzz --target-dir /tmp/fuzz-build
/tmp/fuzz-build/release/examples/fuzz seed /tmp/fuzz
/tmp/fuzz-build/release/examples/fuzz look /tmp/fuzz 60   # minutes
```

What it finds lands in `/tmp/fuzz/found`; please report a crash privately.

- No C or C++ dependencies. A new dependency needs a reason, and its licence
  has to be one that `deny.toml` allows.
- No `unsafe` code in Medu's own crates.
- Every feature has a test that looks at the result: text and structure read
  back from the PDF, and pages compared as pictures.
- Every limit has a test that reaches it, and every fault a review finds gets
  a test with the input that showed it.
- The JSON format only grows: a word that exists keeps its name and meaning
  (`docs/FORMAT.md`). Sister projects build on it.
- A new way in for input, or a new way out, has its place in the
  [threat model](docs/THREAT-MODEL.md).
- Code adapted from another project keeps its licence notice and is listed in
  `NOTICE`.
- A roadmap item is ticked when it works, is tested and is documented.
