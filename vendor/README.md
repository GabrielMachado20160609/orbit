# Vendored crates

Third-party crates that Orbit patches through `[patch.crates-io]` in the
workspace `Cargo.toml`. They are excluded from the workspace, so `cargo fmt`
and `cargo clippy` do not check them.

## iced_graphics 0.13.0

Copied from crates.io (checksum
`ba25a18cfa6d5cc160aca7e1b34f73ccdff21680fa8702168c09739767b6c66f`), MIT
license in `iced_graphics/LICENSE`.

The only change is in `src/damage.rs` (`group`): regions with a NaN or
infinite coordinate become the whole viewport, and the sort uses
`f32::total_cmp`. Without it, the software renderer (tiny-skia, used when there
is no GPU: remote desktop, virtual machines, some laptops) could panic with
"user-provided comparison function does not correctly implement a total
order" and close Orbit, for example when switching or opening tabs.

iced 0.14 sorts with `total_cmp` upstream. Remove this folder and the patch
when Orbit moves to iced 0.14.
