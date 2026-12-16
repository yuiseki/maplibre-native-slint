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
   - Uses Slint 1.19's `unstable-wgpu-30` (`BackendSelector::require_wgpu_30`,
     `GraphicsAPI::WGPU30 { instance, device, queue }`) together with
     `mln-rs`'s `webgpu` feature (`wgpu 30.0.1`).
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

**Compiled and headless-tested on `aarch64-apple-darwin` (Rust `1.100.0`); live
GPU rendering and interactive GUI still require running outside the sandbox.**

Verified in this worktree (`mln-rs v0.0.26`, `slint v1.19.1`, `wgpu v30.0.2`,
`rustc 1.100.0`):

- `cargo +1.100.0 build` and `cargo +1.100.0 build --features wgpu-zero-copy`
  both succeed with zero warnings and zero errors.
- `wgpu v30.0.2` unifies cleanly across `slint v1.19.1` (`unstable-wgpu-30`)
  and `mln-rs-webgpu v0.0.26` with no duplicate `wgpu` major versions.
- `cargo +1.100.0 test` and `cargo +1.100.0 test --features wgpu-zero-copy`
  pass (`2 passed, 0 failed, 1 ignored` each), exercising `mln_rs::context`,
  targetless `Map` creation, inline style JSON loading, `jump_to`, `set_pitch`
  clamping, `set_bearing`, `set_zoom`, mouse pan drag, cursor-anchored wheel
  zoom, and `slint::Image::from_rgba8_premultiplied`.
- `WGPUSettings::device_required_limits` is explicitly raised from Slint's
  `downlevel_webgl2_defaults()` (2048px max texture) to `wgpu::Limits::default()`
  so HiDPI macOS windows and `mln-rs-webgpu` pipelines fit.

Not yet verified in a live GPU environment (the macOS command sandbox hides
Metal GPU adapters from both `mln-rs-mtl` and `wgpu`):

- Running the ignored GPU integration tests (`cargo +1.100.0 test -- --ignored`
  and `cargo +1.100.0 test --features wgpu-zero-copy -- --ignored`) to verify
  real Metal pixel output, `BorrowedRing::webgpu` + `slint::Image::try_from`,
  and `Map::set_ring` resize reallocation.
- Interactive window execution (`cargo +1.100.0 run --release` and
  `cargo +1.100.0 run --release --features wgpu-zero-copy`): live HTTPS tile
  streaming, visual map output, HiDPI resize, `fly-to` / double-click
  animations, and clean `RenderingTeardown` shutdown without wgpu validation
  errors.

### Notes on `mln-rs 0.0.26` API Churn

When compiling against crates.io `mln-rs 0.0.26` vs. upstream `mln-rs` `main`,
three API differences were observed:

1. `MapOptions` uses `pixel_ratio: f32` in `0.0.26` (renamed to `scale_factor: f64` on `main`).
2. `CameraDelta` does not have a `discrete` field in `0.0.26` (added on `main`).
3. `MapEvent::CameraIsChanging` is a unit variant in `0.0.26` (changed to a tuple variant on `main`).
