# Bundled fonts

These files are copied unchanged from the `typst-assets` crate, version 0.15.1.
Their licences are reproduced in `NOTICE-typst-assets.txt`.

| Files | Licence |
|---|---|
| `LibertinusSerif-*.otf` | SIL Open Font License 1.1 |
| `NewCMMath-Regular.otf` | GUST Font License 1.0 |
| `DejaVuSansMono*.ttf` | Bitstream Vera licence; DejaVu changes are public domain |

With the feature `diagrams`, Iteru adds `Liberation Sans` (regular and bold,
about 820 KB), under the SIL Open Font License 1.1. The files lie in Iteru; the
licence is in `LICENSE-LiberationFonts.txt`.

They are compiled into the library by the feature `bundled-fonts`, which is on
by default. `build.rs` packs them for that, which leaves about 3 MB; they are
unpacked, unchanged, when the first `FontBook` is made.
