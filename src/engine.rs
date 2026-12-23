//! The thread that prepares camera frames, feeds the virtual camera and takes
//! screenshots. It has no UI types, so it also runs headless.

use std::{
    borrow::Cow,
    collections::VecDeque,
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicU8, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use eframe::egui_wgpu::wgpu;
use windows::Win32::{
    Media::{timeBeginPeriod, timeEndPeriod},
    System::{
        SystemInformation::GetSystemTime,
        Threading::{
            GetCurrentProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, PROCESS_POWER_THROTTLING_STATE,
            ProcessPowerThrottling, SetProcessInformation,
        },
    },
};

use crate::{
    decode::Nv12Frame,
    gpu::{Canvas, Compositor, OUTPUT, PackTargets, Source, SourcePrep},
    scene::{Filters, Scene},
    vcam,
};

pub enum Command {
    StartVcam(u32),
    StopVcam,
    SceneChanged,
    /// Forget the camera image (disconnect). Send only after the decoder stopped.
    ClearSource,
    Snapshot,
    Shutdown,
}

#[derive(Default)]
pub struct Status {
    pub source: Option<Source>,
    pub vcam_active: bool,
    pub vcam_frames: u64,
    pub vcam_error: Option<String>,
    /// Outcome of the last [`Command::Snapshot`]; taken by the UI.
    pub snapshot: Option<Result<PathBuf, String>>,
}

#[derive(Default)]
struct Inbox {
    state: Mutex<InboxState>,
    wake: Condvar,
}

#[derive(Default)]
struct InboxState {
    /// Latest decoded frame; older unprocessed ones are replaced.
    frame: Option<Nv12Frame>,
    spare: Option<Nv12Frame>,
    commands: VecDeque<Command>,
}

pub type Repaint = Arc<dyn Fn() + Send + Sync>;

pub struct Engine {
    inbox: Arc<Inbox>,
    status: Arc<Mutex<Status>>,
    thread: Option<JoinHandle<()>>,
}

impl Engine {
    pub fn start(compositor: Arc<Compositor>, scene: Arc<Mutex<Scene>>, repaint: Repaint) -> Self {
        let inbox = Arc::new(Inbox::default());
        let status = Arc::new(Mutex::new(Status::default()));
        let worker = Worker {
            c: compositor,
            scene,
            inbox: inbox.clone(),
            status: status.clone(),
            repaint,
            prep: SourcePrep::default(),
            source: None,
            rendered_with: Filters::default(),
            canvas: None,
            vcam: None,
        };
        let thread = thread::Builder::new()
            .name("engine".into())
            .spawn(move || worker.run())
            .expect("spawn engine thread");
        Self {
            inbox,
            status,
            thread: Some(thread),
        }
    }

    pub fn send(&self, command: Command) {
        self.inbox.state.lock().unwrap().commands.push_back(command);
        self.inbox.wake.notify_one();
    }

    /// The decoder's output: stores the frame and returns a buffer to reuse.
    pub fn frame_sink(&self) -> impl FnMut(Nv12Frame) -> Option<Nv12Frame> + Send + 'static {
        let inbox = self.inbox.clone();
        move |frame| {
            let mut state = inbox.state.lock().unwrap();
            let replaced = state.frame.replace(frame);
            let reuse = replaced.or_else(|| state.spare.take());
            drop(state);
            inbox.wake.notify_one();
            reuse
        }
    }

    pub fn status(&self) -> MutexGuard<'_, Status> {
        self.status.lock().unwrap()
    }

    /// Stops the thread, marking the virtual camera as stopping.
    pub fn shutdown(&mut self) {
        if let Some(t) = self.thread.take() {
            self.send(Command::Shutdown);
            let _ = t.join();
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

const IDLE: u8 = 0;
const PENDING: u8 = 1;
const MAPPED: u8 = 2;
const FAILED: u8 = 3;

struct Slot {
    buffer: wgpu::Buffer,
    state: Arc<AtomicU8>,
    serial: u64,
    timestamp: u64,
}

struct Vcam {
    writer: vcam::Writer,
    interval: Duration,
    next: Instant,
    epoch: Instant,
    targets: PackTargets,
    slots: [Slot; 3],
    serial: u64,
    frames: u64,
}

impl Vcam {
    fn start(c: &Compositor, fps: u32) -> Result<Self, &'static str> {
        let writer = vcam::Writer::start(fps)?;
        let targets = PackTargets::new(&c.device, vcam::WIDTH, vcam::HEIGHT);
        let slots = [0, 1, 2].map(|_| Slot {
            buffer: targets.readback_buffer(&c.device),
            state: Arc::new(AtomicU8::new(IDLE)),
            serial: 0,
            timestamp: 0,
        });
        set_timer_precision(true);
        Ok(Self {
            writer,
            interval: Duration::from_secs(1) / fps,
            next: Instant::now(),
            epoch: Instant::now(),
            targets,
            slots,
            serial: 0,
            frames: 0,
        })
    }

    fn pending(&self) -> bool {
        self.slots
            .iter()
            .any(|s| s.state.load(Ordering::Acquire) != IDLE)
    }

    /// Writes the newest finished readback to shared memory and frees every
    /// finished slot. Returns true when a frame was written.
    fn deliver(&mut self) -> bool {
        let newest = self
            .slots
            .iter()
            .filter(|s| s.state.load(Ordering::Acquire) == MAPPED)
            .map(|s| s.serial)
            .max();
        let mut written = false;
        for slot in &mut self.slots {
            match slot.state.load(Ordering::Acquire) {
                MAPPED => {
                    if Some(slot.serial) == newest
                        && let Ok(data) = slot.buffer.get_mapped_range(..)
                    {
                        self.writer.write_frame(&data, slot.timestamp);
                        self.frames += 1;
                        written = true;
                    }
                    slot.buffer.unmap();
                    slot.state.store(IDLE, Ordering::Release);
                }
                FAILED => slot.state.store(IDLE, Ordering::Release),
                _ => {}
            }
        }
        written
    }
}

impl Drop for Vcam {
    fn drop(&mut self) {
        set_timer_precision(false);
    }
}

/// 1 ms sleeps while broadcasting, including when the window is hidden
/// (Windows 11 otherwise coarsens timers for invisible processes).
fn set_timer_precision(on: bool) {
    unsafe {
        let state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: if on {
                PROCESS_POWER_THROTTLING_EXECUTION_SPEED
                    | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION
            } else {
                0
            },
            StateMask: 0,
        };
        let _ = SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            (&raw const state).cast(),
            size_of_val(&state) as u32,
        );
        if on {
            timeBeginPeriod(1);
        } else {
            timeEndPeriod(1);
        }
    }
}

