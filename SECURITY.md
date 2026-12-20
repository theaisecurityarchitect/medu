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

Report vulnerabilities privately to the maintainer, not in public issues.
