//! Power-efficient Android winit + glutin + egui_glow runner.
//!
//! Unlike `eframe 0.31`'s desktop-oriented `WinitAppWrapper`, this runner never
//! sets `ControlFlow::Poll`. On Android, `winit 0.30` skips `RedrawRequested`
//! while paused (`running == false`), which traps `eframe` in `ControlFlow::Poll`
//! spinning at 100% CPU in the background. Keeping `ControlFlow::Wait` (or
//! `WaitUntil` only while resumed) lets `ALooper_pollOnce` sleep at 0% CPU.

use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::{Duration, Instant};

use android_activity::AndroidApp;
use glutin::config::{Config, ConfigTemplateBuilder};
use glutin::context::{
    ContextApi, ContextAttributesBuilder, NotCurrentContext, PossiblyCurrentContext,
};
use glutin::display::GetGlDisplay;
use glutin::prelude::*;
use glutin::surface::{Surface, SurfaceAttributesBuilder, SwapInterval, WindowSurface};
use raw_window_handle::HasWindowHandle;
use winit::application::ApplicationHandler;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::platform::android::EventLoopBuilderExtAndroid;
use winit::window::{Window, WindowAttributes, WindowId};

use sony_ui::{SonyBackend, SonyLightApp};

struct AndroidRunner<B: SonyBackend> {
    app: SonyLightApp<B>,
    egui_ctx: egui::Context,
    proxy: EventLoopProxy<Duration>,
    gl_config: Option<Config>,
    current_ctx: Option<PossiblyCurrentContext>,
    not_current_ctx: Option<NotCurrentContext>,
    gl_surface: Option<Surface<WindowSurface>>,
    window: Option<Arc<Window>>,
    egui_winit: Option<egui_winit::State>,
    painter: Option<egui_glow::Painter>,
    suspended: bool,
    next_repaint: Option<Instant>,
}

impl<B: SonyBackend> AndroidRunner<B> {
    fn new(app: SonyLightApp<B>, proxy: EventLoopProxy<Duration>) -> Self {
        let egui_ctx = egui::Context::default();
        let wake = proxy.clone();
        egui_ctx.set_request_repaint_callback(move |info| {
            let _ = wake.send_event(info.delay);
        });
        Self {
            app,
            egui_ctx,
            proxy,
            gl_config: None,
            current_ctx: None,
            not_current_ctx: None,
            gl_surface: None,
            window: None,
            egui_winit: None,
            painter: None,
            suspended: true,
            next_repaint: None,
        }
    }

