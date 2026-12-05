use anyhow::{Context, Result};
use calloop::signals::{Signal, Signals};
use calloop::timer::{TimeoutAction, Timer};
use calloop::{EventLoop, LoopHandle};
use smithay_client_toolkit::compositor::{
    CompositorHandler, CompositorState, FrameCallbackData, Region,
};
use smithay_client_toolkit::dispatch2::Dispatch2;
use smithay_client_toolkit::output::{OutputHandler, OutputState};
use smithay_client_toolkit::reexports::calloop_wayland_source::WaylandSource;
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::seat::keyboard::{
    KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers,
};
use smithay_client_toolkit::seat::pointer::{PointerEvent, PointerEventKind, PointerHandler};
use smithay_client_toolkit::seat::{Capability, SeatHandler, SeatState};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
    LayerSurfaceConfigure,
};
use smithay_client_toolkit::shell::xdg::XdgShell;
use smithay_client_toolkit::shell::xdg::window::{
    Window, WindowConfigure, WindowDecorations, WindowHandler,
};
use smithay_client_toolkit::{delegate_dispatch2, delegate_registry, registry_handlers};
use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use wayland_client::globals::registry_queue_init;
use wayland_client::protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_surface};
use wayland_client::{Connection, Proxy, QueueHandle};
use wayland_protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
    wp_fractional_scale_v1::{self, WpFractionalScaleV1},
};
use wayland_protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
};

use crate::config::{Config, Mode};
use crate::render::{FrameParams, Gpu, SurfaceRenderer};
use crate::sim::{InstanceBuffers, Simulation};

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;

struct NoopProtocolData;
struct FractionalScaleData(wayland_client::backend::ObjectId);

enum SurfaceRole {
    Layer {
        _layer: LayerSurface,
        output: wl_output::WlOutput,
        output_name: Option<String>,
    },
    Window {
        _window: Window,
    },
}

struct ManagedSurface {
    wl_surface: wl_surface::WlSurface,
    role: SurfaceRole,
    viewport: Option<WpViewport>,
    _fractional_scale: Option<WpFractionalScaleV1>,
    renderer: Option<SurfaceRenderer>,
    sim: Simulation,
    logical_width: u32,
    logical_height: u32,
    /// Scale factor (e.g. 2.0 for 200%, 1.5 for 150%).
    scale: f64,
    configured: bool,
    opaque_set: bool,
    frame_cb_pending: bool,
    timer_armed: bool,
    last_draw: Option<Instant>,
    last_frame_cb: Option<Instant>,
    pointer_start: Option<(f64, f64)>,
}

impl ManagedSurface {
    fn physical_size(&self) -> (u32, u32) {
        let w = ((self.logical_width as f64) * self.scale).round().max(1.0) as u32;
        let h = ((self.logical_height as f64) * self.scale).round().max(1.0) as u32;
        (w, h)
    }
}

struct App {
    cfg: Config,
    conn: Connection,
    qh: QueueHandle<Self>,
    loop_handle: LoopHandle<'static, Self>,

    registry_state: RegistryState,
    compositor_state: CompositorState,
    output_state: OutputState,
    seat_state: SeatState,
    layer_shell: Option<LayerShell>,
    xdg_shell: Option<XdgShell>,
    fractional_scale_mgr: Option<WpFractionalScaleManagerV1>,
    viewporter: Option<WpViewporter>,

    gpu: Gpu,
    instances: InstanceBuffers,

    /// Map from `wl_surface.id()` to `ManagedSurface`.
    surfaces: HashMap<wayland_client::backend::ObjectId, ManagedSurface>,
    keyboards: Vec<wl_keyboard::WlKeyboard>,
    pointers: Vec<wl_pointer::WlPointer>,

    // Screensaver fade / dismissal / lock state
    fade_start: Option<Instant>,
    leaving_at: Option<(Instant, f32)>,
    lock_spawned_at: Option<Instant>,
    exit: bool,
}

