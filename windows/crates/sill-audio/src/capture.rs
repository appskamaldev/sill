//! WASAPI loopback of the default output device (what the speakers play), as 48 kHz float
//! stereo: Windows converts whatever the mix format is (`AUTOCONVERTPCM`, Windows 10 and later).
//!
//! Each packet WASAPI hands over becomes a `Chunk` stamped with the wall clock of its first frame
//! (its QPC position, moved onto the wall clock at the moment it is read). While nothing plays,
//! loopback delivers nothing, and the packetizer starts a new segment when sound comes back.

use crate::packetizer::Chunk;
use crate::{CHANNELS, SAMPLE_RATE};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator,
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX,
};
/// `WAVE_FORMAT_IEEE_FLOAT`.
const IEEE_FLOAT: u16 = 3;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

fn wall() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// QPC now, in 100 ns units (WASAPI's QPC positions are in these).
fn qpc_100ns() -> u64 {
    let (mut c, mut f) = (0i64, 0i64);
    unsafe {
        let _ = QueryPerformanceCounter(&mut c);
        let _ = QueryPerformanceFrequency(&mut f);
    }
    if f <= 0 {
        return 0;
    }
    ((c as i128 * 10_000_000) / f as i128) as u64
}

/// The format asked for: 48 kHz, 2 channels, 32-bit float.
fn wanted() -> WAVEFORMATEX {
    let block = (CHANNELS * 4) as u16;
    WAVEFORMATEX {
        wFormatTag: IEEE_FLOAT,
        nChannels: CHANNELS as u16,
        nSamplesPerSec: SAMPLE_RATE,
        nAvgBytesPerSec: SAMPLE_RATE * u32::from(block),
        nBlockAlign: block,
        wBitsPerSample: 32,
        cbSize: 0,
    }
}

/// Captures until `keep_going` (asked every 5 ms, sound or not) or `chunk` returns false, or the
/// device goes (another default output, unplugged): `Ok` when asked to stop, `Err` with the reason
/// otherwise (the caller starts again, a new epoch). Runs on the caller's thread.
pub fn run(mut keep_going: impl FnMut() -> bool, mut chunk: impl FnMut(Chunk) -> bool) -> Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let devices: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| format!("no device list: {e}"))?;
        let device =
            devices.GetDefaultAudioEndpoint(eRender, eConsole).map_err(|e| format!("no output device: {e}"))?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None).map_err(|e| format!("no audio client: {e}"))?;
        let fmt = wanted();
        client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                2_000_000, // 200 ms of buffer; read every 5 ms
                0,
                &fmt,
                None,
            )
            .map_err(|e| format!("loopback refused: {e}"))?;
        let capture: IAudioCaptureClient = client.GetService().map_err(|e| format!("no capture client: {e}"))?;
        client.Start().map_err(|e| format!("loopback did not start: {e}"))?;
        let result = loop {
            std::thread::sleep(Duration::from_millis(5));
            if !keep_going() {
                break Ok(());
            }
            let mut stop = false;
            loop {
                match capture.GetNextPacketSize() {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(e) => {
                        let _ = client.Stop();
                        return Err(format!("the output device went: {e}"));
                    }
                }
                let mut data = std::ptr::null_mut();
                let (mut frames, mut flags, mut qpc) = (0u32, 0u32, 0u64);
                if let Err(e) = capture.GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut qpc)) {
                    let _ = client.Stop();
                    return Err(format!("the output device went: {e}"));
                }
                let n = frames as usize * CHANNELS;
                let samples = if flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || data.is_null() {
                    vec![0f32; n]
                } else {
                    std::slice::from_raw_parts(data as *const f32, n).to_vec()
                };
                let _ = capture.ReleaseBuffer(frames);
                let age = qpc_100ns().saturating_sub(qpc) as f64 / 1e7;
                let time = wall() - if qpc > 0 && age < 5.0 { age } else { 0.0 };
                if !chunk(Chunk { samples, channels: CHANNELS, sample_rate: SAMPLE_RATE, time }) {
                    stop = true;
                    break;
                }
            }
            if stop {
                break Ok(());
            }
        };
        let _ = client.Stop();
        result
    }
}
