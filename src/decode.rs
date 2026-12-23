//! H.264 (Annex B) to NV12 on the Media Foundation hardware decoder.

use std::{
    mem::ManuallyDrop,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::Receiver,
    },
    thread::{self, JoinHandle},
};

use windows::{
    Win32::{
        Foundation::HMODULE,
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_HARDWARE, Direct3D11::*, Dxgi::Common::DXGI_SAMPLE_DESC,
        },
        Media::MediaFoundation::*,
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
    },
    core::{Interface, Result},
};

use crate::net::Packet;

/// Tightly packed NV12: `width * height` luma then `width * height / 2`
/// interleaved chroma.
#[derive(Default)]
pub struct Nv12Frame {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
    pub bt709: bool,
    pub full_range: bool,
}

/// Annex B NAL units as `(type, bytes including the start code)`.
pub fn nal_units(data: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
    // Returns (start of start code, index of the NAL header byte).
    fn find(data: &[u8], from: usize) -> Option<(usize, usize)> {
        let i = from + data.get(from..)?.windows(3).position(|w| w == [0, 0, 1])?;
        let start = if i > from && data[i - 1] == 0 {
            i - 1
        } else {
            i
        };
        Some((start, i + 3))
    }
    let mut next = find(data, 0);
    std::iter::from_fn(move || {
        let (start, header) = next?;
        next = find(data, header);
        let end = next.map_or(data.len(), |n| n.0);
        Some((data.get(header).map_or(0, |b| b & 0x1f), &data[start..end]))
    })
}

pub fn is_idr(data: &[u8]) -> bool {
    nal_units(data).any(|(t, _)| t == 5)
}

/// SPS followed by PPS from a config packet; empty if it has neither.
pub fn sps_pps(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for want in [7, 8] {
        for (_, unit) in nal_units(data).filter(|(t, _)| *t == want) {
            out.extend_from_slice(unit);
        }
    }
    out
}

/// Decodes until `packets` disconnects. `publish` takes each frame and hands
/// back a previous one for buffer reuse.
pub fn spawn(
    packets: Receiver<Packet>,
    need_keyframe: Arc<AtomicBool>,
    mut publish: impl FnMut(Nv12Frame) -> Option<Nv12Frame> + Send + 'static,
    on_error: impl Fn(String) + Send + 'static,
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("h264-decode".into())
        .spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
                on_error(format!("H.264 decoder unavailable: {e}"));
            } else {
                run(&packets, &need_keyframe, &mut publish, &on_error);
                let _ = MFShutdown();
            }
            CoUninitialize();
        })
        .expect("spawn decoder thread")
}

fn run(
    packets: &Receiver<Packet>,
    need_keyframe: &AtomicBool,
    publish: &mut dyn FnMut(Nv12Frame) -> Option<Nv12Frame>,
    on_error: &dyn Fn(String),
) {
    let mut decoder: Option<Decoder> = None;
    let mut config = Vec::new();
    let mut waiting_idr = true;
    let mut spare = Nv12Frame::default();
    let mut annex_b = Vec::new();

    for packet in packets.iter() {
        if need_keyframe.swap(false, Ordering::SeqCst) {
            waiting_idr = true;
            if let Some(d) = &decoder {
                d.flush();
            }
        }
        if packet.config {
            let next = sps_pps(&packet.data);
            if !next.is_empty() && next != config {
                config = next;
                decoder = None;
                waiting_idr = true;
            }
            continue;
        }
        let idr = is_idr(&packet.data);
        if waiting_idr && !idr {
            continue;
        }
        if decoder.is_none() {
            match Decoder::new() {
                Ok(d) => decoder = Some(d),
                Err(e) => {
                    on_error(format!("H.264 decoder unavailable: {e}"));
                    continue;
                }
            }
        }
        let Some(d) = decoder.as_mut() else { continue };
        annex_b.clear();
        if idr {
            annex_b.extend_from_slice(&config);
        }
        annex_b.extend_from_slice(&packet.data);
        waiting_idr = false;

        let time = (packet.pts as i64).wrapping_mul(10);
        let result = d.decode(&annex_b, time, &mut spare, &mut |spare| {
            let full = std::mem::take(spare);
            if let Some(old) = publish(full) {
                *spare = old;
            }
        });
        if let Err(e) = result {
            eprintln!("decode: {e}");
            decoder = None;
            waiting_idr = true;
        }
    }
}