    fn init_surface(&mut self, event_loop: &ActiveEventLoop) -> Result<(), String> {
        let attrs = WindowAttributes::default().with_title("Sony Light");
        let (window, gl_config) = if let Some(cfg) = self.gl_config.clone() {
            let w = glutin_winit::finalize_window(event_loop, attrs, &cfg)
                .map_err(|e| format!("finalize_window failed: {e}"))?;
            (w, cfg)
        } else {
            let template = ConfigTemplateBuilder::new()
                .with_alpha_size(0)
                .with_depth_size(0)
                .with_stencil_size(0);
            let (win_opt, cfg) = glutin_winit::DisplayBuilder::new()
                .with_window_attributes(Some(attrs))
                .build(event_loop, template, |mut configs| {
                    configs.next().expect("no matching EGL config")
                })
                .map_err(|e| format!("DisplayBuilder::build failed: {e}"))?;
            let w = win_opt.ok_or("DisplayBuilder returned no window")?;
            self.gl_config = Some(cfg.clone());
            (w, cfg)
        };

        let raw_handle = window
            .window_handle()
            .map_err(|e| format!("window_handle failed: {e}"))?
            .as_raw();

        if self.not_current_ctx.is_none() && self.current_ctx.is_none() {
            let display = gl_config.display();
            let gles = ContextAttributesBuilder::new()
                .with_context_api(ContextApi::Gles(None))
                .build(Some(raw_handle));
            let default_attrs = ContextAttributesBuilder::new().build(Some(raw_handle));
            let ctx = unsafe {
                display
                    .create_context(&gl_config, &gles)
                    .or_else(|_| display.create_context(&gl_config, &default_attrs))
            }
            .map_err(|e| format!("create_context failed: {e}"))?;
            self.not_current_ctx = Some(ctx);
        }

        let size = window.inner_size();
        let w = NonZeroU32::new(size.width).unwrap_or(NonZeroU32::MIN);
        let h = NonZeroU32::new(size.height).unwrap_or(NonZeroU32::MIN);
        let surf_attrs = SurfaceAttributesBuilder::<WindowSurface>::new().build(raw_handle, w, h);
        let surface = unsafe {
            gl_config
                .display()
                .create_window_surface(&gl_config, &surf_attrs)
        }
        .map_err(|e| format!("create_window_surface failed: {e}"))?;

        let not_current = if let Some(ctx) = self.not_current_ctx.take() {
            ctx
        } else {
            self.current_ctx
                .take()
                .ok_or("missing GL context")?
                .make_not_current()
                .map_err(|e| format!("make_not_current failed: {e}"))?
        };
        let current = not_current
            .make_current(&surface)
            .map_err(|e| format!("make_current failed: {e}"))?;
        let _ = surface.set_swap_interval(&current, SwapInterval::Wait(NonZeroU32::MIN));

        if self.painter.is_none() {
            let display = gl_config.display();
            let gl = Arc::new(unsafe {
                glow::Context::from_loader_function_cstr(|name| display.get_proc_address(name))
            });
            let painter = egui_glow::Painter::new(gl, "", None, false)
                .map_err(|e| format!("egui_glow::Painter::new failed: {e}"))?;
            self.painter = Some(painter);
        }

        let max_tex = self.painter.as_ref().map(|p| p.max_texture_side());
        let egui_winit = self.egui_winit.get_or_insert_with(|| {
            egui_winit::State::new(
                self.egui_ctx.clone(),
                egui::ViewportId::ROOT,
                event_loop,
                Some(window.scale_factor() as f32),
                event_loop.system_theme(),
                max_tex,
            )
        });
        egui_winit.set_max_texture_side(max_tex.unwrap_or(2048));

        let window = Arc::new(window);
        window.request_redraw();
        self.gl_surface = Some(surface);
        self.current_ctx = Some(current);
        self.window = Some(window);
        Ok(())
    }

    fn schedule_repaint(&mut self, delay: Duration) {
        if self.suspended {
            return;
        }
        if delay.is_zero() {
            self.next_repaint = None;
            if let Some(window) = &self.window {
                window.request_redraw();
            }
            return;
        }
        let target = Instant::now() + delay;
        self.next_repaint = Some(match self.next_repaint {
            Some(prev) => prev.min(target),
            None => target,
        });
    }

