use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use mln_rs::mln_engine::MapMode;
use mln_rs::mln_engine::camera::{
    AnimationOptions, CameraDelta, CameraOptions, CameraUpdate, CameraUpdateMode, GesturePhase,
};
use mln_rs::mln_engine::geo::ScreenCoordinate;
use mln_rs::mln_engine::map::MapEvent;
use mln_rs::mln_engine::tile::feature::Feature;
#[cfg(not(feature = "wgpu-zero-copy"))]
use mln_rs::mln_style::bitmap::PremultipliedImage;
use mln_rs::mln_style::geo::{LatLng, WrapMode};
use mln_rs::mln_style::size::Size as MlnSize;
use mln_rs::{
    Context, ContextOptions, DemandMode, FrameDisposition, LogicalExtent, Map, MapOptions,
    MapTarget, RenderedQueryGeometry, RenderedQueryOptions,
};

#[cfg(feature = "wgpu-zero-copy")]
use mln_rs::{
    AcquiredFrame, BorrowedRing, ConsumerSync, Device, GpuSync, SyncKind, SyncKinds,
    mln_gfx::Size as GfxSize, mln_webgpu::BorrowedTextures,
};
#[cfg(feature = "wgpu-zero-copy")]
use slint::wgpu_30::wgpu;

const DEFAULT_WIDTH: u32 = 800;
const DEFAULT_HEIGHT: u32 = 600;
const DEFAULT_STYLE_URL: &str = "https://demotiles.maplibre.org/style.json";
const FLY_TO_DURATION: Duration = Duration::from_millis(800);
const DOUBLE_CLICK_DURATION: Duration = Duration::from_millis(250);

#[cfg(feature = "wgpu-zero-copy")]
const WGPU_RING_DEPTH: usize = 3;
#[cfg(feature = "wgpu-zero-copy")]
const WGPU_TEXTURE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MapCamera {
    pub lat: f64,
    pub lon: f64,
    pub zoom: f64,
    pub bearing: f64,
    pub pitch: f64,
}

#[cfg(feature = "wgpu-zero-copy")]
struct WgpuRingState {
    device: wgpu::Device,
    textures: Vec<wgpu::Texture>,
    displayed: Option<AcquiredFrame>,
    retiring: Option<AcquiredFrame>,
    physical_size: MlnSize,
    pending_resize: bool,
}

pub struct MapBackend {
    _context: Context,
    map: Map,
    logical_size: MlnSize,
    scale_factor: f64,
    dirty: Arc<AtomicBool>,
    needs_repaint: bool,
    state_changed: bool,
    style_loaded: bool,
    map_idle: bool,
    dragging: bool,
    last_pointer: Option<ScreenCoordinate>,
    #[cfg(feature = "wgpu-zero-copy")]
    wgpu_ring: Option<WgpuRingState>,
}

fn sanitize_extent(width: f32, height: f32, scale_factor: f64) -> (MlnSize, f64) {
    let w = if width.is_finite() && width >= 1.0 {
        width.round() as u32
    } else {
        DEFAULT_WIDTH
    };
    let h = if height.is_finite() && height >= 1.0 {
        height.round() as u32
    } else {
        DEFAULT_HEIGHT
    };
    let sf = if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    };
    (MlnSize::new(w.max(1), h.max(1)), sf)
}

impl MapBackend {
    pub fn new(width: f32, height: f32, scale_factor: f64) -> Result<Self, mln_rs::Error> {
        let (logical_size, scale_factor) = sanitize_extent(width, height, scale_factor);
        let context = mln_rs::context(&ContextOptions::default())?;
        let mut map = context.create_map(MapOptions {
            map_mode: MapMode::Continuous,
            size: logical_size,
            scale_factor,
            ..Default::default()
        })?;

        #[cfg(not(feature = "wgpu-zero-copy"))]
        {
            map.set_target(MapTarget::Offscreen {
                size: logical_size,
                device: None,
            })?;
        }

        map.set_style_url(DEFAULT_STYLE_URL);

        Ok(Self {
            _context: context,
            map,
            logical_size,
            scale_factor,
            dirty: Arc::new(AtomicBool::new(true)),
            needs_repaint: true,
            state_changed: true,
            style_loaded: false,
            map_idle: false,
            dragging: false,
            last_pointer: None,
            #[cfg(feature = "wgpu-zero-copy")]
            wgpu_ring: None,
        })
    }

    pub fn install_waker<F>(&mut self, notify: F)
    where
        F: Fn() + Send + Sync + 'static,
    {
        let dirty = Arc::clone(&self.dirty);
        self.map.set_waker(Some(Arc::new(move || {
            dirty.store(true, Ordering::Release);
            notify();
        })));
    }