pub fn run(cfg: Config) -> Result<()> {
    let conn = Connection::connect_to_env().context("failed to connect to Wayland display")?;
    let (globals, event_queue) =
        registry_queue_init::<App>(&conn).context("failed to initialize Wayland registry")?;
    let qh = event_queue.handle();

    let compositor_state =
        CompositorState::bind(&globals, &qh).context("wl_compositor not available")?;
    let output_state = OutputState::new(&globals, &qh);
    let seat_state = SeatState::new(&globals, &qh);
    let registry_state = RegistryState::new(&globals);

    let (layer_shell, xdg_shell) = if cfg.window {
        let xdg = XdgShell::bind(&globals, &qh).context("xdg_wm_base not available")?;
        (None, Some(xdg))
    } else {
        let ls = LayerShell::bind(&globals, &qh).context("zwlr_layer_shell_v1 not available")?;
        (Some(ls), None)
    };

    let fractional_scale_mgr = globals
        .bind::<WpFractionalScaleManagerV1, _, _>(&qh, 1..=1, NoopProtocolData)
        .ok();
    let viewporter = globals
        .bind::<WpViewporter, _, _>(&qh, 1..=1, NoopProtocolData)
        .ok();

    if fractional_scale_mgr.is_some() && viewporter.is_some() {
        log::info!("Fractional scaling and viewporter enabled");
    } else {
        log::info!("Using integer buffer scale fallback");
    }

    let mut event_loop: EventLoop<'static, App> =
        EventLoop::try_new().context("failed to create calloop event loop")?;
    let loop_handle = event_loop.handle();

    // Handle SIGINT & SIGTERM cleanly.
    let signals =
        Signals::new(&[Signal::SIGINT, Signal::SIGTERM]).context("failed to register signals")?;
    loop_handle
        .insert_source(signals, |_, _, app| {
            app.exit = true;
        })
        .map_err(|e| anyhow::anyhow!("failed to insert signal source: {e}"))?;

    // Optional --exit-after timer.
    if let Some(secs) = cfg.exit_after {
        let dur = Duration::from_secs_f64(secs.max(0.0));
        loop_handle
            .insert_source(Timer::from_duration(dur), |_, _, app| {
                app.exit = true;
                TimeoutAction::Drop
            })
            .map_err(|e| anyhow::anyhow!("failed to insert exit timer: {e}"))?;
    }

    let gpu = Gpu::new(cfg.backend, cfg.gpu);

    let mut app = App {
        cfg,
        conn: conn.clone(),
        qh: qh.clone(),
        loop_handle: loop_handle.clone(),
        registry_state,
        compositor_state,
        output_state,
        seat_state,
        layer_shell,
        xdg_shell,
        fractional_scale_mgr,
        viewporter,
        gpu,
        instances: InstanceBuffers::default(),
        surfaces: HashMap::new(),
        keyboards: Vec::new(),
        pointers: Vec::new(),
        fade_start: None,
        leaving_at: None,
        lock_spawned_at: None,
        exit: false,
    };

    WaylandSource::new(conn, event_queue)
        .insert(loop_handle)
        .map_err(|e| anyhow::anyhow!("failed to insert Wayland source: {e}"))?;

    if app.cfg.window {
        app.create_window_surface();
    } else {
        // Initial roundtrip so existing outputs are discovered via OutputHandler::new_output.
        // Calloop will dispatch them on the first iteration.
        let outputs: Vec<_> = app.output_state.outputs().collect();
        for output in outputs {
            app.maybe_create_layer_surface(output);
        }
    }

    while !app.exit {
        event_loop
            .dispatch(None, &mut app)
            .context("event loop dispatch failed")?;
    }

    // Drop GPU surfaces before Wayland surfaces tear down.
    for s in app.surfaces.values_mut() {
        s.renderer = None;
    }
    app.surfaces.clear();
    let _ = app.conn.flush();
    Ok(())
}

impl App {
    fn output_allowed(&self, name: Option<&str>) -> bool {
        if self.cfg.outputs.is_empty() {
            return true;
        }
        match name {
            Some(n) => self.cfg.outputs.iter().any(|allowed| allowed == n),
            None => false,
        }
    }

    fn create_window_surface(&mut self) {
        let Some(xdg) = &self.xdg_shell else { return };
        let wl_surface = self.compositor_state.create_surface(&self.qh);
        let id = wl_surface.id();

        let (viewport, fractional_scale) = self.attach_scaling(&wl_surface);

        let window = xdg.create_window(
            wl_surface.clone(),
            WindowDecorations::RequestServer,
            &self.qh,
        );
        window.set_title("omarchy-particles");
        window.set_app_id("omarchy-particles");
        window.commit();

        let (w, h) = self.cfg.window_size;
        self.surfaces.insert(
            id,
            ManagedSurface {
                wl_surface,
                role: SurfaceRole::Window { _window: window },
                viewport,
                _fractional_scale: fractional_scale,
                renderer: None,
                sim: Simulation::new(w as f32, h as f32, None),
                logical_width: w,
                logical_height: h,
                scale: 1.0,
                configured: false,
                opaque_set: false,
                frame_cb_pending: false,
                timer_armed: false,
                last_draw: None,
                last_frame_cb: None,
                pointer_start: None,
            },
        );
    }

