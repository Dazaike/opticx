//! DroidCam video client, ported from `droidcam-client-addon.cc`.

use std::{
    io::{self, Read, Write},
    net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use socket2::{Domain, Protocol, Socket, Type};

const HEADER_SIZE: usize = 12;
const NO_PTS: u64 = u64::MAX;
const MAX_PACKET: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Status {
    #[default]
    Disconnected,
    Connecting,
    Connected,
    Error(String),
}

pub struct Packet {
    /// SPS/PPS configuration packet.
    pub config: bool,
    /// Device presentation time in microseconds.
    pub pts: u64,
    pub data: Vec<u8>,
}

#[derive(Debug, PartialEq)]
pub struct Header {
    pub pts: u64,
    pub len: usize,
}

pub fn parse_header(b: &[u8; HEADER_SIZE]) -> Option<Header> {
    let pts = u64::from_be_bytes(b[..8].try_into().unwrap());
    let len = u32::from_be_bytes(b[8..].try_into().unwrap()) as usize;
    (len != 0 && len <= MAX_PACKET).then_some(Header { pts, len })
}

/// The DroidCam handshake, sent without any line terminator.
pub fn request(width: u32, height: u32) -> String {
    format!(
        "GET /v5/video/avc/{width}x{height}/port/0/os/win10.0.22631/obs//client/721/nonce/5912/"
    )
}

pub struct VideoClient {
    stop: Arc<AtomicBool>,
    socket: Arc<Mutex<Option<TcpStream>>>,
    thread: Option<JoinHandle<()>>,
}

impl VideoClient {
    /// `need_keyframe` is set whenever a packet is dropped because the decoder
    /// fell behind.
    pub fn start(
        host: String,
        port: u16,
        width: u32,
        height: u32,
        packets: SyncSender<Packet>,
        need_keyframe: Arc<AtomicBool>,
        status: impl Fn(Status) + Send + 'static,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let socket = Arc::new(Mutex::new(None));
        status(Status::Connecting);
        let thread = thread::Builder::new()
            .name("droidcam-net".into())
            .spawn({
                let (stop, socket) = (stop.clone(), socket.clone());
                move || {
                    let req = request(width, height);
                    let ctx = Ctx {
                        host,
                        port,
                        stop: &stop,
                        socket: &socket,
                    };
                    while !stop.load(Ordering::SeqCst) {
                        let err = ctx.session(&req, &packets, &need_keyframe, &status);
                        if stop.load(Ordering::SeqCst) {
                            break;
                        }
                        status(Status::Error(err.to_string()));
                        for _ in 0..100 {
                            if stop.load(Ordering::SeqCst) {
                                return;
                            }
                            thread::sleep(Duration::from_millis(20));
                        }
                    }
                }
            })
            .expect("spawn network thread");
        Self {
            stop,
            socket,
            thread: Some(thread),
        }
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(s) = self.socket.lock().unwrap().as_ref() {
            let _ = s.shutdown(Shutdown::Both);
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for VideoClient {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Ctx<'a> {
    host: String,
    port: u16,
    stop: &'a AtomicBool,
    socket: &'a Mutex<Option<TcpStream>>,
}

impl Ctx<'_> {
    fn connect(&self) -> io::Result<TcpStream> {
        let addrs: Vec<SocketAddr> = (self.host.as_str(), self.port).to_socket_addrs()?.collect();
        let mut last = io::Error::new(io::ErrorKind::NotFound, "no address for host");
        for addr in addrs {
            let socket = Socket::new(Domain::for_address(addr), Type::STREAM, Some(Protocol::TCP))?;
            socket.set_recv_buffer_size(65536 * 4)?;
            match socket.connect_timeout(&addr.into(), Duration::from_secs(2)) {
                Ok(()) => return Ok(socket.into()),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    /// Runs one connection until it fails or stop is requested.
    fn session(
        &self,
        req: &str,
        packets: &SyncSender<Packet>,
        need_keyframe: &AtomicBool,
        status: &impl Fn(Status),
    ) -> io::Error {
        let run = || -> io::Result<()> {
            let mut stream = self.connect()?;
            stream.set_read_timeout(Some(Duration::from_secs(5)))?;
            *self.socket.lock().unwrap() = Some(stream.try_clone()?);
            if self.stop.load(Ordering::SeqCst) {
                return Ok(());
            }
            stream.write_all(req.as_bytes())?;
            status(Status::Connected);
            loop {
                let mut header = [0; HEADER_SIZE];
                stream.read_exact(&mut header)?;
                let Some(h) = parse_header(&header) else {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid frame length",
                    ));
                };
                let mut data = vec![0; h.len];
                stream.read_exact(&mut data)?;
                let packet = Packet {
                    config: h.pts == NO_PTS,
                    pts: h.pts,
                    data,
                };
                match packets.try_send(packet) {
                    Ok(()) => {}
                    Err(TrySendError::Full(_)) => need_keyframe.store(true, Ordering::SeqCst),
                    Err(TrySendError::Disconnected(_)) => return Ok(()),
                }
            }
        };
        let err = run()
            .err()
            .unwrap_or_else(|| io::ErrorKind::Interrupted.into());
        *self.socket.lock().unwrap() = None;
        err
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(pts: u64, len: u32) -> [u8; HEADER_SIZE] {
        let mut b = [0; HEADER_SIZE];
        b[..8].copy_from_slice(&pts.to_be_bytes());
        b[8..].copy_from_slice(&len.to_be_bytes());
        b
    }

    #[test]
    fn request_has_no_terminator() {
        assert_eq!(
            request(3840, 2160),
            "GET /v5/video/avc/3840x2160/port/0/os/win10.0.22631/obs//client/721/nonce/5912/"
        );
    }

    #[test]
    fn headers() {
        assert_eq!(
            parse_header(&header(NO_PTS, 40)),
            Some(Header {
                pts: NO_PTS,
                len: 40
            })
        );
        assert_eq!(parse_header(&header(1, 0)), None);
        assert_eq!(parse_header(&header(1, MAX_PACKET as u32 + 1)), None);
        assert!(parse_header(&header(1, MAX_PACKET as u32)).is_some());
    }
}