struct Decoder {
    transform: IMFTransform,
    context: ID3D11DeviceContext,
    device: ID3D11Device,
    staging: Option<(ID3D11Texture2D, u32, u32)>,
    // Visible rectangle and colour description of the current output type.
    crop: (u32, u32, u32, u32),
    bt709: Option<bool>,
    full_range: bool,
    _manager: IMFDXGIDeviceManager,
}

impl Decoder {
    fn new() -> Result<Self> {
        unsafe {
            let mut device = None;
            let mut context = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let device: ID3D11Device = device.expect("device on success");
            let context: ID3D11DeviceContext = context.expect("context on success");
            let _ = context
                .cast::<ID3D11Multithread>()?
                .SetMultithreadProtected(true);

            let mut token = 0;
            let mut manager = None;
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager: IMFDXGIDeviceManager = manager.expect("manager on success");
            manager.ResetDevice(&device, token)?;

            let transform: IMFTransform =
                CoCreateInstance(&CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER)?;
            transform
                .GetAttributes()?
                .SetUINT32(&CODECAPI_AVLowLatencyMode, 1)?;
            transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;

            let input = MFCreateMediaType()?;
            input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            transform.SetInputType(0, &input, 0)?;

            let mut decoder = Self {
                transform,
                context,
                device,
                staging: None,
                crop: (0, 0, 0, 0),
                bt709: None,
                full_range: false,
                _manager: manager,
            };
            decoder.select_output()?;
            decoder
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            decoder
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(decoder)
        }
    }

    fn flush(&self) {
        unsafe {
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
        }
    }