    fn maybe_create_layer_surface(&mut self, output: wl_output::WlOutput) {
        if self.cfg.window {
            return;
        }
        let info = self.output_state.info(&output);
        let output_name = info.as_ref().and_then(|i| i.name.clone());
        if !self.output_allowed(output_name.as_deref()) {
            log::info!("Skipping output {:?} (filtered by --output)", output_name);
            return;
        }
        // Avoid duplicates for the same output.
        if self.surfaces.values().any(|s| match &s.role {
            SurfaceRole::Layer { output: o, .. } => *o == output,
            _ => false,
        }) {
            return;
        }

        let Some(layer_shell) = &self.layer_shell else {
            return;
        };

        let wl_surface = self.compositor_state.create_surface(&self.qh);
        let id = wl_surface.id();
        let (viewport, fractional_scale) = self.attach_scaling(&wl_surface);

        let (layer, kb) = match self.cfg.mode {
            Mode::Background => (Layer::Bottom, KeyboardInteractivity::None),
            Mode::Screensaver => (Layer::Overlay, KeyboardInteractivity::Exclusive),
        };

        let layer_surface = layer_shell.create_layer_surface(
            &self.qh,
            wl_surface.clone(),
            layer,
            Some(self.cfg.namespace.clone()),
            Some(&output),
        );
        layer_surface.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        layer_surface.set_exclusive_zone(-1);
        layer_surface.set_keyboard_interactivity(kb);
        layer_surface.set_size(0, 0);
        layer_surface.commit();

        let initial_scale = info
            .as_ref()
            .map(|i| i.scale_factor.max(1) as f64)
            .unwrap_or(1.0);

        log::info!(
            "Created {:?} layer surface '{}' on output {:?} (initial scale {})",
            layer,
            self.cfg.namespace,
            output_name,
            initial_scale
        );

        self.surfaces.insert(
            id,
            ManagedSurface {
                wl_surface,
                role: SurfaceRole::Layer {
                    _layer: layer_surface,
                    output,
                    output_name,
                },
                viewport,
                _fractional_scale: fractional_scale,
                renderer: None,
                sim: Simulation::new(0.0, 0.0, None),
                logical_width: 0,
                logical_height: 0,
                scale: initial_scale,
                configured: false,
                opaque_set: false,
                frame_cb_pending: false,
                timer_armed: false,
                last_draw: None,
                last_frame_cb: None,
                pointer_start: None,
            },
        );
    }

    fn attach_scaling(
        &self,
        wl_surface: &wl_surface::WlSurface,
    ) -> (Option<WpViewport>, Option<WpFractionalScaleV1>) {
        if let (Some(vp_mgr), Some(fs_mgr)) = (&self.viewporter, &self.fractional_scale_mgr) {
            let vp = vp_mgr.get_viewport(wl_surface, &self.qh, NoopProtocolData);
            let fs =
                fs_mgr.get_fractional_scale(wl_surface, &self.qh, FractionalScaleData(wl_surface.id()));
            (Some(vp), Some(fs))
        } else {
            (None, None)
        }
    }

    fn current_global_alpha(&mut self, now: Instant) -> f32 {
        if self.cfg.mode == Mode::Background {
            return 1.0;
        }
        if let Some((leaving_at, start_alpha)) = self.leaving_at {
            if self.cfg.fade_out_ms == 0 {
                self.exit = true;
                return 0.0;
            }
            let elapsed = now.duration_since(leaving_at).as_secs_f32();
            let dur = self.cfg.fade_out_ms as f32 / 1000.0;
            let t = (elapsed / dur).clamp(0.0, 1.0);
            let eased = 1.0 - (1.0 - t).powi(3);
            if t >= 1.0 {
                self.exit = true;
            }
            return (start_alpha * (1.0 - eased)).clamp(0.0, 1.0);
        }
        let fade_start = *self.fade_start.get_or_insert(now);
        if self.cfg.fade_in_ms == 0 {
            return 1.0;
        }
        let elapsed = now.duration_since(fade_start).as_secs_f32();
        let dur = self.cfg.fade_in_ms as f32 / 1000.0;
        let t = (elapsed / dur).clamp(0.0, 1.0);
        // Easing.OutCubic
        1.0 - (1.0 - t).powi(3)
    }

