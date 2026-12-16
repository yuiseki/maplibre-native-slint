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

# 4. Run unit tests (no GPU required)
cargo test
```

## Verification Status

**Not yet compiled or GPU-tested.** This prototype was authored in a sandboxed
environment without access to `~/.cargo/bin` (`rustc` / `cargo`) or a live GPU
display. Before treating either rendering path as working, run `cargo test` and
manually verify both `cargo run` and `cargo run --features wgpu-zero-copy` on a
real GPU (macOS Metal / Linux Vulkan / Windows DX12 or Vulkan), checking:

- Initial style load, tile streaming, and `MMapAdapter` camera/idle state sync.
- Pan, cursor-anchored wheel zoom, double-click ease zoom, and `fly-to`
  animations.
- Window resize (especially `Map::set_ring` texture reallocation in
  `wgpu-zero-copy` mode and HiDPI scale factor updates).
- Clean shutdown (`RenderingTeardown` + `Map::clear_target`) without wgpu
  validation errors.
- Note on Slint `1.19.0` vs `1.19.1`: Slint issue #14577 (`require_wgpu_30`
  fallback regression) was fixed in Slint `1.19.1`; ensure `Cargo.lock` resolves
  `slint >= 1.19.1` when testing `--features wgpu-zero-copy`.