    pub fn camera(&self) -> MapCamera {
        let cam = self.map.camera();
        MapCamera {
            lat: cam.center.latitude(),
            lon: cam.center.longitude(),
            zoom: cam.zoom,
            bearing: cam.bearing,
            pitch: cam.pitch,
        }
    }

    pub fn style_loaded(&self) -> bool {
        self.style_loaded
    }

    pub fn map_idle(&self) -> bool {
        self.map_idle
    }

    pub fn take_state_changed(&mut self) -> bool {
        let changed = self.state_changed;
        self.state_changed = false;
        changed
    }

    #[cfg(feature = "wgpu-zero-copy")]
    pub fn needs_redraw(&self) -> bool {
        self.dirty.load(Ordering::Acquire)
            || self.needs_repaint
            || self.map.has_pending_update()
            || self
                .wgpu_ring
                .as_ref()
                .is_some_and(|ring| ring.pending_resize)
    }

    pub fn load_style(&mut self, url: &str) {
        if url.is_empty() {
            return;
        }
        self.style_loaded = false;
        self.map_idle = false;
        self.state_changed = true;
        self.map.set_style_url(url);
        self.mark_dirty();
    }

    pub fn jump_to(&mut self, lat: f64, lon: f64, zoom: f64, bearing: f64, pitch: f64) {
        let center = LatLng::saturating(lat, lon, WrapMode::Unwrapped);
        self.map.jump_to(&CameraOptions {
            center: Some(center),
            zoom: Some(zoom),
            bearing: Some(bearing),
            pitch: Some(pitch),
            ..Default::default()
        });
        self.mark_dirty();
    }

    pub fn fly_to(&mut self, lat: f64, lon: f64, zoom: f64) {
        let center = LatLng::saturating(lat, lon, WrapMode::Unwrapped);
        self.map.update_camera(&CameraUpdate {
            mode: CameraUpdateMode::Fly,
            camera: CameraOptions {
                center: Some(center),
                zoom: Some(zoom),
                ..Default::default()
            },
            animation: AnimationOptions::new(FLY_TO_DURATION),
            phase: GesturePhase::None,
        });
        self.mark_dirty();
    }

    pub fn set_zoom(&mut self, zoom: f64) {
        self.map.jump_to(&CameraOptions {
            zoom: Some(zoom),
            ..Default::default()
        });
        self.mark_dirty();
    }

    pub fn set_pitch(&mut self, pitch: f64) {
        self.map.jump_to(&CameraOptions {
            pitch: Some(pitch.clamp(0.0, 60.0)),
            ..Default::default()
        });
        self.mark_dirty();
    }

    pub fn set_bearing(&mut self, bearing: f64) {
        self.map.jump_to(&CameraOptions {
            bearing: Some(bearing),
            ..Default::default()
        });
        self.mark_dirty();
    }

    pub fn mouse_pressed(&mut self, x: f64, y: f64) {
        let pos = ScreenCoordinate::new(x, y);
        self.dragging = true;
        self.last_pointer = Some(pos);
        let _ = self.map.apply_camera_delta(&CameraDelta {
            offset: Some(ScreenCoordinate::new(0.0, 0.0)),
            anchor: Some(pos),
            phase: GesturePhase::Begin,
            ..Default::default()
        });
    }

    pub fn mouse_released(&mut self) {
        if !self.dragging {
            return;
        }
        self.dragging = false;
        let anchor = self.last_pointer.take();
        let _ = self.map.apply_camera_delta(&CameraDelta {
            offset: Some(ScreenCoordinate::new(0.0, 0.0)),
            anchor,
            phase: GesturePhase::End,
            ..Default::default()
        });
        self.mark_dirty();
    }

    pub fn mouse_moved(&mut self, x: f64, y: f64) {
        if !self.dragging {
            return;
        }
        let pos = ScreenCoordinate::new(x, y);
        if let Some(prev) = self.last_pointer {
            let dx = pos.x - prev.x;
            let dy = pos.y - prev.y;
            if dx != 0.0 || dy != 0.0 {
                let _ = self.map.apply_camera_delta(&CameraDelta {
                    offset: Some(ScreenCoordinate::new(dx, dy)),
                    anchor: Some(pos),
                    phase: GesturePhase::Update,
                    ..Default::default()
                });
                self.mark_dirty();
            }
        }
        self.last_pointer = Some(pos);
    }

    pub fn wheel_zoomed(&mut self, x: f64, y: f64, delta: f64) {
        if !delta.is_finite() || delta == 0.0 {
            return;
        }
        // Match the desktop scroll feel: positive delta zooms in, anchored at cursor.
        let zoom_step = (delta / 120.0).clamp(-2.0, 2.0);
        let scale = 2.0_f64.powf(zoom_step);
        let _ = self.map.apply_camera_delta(&CameraDelta {
            scale: Some(scale),
            anchor: Some(ScreenCoordinate::new(x, y)),
            phase: GesturePhase::None,
            discrete: true,
            ..Default::default()
        });
        self.mark_dirty();
    }

