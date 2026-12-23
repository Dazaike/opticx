//! Application state and the actions behind the controls (`App.tsx`).

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, sync_channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use eframe::{
    egui::{self, TextureHandle, ViewportCommand},
    egui_wgpu::RenderState,
};
use opticx::{
    decode,
    engine::{Command, Engine, Repaint},
    gpu::Compositor,
    http::{self, Battery, Reply, Request},
    net::{Status, VideoClient},
    scene::{Scene, Transform},
    sound,
};

use super::{
    overlays,
    settings::{self, Tab},
    stage, theme, window,
};
use crate::tray::Tray;

const HOST: &str = "192.168.1.184";
const PORT: u16 = 4747;
/// Time the phone needs between streams when changing resolution.
const RESOLUTION_SETTLE: Duration = Duration::from_millis(700);
pub const TOAST_DURATION: Duration = Duration::from_millis(3500);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    Uhd,
    Fhd,
    Hd,
    Sd,
}

impl Resolution {
    pub fn size(self) -> (u32, u32) {
        match self {
            Self::Uhd => (3840, 2160),
            Self::Fhd => (1920, 1080),
            Self::Hd => (1280, 720),
            Self::Sd => (640, 480),
        }
    }

    pub fn name(self) -> String {
        let (w, h) = self.size();
        format!("{w}x{h}")
    }
}

pub struct Countdown {
    pub started: Instant,
    pub seconds: u32,
}

impl Countdown {
    pub fn remaining(&self) -> u32 {
        self.seconds
            .saturating_sub(self.started.elapsed().as_secs() as u32)
    }
}

struct Session {
    client: VideoClient,
    decoder: JoinHandle<()>,
}

pub struct App {
    pub render: RenderState,
    pub compositor: Arc<Compositor>,
    pub engine: Engine,
    /// The UI's editable copy; published to the engine when it changes.
    pub scene: Scene,
    published: Scene,
    shared_scene: Arc<Mutex<Scene>>,
    saved_transform: Transform,
    repaint: Repaint,

    session: Option<Session>,
    net_status: Arc<Mutex<Status>>,
    pub status: Status,
    http: Sender<Request>,
    replies: Receiver<Reply>,
    pub phone_name: String,
    pub battery: Option<Battery>,
    pub resolution: Resolution,
    reconnect_at: Option<Instant>,
    auto_connect_at: Option<Instant>,
    pub active_camera: i64,
    pub cameras: Vec<(i64, String)>,
    pub torch: bool,
    pub zoom: f32,
    pub ev: f32,
    pub fps: u32,
    pub vcam_active: bool,

    pub show_grid: bool,
    /// Open tab of the settings panel.
    pub settings: Option<Tab>,
    pub json_note: Option<(Instant, &'static str)>,
    pub active_timer: Option<u32>,
    pub countdown: Option<Countdown>,
    pub flash: Option<Instant>,
    /// Snapshot result: shown when, and `Err` carries the message.
    pub toast: Option<(Instant, Result<(), String>)>,

    pub stage: stage::State,
    pub editor: overlays::State,
    pub thumbnails: HashMap<u64, TextureHandle>,

    tray: Option<Tray>,
    quit: Arc<AtomicBool>,
    hwnd: isize,
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let render = cc
            .wgpu_render_state
            .clone()
            .ok_or("the wgpu renderer is unavailable")?;
        theme::install(&cc.egui_ctx);
        let ctx = cc.egui_ctx.clone();
        let repaint: Repaint = Arc::new(move || ctx.request_repaint());

        let compositor = Arc::new(Compositor::new(render.device.clone(), render.queue.clone()));
        let scene = Scene {
            transform: Transform::load(),
            ..Default::default()
        };
        let shared_scene = Arc::new(Mutex::new(scene.clone()));
        let engine = Engine::start(compositor.clone(), shared_scene.clone(), repaint.clone());
        let (http, replies) = http::spawn(HOST, PORT, repaint.clone());

        let hwnd = crate::window_handle(cc)?;
        let quit = Arc::new(AtomicBool::new(false));
        let tray = Tray::new(hwnd, quit.clone(), cc.egui_ctx.clone())
            .map_err(|e| eprintln!("tray icon: {e}"))
            .ok();

        let auto = Duration::from_millis(600);
        Ok(Self {
            render,
            compositor,
            engine,
            published: scene.clone(),
            saved_transform: scene.transform,
            scene,
            shared_scene,
            repaint,
            session: None,
            net_status: Arc::default(),
            status: Status::Disconnected,
            http,
            replies,
            phone_name: "Galaxy Note 9".to_owned(),
            battery: None,
            resolution: Resolution::Uhd,
            reconnect_at: None,
            auto_connect_at: Some(Instant::now() + auto),
            active_camera: 0,
            cameras: vec![
                (0, "Back Camera (4K)".to_owned()),
                (1, "Front Camera".to_owned()),
            ],
            torch: false,
            zoom: 1.0,
            ev: 0.0,
            fps: 30,
            vcam_active: false,
            show_grid: false,
            settings: None,
            json_note: None,
            active_timer: None,
            countdown: None,
            flash: None,
            toast: None,
            stage: Default::default(),
            editor: Default::default(),
            thumbnails: HashMap::new(),
            tray,
            quit,
            hwnd,
        })
    }