    fn trigger_dismiss(&mut self, reason: &str) {
        if self.cfg.mode != Mode::Screensaver {
            return;
        }
        if self.leaving_at.is_some() || self.lock_spawned_at.is_some() {
            return;
        }
        log::info!("Screensaver dismissed by {reason}");

        if self.cfg.lock {
            let now = Instant::now();
            self.lock_spawned_at = Some(now);
            spawn_lock_command(&self.cfg.lock_cmd);

            // Poll every 100 ms to exit as soon as the lock screen stops our frame callbacks
            // (covered for >= 300 ms), with a 4 s fallback mirroring Service.qml.
            let _ = self.loop_handle.insert_source(
                Timer::from_duration(Duration::from_millis(100)),
                |_, _, app| {
                    let Some(spawned_at) = app.lock_spawned_at else {
                        return TimeoutAction::Drop;
                    };
                    let since_lock = spawned_at.elapsed();
                    if since_lock >= Duration::from_millis(app.cfg.lock_fallback_ms) {
                        log::info!("Lock fallback timeout reached; exiting");
                        app.exit = true;
                        return TimeoutAction::Drop;
                    }
                    if since_lock >= Duration::from_millis(350) {
                        let any_recent_cb = app.surfaces.values().any(|s| {
                            s.last_frame_cb
                                .map(|t| t.elapsed() < Duration::from_millis(300))
                                .unwrap_or(false)
                        });
                        if !any_recent_cb {
                            log::info!("Lock screen covered screensaver; exiting");
                            app.exit = true;
                            return TimeoutAction::Drop;
                        }
                    }
                    TimeoutAction::ToDuration(Duration::from_millis(100))
                },
            );
            return;
        }

        let now = Instant::now();
        let current = self.current_global_alpha(now);
        self.leaving_at = Some((now, current));
        // Clear opaque regions so fade-out blends smoothly over the desktop.
        for s in self.surfaces.values_mut() {
            if s.opaque_set {
                s.wl_surface.set_opaque_region(None);
                s.opaque_set = false;
            }
        }
        if self.cfg.fade_out_ms == 0 {
            self.exit = true;
        } else {
            let dur = Duration::from_millis(u64::from(self.cfg.fade_out_ms) + 20);
            let _ = self.loop_handle.insert_source(Timer::from_duration(dur), |_, _, app| {
                app.exit = true;
                TimeoutAction::Drop
            });
        }
    }

    fn apply_surface_geometry(&mut self, id: &wayland_client::backend::ObjectId) {
        let Some(s) = self.surfaces.get_mut(id) else {
            return;
        };
        if s.logical_width == 0 || s.logical_height == 0 {
            return;
        }
        let (phys_w, phys_h) = s.physical_size();

        if let Some(vp) = &s.viewport {
            vp.set_destination(s.logical_width as i32, s.logical_height as i32);
        } else {
            s.wl_surface
                .set_buffer_scale(s.scale.round().max(1.0) as i32);
        }

        if self.cfg.mode == Mode::Background
            && let Ok(region) = Region::new(&self.compositor_state)
        {
            region.add(0, 0, s.logical_width as i32, s.logical_height as i32);
            s.wl_surface.set_opaque_region(Some(region.wl_region()));
            s.opaque_set = true;
        }

        s.sim
            .resize(s.logical_width as f32, s.logical_height as f32, &self.cfg);

        if let Some(renderer) = &mut s.renderer {
            self.gpu.reconfigure(renderer, phys_w, phys_h);
        } else {
            let display_ptr = self.conn.backend().display_ptr() as *mut std::ffi::c_void;
            let surface_ptr = s.wl_surface.id().as_ptr() as *mut std::ffi::c_void;
            match unsafe {
                self.gpu.create_surface_renderer(
                    display_ptr,
                    surface_ptr,
                    phys_w,
                    phys_h,
                    self.cfg.mode,
                )
            } {
                Ok(renderer) => {
                    s.renderer = Some(renderer);
                }
                Err(err) => {
                    log::error!("Failed to create GPU renderer for surface: {err:#}");
                    self.exit = true;
                }
            }
        }
    }

