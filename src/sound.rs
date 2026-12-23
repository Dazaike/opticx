//! The timer chime from `audio.ts`, synthesized once into a WAV.

use std::{f64::consts::TAU, sync::LazyLock};

use windows::{
    Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT},
    core::PCWSTR,
};

const RATE: u32 = 48_000;
const SECONDS: f64 = 0.85;

/// A sine gliding exponentially from `f0` to `f1` over `glide` seconds, with an
/// 8 ms linear attack and exponential decay reaching silence at `end`.
fn tone(out: &mut [f64], (f0, f1, glide): (f64, f64, f64), peak: f64, end: f64) {
    let mut phase = 0.0;
    for (i, sample) in out.iter_mut().enumerate() {
        let t = i as f64 / f64::from(RATE);
        if t >= end {
            break;
        }
        let gain = if t < 0.008 {
            0.0001 + (peak - 0.0001) * t / 0.008
        } else {
            peak * (0.0001 / peak).powf((t - 0.008) / (end - 0.008))
        };
        *sample += gain * f64::sin(phase);
        phase += TAU * f0 * (f1 / f0).powf((t / glide).min(1.0)) / f64::from(RATE);
    }
}

fn ding() -> Vec<u8> {
    let mut samples = vec![0.0; (SECONDS * f64::from(RATE)) as usize];
    tone(&mut samples, (1760.0, 1740.0, 0.9), 0.35, 0.85);
    tone(&mut samples, (2637.0, 2610.0, 0.6), 0.18, 0.55);

    let data = samples.len() as u32 * 2;
    let mut wav = Vec::with_capacity(44 + data as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&RATE.to_le_bytes());
    wav.extend_from_slice(&(RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        wav.extend_from_slice(&((s.clamp(-1.0, 1.0) * f64::from(i16::MAX)) as i16).to_le_bytes());
    }
    wav
}

pub fn play_ding() {
    static WAV: LazyLock<Vec<u8>> = LazyLock::new(ding);
    // SAFETY: with SND_MEMORY the pointer is a WAV image, alive for 'static.
    unsafe {
        let _ = PlaySoundW(
            PCWSTR(WAV.as_ptr().cast()),
            None,
            SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
        );
    }
}
