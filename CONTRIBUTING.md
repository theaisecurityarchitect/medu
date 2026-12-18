# Contributing

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
cargo deny check
```

- No C or C++ dependencies. A new dependency needs a reason.
- Every feature has a test that looks at the result: text and structure read
  back from the PDF, and pages compared as pictures.
- Every limit has a test that reaches it.
- Code adapted from another project keeps its licence notice and is listed in
  `NOTICE`.
- A roadmap item is ticked when it works, is tested and is documented.