    pub fn is_connected(&self) -> bool {
        self.session.is_some()
    }

    /// Resolution being applied while switching, if any.
    pub fn switching(&self) -> Option<Resolution> {
        self.reconnect_at.map(|_| self.resolution)
    }

    pub fn connect(&mut self) {
        self.stop_session();
        self.reconnect_at = None;
        let (packets, inbox) = sync_channel(30);
        let need_keyframe = Arc::new(AtomicBool::new(false));
        let decoder = decode::spawn(inbox, need_keyframe.clone(), self.engine.frame_sink(), {
            let (status, repaint) = (self.net_status.clone(), self.repaint.clone());
            move |error| {
                *status.lock().unwrap() = Status::Error(error);
                repaint();
            }
        });
        let (width, height) = self.resolution.size();
        let client = VideoClient::start(
            HOST.to_owned(),
            PORT,
            width,
            height,
            packets,
            need_keyframe,
            {
                let (status, repaint) = (self.net_status.clone(), self.repaint.clone());
                move |s| {
                    *status.lock().unwrap() = s;
                    repaint();
                }
            },
        );
        self.session = Some(Session { client, decoder });
        let _ = self.http.send(Request::Session(true));
    }

    fn stop_session(&mut self) {
        let Some(mut session) = self.session.take() else {
            return;
        };
        // Stopping the client drops the packet sender, which ends the decoder.
        session.client.stop();
        drop(session.client);
        let _ = session.decoder.join();
        self.engine.send(Command::ClearSource);
    }

    pub fn disconnect(&mut self) {
        self.stop_session();
        self.reconnect_at = None;
        *self.net_status.lock().unwrap() = Status::Disconnected;
        self.status = Status::Disconnected;
        let _ = self.http.send(Request::Session(false));
    }

    pub fn set_resolution(&mut self, resolution: Resolution) {
        self.resolution = resolution;
        if self.session.is_some() {
            self.disconnect();
            self.reconnect_at = Some(Instant::now() + RESOLUTION_SETTLE);
        }
    }

    pub fn set_zoom(&mut self, zoom: f32) {
        self.zoom = (zoom * 10.0).round().clamp(10.0, 100.0) / 10.0;
        self.request(Request::Zoom(self.zoom));
    }

    /// Opens, switches or closes the settings panel, widening the window so
    /// the picture keeps its size.
    pub fn set_settings(&mut self, ctx: &egui::Context, tab: Option<Tab>) {
        if self.settings.is_some() != tab.is_some()
            && !ctx.input(|i| i.viewport().maximized.unwrap_or(false))
        {
            let mut size = ctx.content_rect().size();
            size.x += if tab.is_some() {
                settings::WIDTH
            } else {
                -settings::WIDTH
            };
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
        }
        self.settings = tab;
    }

