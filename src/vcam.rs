//! Writer for the shared-memory queue read by the registered OpticX Cam
//! DirectShow filter. Byte-exact port of `writer-addon.cpp`.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use windows::{
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, INVALID_HANDLE_VALUE},
        System::{
            Memory::{
                CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
                PAGE_READWRITE, UnmapViewOfFile,
            },
            Threading::CreateMutexW,
        },
    },
    core::{HSTRING, Owned},
};

pub const SECTION: &str = "OpticXCamVideo4K";
pub const PRODUCER_MUTEX: &str = "OpticXCamProducer4K";
pub const WIDTH: u32 = 3840;
pub const HEIGHT: u32 = 2160;
pub const FRAME_BYTES: usize = (WIDTH * HEIGHT * 3 / 2) as usize;
const FRAME_HEADER: usize = 32;
const SLOT_OFFSETS: [usize; 3] = [0x60, 0x00BD_D880, 0x017B_B0A0];
pub const TOTAL_SIZE: usize = 0x0239_88C0;
const STATE_STARTING: u32 = 1;
const STATE_READY: u32 = 2;
const STATE_STOPPING: u32 = 3;

pub struct Writer {
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    index: u32,
    _mapping: Owned<HANDLE>,
    _producer: Owned<HANDLE>,
}

// The mapping is process-global memory; Writer has exclusive use of it.
unsafe impl Send for Writer {}

impl Writer {
    pub fn start(fps: u32) -> Result<Self, &'static str> {
        Self::start_named(SECTION, PRODUCER_MUTEX, fps)
    }

    pub fn start_named(section: &str, mutex: &str, fps: u32) -> Result<Self, &'static str> {
        unsafe {
            let producer = CreateMutexW(None, false, &HSTRING::from(mutex));
            let last = GetLastError();
            let producer =
                Owned::new(producer.map_err(|_| "Could not create the OpticX Cam producer lock.")?);
            if last == ERROR_ALREADY_EXISTS {
                return Err("Another OpticX Cam producer is already running.");
            }
            let mapping = Owned::new(
                CreateFileMappingW(
                    INVALID_HANDLE_VALUE,
                    None,
                    PAGE_READWRITE,
                    0,
                    TOTAL_SIZE as u32,
                    &HSTRING::from(section),
                )
                .map_err(|_| "CreateFileMappingW failed.")?,
            );
            let view = MapViewOfFile(*mapping, FILE_MAP_ALL_ACCESS, 0, 0, TOTAL_SIZE);
            if view.Value.is_null() {
                return Err("MapViewOfFile failed.");
            }
            let writer = Self {
                view,
                index: 0,
                _mapping: mapping,
                _producer: producer,
            };
            // A consumer may still hold the section from an earlier producer.
            std::ptr::write_bytes(writer.base(), 0, TOTAL_SIZE);
            writer.set_u32(0x0C, SLOT_OFFSETS[0] as u32);
            writer.set_u32(0x10, SLOT_OFFSETS[1] as u32);
            writer.set_u32(0x14, SLOT_OFFSETS[2] as u32);
            writer.set_u32(0x18, 0);
            writer.set_u32(0x1C, WIDTH);
            writer.set_u32(0x20, HEIGHT);
            writer.set_u64(0x28, if fps == 60 { 166_666 } else { 333_333 });
            writer.set_u32(0x08, STATE_STARTING);
            Ok(writer)
        }
    }

    fn base(&self) -> *mut u8 {
        self.view.Value.cast()
    }

    fn set_u32(&self, offset: usize, value: u32) {
        // SAFETY: every offset used is 4-aligned and inside the mapping.
        unsafe {
            AtomicU32::from_ptr(self.base().add(offset).cast()).store(value, Ordering::Release)
        }
    }

    fn set_u64(&self, offset: usize, value: u64) {
        // SAFETY: every offset used is 8-aligned and inside the mapping.
        unsafe {
            AtomicU64::from_ptr(self.base().add(offset).cast()).store(value, Ordering::Release)
        }
    }

    /// Publishes one 3840x2160 NV12 frame; `timestamp` is in 100 ns units.
    pub fn write_frame(&mut self, nv12: &[u8], timestamp: u64) {
        assert_eq!(
            nv12.len(),
            FRAME_BYTES,
            "OpticX Cam requires 3840x2160 NV12"
        );
        self.index = self.index.wrapping_add(1);
        let slot = SLOT_OFFSETS[(self.index % 3) as usize];
        self.set_u32(0x00, self.index);
        self.set_u64(slot, timestamp);
        // SAFETY: each slot holds FRAME_HEADER + FRAME_BYTES inside the mapping.
        unsafe {
            std::ptr::copy_nonoverlapping(
                nv12.as_ptr(),
                self.base().add(slot + FRAME_HEADER),
                FRAME_BYTES,
            );
        }
        // Release stores keep the pixel copy visible before the new read index.
        self.set_u32(0x04, self.index);
        self.set_u32(0x08, STATE_READY);
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.set_u32(0x08, STATE_STOPPING);
        unsafe {
            let _ = UnmapViewOfFile(self.view);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Memory::{FILE_MAP_READ, OpenFileMappingW};

    #[test]
    fn shared_memory_contract() {
        let id = std::process::id();
        let section = format!("OpticXTestVideo{id}");
        let mutex = format!("OpticXTestProducer{id}");
        let mut writer = Writer::start_named(&section, &mutex, 60).unwrap();
        assert_eq!(
            Writer::start_named(&section, &mutex, 30).err(),
            Some("Another OpticX Cam producer is already running.")
        );

        unsafe {
            let mapping = Owned::new(
                OpenFileMappingW(FILE_MAP_READ.0, false, &HSTRING::from(&section)).unwrap(),
            );
            let view = MapViewOfFile(*mapping, FILE_MAP_READ, 0, 0, TOTAL_SIZE);
            assert!(!view.Value.is_null());
            let base = view.Value.cast::<u8>().cast_const();
            let u32_at = |o: usize| std::ptr::read_volatile(base.add(o).cast::<u32>());
            let u64_at = |o: usize| std::ptr::read_volatile(base.add(o).cast::<u64>());

            assert_eq!(u32_at(0x08), 1);
            assert_eq!(u64_at(0x28), 166_666);
            let mut frame = vec![7u8; FRAME_BYTES];
            frame[FRAME_BYTES - 1] = 9;
            writer.write_frame(&frame, 12345);

            assert_eq!((u32_at(0x00), u32_at(0x04), u32_at(0x08)), (1, 1, 2));
            assert_eq!(
                (u32_at(0x0C), u32_at(0x10), u32_at(0x14)),
                (0x60, 0xBDD880, 0x17BB0A0)
            );
            assert_eq!((u32_at(0x18), u32_at(0x1C), u32_at(0x20)), (0, 3840, 2160));
            assert_eq!(u64_at(0xBDD880), 12345);
            assert_eq!(*base.add(0xBDD880 + 32), 7);
            assert_eq!(*base.add(0xBDD880 + 32 + FRAME_BYTES - 1), 9);

            drop(writer);
            assert_eq!(u32_at(0x08), 3);
            let _ = UnmapViewOfFile(view);
        }
    }
}
