use std::cell::RefCell;
use std::rc::Rc;

use slint::ComponentHandle;

use crate::{MMapAdapter, MapWindow, Size};

mod backend;
pub use backend::{MapBackend, MapCamera};

pub fn create_map(size: Size, scale_factor: f64) -> Result<Rc<RefCell<MapBackend>>, mln_rs::Error> {
    let backend = MapBackend::new(size.width, size.height, scale_factor)?;
    Ok(Rc::new(RefCell::new(backend)))
}

fn push_camera_state(ui: &MapWindow, camera: MapCamera) {
    let adapter = ui.global::<MMapAdapter>();
    adapter.set_current_lat(camera.lat as f32);
    adapter.set_current_lon(camera.lon as f32);
    adapter.set_current_zoom(camera.zoom as f32);
    adapter.set_current_bearing(camera.bearing as f32);
    adapter.set_current_pitch(camera.pitch as f32);
}

fn sync_state_to_ui(ui: &MapWindow, backend: &MapBackend) {
    push_camera_state(ui, backend.camera());
    let adapter = ui.global::<MMapAdapter>();
    adapter.set_style_loaded(backend.style_loaded());
    adapter.set_map_idle(backend.map_idle());
}

fn apply_initial_config(ui: &MapWindow, backend: &mut MapBackend) {
    let adapter = ui.global::<MMapAdapter>();
    if !adapter.get_initial_config_set() {
        return;
    }
    let style_url = adapter.get_initial_style_url();
    if !style_url.is_empty() {
        backend.load_style(style_url.as_str());
    }
    backend.jump_to(
        f64::from(adapter.get_initial_lat()),
        f64::from(adapter.get_initial_lon()),
        f64::from(adapter.get_initial_zoom()),
        f64::from(adapter.get_initial_bearing()),
        f64::from(adapter.get_initial_pitch()),
    );
    sync_state_to_ui(ui, backend);
}

/// Connect `MMapAdapter` callbacks and (when `wgpu-zero-copy` is enabled) the
/// Slint WGPU rendering notifier to `map`.
pub fn init(ui: &MapWindow, map: &Rc<RefCell<MapBackend>>) -> Result<(), slint::PlatformError> {
    let ui_handle = ui.as_weak();

    {
        let mut backend = map.borrow_mut();
        apply_initial_config(ui, &mut backend);

        let ui_wake = ui_handle.clone();
        backend.install_waker(move || {
            let ui_wake = ui_wake.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = ui_wake.upgrade() {
                    ui.window().request_redraw();
                }
            });
        });
    }

    #[cfg(feature = "wgpu-zero-copy")]
    install_wgpu_rendering_notifier(ui, map)?;

    ui.on_map_size_changed({
        let map = Rc::downgrade(map);
        let ui_handle = ui_handle.clone();
        move || {
            if let (Some(map), Some(ui)) = (map.upgrade(), ui_handle.upgrade()) {
                let size = ui.get_map_size();
                let scale_factor = f64::from(ui.window().scale_factor().max(1.0));
                map.borrow_mut().resize(size.width, size.height, scale_factor);
                ui.window().request_redraw();
            }
        }
    });

    ui.global::<MMapAdapter>().on_tick({
        let map = Rc::downgrade(map);
        let ui_handle = ui_handle.clone();
        move || {
            let (Some(map), Some(ui)) = (map.upgrade(), ui_handle.upgrade()) else {
                return;
            };

            #[cfg(not(feature = "wgpu-zero-copy"))]
            {
                let mut backend = map.borrow_mut();
                match backend.tick_offscreen() {
                    Ok(Some(pixels)) => {
                        let buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                            &pixels.data,
                            pixels.size.width,
                            pixels.size.height,
                        );
                        ui.global::<MMapAdapter>()
                            .set_frame(slint::Image::from_rgba8_premultiplied(buffer));
                        sync_state_to_ui(&ui, &backend);
                    }
                    Ok(None) => {
                        if backend.take_state_changed() {
                            sync_state_to_ui(&ui, &backend);
                        }
                    }
                    Err(err) => {
                        tracing::error!(error = %err, "mln-rs offscreen tick failed");
                    }
                }
            }

            #[cfg(feature = "wgpu-zero-copy")]
            {
                let backend = map.borrow();
                if backend.needs_redraw() {
                    ui.window().request_redraw();
                }
            }
        }
    });

    ui.global::<MMapAdapter>().on_mouse_pressed({
        let map = Rc::downgrade(map);
        move |x: f32, y: f32| {
            if let Some(map) = map.upgrade() {
                map.borrow_mut().mouse_pressed(f64::from(x), f64::from(y));
            }
        }
    });

    ui.global::<MMapAdapter>().on_mouse_released({
        let map = Rc::downgrade(map);
        move |_x: f32, _y: f32| {
            if let Some(map) = map.upgrade() {
                map.borrow_mut().mouse_released();
            }
        }
    });

    ui.global::<MMapAdapter>().on_mouse_moved({
        let map = Rc::downgrade(map);
        let ui_handle = ui_handle.clone();
        move |x: f32, y: f32| {
            if let Some(map) = map.upgrade() {
                map.borrow_mut().mouse_moved(f64::from(x), f64::from(y));
                if let Some(ui) = ui_handle.upgrade() {
                    ui.window().request_redraw();
                }
            }
        }
    });

    ui.global::<MMapAdapter>().on_double_clicked({
        let map = Rc::downgrade(map);
        let ui_handle = ui_handle.clone();
        move |x: f32, y: f32, shift: bool| {
            if let Some(map) = map.upgrade() {
                map.borrow_mut()
                    .double_clicked(f64::from(x), f64::from(y), shift);
                if let Some(ui) = ui_handle.upgrade() {
                    ui.window().request_redraw();
                }
            }
        }
    });

    ui.global::<MMapAdapter>().on_wheel_zoomed({
        let map = Rc::downgrade(map);
        let ui_handle = ui_handle.clone();
        move |x: f32, y: f32, delta: f32| {
            if let Some(map) = map.upgrade() {
                map.borrow_mut()
                    .wheel_zoomed(f64::from(x), f64::from(y), f64::from(delta));
                if let Some(ui) = ui_handle.upgrade() {
                    ui.window().request_redraw();
                }
            }
        }
    });

    ui.global::<MMapAdapter>().on_request_style_change({
        let map = Rc::downgrade(map);
        let ui_handle = ui_handle.clone();
        move |style_url: slint::SharedString| {
            if let Some(map) = map.upgrade() {
                map.borrow_mut().load_style(style_url.as_str());
                if let Some(ui) = ui_handle.upgrade() {
                    ui.window().request_redraw();
                }
            }
        }
    });

    ui.global::<MMapAdapter>().on_request_fly_to({
        let map = Rc::downgrade(map);
        let ui_handle = ui_handle.clone();
        move |lat: f32, lon: f32, zoom: f32| {
            if let Some(map) = map.upgrade() {
                map.borrow_mut()
                    .fly_to(f64::from(lat), f64::from(lon), f64::from(zoom));
                if let Some(ui) = ui_handle.upgrade() {
                    ui.window().request_redraw();
                }
            }
        }
    });

    ui.global::<MMapAdapter>().on_request_zoom_change({
        let map = Rc::downgrade(map);
        let ui_handle = ui_handle.clone();
        move |zoom: f32| {
            if let Some(map) = map.upgrade() {
                map.borrow_mut().set_zoom(f64::from(zoom));
                if let Some(ui) = ui_handle.upgrade() {
                    ui.window().request_redraw();
                }
            }
        }
    });

    ui.global::<MMapAdapter>().on_request_pitch_change({
        let map = Rc::downgrade(map);
        let ui_handle = ui_handle.clone();
        move |pitch: f32| {
            if let Some(map) = map.upgrade() {
                map.borrow_mut().set_pitch(f64::from(pitch));
                if let Some(ui) = ui_handle.upgrade() {
                    ui.window().request_redraw();
                }
            }
        }
    });

    ui.global::<MMapAdapter>().on_request_bearing_change({
        let map = Rc::downgrade(map);
        let ui_handle = ui_handle.clone();
        move |bearing: f32| {
            if let Some(map) = map.upgrade() {
                map.borrow_mut().set_bearing(f64::from(bearing));
                if let Some(ui) = ui_handle.upgrade() {
                    ui.window().request_redraw();
                }
            }
        }
    });

    Ok(())
}