    fn render_surface(&mut self, id: wayland_client::backend::ObjectId) {
        if self.exit {
            return;
        }
        let now = Instant::now();
        let global_alpha = self.current_global_alpha(now);

        let Some(s) = self.surfaces.get_mut(&id) else {
            return;
        };
        if !s.configured || s.logical_width == 0 || s.logical_height == 0 {
            return;
        }

        // Set opaque region on screensaver once fully faded in and not leaving.
        if self.cfg.mode == Mode::Screensaver
            && self.leaving_at.is_none()
            && global_alpha >= 0.999
            && !s.opaque_set
            && let Ok(region) = Region::new(&self.compositor_state)
        {
            region.add(0, 0, s.logical_width as i32, s.logical_height as i32);
            s.wl_surface.set_opaque_region(Some(region.wl_region()));
            s.opaque_set = true;
        }

        let dt = s
            .last_draw
            .map(|prev| now.duration_since(prev).as_secs_f32())
            .unwrap_or(1.0 / self.cfg.fps as f32);
        s.last_draw = Some(now);

        s.sim.step(dt, &self.cfg);
        s.sim.build_instances(&self.cfg, &mut self.instances);

        let logical_w = s.logical_width as f32;
        let logical_h = s.logical_height as f32;
        let scale = s.scale as f32;

        let wl_surface = s.wl_surface.clone();
        let qh = self.qh.clone();

        if let Some(renderer) = &mut s.renderer {
            let res = self.gpu.render(
                renderer,
                FrameParams {
                    logical_w,
                    logical_h,
                    scale,
                    global_alpha,
                    cfg: &self.cfg,
                    instances: &self.instances,
                },
                || {
                    wl_surface.frame(&qh, FrameCallbackData(wl_surface.clone()));
                },
            );
            match res {
                Ok(()) => {
                    s.frame_cb_pending = true;
                }
                Err(err) => {
                    log::error!("Render failed: {err:#}");
                }
            }
        }
        let _ = self.conn.flush();
    }

    fn schedule_or_render(&mut self, id: wayland_client::backend::ObjectId) {
        let Some(s) = self.surfaces.get_mut(&id) else {
            return;
        };
        if !s.configured || s.frame_cb_pending || s.timer_armed {
            return;
        }
        // During screensaver fade-in/out, render at full compositor cadence for silky fades.
        let fading = self.cfg.mode == Mode::Screensaver
            && (self.leaving_at.is_some()
                || self
                    .fade_start
                    .map(|t| t.elapsed() < Duration::from_millis(u64::from(self.cfg.fade_in_ms)))
                    .unwrap_or(true));

        let min_interval =
            Duration::from_secs_f64((1.0_f64 / self.cfg.fps as f64 - 0.002_f64).max(0.0));
        if !fading
            && let Some(last) = s.last_draw
        {
            let elapsed = last.elapsed();
            if elapsed < min_interval {
                let wait = min_interval - elapsed;
                s.timer_armed = true;
                let id_clone = id.clone();
                let _ = self.loop_handle.insert_source(
                    Timer::from_duration(wait),
                    move |_, _, app| {
                        if let Some(surf) = app.surfaces.get_mut(&id_clone) {
                            surf.timer_armed = false;
                        }
                        app.render_surface(id_clone.clone());
                        TimeoutAction::Drop
                    },
                );
                return;
            }
        }
        self.render_surface(id);
    }
}

fn spawn_lock_command(cmd: &str) {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return;
    }
    log::info!("Spawning lock command: {trimmed}");
    let res = if !trimmed.contains(char::is_whitespace) {
        Command::new(trimmed)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    } else {
        Command::new("sh")
            .arg("-c")
            .arg(trimmed)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    };
    if let Err(err) = res {
        log::error!("Failed to spawn lock command '{trimmed}': {err}");
    }
}

// ---------- Protocol handlers ----------

impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        new_factor: i32,
    ) {
        let id = surface.id();
        if let Some(s) = self.surfaces.get_mut(&id) {
            // Only use integer scale when fractional scaling isn't active.
            if s._fractional_scale.is_none() {
                s.scale = new_factor.max(1) as f64;
                if s.configured {
                    self.apply_surface_geometry(&id);
                }
            }
        }
    }

    fn transform_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _new_transform: wl_output::Transform,
    ) {
    }

    fn frame(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        _time: u32,
    ) {
        let id = surface.id();
        if let Some(s) = self.surfaces.get_mut(&id) {
            s.frame_cb_pending = false;
            s.last_frame_cb = Some(Instant::now());
        }
        self.schedule_or_render(id);
    }

    fn surface_enter(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }

    fn new_output(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        self.maybe_create_layer_surface(output);
    }

    fn update_output(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        if !self.cfg.window {
            // Output name may arrive on update rather than new_output.
            self.maybe_create_layer_surface(output);
        }
    }

    fn output_destroyed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        let victim = self.surfaces.iter().find_map(|(id, s)| match &s.role {
            SurfaceRole::Layer { output: o, .. } if *o == output => Some(id.clone()),
            _ => None,
        });
        if let Some(id) = victim
            && let Some(mut s) = self.surfaces.remove(&id)
        {
            if let SurfaceRole::Layer { output_name, .. } = &s.role {
                log::info!("Output {:?} destroyed; removing surface", output_name);
            }
            s.renderer = None;
        }
    }
}

impl LayerShellHandler for App {
    fn closed(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, layer: &LayerSurface) {
        let id = layer.wl_surface().id();
        if let Some(mut s) = self.surfaces.remove(&id) {
            s.renderer = None;
        }
        if self.surfaces.is_empty() {
            self.exit = true;
        }
    }

    fn configure(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _serial: u32,
    ) {
        let id = layer.wl_surface().id();
        let (w, h) = configure.new_size;
        let first_configure = {
            let Some(s) = self.surfaces.get_mut(&id) else {
                return;
            };
            if w > 0 {
                s.logical_width = w;
            }
            if h > 0 {
                s.logical_height = h;
            }
            let first = !s.configured;
            s.configured = true;
            first
        };

        self.apply_surface_geometry(&id);
        if first_configure {
            self.render_surface(id);
        } else {
            self.schedule_or_render(id);
        }
    }
}

impl WindowHandler for App {
    fn request_close(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, _window: &Window) {
        self.exit = true;
    }

    fn configure(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        window: &Window,
        configure: WindowConfigure,
        _serial: u32,
    ) {
        let id = window.wl_surface().id();
        let first_configure = {
            let Some(s) = self.surfaces.get_mut(&id) else {
                return;
            };
            if let Some(w) = configure.new_size.0
                && s.logical_width != w.get()
            {
                s.logical_width = w.get();
                s.pointer_start = None;
            }
            if let Some(h) = configure.new_size.1
                && s.logical_height != h.get()
            {
                s.logical_height = h.get();
                s.pointer_start = None;
            }
            let first = !s.configured;
            s.configured = true;
            first
        };

        self.apply_surface_geometry(&id);
        if first_configure {
            self.render_surface(id);
        } else {
            self.schedule_or_render(id);
        }
    }
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, _seat: wl_seat::WlSeat) {}

    fn new_capability(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard
            && self.cfg.mode == Mode::Screensaver
            && let Ok(kb) = self.seat_state.get_keyboard(qh, &seat, None)
        {
            self.keyboards.push(kb);
        }
        if capability == Capability::Pointer
            && let Ok(ptr) = self.seat_state.get_pointer(qh, &seat)
        {
            self.pointers.push(ptr);
        }
    }

    fn remove_capability(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard {
            for kb in self.keyboards.drain(..) {
                kb.release();
            }
        }
        if capability == Capability::Pointer {
            for ptr in self.pointers.drain(..) {
                ptr.release();
            }
        }
    }

    fn remove_seat(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, _seat: wl_seat::WlSeat) {
    }
}

impl KeyboardHandler for App {
    fn enter(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _surface: &wl_surface::WlSurface,
        _serial: u32,
        _raw: &[u32],
        _keysyms: &[Keysym],
    ) {
    }

    fn leave(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _surface: &wl_surface::WlSurface,
        _serial: u32,
    ) {
    }

    fn press_key(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _serial: u32,
        event: KeyEvent,
    ) {
        if self.cfg.mode == Mode::Screensaver {
            self.trigger_dismiss(&format!("key press (raw={})", event.raw_code));
        }
    }

    fn release_key(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _serial: u32,
        _event: KeyEvent,
    ) {
    }

    fn repeat_key(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _serial: u32,
        _event: KeyEvent,
    ) {
    }

    fn update_modifiers(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _serial: u32,
        _modifiers: Modifiers,
        _raw_modifiers: RawModifiers,
        _layout: u32,
    ) {
    }
}

