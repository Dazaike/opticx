//! Headless end-to-end run: phone -> decoder -> engine -> OpticX Cam.
//! `cargo run --release --example smoke [host] [seconds]`

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::sync_channel,
    },
    thread,
    time::Duration,
};

use opticx::{
    decode,
    engine::{Command, Engine},
    gpu::{Compositor, headless_device},
    net::VideoClient,
    scene::Scene,
};

fn main() {
    let mut args = std::env::args().skip(1);
    let host = args.next().unwrap_or_else(|| "192.168.1.184".to_owned());
    let seconds: u32 = args.next().and_then(|s| s.parse().ok()).unwrap_or(30);

    let (device, queue) = headless_device().expect("GPU");
    let compositor = Arc::new(Compositor::new(device, queue));
    let scene = Arc::new(Mutex::new(Scene::default()));
    let engine = Engine::start(compositor, scene, Arc::new(|| {}));

    let decoded = Arc::new(AtomicU64::new(0));
    let size = Arc::new(Mutex::new((0, 0)));
    let (tx, rx) = sync_channel(30);
    let need_keyframe = Arc::new(AtomicBool::new(false));
    let mut sink = engine.frame_sink();
    let decoder = decode::spawn(
        rx,
        need_keyframe.clone(),
        {
            let (decoded, size) = (decoded.clone(), size.clone());
            move |frame| {
                decoded.fetch_add(1, Ordering::Relaxed);
                *size.lock().unwrap() = (frame.width, frame.height);
                sink(frame)
            }
        },
        |e| println!("decoder error: {e}"),
    );
    let mut client = VideoClient::start(host, 4747, 3840, 2160, tx, need_keyframe, |s| {
        println!("status: {s:?}")
    });
    engine.send(Command::StartVcam(30));

    let mut last = 0;
    for second in 1..=seconds {
        thread::sleep(Duration::from_secs(1));
        let now = decoded.load(Ordering::Relaxed);
        let status = engine.status();
        println!(
            "t={second:>2}s decoded {:>3} fps {:?}, vcam active={} frames={} error={:?}",
            now - last,
            *size.lock().unwrap(),
            status.vcam_active,
            status.vcam_frames,
            status.vcam_error,
        );
        drop(status);
        last = now;
        if second == 8 {
            engine.send(Command::Snapshot);
        }
        if let Some(result) = engine.status().snapshot.take() {
            println!("snapshot: {result:?}");
        }
    }

    client.stop();
    drop(client);
    decoder.join().unwrap();
    drop(engine);
}
