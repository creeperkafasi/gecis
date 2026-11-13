//! The laptop's side of the film: a click-through layer-shell surface over the whole crossing monitor (the shockwave
//! crosses it), drawn only while the film moves (a frame callback per frame then, nothing at rest).

use std::time::Instant;

use anyhow::{Context, Result};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, Region},
    delegate_compositor, delegate_layer, delegate_output, delegate_registry, delegate_shm,
    output::{OutputHandler, OutputState},
    reexports::calloop::{EventLoop, channel},
    reexports::calloop_wayland_source::WaylandSource,
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface, LayerSurfaceConfigure,
        },
    },
    shm::{Shm, ShmHandler, slot::SlotPool},
};
use wayland_client::{
    Connection, QueueHandle,
    globals::registry_queue_init,
    protocol::{wl_output, wl_shm, wl_surface},
};

use crate::hypr::Edge;
use crate::membrane::Membrane;

pub enum Msg {
    /// pressure `p` at `y` along the edge (output-local); p = 0 lets go
    Push { y: f32, p: f32, blocked: bool },
    /// the cursor broke through here, to the phone
    Burst { y: f32 },
    /// the cursor came back through here
    Arrive { y: f32 },
    /// the phone moved: draw along this edge of this output from now on
    Retarget { edge: Edge, output: String },
}

pub type Sender = channel::Sender<Msg>;

/// Starts the overlay on its own thread, on the output named `output` (any output if it isn't found).
pub fn spawn(edge: Edge, output: String) -> Sender {
    let (tx, rx) = channel::channel();
    std::thread::spawn(move || {
        if let Err(e) = run(edge, output, rx) {
            eprintln!("overlay: {e:#} (crossing still works, without the effect)");
        }
    });
    tx
}

fn run(edge: Edge, output_name: String, rx: channel::Channel<Msg>) -> Result<()> {
    let conn = Connection::connect_to_env().context("no Wayland display")?;
    let (globals, mut queue) = registry_queue_init::<Overlay>(&conn)?;
    let qh = queue.handle();
    let compositor = CompositorState::bind(&globals, &qh).context("wl_compositor")?;
    let layer_shell = LayerShell::bind(&globals, &qh).context("layer shell")?;
    let shm = Shm::bind(&globals, &qh).context("wl_shm")?;
    let mut state = Overlay {
        compositor,
        layer_shell,
        registry: RegistryState::new(&globals),
        outputs: OutputState::new(&globals, &qh),
        shm,
        pool: None,
        layer: None,
        width: 0,
        height: 0,
        edge,
        film: Membrane::default(),
        animating: false,
        last: Instant::now(),
    };
    queue.roundtrip(&mut state)?; // output names
    state.place(&qh, &output_name);
    state.pool = Some(SlotPool::new(1920 * 1080 * 4, &state.shm)?);

    let mut event_loop: EventLoop<Overlay> = EventLoop::try_new()?;
    WaylandSource::new(conn.clone(), queue)
        .insert(event_loop.handle())
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let handle = qh.clone();
    event_loop
        .handle()
        .insert_source(rx, move |event, _, state: &mut Overlay| {
            if let channel::Event::Msg(msg) = event {
                match msg {
                    Msg::Push { y, p, blocked } => state.film.push(y, p, blocked),
                    Msg::Burst { y } => state.film.burst(y),
                    Msg::Arrive { y } => state.film.arrive(y),
                    Msg::Retarget { edge, output } => {
                        state.edge = edge;
                        state.film = Membrane::default();
                        state.place(&handle, &output);
                        return;
                    }
                }
                state.wake(&handle);
            }
        })
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    loop {
        event_loop.dispatch(None, &mut state)?;
    }
}

struct Overlay {
    compositor: CompositorState,
    layer_shell: LayerShell,
    registry: RegistryState,
    outputs: OutputState,
    shm: Shm,
    pool: Option<SlotPool>,
    layer: Option<LayerSurface>,
    width: u32,
    height: u32,
    edge: Edge,
    film: Membrane,
    animating: bool,
    last: Instant,
}

impl Overlay {
    /// (Re)creates the surface over the whole of the output named `output_name` (any output if it isn't found).
    fn place(&mut self, qh: &QueueHandle<Self>, output_name: &str) {
        self.layer = None; // dropping it destroys the old surface
        self.width = 0;
        self.height = 0;
        self.animating = false;
        let output = self
            .outputs
            .outputs()
            .find(|o| self.outputs.info(o).and_then(|i| i.name).as_deref() == Some(output_name));
        let surface = self.compositor.create_surface(qh);
        let layer = self
            .layer_shell
            .create_layer_surface(qh, surface, Layer::Overlay, Some("gecis"), output.as_ref());
        layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        layer.set_size(0, 0);
        layer.set_exclusive_zone(-1); // over bars too
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        if let Ok(nothing) = Region::new(&self.compositor) {
            layer.wl_surface().set_input_region(Some(nothing.wl_region())); // clicks go through
        }
        layer.commit();
        self.layer = Some(layer);
    }

    fn wake(&mut self, qh: &QueueHandle<Self>) {
        if !self.animating && self.height > 0 {
            self.animating = true;
            self.last = Instant::now();
            self.draw(qh);
        }
    }

    fn draw(&mut self, qh: &QueueHandle<Self>) {
        let (Some(layer), Some(pool)) = (&self.layer, &mut self.pool) else {
            return;
        };
        let now = Instant::now();
        self.film.step((now - self.last).as_secs_f32());
        self.last = now;
        let (w, h) = (self.width as i32, self.height as i32);
        let Ok((buffer, canvas)) = pool.create_buffer(w, h, w * 4, wl_shm::Format::Argb8888) else {
            return;
        };
        self.film.render(canvas, self.width, self.height, self.edge);
        let surface = layer.wl_surface();
        surface.damage_buffer(0, 0, w, h);
        // at rest the cleared frame above is the last one
        self.animating = !self.film.idle();
        if self.animating {
            surface.frame(qh, surface.clone());
        }
        let _ = buffer.attach_to(surface);
        layer.commit();
    }
}

impl CompositorHandler for Overlay {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: i32) {}
    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }
    fn frame(&mut self, _: &Connection, qh: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {
        if self.animating {
            self.draw(qh);
        }
    }
    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for Overlay {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl LayerShellHandler for Overlay {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        self.layer = None;
    }

    fn configure(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        _: &LayerSurface,
        cfg: LayerSurfaceConfigure,
        _: u32,
    ) {
        let first = self.height == 0;
        self.width = cfg.new_size.0.max(1);
        self.height = cfg.new_size.1.max(1);
        if first {
            // map it with one clear frame
            self.animating = true;
            self.draw(qh);
        }
    }
}

impl ShmHandler for Overlay {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for Overlay {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState];
}

delegate_compositor!(Overlay);
delegate_output!(Overlay);
delegate_shm!(Overlay);
delegate_layer!(Overlay);
delegate_registry!(Overlay);