    fn update_control_flow(&mut self, event_loop: &ActiveEventLoop) {
        if self.suspended || self.app.backend_mut().is_backgrounded() {
            self.next_repaint = None;
            // winit 0.30 does not translate MainEvent::Destroy to CloseRequested.
            // The Destroy command still drives a NewEvents iteration while paused.
            // Return from android_main so NativeActivity can finish on the UI thread.
            if crate::bt_android::is_activity_destroying() {
                if !event_loop.exiting() {
                    log::info!("NativeActivity destroy requested, exiting event loop");
                    event_loop.exit();
                }
                return;
            }
            event_loop.set_control_flow(ControlFlow::Wait);
            return;
        }
        let now = Instant::now();
        match self.next_repaint {
            Some(when) if when <= now => {
                self.next_repaint = None;
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
                event_loop.set_control_flow(ControlFlow::Wait);
            }
            Some(when) => event_loop.set_control_flow(ControlFlow::WaitUntil(when)),
            None => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }

    fn paint(&mut self) {
        if self.suspended {
            return;
        }
        let (Some(window), Some(surface), Some(ctx), Some(egui_winit), Some(painter)) = (
            self.window.as_ref(),
            self.gl_surface.as_ref(),
            self.current_ctx.as_ref(),
            self.egui_winit.as_mut(),
            self.painter.as_mut(),
        ) else {
            return;
        };

        let raw_input = egui_winit.take_egui_input(window);
        let full_output = self.egui_ctx.run(raw_input, |egui_ctx| {
            self.app.render(egui_ctx);
        });

        egui_winit.handle_platform_output(window, full_output.platform_output);
        let clipped = self
            .egui_ctx
            .tessellate(full_output.shapes, full_output.pixels_per_point);

        let size: [u32; 2] = window.inner_size().into();
        if size[0] > 0 && size[1] > 0 {
            painter.clear(size, [10.0 / 255.0, 10.0 / 255.0, 11.0 / 255.0, 1.0]);
            painter.paint_and_update_textures(
                size,
                full_output.pixels_per_point,
                &clipped,
                &full_output.textures_delta,
            );
            if let Err(e) = surface.swap_buffers(ctx) {
                log::warn!("swap_buffers failed: {e}");
            }
        }

        if let Some(vp) = full_output.viewport_output.get(&egui::ViewportId::ROOT) {
            if vp.repaint_delay < Duration::from_secs(3600) {
                self.schedule_repaint(vp.repaint_delay);
            }
        }
    }
}

impl<B: SonyBackend> ApplicationHandler<Duration> for AndroidRunner<B> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        self.suspended = false;
        self.next_repaint = None;
        if let Err(e) = self.init_surface(event_loop) {
            log::error!("Android surface init failed: {e}");
            self.suspended = true;
        }
        self.update_control_flow(event_loop);
    }

    fn suspended(&mut self, event_loop: &ActiveEventLoop) {
        self.suspended = true;
        self.next_repaint = None;
        self.gl_surface = None;
        self.window = None;
        if let Some(current) = self.current_ctx.take() {
            match current.make_not_current() {
                Ok(nc) => self.not_current_ctx = Some(nc),
                Err(e) => log::warn!("make_not_current on suspend failed: {e}"),
            }
        }
        event_loop.set_control_flow(ControlFlow::Wait);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, delay: Duration) {
        self.schedule_repaint(delay);
        self.update_control_flow(event_loop);
    }

    fn new_events(&mut self, event_loop: &ActiveEventLoop, _cause: StartCause) {
        self.update_control_flow(event_loop);
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        if self.suspended {
            event_loop.set_control_flow(ControlFlow::Wait);
            return;
        }
        match event {
            WindowEvent::RedrawRequested => {
                self.paint();
            }
            WindowEvent::Resized(size) => {
                if let (Some(surface), Some(ctx)) = (self.gl_surface.as_ref(), self.current_ctx.as_ref()) {
                    let w = NonZeroU32::new(size.width).unwrap_or(NonZeroU32::MIN);
                    let h = NonZeroU32::new(size.height).unwrap_or(NonZeroU32::MIN);
                    surface.resize(ctx, w, h);
                }
                if let (Some(window), Some(ew)) = (self.window.as_ref(), self.egui_winit.as_mut()) {
                    let _ = ew.on_window_event(window, &WindowEvent::Resized(size));
                    window.request_redraw();
                }
            }
            WindowEvent::Focused(false) => {
                if let (Some(window), Some(ew)) = (self.window.as_ref(), self.egui_winit.as_mut()) {
                    let _ = ew.on_window_event(window, &WindowEvent::Focused(false));
                }
                // Never schedule a repaint on LostFocus right before Android pauses.
                self.next_repaint = None;
            }
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            other => {
                if let (Some(window), Some(ew)) = (self.window.as_ref(), self.egui_winit.as_mut()) {
                    let resp = ew.on_window_event(window, &other);
                    if resp.repaint {
                        window.request_redraw();
                    }
                }
            }
        }
        self.update_control_flow(event_loop);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.update_control_flow(event_loop);
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        let _ = &self.proxy;
        if let Some(mut painter) = self.painter.take() {
            painter.destroy();
        }
    }
}

pub fn run<B: SonyBackend>(android_app: AndroidApp, app: SonyLightApp<B>) -> Result<(), String> {
    let event_loop = EventLoop::<Duration>::with_user_event()
        .with_android_app(android_app)
        .build()
        .map_err(|e| format!("EventLoop build failed: {e}"))?;
    let proxy = event_loop.create_proxy();
    let mut runner = AndroidRunner::new(app, proxy);
    event_loop
        .run_app(&mut runner)
        .map_err(|e| format!("EventLoop run failed: {e}"))
}
