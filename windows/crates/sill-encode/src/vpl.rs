//! Intel oneVPL's hardware HEVC encoder, directly (`vpl/sill_vpl.c`): the same calls as `mf`'s
//! encoder (`ready`, `submit`, `output`, `force_keyframe`), `DEPTH` frames in flight.
//! Media Foundation's Intel MFT takes one frame at a time and asks for the next only as long
//! after its output as the encode took (a 31 ms cycle at 1920×1200 with motion, about 30 fps);
//! oneVPL takes the next as soon as the last is out. NV12 input only, on the capture's D3D11 device. `open` fails on a PC without
//! oneVPL (another GPU, an old driver), and the host falls back to Media Foundation.

use crate::mf::{Output, Settings};
use std::ffi::{c_char, c_int, c_void, CStr};
use std::time::Duration;
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};

/// Frames in flight (`AsyncDepth`). One already streams 60 fps at 1920×1200 with motion on Intel
/// Arc (14.7 ms an encode, capture → sent 16 ms); two kept 60 fps but held every frame a cycle
/// longer (27 ms), so one it is. `SILL_VPL_DEPTH` (1 to 4) overrides it, for measuring.
pub const DEPTH: u32 = 1;

#[repr(C)]
struct Raw {
    _p: [u8; 0],
}

unsafe extern "C" {
    fn sill_vpl_open(
        device: *mut c_void,
        width: u32,
        height: u32,
        fps: u32,
        kbps: u32,
        depth: u32,
        err: *mut c_char,
        errlen: c_int,
    ) -> *mut Raw;
    fn sill_vpl_close(v: *mut Raw);
    fn sill_vpl_impl(v: *mut Raw) -> *const c_char;
    fn sill_vpl_submit(v: *mut Raw, nv12: *mut c_void, pts90k: u64, keyframe: c_int) -> c_int;
    fn sill_vpl_poll(v: *mut Raw, wait_ms: u32, data: *mut *const u8, len: *mut u32, key: *mut c_int) -> c_int;
    fn sill_vpl_in_flight(v: *mut Raw) -> c_int;
}

pub struct Encoder {
    raw: *mut Raw,
    pub settings: Settings,
    pub name: String,
    keyframe: bool,
    fps: u32,
    depth: u32,
}

// One thread drives it (the pipeline's); the runtime's own threads use the device, which the
// shim sets multithread-protected.
unsafe impl Send for Encoder {}

impl Encoder {
    pub fn new(device: &ID3D11Device, s: Settings) -> Result<Encoder, String> {
        if s.bgra_input {
            return Err("oneVPL takes NV12 only here".into());
        }
        let mut err = [0 as c_char; 256];
        let kbps = (s.bitrate / 1000).max(100);
        let depth = std::env::var("SILL_VPL_DEPTH").ok().and_then(|v| v.parse().ok()).unwrap_or(DEPTH).clamp(1, 4);
        let raw = unsafe {
            sill_vpl_open(
                device.as_raw(),
                s.width,
                s.height,
                s.fps.max(1),
                kbps,
                depth,
                err.as_mut_ptr(),
                err.len() as c_int,
            )
        };
        if raw.is_null() {
            let why = unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy().into_owned();
            return Err(if why.is_empty() { "oneVPL did not open".into() } else { why });
        }
        let imp = unsafe { CStr::from_ptr(sill_vpl_impl(raw)) }.to_string_lossy().into_owned();
        Ok(Encoder {
            raw,
            name: format!("Intel oneVPL HEVC ({imp}, {depth} in flight)"),
            keyframe: true,
            fps: s.fps.max(1),
            depth,
            settings: s,
        })
    }

    pub fn force_keyframe(&mut self) {
        self.keyframe = true;
    }

    /// Whether a frame can be submitted now (fewer than `DEPTH` in flight).
    pub fn ready(&mut self, _wait: Duration) -> Result<bool, String> {
        Ok(unsafe { sill_vpl_in_flight(self.raw) } < self.depth as c_int)
    }

    pub fn in_flight(&self) -> usize {
        unsafe { sill_vpl_in_flight(self.raw) }.max(0) as usize
    }

    /// `time` in 100 ns units, as `mf`'s.
    pub fn submit(&mut self, nv12: &ID3D11Texture2D, time: i64, _duration: i64) -> Result<(), String> {
        let pts = (time.max(0) as u64).saturating_mul(9) / 1000;
        let r = unsafe { sill_vpl_submit(self.raw, nv12.as_raw(), pts, c_int::from(self.keyframe)) };
        match r {
            0 => {
                self.keyframe = false;
                Ok(())
            }
            1 => Err("the encoder is busy".into()),
            e => Err(format!("oneVPL submit {e}")),
        }
    }

    /// The oldest frame's access unit, waiting up to `wait` for it.
    pub fn output(&mut self, wait: Duration) -> Result<Option<Output>, String> {
        let (mut data, mut len, mut key) = (std::ptr::null(), 0u32, 0 as c_int);
        let ms = wait.as_millis().min(u128::from(u32::MAX)) as u32;
        let r = unsafe { sill_vpl_poll(self.raw, ms, &mut data, &mut len, &mut key) };
        match r {
            0 => Ok(None),
            1 => {
                let annexb = unsafe { std::slice::from_raw_parts(data, len as usize) }.to_vec();
                Ok(Some(Output { annexb, clean_point: key != 0 }))
            }
            e => Err(format!("oneVPL output {e}")),
        }
    }

    pub fn fps(&self) -> u32 {
        self.fps
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe { sill_vpl_close(self.raw) };
    }
}