struct Worker {
    c: Arc<Compositor>,
    scene: Arc<Mutex<Scene>>,
    inbox: Arc<Inbox>,
    status: Arc<Mutex<Status>>,
    repaint: Repaint,
    prep: SourcePrep,
    source: Option<Source>,
    rendered_with: Filters,
    /// 4K output canvas, allocated on first broadcast or screenshot.
    canvas: Option<Canvas>,
    vcam: Option<Vcam>,
}

impl Worker {
    fn run(mut self) {
        loop {
            let (frame, commands) = self.wait();
            if let Some(frame) = frame {
                self.prep.upload(&self.c, &frame);
                self.inbox.state.lock().unwrap().spare = Some(frame);
                self.render_source();
            }
            for command in commands {
                match command {
                    Command::StartVcam(fps) => self.start_vcam(fps),
                    Command::StopVcam => {
                        self.vcam = None;
                        let mut status = self.status.lock().unwrap();
                        status.vcam_active = false;
                        status.vcam_error = None;
                        drop(status);
                        (self.repaint)();
                    }
                    Command::SceneChanged => {
                        let filters = self.scene.lock().unwrap().filters;
                        if filters != self.rendered_with {
                            self.render_source();
                        }
                    }
                    Command::ClearSource => {
                        self.prep = SourcePrep::default();
                        self.source = None;
                        self.status.lock().unwrap().source = None;
                        (self.repaint)();
                    }
                    Command::Snapshot => self.snapshot(),
                    Command::Shutdown => return,
                }
            }
            self.pump_vcam();
        }
    }

    /// Sleeps until a frame, a command, the next broadcast tick or a readback
    /// that may have finished.
    fn wait(&self) -> (Option<Nv12Frame>, VecDeque<Command>) {
        let timeout = self.vcam.as_ref().map(|v| {
            let until_tick = v.next.saturating_duration_since(Instant::now());
            if v.pending() {
                until_tick.min(Duration::from_millis(2))
            } else {
                until_tick
            }
        });
        let mut state = self.inbox.state.lock().unwrap();
        let idle = |s: &mut InboxState| s.frame.is_none() && s.commands.is_empty();
        state = match timeout {
            Some(t) => {
                self.inbox
                    .wake
                    .wait_timeout_while(state, t, idle)
                    .unwrap()
                    .0
            }
            None => self.inbox.wake.wait_while(state, idle).unwrap(),
        };
        (state.frame.take(), std::mem::take(&mut state.commands))
    }

