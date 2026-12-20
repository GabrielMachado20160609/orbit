# Browser cryptography bundle

`noble-crypto.js` is a tree-shaken ESM bundle of the following MIT-licensed,
version-pinned libraries. The bundle is self-contained and has no CDN/runtime
package dependency:

- `@noble/curves` 1.9.7 (X25519)
- `@noble/hashes` 1.8.0 (SHA-256, HKDF-SHA256, BLAKE3)
- `@noble/ciphers` 1.3.0 (ChaCha20-Poly1305)

The corresponding license texts are in `LICENSES.txt`.

## QR code decoder

`jsQR.min.js` is jsQR 1.4.0 (Apache-2.0, https://github.com/cozmo/jsQR), bundled
with esbuild as an IIFE that exposes the global `jsQR(data, width, height)`. It is
the QR reader used by the app everywhere (camera and photo), because the Safari on
iOS has no `BarcodeDetector`. The license text is in `jsQR-LICENSE.txt`.

## Wide-screen terminal emulator (xterm.js)

- `@xterm/xterm` 6.0.0 (`xterm.mjs`, `xterm.css`) — MIT License
- `@xterm/addon-fit` 0.11.0 (`addon-fit.mjs`) — MIT License

Loaded lazily on viewports `>= 900px` for full-color interactive terminal rendering
against `orbit-server` and desktop hosts. License notice included in `LICENSES.txt`.