    fn select_output(&mut self) -> Result<()> {
        unsafe {
            for index in 0.. {
                let ty = self.transform.GetOutputAvailableType(0, index)?;
                if ty.GetGUID(&MF_MT_SUBTYPE)? != MFVideoFormat_NV12 {
                    continue;
                }
                self.transform.SetOutputType(0, &ty, 0)?;
                let size = ty.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0);
                self.crop = (0, 0, (size >> 32) as u32, size as u32);
                // MFVideoArea: two MFOffset {u16 fraction, i16 value} then SIZE.
                let mut area = [0u8; 16];
                if ty
                    .GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut area, None)
                    .is_ok()
                {
                    let word = |i: usize| u32::from_le_bytes(area[i..i + 4].try_into().unwrap());
                    self.crop = (word(0) >> 16, word(4) >> 16, word(8), word(12));
                }
                self.bt709 = ty
                    .GetUINT32(&MF_MT_YUV_MATRIX)
                    .ok()
                    .map(|m| m == MFVideoTransferMatrix_BT709.0 as u32);
                self.full_range = ty
                    .GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE)
                    .is_ok_and(|r| r == MFNominalRange_0_255.0 as u32);
                return Ok(());
            }
            unreachable!("GetOutputAvailableType ends with an error")
        }
    }

    fn decode(
        &mut self,
        data: &[u8],
        time: i64,
        frame: &mut Nv12Frame,
        emit: &mut dyn FnMut(&mut Nv12Frame),
    ) -> Result<()> {
        unsafe {
            let buffer = MFCreateMemoryBuffer(data.len() as u32)?;
            let mut ptr = std::ptr::null_mut();
            buffer.Lock(&mut ptr, None, None)?;
            std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(data.len() as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(time)?;

            if let Err(e) = self.transform.ProcessInput(0, &sample, 0) {
                if e.code() != MF_E_NOTACCEPTING {
                    return Err(e);
                }
                self.drain(frame, emit)?;
                self.transform.ProcessInput(0, &sample, 0)?;
            }
            self.drain(frame, emit)
        }
    }

    fn drain(&mut self, frame: &mut Nv12Frame, emit: &mut dyn FnMut(&mut Nv12Frame)) -> Result<()> {
        loop {
            let mut output = [MFT_OUTPUT_DATA_BUFFER::default()];
            let mut status = 0;
            let result = unsafe { self.transform.ProcessOutput(0, &mut output, &mut status) };
            // The MFT allocates output samples in D3D mode; release ours.
            let sample = ManuallyDrop::into_inner(std::mem::take(&mut output[0].pSample));
            drop(ManuallyDrop::into_inner(std::mem::take(
                &mut output[0].pEvents,
            )));
            match result {
                Ok(()) => {
                    if let Some(sample) = sample {
                        self.read_back(&sample, frame)?;
                        emit(frame);
                    }
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => self.select_output()?,
                Err(e) => return Err(e),
            }
        }
    }

    fn read_back(&mut self, sample: &IMFSample, frame: &mut Nv12Frame) -> Result<()> {
        unsafe {
            let dxgi: IMFDXGIBuffer = sample.GetBufferByIndex(0)?.cast()?;
            let mut raw = std::ptr::null_mut();
            dxgi.GetResource(&ID3D11Texture2D::IID, &mut raw)?;
            let texture = ID3D11Texture2D::from_raw(raw);
            let slice = dxgi.GetSubresourceIndex()?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);

            if !matches!(&self.staging, Some((_, w, h)) if (*w, *h) == (desc.Width, desc.Height)) {
                let staging_desc = D3D11_TEXTURE2D_DESC {
                    Width: desc.Width,
                    Height: desc.Height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: desc.Format,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_STAGING,
                    BindFlags: 0,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    MiscFlags: 0,
                };
                let mut staging = None;
                self.device
                    .CreateTexture2D(&staging_desc, None, Some(&mut staging))?;
                self.staging = Some((
                    staging.expect("texture on success"),
                    desc.Width,
                    desc.Height,
                ));
            }
            let Some((staging, _, _)) = &self.staging else {
                unreachable!()
            };
            self.context
                .CopySubresourceRegion(staging, 0, 0, 0, 0, &texture, slice, None);

            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;

            let (x, y) = (self.crop.0 & !1, self.crop.1 & !1);
            let w = (self.crop.2.min(desc.Width - x) & !1) as usize;
            let h = (self.crop.3.min(desc.Height - y) & !1) as usize;
            let pitch = map.RowPitch as usize;
            let base = map.pData as *const u8;
            let chroma = base.add(pitch * desc.Height as usize);

            frame.width = w as u32;
            frame.height = h as u32;
            frame.bt709 = self.bt709.unwrap_or(h >= 720);
            frame.full_range = self.full_range;
            frame.data.resize(w * h * 3 / 2, 0);
            let (luma_out, chroma_out) = frame.data.split_at_mut(w * h);
            for (row, out) in luma_out.chunks_exact_mut(w).enumerate() {
                let src = base.add((y as usize + row) * pitch + x as usize);
                std::ptr::copy_nonoverlapping(src, out.as_mut_ptr(), w);
            }
            for (row, out) in chroma_out.chunks_exact_mut(w).enumerate() {
                let src = chroma.add((y as usize / 2 + row) * pitch + x as usize);
                std::ptr::copy_nonoverlapping(src, out.as_mut_ptr(), w);
            }
            self.context.Unmap(staging, 0);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // SPS (4-byte start code), PPS (3-byte), then an IDR slice.
    const STREAM: &[u8] = &[
        0, 0, 0, 1, 0x67, 0xaa, 0, 0, 1, 0x68, 0xbb, 0, 0, 0, 1, 0x65, 0xcc,
    ];

    #[test]
    fn splits_parameter_sets() {
        let types: Vec<u8> = nal_units(STREAM).map(|(t, _)| t).collect();
        assert_eq!(types, [7, 8, 5]);
        assert_eq!(sps_pps(STREAM), &STREAM[..11]);
        assert!(sps_pps(&[0, 0, 1, 0x41, 1]).is_empty());
    }

    #[test]
    fn detects_idr_with_both_start_codes() {
        assert!(is_idr(&[0, 0, 1, 0x65, 1]));
        assert!(is_idr(&[0, 0, 0, 1, 0x65, 1]));
        assert!(!is_idr(&[0, 0, 0, 1, 0x41, 1]));
        assert!(!is_idr(&[0, 0, 1]));
    }
}
