# Experimental `mln-rs` Backend for `maplibre-native-slint`

Experimental prototype evaluating [`mln-rs`](https://github.com/maplibre/mln-rs)
(`0.0.26`) as a pure-Rust rendering backend behind the existing
`src/maplibre.slint` (`MMapView` / `MMapAdapter`) contract — with no C++
MapLibre Native submodule or CMake build.

## Architecture & Rendering Paths

This prototype supports two rendering modes behind the exact same `MMapAdapter`
UI contract:

1. **Default — Native GPU Offscreen + Premultiplied RGBA8 Readback (`MapTarget::Offscreen`)**
   - `mln-rs` selects the platform-native GPU backend (Metal on macOS, Vulkan on
     Linux/Windows, D3D12 on Windows, OpenGL fallback) and runs in
     `MapMode::Continuous`.
   - `Map::read_pixels()` returns premultiplied RGBA8 pixels directly compatible
     with `slint::Image::from_rgba8_premultiplied(...)` (eliminating the
     unpremultiply loop in `cpp/src/slint_maplibre_headless.cpp`).
   - Background tile/style completions wake the Slint event loop via
     `Map::set_waker` + `slint::invoke_from_event_loop`.

2. **Optional `--features wgpu-zero-copy` — Shared `wgpu 30` Borrowed Texture Ring (`MapTarget::Borrowed`)**
   - Uses Slint 1.19's `unstable-wgpu-30` + `renderer-femtovg-wgpu`
     (`BackendSelector::require_wgpu_30`,
     `GraphicsAPI::WGPU30 { instance, device, queue }`) together with
     `mln-rs`'s `webgpu` feature (unified on `wgpu 30.0.2`).
   - Allocates a 3-slot `wgpu::Texture` ring (`Rgba8Unorm`,
     `RENDER_ATTACHMENT | TEXTURE_BINDING`) on Slint's `wgpu::Device` and
     attaches it via `BorrowedRing::webgpu` + `SyncKind::QueueOrder`.
   - Each rendered frame is handed to Slint via `slint::Image::try_from(texture)`
     with zero CPU pixel readback.

## Prerequisites

- **Rust `>= 1.98`** (required by `mln-rs 0.0.26` / `mlt-core` and Rust edition
  `2024`).
- No CMake, no C++ compiler for MapLibre Native, and no `maplibre-native`
  submodule checkout.
- Note on SQLite: `mln-rs` enables `sqlite-cache` by default (`rusqlite >=0.39, <0.41`).
  To avoid linking SQLite in apps that do not need offline caching or `mbtiles://`,
  switch to `default-features = false` with `metal,vulkan,d3d12,gl,mlt,memory-cache`.

## Build & Run Commands

```sh
cd experiments/mln-rs

# 1. Default mode: native GPU offscreen readback (Metal / Vulkan / D3D12 / GL)
cargo run --release

# 2. Zero-copy mode: shared wgpu 30 texture ring with Slint 1.19
cargo run --release --features wgpu-zero-copy

# 3. Override initial style URL
MAPLIBRE_STYLE_URL="https://tile.openstreetmap.jp/styles/osm-bright/style.json" \
  cargo run --release

# 4. Run non-GPU unit/engine tests (works in headless / sandboxed environments)
cargo test
cargo test --features wgpu-zero-copy

# 5. Run GPU rendering + Slint Image import integration tests (requires a real GPU adapter)
cargo test -- --ignored --nocapture
cargo test --features wgpu-zero-copy -- --ignored --nocapture
```

## Verification Status

Verified on **macOS Apple Silicon (`aarch64-apple-darwin`, Metal)** with
`rustc 1.100.0`, `mln-rs v0.0.26`, `slint v1.19.1`, and `wgpu v30.0.2`:

- **Interactive GUI (`ui.run()`)**: Both `cargo +1.100.0 run --release`
  (Offscreen Metal readback) and
  `cargo +1.100.0 run --release --features wgpu-zero-copy` (shared `wgpu 30`
  borrowed ring with `slint/renderer-femtovg-wgpu`) launched and rendered maps
  interactively on macOS Apple Silicon (UI buttons, zoom in/out, rapid window
  resizing, and 4K fullscreen).
- **Builds & crate unification**: Both default and `--features wgpu-zero-copy`
  compile with zero warnings and unify cleanly on a single `wgpu v30.0.2`.
- **Headless unit/engine tests**: `cargo +1.100.0 test` and
  `cargo +1.100.0 test --features wgpu-zero-copy` pass (`2 passed, 0 failed,
  1 ignored` each), covering `mln_rs::context`, targetless `Map`, inline style
  JSON loading, `jump_to`, `set_pitch` clamping, `set_bearing`, `set_zoom`,
  mouse pan drag, cursor-anchored wheel zoom, and
  `slint::Image::from_rgba8_premultiplied`.
- **WGPU limits**: `WGPUSettings::device_required_limits` is raised from
  Slint's `downlevel_webgl2_defaults()` (2048px max texture) to
  `wgpu::Limits::default()` so HiDPI windows and `mln-rs-webgpu` pipelines fit.

Not yet verified:

- **Linux (Vulkan / OpenGL)** and **Windows (D3D12 / Vulkan)** builds and live
  rendering.
- Automated GPU readback tests (`cargo +1.100.0 test -- --ignored` and
  `cargo +1.100.0 test --features wgpu-zero-copy -- --ignored`).

### Notes on `mln-rs 0.0.26` API Churn

When compiling against crates.io `mln-rs 0.0.26` vs. upstream `mln-rs` `main`,
three API differences were observed:

1. `MapOptions` uses `pixel_ratio: f32` in `0.0.26` (renamed to `scale_factor: f64` on `main`).
2. `CameraDelta` does not have a `discrete` field in `0.0.26` (added on `main`).
3. `MapEvent::CameraIsChanging` is a unit variant in `0.0.26` (changed to a tuple variant on `main`).