    pub fn request(&self, request: Request) {
        let _ = self.http.send(request);
    }

    pub fn toggle_vcam(&mut self) {
        if self.vcam_active {
            self.vcam_active = false;
            self.engine.send(Command::StopVcam);
        } else {
            self.engine.send(Command::StartVcam(self.fps));
        }
    }

    pub fn set_fps(&mut self, fps: u32) {
        self.fps = fps;
        if self.vcam_active {
            self.engine.send(Command::StopVcam);
            self.engine.send(Command::StartVcam(fps));
        }
    }

    fn capture(&mut self) {
        self.flash = Some(Instant::now());
        self.engine.send(Command::Snapshot);
    }

    /// The shutter: cancel a countdown, start the self timer or shoot now.
    pub fn shutter_clicked(&mut self) {
        if self.countdown.is_some() {
            self.countdown = None;
        } else if let Some(seconds) = self.active_timer {
            self.countdown = Some(Countdown {
                started: Instant::now(),
                seconds,
            });
        } else {
            self.capture();
        }
    }

    fn tick_countdown(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.countdown = None;
        }
        let Some(countdown) = &self.countdown else {
            return;
        };
        ctx.request_repaint_after(Duration::from_millis(30));
        if countdown.remaining() == 0 {
            self.countdown = None;
            sound::play_ding();
            self.capture();
        }
    }

    fn poll_workers(&mut self, ctx: &egui::Context) {
        while let Ok(reply) = self.replies.try_recv() {
            match reply {
                Reply::Name(name) => self.phone_name = name,
                Reply::Cameras(cameras) if !cameras.is_empty() => self.cameras = cameras,
                Reply::Cameras(_) => {}
                Reply::Battery(battery) => self.battery = Some(battery),
            }
        }

        if self.session.is_some() {
            let status = self.net_status.lock().unwrap().clone();
            if status != self.status {
                if status == Status::Connected {
                    let _ = self.http.send(Request::Device);
                }
                self.status = status;
            }
        }

        let (vcam_active, snapshot) = {
            let mut engine = self.engine.status();
            (engine.vcam_active, engine.snapshot.take())
        };
        if vcam_active != self.vcam_active {
            self.vcam_active = vcam_active;
        }
        if let Some(tray) = &mut self.tray {
            tray.set_broadcasting(self.vcam_active);
        }
        if let Some(result) = snapshot {
            self.toast = Some((Instant::now(), result.map(|_| ())));
        }

        let now = Instant::now();
        if let Some(at) = self.auto_connect_at {
            if now >= at {
                self.auto_connect_at = None;
                self.connect();
            } else {
                // Requested each frame: egui drops requests made before the first.
                ctx.request_repaint_after(at - now);
            }
        }
        if let Some(at) = self.reconnect_at {
            if now >= at {
                self.connect();
            } else {
                ctx.request_repaint_after(at - now);
            }
        }
    }

    /// Hands scene edits to the engine and persists committed transforms.
    fn publish(&mut self, ctx: &egui::Context) {
        if self.scene != self.published {
            self.published = self.scene.clone();
            *self.shared_scene.lock().unwrap() = self.scene.clone();
            self.engine.send(Command::SceneChanged);
        }
        // Save once the pointer is released, not on every drag step.
        if self.scene.transform != self.saved_transform && !ctx.input(|i| i.pointer.any_down()) {
            self.saved_transform = self.scene.transform;
            self.saved_transform.save();
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if ctx.input(|i| i.viewport().close_requested()) && !self.quit.load(Ordering::SeqCst) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            crate::tray::hide_window(self.hwnd);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_workers(&ctx);
        self.tick_countdown(&ctx);
        overlays::keyboard(self, &ctx);

        settings::show(self, ui);
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::WINDOW))
            .show(ui, |ui| window::show(self, ui));
        overlays::context_menu(self, &ctx);

        self.publish(&ctx);
    }

    fn on_exit(&mut self) {
        self.disconnect();
        self.engine.shutdown();
        self.saved_transform = self.scene.transform;
        self.saved_transform.save();
    }
}