    fn render_source(&mut self) {
        let filters = self.scene.lock().unwrap().filters;
        self.rendered_with = filters;
        self.source = self.prep.render(&self.c, &filters);
        self.status.lock().unwrap().source = self.source.clone();
        (self.repaint)();
    }

    fn start_vcam(&mut self, fps: u32) {
        if self.vcam.is_some() {
            return;
        }
        let started = Vcam::start(&self.c, fps);
        let mut status = self.status.lock().unwrap();
        match started {
            Ok(vcam) => {
                self.vcam = Some(vcam);
                status.vcam_active = true;
                status.vcam_frames = 0;
                status.vcam_error = None;
            }
            Err(e) => {
                status.vcam_active = false;
                status.vcam_error = Some(e.to_owned());
            }
        }
        drop(status);
        (self.repaint)();
    }

    fn pump_vcam(&mut self) {
        let Some(v) = self.vcam.as_mut() else { return };
        let _ = self.c.device.poll(wgpu::PollType::Poll);
        if v.deliver() && v.frames % 30 == 0 {
            self.status.lock().unwrap().vcam_frames = v.frames;
            (self.repaint)();
        }

        let now = Instant::now();
        if now < v.next {
            return;
        }
        v.next += v.interval;
        if v.next < now {
            v.next = now + v.interval;
        }
        let scene = self.scene.lock().unwrap().clone();
        if self.source.is_none() && !scene.overlays.iter().any(|o| o.visible) {
            return;
        }
        let Some(slot) = v
            .slots
            .iter_mut()
            .find(|s| s.state.load(Ordering::Acquire) == IDLE)
        else {
            return;
        };
        let canvas = self
            .canvas
            .get_or_insert_with(|| Canvas::new(&self.c.device, OUTPUT.0, OUTPUT.1));
        let mut encoder = self.c.device.create_command_encoder(&Default::default());
        let out = self
            .c
            .compose(&mut encoder, canvas, self.source.as_ref(), &scene, 1.0, 0.0);
        self.c
            .pack_nv12(&mut encoder, canvas.view(out), &v.targets, &slot.buffer);
        self.c.queue.submit([encoder.finish()]);

        v.serial += 1;
        slot.serial = v.serial;
        slot.timestamp = (v.epoch.elapsed().as_nanos() / 100) as u64;
        slot.state.store(PENDING, Ordering::Release);
        let state = slot.state.clone();
        slot.buffer
            .map_async(wgpu::MapMode::Read, .., move |result| {
                state.store(
                    if result.is_ok() { MAPPED } else { FAILED },
                    Ordering::Release,
                );
            });
    }

    fn snapshot(&mut self) {
        let scene = self.scene.lock().unwrap().clone();
        if self.source.is_none() && !scene.overlays.iter().any(|o| o.visible) {
            return;
        }
        let canvas = self
            .canvas
            .get_or_insert_with(|| Canvas::new(&self.c.device, OUTPUT.0, OUTPUT.1));
        let mut encoder = self.c.device.create_command_encoder(&Default::default());
        let out = self
            .c
            .compose(&mut encoder, canvas, self.source.as_ref(), &scene, 1.0, 0.0);
        let pixels = self.c.read_rgba(encoder, canvas.texture(out));
        let (status, repaint) = (self.status.clone(), self.repaint.clone());
        // PNG encoding takes long enough to stall the broadcast.
        thread::spawn(move || {
            let result = pixels.and_then(save_snapshot);
            status.lock().unwrap().snapshot = Some(result);
            repaint();
        });
    }
}

/// Saves a 4K RGBA frame to Downloads and puts it on the clipboard.
fn save_snapshot(rgba: Vec<u8>) -> Result<PathBuf, String> {
    let t = unsafe { GetSystemTime() };
    let name = format!(
        "opticx_{:04}-{:02}-{:02}T{:02}-{:02}-{:02}-{:03}Z.png",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    );
    let path = dirs::download_dir()
        .ok_or("No Downloads folder")?
        .join(name);
    image::save_buffer(
        &path,
        &rgba,
        OUTPUT.0,
        OUTPUT.1,
        image::ExtendedColorType::Rgba8,
    )
    .map_err(|e| format!("Saving screenshot failed: {e}"))?;
    arboard::Clipboard::new()
        .and_then(|mut clipboard| {
            clipboard.set_image(arboard::ImageData {
                width: OUTPUT.0 as usize,
                height: OUTPUT.1 as usize,
                bytes: Cow::Owned(rgba),
            })
        })
        .map_err(|e| format!("Copying screenshot failed: {e}"))?;
    Ok(path)
}