    pub fn double_clicked(&mut self, x: f64, y: f64, shift: bool) {
        let current_zoom = self.map.camera().zoom;
        let target_zoom = if shift {
            current_zoom - 1.0
        } else {
            current_zoom + 1.0
        };
        self.map.update_camera(&CameraUpdate {
            mode: CameraUpdateMode::Ease,
            camera: CameraOptions {
                zoom: Some(target_zoom),
                anchor: Some(ScreenCoordinate::new(x, y)),
                ..Default::default()
            },
            animation: AnimationOptions::new(DOUBLE_CLICK_DURATION),
            phase: GesturePhase::None,
        });
        self.mark_dirty();
    }

    pub fn resize(&mut self, width: f32, height: f32, scale_factor: f64) {
        let (new_size, new_scale) = sanitize_extent(width, height, scale_factor);
        if new_size == self.logical_size && (new_scale - self.scale_factor).abs() < f64::EPSILON {
            return;
        }
        self.logical_size = new_size;
        self.scale_factor = new_scale;

        #[cfg(not(feature = "wgpu-zero-copy"))]
        {
            if let Err(err) = self
                .map
                .resize(LogicalExtent::new(self.logical_size, self.scale_factor))
            {
                tracing::error!(error = %err, "mln-rs offscreen resize failed");
            }
        }

        #[cfg(feature = "wgpu-zero-copy")]
        {
            if let Some(ring) = self.wgpu_ring.as_mut() {
                ring.pending_resize = true;
            }
        }

        self.mark_dirty();
    }

    /// Query rendered features at logical pixel `(x, y)` (parity with `cpp/`).
    #[allow(dead_code)]
    pub fn query_rendered_features(
        &mut self,
        x: f64,
        y: f64,
        layer_ids: Option<Vec<String>>,
    ) -> Result<Vec<Feature>, mln_rs::Error> {
        let geometry = RenderedQueryGeometry::Point(ScreenCoordinate::new(x, y));
        let options = RenderedQueryOptions::new(layer_ids, None);
        self.map.query_rendered_features(&geometry, &options)
    }

    #[cfg(not(feature = "wgpu-zero-copy"))]
    pub fn tick_offscreen(&mut self) -> Result<Option<PremultipliedImage>, mln_rs::Error> {
        let was_dirty = self.dirty.swap(false, Ordering::AcqRel);
        if !was_dirty && !self.needs_repaint && !self.map.has_pending_update() {
            self.drain_map_events();
            return Ok(None);
        }

        let result = self.map.render(DemandMode::IfChanged)?;
        self.needs_repaint = result.needs_repaint;
        self.drain_map_events();

        if result.disposition == FrameDisposition::Rendered {
            let pixels = self.map.read_pixels()?;
            self.state_changed = false;
            return Ok(Some(pixels));
        }

        Ok(None)
    }

    #[cfg(feature = "wgpu-zero-copy")]
    pub fn attach_wgpu_ring(
        &mut self,
        instance: wgpu::Instance,
        device: wgpu::Device,
        queue: wgpu::Queue,
    ) -> Result<(), mln_rs::Error> {
        let extent = LogicalExtent::new(self.logical_size, self.scale_factor);
        let physical = extent.physical_size().unwrap_or(self.logical_size);
        let textures = allocate_ring_textures(&device, physical, WGPU_RING_DEPTH);
        let ring = BorrowedRing::webgpu(BorrowedTextures {
            textures: textures.clone(),
            size: GfxSize::new(physical.width, physical.height),
            depth_textures: Vec::new(),
        });
        let mln_device = Device::webgpu(instance, device.clone(), queue, WGPU_TEXTURE_FORMAT);
        self.map.set_target(MapTarget::Borrowed {
            size: self.logical_size,
            ring,
            device: mln_device,
            producer_sync_kinds: SyncKinds::of(&[SyncKind::QueueOrder]),
        })?;
        self.wgpu_ring = Some(WgpuRingState {
            device,
            textures,
            displayed: None,
            retiring: None,
            physical_size: physical,
            pending_resize: false,
        });
        self.mark_dirty();
        Ok(())
    }

