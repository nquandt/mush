# Spike 5: a browser dials a machine

Date: 2026-12-19. Code: `spikes/browser`. Crate: `iroh` 1.7.0 as WebAssembly, in Microsoft Edge with no window.

## Answer

Yes. A browser page dialed a native program on Windows with only the dial ID.

| Test | Result (2 runs) |
|---|---|
| Start in the browser until the relay is ready | 1.3 s |
| Connect | 0.6 s |
| Small request | 58 ms |
| 256 KiB | 2.0 s |
| Download size of the WebAssembly file | 2.3 MB, or 1.0 MB with gzip |

All data went through the relay, because a browser cannot open a direct path. So the limit of 125 kB/s applies to a browser portal that uses a public relay. Lists, controls and a shell work at that speed. Large copies do not.

The third run did not start, because the USB disk with the test files stopped. It was not a fault of iroh.

Not tested: a phone, Safari, Firefox, and storage of a controller key in a browser.

## Build notes

- Use `default-features = false` and the feature `tls-ring`.
- The build needs `clang` for `ring`, and the flag `--cfg getrandom_backend="wasm_js"`.
