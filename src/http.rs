//! Phone control over the DroidCam HTTP API, ported from `droidcam-http.ts`.

use std::{
    sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    thread,
    time::{Duration, Instant},
};

use serde_json::Value;

use crate::engine::Repaint;

const BATTERY_POLL: Duration = Duration::from_secs(2);

pub enum Request {
    /// Whether a video session is active (drives battery polling).
    Session(bool),
    /// Name, battery and camera list, after a connection.
    Device,
    Torch,
    Autofocus,
    Zoom(f32),
    Ev(i32),
    Camera(i64),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Battery {
    pub level: i64,
    pub charging: bool,
}

pub enum Reply {
    Name(String),
    Cameras(Vec<(i64, String)>),
    Battery(Battery),
}

pub fn parse_battery(body: &str) -> Option<Battery> {
    let v: Value = serde_json::from_str(body).ok()?;
    let state = v["state"].as_i64().unwrap_or(0);
    Some(Battery {
        level: v["level"].as_i64().unwrap_or(0),
        charging: state > 700 && state < 800,
    })
}

fn parse_name(body: &str) -> String {
    match serde_json::from_str::<Value>(body) {
        Ok(v) => [&v["name"], &v["phone"]]
            .iter()
            .find_map(|v| v.as_str().filter(|s| !s.is_empty()))
            .unwrap_or(body)
            .to_owned(),
        Err(_) => "Android Device".to_owned(),
    }
}

fn parse_cameras(body: Option<&str>) -> Vec<(i64, String)> {
    let parsed: Option<Value> = body.and_then(|b| serde_json::from_str(b).ok());
    let list = parsed
        .as_ref()
        .and_then(|v| v["cameras"].as_array().or_else(|| v.as_array()));
    match list {
        Some(list) => list
            .iter()
            .filter_map(|c| Some((c["id"].as_i64()?, c["name"].as_str()?.to_owned())))
            .collect(),
        None => vec![
            (0, "Back Camera".to_owned()),
            (1, "Front Camera".to_owned()),
        ],
    }
}

struct Phone {
    agent: ureq::Agent,
    base: String,
}

impl Phone {
    fn get(&self, path: &str) -> Result<String, ureq::Error> {
        self.agent
            .get(format!("{}{path}", self.base))
            .header("User-Agent", "DroidCamDesktop/1.0")
            .header("Accept", "application/json, text/plain, */*")
            .call()?
            .body_mut()
            .read_to_string()
    }

    fn put(&self, path: &str) {
        let result = self
            .agent
            .put(format!("{}{path}", self.base))
            .header("User-Agent", "DroidCamDesktop/1.0")
            .header("Accept", "application/json, text/plain, */*")
            .send_empty();
        if let Err(e) = result {
            eprintln!("PUT {path}: {e}");
        }
    }
}

/// Starts the worker; replies arrive on the returned receiver.
pub fn spawn(host: &str, port: u16, repaint: Repaint) -> (Sender<Request>, Receiver<Reply>) {
    let (requests, inbox) = channel();
    let (outbox, replies) = channel();
    let phone = Phone {
        agent: ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(4)))
            .build()
            .into(),
        base: format!("http://{host}:{port}"),
    };
    thread::Builder::new()
        .name("droidcam-http".into())
        .spawn(move || run(&phone, &inbox, &outbox, &repaint))
        .expect("spawn http thread");
    (requests, replies)
}

fn run(phone: &Phone, inbox: &Receiver<Request>, outbox: &Sender<Reply>, repaint: &Repaint) {
    let mut next_poll: Option<Instant> = None;
    let reply = |r| {
        if outbox.send(r).is_ok() {
            repaint();
        }
    };
    let battery = || {
        // The phone can drop a sample; the next poll retries.
        if let Some(b) = phone
            .get("/v1/phone/battery_info")
            .ok()
            .and_then(|body| parse_battery(&body))
        {
            reply(Reply::Battery(b));
        }
    };
    loop {
        let first = match next_poll {
            Some(at) => inbox.recv_timeout(at.saturating_duration_since(Instant::now())),
            None => inbox.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let pending = match first {
            Ok(first) => std::iter::once(first).chain(inbox.try_iter()).collect(),
            Err(RecvTimeoutError::Timeout) => Vec::new(),
            Err(RecvTimeoutError::Disconnected) => return,
        };
        // Sliders produce bursts; only the latest value matters.
        let (mut zoom, mut ev) = (None, None);
        for request in pending {
            match request {
                Request::Session(true) => next_poll = Some(Instant::now()),
                Request::Session(false) => next_poll = None,
                Request::Device => {
                    reply(Reply::Name(phone.get("/v1/phone/name").map_or_else(
                        |_| "Android Device".to_owned(),
                        |b| parse_name(&b),
                    )));
                    battery();
                    reply(Reply::Cameras(parse_cameras(
                        phone.get("/v1/camera/camera_list").ok().as_deref(),
                    )));
                }
                Request::Torch => phone.put("/v1/camera/torch_toggle"),
                Request::Autofocus => phone.put("/v1/camera/autofocus"),
                Request::Zoom(v) => zoom = Some(v),
                Request::Ev(v) => ev = Some(v),
                Request::Camera(id) => phone.put(&format!("/v1/camera/active/{id}")),
            }
        }
        if let Some(v) = zoom {
            phone.put(&format!(
                "/v3/camera/zoom/{}",
                (f64::from(v) * 10.0).round() / 10.0
            ));
        }
        if let Some(v) = ev {
            phone.put(&format!("/v3/camera/ev/{v}"));
        }
        if next_poll.is_some_and(|at| Instant::now() >= at) {
            battery();
            next_poll = Some(Instant::now() + BATTERY_POLL);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_phone_replies() {
        assert_eq!(
            parse_battery(r#"{"level":100,"state":3}"#),
            Some(Battery {
                level: 100,
                charging: false
            })
        );
        assert!(
            parse_battery(r#"{"level":40,"state":702}"#)
                .unwrap()
                .charging
        );
        assert_eq!(parse_name("SM-N960U1"), "Android Device");
        assert_eq!(parse_name(r#"{"phone":"Pixel"}"#), "Pixel");
        assert_eq!(parse_cameras(Some("0 - Back\n1 - Front")).len(), 2);
        assert_eq!(
            parse_cameras(Some(r#"{"cameras":[{"id":2,"name":"Wide"}]}"#)),
            [(2, "Wide".to_owned())]
        );
    }
}
