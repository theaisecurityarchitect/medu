# Security

A document's JSON, images and fonts are treated as hostile: they may come from
an AI agent that has been taken over.

- Nothing in a document is executed.
- Medu opens no network connection, and no file a document names unless the
  caller handed it over.
- Size, nesting, page count, image dimensions, layout rounds and time are
  limited. Reaching a limit is an error, not a crash.
- No `unsafe` code in Medu's own crates.

What can go wrong, what is done against it, how it is tested and what is
still open is listed in [docs/THREAT-MODEL.md](docs/THREAT-MODEL.md).

Report a vulnerability privately, not in a public issue: on GitHub, under
**Security**, choose **Report a vulnerability**. Say which input shows it and
what happens; a document, picture, font or PDF that crashes Medu, runs too
long, uses too much memory, reaches a file or the network, or hides text that
the warnings do not name all count. A fix comes with a test that uses that
input, and the threat model is brought up to date.