#[cfg(feature = "wgpu-zero-copy")]
fn install_wgpu_rendering_notifier(
    ui: &MapWindow,
    map: &Rc<RefCell<MapBackend>>,
) -> Result<(), slint::PlatformError> {
    use slint::{GraphicsAPI, RenderingState};

    let map = Rc::clone(map);
    let ui_handle = ui.as_weak();

    ui.window().set_rendering_notifier(move |state, graphics_api| {
        match (state, graphics_api) {
            (
                RenderingState::RenderingSetup,
                GraphicsAPI::WGPU30 {
                    instance,
                    device,
                    queue,
                    ..
                },
            ) => {
                if let Err(err) =
                    map.borrow_mut()
                        .attach_wgpu_ring(instance.clone(), device.clone(), queue.clone())
                {
                    tracing::error!(error = %err, "failed to attach mln-rs borrowed WGPU ring");
                }
            }
            (RenderingState::BeforeRendering, GraphicsAPI::WGPU30 { .. }) => {
                let Some(ui) = ui_handle.upgrade() else {
                    return;
                };
                let mut backend = map.borrow_mut();
                match backend.render_wgpu_frame(|| {
                    ui.global::<MMapAdapter>().set_frame(slint::Image::default());
                }) {
                    Ok(Some(texture)) => match slint::Image::try_from(texture) {
                        Ok(image) => {
                            ui.global::<MMapAdapter>().set_frame(image);
                            sync_state_to_ui(&ui, &backend);
                        }
                        Err(err) => {
                            tracing::error!(error = ?err, "Slint rejected imported wgpu::Texture");
                        }
                    },
                    Ok(None) => {
                        if backend.take_state_changed() {
                            sync_state_to_ui(&ui, &backend);
                        }
                    }
                    Err(err) => {
                        tracing::error!(error = %err, "mln-rs borrowed WGPU render failed");
                    }
                }
                if backend.needs_redraw() {
                    ui.window().request_redraw();
                }
            }
            (RenderingState::RenderingTeardown, _) => {
                if let Some(ui) = ui_handle.upgrade() {
                    ui.global::<MMapAdapter>().set_frame(slint::Image::default());
                }
                map.borrow_mut().detach_wgpu_ring();
            }
            _ => {}
        }
    })
    .map_err(|err| slint::PlatformError::from(format!("set_rendering_notifier failed: {err:?}")))?;

    Ok(())
}
