mod maplibre;

slint::include_modules!();

/// Build the style dropdown list. When MAPLIBRE_STYLE_URL is set, prepend it so
/// it becomes the default-selected entry and the dropdown can still switch
/// between all styles.
fn setup_styles(ui: &MapWindow) {
    use slint::{ModelRc, SharedString, VecModel};

    let mut urls: Vec<SharedString> = vec![
        "https://demotiles.maplibre.org/style.json".into(),
        "https://tile.openstreetmap.jp/styles/osm-bright/style.json".into(),
    ];
    if let Ok(env) = std::env::var("MAPLIBRE_STYLE_URL") {
        let env = env.trim().to_string();
        if !env.is_empty() && !urls.iter().any(|u| u.as_str() == env) {
            urls.insert(0, env.into());
        }
    }
    ui.set_style_urls(ModelRc::new(VecModel::from(urls)));
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .try_init();

    #[cfg(feature = "wgpu-zero-copy")]
    {
        use slint::wgpu_30::{WGPUConfiguration, WGPUSettings, wgpu};
        // Slint defaults to downlevel_webgl2_defaults() (max 2048px textures);
        // request standard WebGPU limits so HiDPI windows and mln-rs pipelines fit.
        let mut settings = WGPUSettings::default();
        settings.device_required_limits = wgpu::Limits::default();
        slint::BackendSelector::new()
            .require_wgpu_30(WGPUConfiguration::Automatic(settings))
            .select()?;
    }

    let ui = MapWindow::new()?;
    let scale_factor = f64::from(ui.window().scale_factor().max(1.0));
    let map = maplibre::create_map(ui.get_map_size(), scale_factor)?;

    maplibre::init(&ui, &map)?;
    setup_styles(&ui);

    ui.run()?;
    Ok(())
}