    #[cfg(feature = "wgpu-zero-copy")]
    pub fn render_wgpu_frame(
        &mut self,
        clear_slint_image: impl FnOnce(),
    ) -> Result<Option<wgpu::Texture>, mln_rs::Error> {
        let Some(ring) = self.wgpu_ring.as_mut() else {
            return Ok(None);
        };

        // Release the frame retired on the previous render pass: both Slint and
        // mln-rs submit to the same wgpu::Queue, so QueueOrder guarantees Slint's
        // prior reads finish before mln-rs writes into this slot again.
        if let Some(frame) = ring.retiring.take() {
            let _ = self
                .map
                .release_frame(frame, ConsumerSync::of(GpuSync::of(SyncKind::QueueOrder)));
        }

        if ring.pending_resize {
            ring.pending_resize = false;
            let extent = LogicalExtent::new(self.logical_size, self.scale_factor);
            let physical = extent.physical_size().unwrap_or(self.logical_size);
            if physical != ring.physical_size {
                // Drop Slint's reference to the old texture and release all held
                // slots before calling Map::set_ring.
                clear_slint_image();
                if let Some(frame) = ring.displayed.take() {
                    let _ = self.map.release_frame(
                        frame,
                        ConsumerSync::of(GpuSync::of(SyncKind::QueueOrder)),
                    );
                }
                let textures = allocate_ring_textures(&ring.device, physical, WGPU_RING_DEPTH);
                let new_ring = BorrowedRing::webgpu(BorrowedTextures {
                    textures: textures.clone(),
                    size: GfxSize::new(physical.width, physical.height),
                    depth_textures: Vec::new(),
                });
                let _sync = self.map.set_ring(extent, new_ring)?;
                ring.textures = textures;
                ring.physical_size = physical;
            }
        }

        let was_dirty = self.dirty.swap(false, Ordering::AcqRel);
        if !was_dirty && !self.needs_repaint && !self.map.has_pending_update() {
            self.drain_map_events();
            return Ok(None);
        }

        let result = self.map.render(DemandMode::IfChanged)?;
        self.needs_repaint = result.needs_repaint;
        self.drain_map_events();

        if result.disposition == FrameDisposition::Rendered
            && let Some(frame) = self.map.acquire_frame()?
        {
            let slot = frame.slot();
            let ring = self
                .wgpu_ring
                .as_mut()
                .expect("wgpu_ring verified present above");
            ring.retiring = ring.displayed.replace(frame);
            let texture = ring.textures[slot].clone();
            self.state_changed = false;
            return Ok(Some(texture));
        }

        Ok(None)
    }

    #[cfg(feature = "wgpu-zero-copy")]
    pub fn detach_wgpu_ring(&mut self) {
        if let Some(mut ring) = self.wgpu_ring.take() {
            if let Some(frame) = ring.retiring.take() {
                let _ = self
                    .map
                    .release_frame(frame, ConsumerSync::of(GpuSync::of(SyncKind::QueueOrder)));
            }
            if let Some(frame) = ring.displayed.take() {
                let _ = self
                    .map
                    .release_frame(frame, ConsumerSync::of(GpuSync::of(SyncKind::QueueOrder)));
            }
        }
        self.map.clear_target();
    }

    fn drain_map_events(&mut self) {
        for event in self.map.drain_events() {
            match event {
                MapEvent::StyleLoaded => {
                    self.style_loaded = true;
                    self.state_changed = true;
                }
                MapEvent::LoadingStarted => {
                    self.style_loaded = false;
                    self.map_idle = false;
                    self.state_changed = true;
                }
                MapEvent::Idle => {
                    self.map_idle = true;
                    self.state_changed = true;
                }
                MapEvent::CameraDidChange(_) | MapEvent::CameraIsChanging(_) => {
                    self.state_changed = true;
                }
                MapEvent::LoadingFailed(err) => {
                    tracing::error!(error = ?err, "mln-rs style load failed");
                }
                MapEvent::RenderError(err) => {
                    tracing::error!(error = %err, "mln-rs render error");
                }
                _ => {}
            }
        }
    }

    fn mark_dirty(&mut self) {
        self.dirty.store(true, Ordering::Release);
        self.state_changed = true;
    }
}

#[cfg(feature = "wgpu-zero-copy")]
fn allocate_ring_textures(
    device: &wgpu::Device,
    physical: MlnSize,
    count: usize,
) -> Vec<wgpu::Texture> {
    (0..count)
        .map(|slot| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(&format!("mln-rs-slint-ring-{slot}")),
                size: wgpu::Extent3d {
                    width: physical.width.max(1),
                    height: physical.height.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: WGPU_TEXTURE_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_extent_handles_zero_and_non_finite_values() {
        assert_eq!(
            sanitize_extent(0.0, -10.0, 0.0),
            (MlnSize::new(DEFAULT_WIDTH, DEFAULT_HEIGHT), 1.0)
        );
        assert_eq!(
            sanitize_extent(f32::NAN, f32::INFINITY, f64::NAN),
            (MlnSize::new(DEFAULT_WIDTH, DEFAULT_HEIGHT), 1.0)
        );
        assert_eq!(
            sanitize_extent(640.4, 480.6, 2.0),
            (MlnSize::new(640, 481), 2.0)
        );
    }
}