impl PointerHandler for App {
    fn pointer_frame(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        pointer: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        let mut dismiss_reason: Option<&'static str> = None;
        let in_grace = self
            .fade_start
            .map(|t| t.elapsed() < Duration::from_millis(self.cfg.grace_ms))
            .unwrap_or(true);

        for event in events {
            let id = event.surface.id();
            match event.kind {
                PointerEventKind::Enter { serial } => {
                    if self.cfg.mode == Mode::Screensaver {
                        // Hide cursor cleanly on this surface only.
                        pointer.set_cursor(serial, None, 0, 0);
                        // Like Network.qml, don't seed start on Enter — wait for settled Motion.
                        if let Some(s) = self.surfaces.get_mut(&id) {
                            s.pointer_start = None;
                        }
                    }
                }
                PointerEventKind::Leave { .. } => {
                    if let Some(s) = self.surfaces.get_mut(&id) {
                        s.pointer_start = None;
                    }
                }
                PointerEventKind::Motion { .. } => {
                    if self.cfg.mode == Mode::Screensaver
                        && let Some(s) = self.surfaces.get_mut(&id)
                    {
                        if in_grace {
                            s.pointer_start = Some(event.position);
                        } else {
                            match s.pointer_start {
                                None => s.pointer_start = Some(event.position),
                                Some((sx, sy)) => {
                                    let dist = (event.position.0 - sx).abs()
                                        + (event.position.1 - sy).abs();
                                    if dist > f64::from(self.cfg.dismiss_distance) {
                                        dismiss_reason = Some("pointer motion");
                                    }
                                }
                            }
                        }
                    }
                }
                PointerEventKind::Press { button, .. } => match self.cfg.mode {
                    Mode::Screensaver => {
                        dismiss_reason = Some("pointer button");
                    }
                    Mode::Background => {
                        if (button == BTN_LEFT || button == BTN_RIGHT)
                            && let Some(s) = self.surfaces.get_mut(&id)
                        {
                            s.sim.burst(
                                event.position.0 as f32,
                                event.position.1 as f32,
                                self.cfg.click_burst,
                                &self.cfg,
                            );
                        }
                    }
                },
                PointerEventKind::Axis {
                    horizontal,
                    vertical,
                    ..
                } => {
                    if self.cfg.mode == Mode::Screensaver
                        && (horizontal.absolute.abs() > 0.0
                            || vertical.absolute.abs() > 0.0
                            || horizontal.discrete != 0
                            || vertical.discrete != 0)
                    {
                        dismiss_reason = Some("pointer scroll");
                    }
                }
                PointerEventKind::Release { .. } => {}
            }
        }

        if let Some(reason) = dismiss_reason {
            self.trigger_dismiss(reason);
        }
    }
}

impl Dispatch2<WpFractionalScaleManagerV1, App> for NoopProtocolData {
    fn event(
        &self,
        _state: &mut App,
        _proxy: &WpFractionalScaleManagerV1,
        _event: <WpFractionalScaleManagerV1 as Proxy>::Event,
        _conn: &Connection,
        _qh: &QueueHandle<App>,
    ) {
    }
}

impl Dispatch2<WpFractionalScaleV1, App> for FractionalScaleData {
    fn event(
        &self,
        state: &mut App,
        _proxy: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _conn: &Connection,
        _qh: &QueueHandle<App>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            let new_scale = (scale.max(1) as f64) / 120.0;
            let surface_id = &self.0;
            let need_reconfig = if let Some(s) = state.surfaces.get_mut(surface_id) {
                if (s.scale - new_scale).abs() > 1e-4 {
                    s.scale = new_scale;
                    s.configured
                } else {
                    false
                }
            } else {
                false
            };
            if need_reconfig {
                state.apply_surface_geometry(surface_id);
            }
        }
    }
}

impl Dispatch2<WpViewporter, App> for NoopProtocolData {
    fn event(
        &self,
        _state: &mut App,
        _proxy: &WpViewporter,
        _event: <WpViewporter as Proxy>::Event,
        _conn: &Connection,
        _qh: &QueueHandle<App>,
    ) {
    }
}

impl Dispatch2<WpViewport, App> for NoopProtocolData {
    fn event(
        &self,
        _state: &mut App,
        _proxy: &WpViewport,
        _event: <WpViewport as Proxy>::Event,
        _conn: &Connection,
        _qh: &QueueHandle<App>,
    ) {
    }
}

impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}

delegate_registry!(App);
delegate_dispatch2!(App);
