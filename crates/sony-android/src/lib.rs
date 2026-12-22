//! Android NativeActivity entry point running the shared Rust `sony-ui` app.

#[cfg(target_os = "android")]
mod bt_android;

#[cfg(target_os = "android")]
mod runner;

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
    let ui_app = sony_ui::SonyLightApp::new(backend, 36.0);

    if let Err(e) = runner::run(app, ui_app) {
        log::error!("Android runner failed: {e}");
    }
}
