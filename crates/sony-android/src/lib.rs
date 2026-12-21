//! Android NativeActivity entry point running the shared Rust `sony-ui` app.

#[cfg(target_os = "android")]
mod bt_android;

#[cfg(any(target_os = "android", test))]
mod codec;

#[cfg(target_os = "android")]
#[no_mangle]
fn android_main(app: android_activity::AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("SonyLight"),
    );

    let backend = bt_android::AndroidBackend::new(&app);

    let options = eframe::NativeOptions {
        android_app: Some(app),
        ..Default::default()
    };

    if let Err(e) = eframe::run_native(
        "Sony Light",
        options,
        Box::new(move |_cc| Ok(Box::new(sony_ui::SonyLightApp::new(backend, 36.0)))),
    ) {
        log::error!("eframe android_main failed: {e}");
    }
}
