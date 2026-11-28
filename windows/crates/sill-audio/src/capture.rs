//! WASAPI loopback, as 48 kHz float stereo (Windows converts: `AUTOCONVERTPCM`, Windows 10 and
//! later):
//!
//! - `Target::Desktop`: the default output device, what the speakers play.
//! - `Target::App(pid)`: one app's own sound, the process and its children
//!   (`AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK`, `INCLUDE_TARGET_PROCESS_TREE`, Windows 10
//!   2004 and later): a browser's sound comes from a child process, which the tree takes in.
//!
//! Each packet WASAPI hands over becomes a `Chunk` stamped with the wall clock of its first frame
//! (its QPC position, moved onto the wall clock at the moment it is read). While nothing plays,
//! loopback delivers nothing, and the packetizer starts a new segment when sound comes back.

use crate::packetizer::Chunk;
use crate::{CHANNELS, SAMPLE_RATE};
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows::core::{implement, IUnknown, Interface, Ref};
use windows::Win32::Media::Audio::{
    eConsole, eRender, ActivateAudioInterfaceAsync, IActivateAudioInterfaceAsyncOperation,
    IActivateAudioInterfaceCompletionHandler, IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient,
    IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
    AUDIOCLIENT_ACTIVATION_PARAMS, AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
    AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
    VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVEFORMATEX,
};
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, IAgileObject, IAgileObject_Impl, BLOB, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Variant::VT_BLOB;

/// `WAVE_FORMAT_IEEE_FLOAT`.
const IEEE_FLOAT: u16 = 3;

/// Whose sound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Desktop,
    App(u32),
}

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

/// Tells the waiting thread that the asynchronous activation finished.
/// Agile, as `ActivateAudioInterfaceAsync` asks of its handler (it calls it on another thread).
#[implement(IActivateAudioInterfaceCompletionHandler, IAgileObject)]
struct Activated(mpsc::Sender<()>);

impl IAgileObject_Impl for Activated_Impl {}

impl IActivateAudioInterfaceCompletionHandler_Impl for Activated_Impl {
    fn ActivateCompleted(&self, _op: Ref<IActivateAudioInterfaceAsyncOperation>) -> windows::core::Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

/// An audio client on one process tree's sound.
unsafe fn app_client(pid: u32) -> Result<IAudioClient, String> {
    let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    // Never dropped: PROPVARIANT's Drop is PropVariantClear, which would free `params` (this
    // stack's) as if the blob were the COM allocator's.
    let pv = std::mem::ManuallyDrop::new(PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: std::mem::ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_BLOB,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: PROPVARIANT_0_0_0 {
                    blob: BLOB {
                        cbSize: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
                        pBlobData: &mut params as *mut _ as *mut u8,
                    },
                },
            }),
        },
    });
    let (tx, rx) = mpsc::channel();
    let handler: IActivateAudioInterfaceCompletionHandler = Activated(tx).into();
    let op =
        ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, &IAudioClient::IID, Some(&*pv), &handler)
            .map_err(|e| format!("the app's sound could not be opened: {e}"))?;
    rx.recv_timeout(Duration::from_secs(5)).map_err(|_| "the app's sound did not open in time".to_string())?;
    let mut hr = windows::core::HRESULT(0);
    let mut unknown: Option<IUnknown> = None;
    op.GetActivateResult(&mut hr, &mut unknown).map_err(|e| format!("the app's sound: {e}"))?;
    hr.ok().map_err(|e| format!("the app's sound: {e}"))?;
    unknown.ok_or("the app's sound: no client")?.cast::<IAudioClient>().map_err(|e| e.to_string())
}

/// Captures `target` until `keep_going` (asked every 5 ms, sound or not) or `chunk` returns
/// false, or the device goes (another default output, unplugged) or the app quits: `Ok` when asked
/// to stop, `Err` with the reason otherwise (the caller starts again, a new epoch). Runs on the
/// caller's thread.
pub fn run(
    target: Target,
    mut keep_going: impl FnMut() -> bool,
    mut chunk: impl FnMut(Chunk) -> bool,
) -> Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let client: IAudioClient = match target {
            Target::Desktop => {
                let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|e| format!("no device list: {e}"))?;
                let device =
                    devices.GetDefaultAudioEndpoint(eRender, eConsole).map_err(|e| format!("no output device: {e}"))?;
                device.Activate(CLSCTX_ALL, None).map_err(|e| format!("no audio client: {e}"))?
            }
            Target::App(pid) => app_client(pid)?,
        };
        let fmt = wanted();
        let flags =
            AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        // 200 ms of buffer; read every 5 ms.
        client
            .Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &fmt, None)
            .map_err(|e| format!("loopback refused: {e}"))?;
        let capture: IAudioCaptureClient = client.GetService().map_err(|e| format!("no capture client: {e}"))?;
        client.Start().map_err(|e| format!("loopback did not start: {e}"))?;
        let result = 'outer: loop {
            std::thread::sleep(Duration::from_millis(5));
            if !keep_going() {
                break Ok(());
            }
            loop {
                match capture.GetNextPacketSize() {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(e) => break 'outer Err(format!("the sound went: {e}")),
                }
                let mut data = std::ptr::null_mut();
                let (mut frames, mut flags, mut qpc) = (0u32, 0u32, 0u64);
                if let Err(e) = capture.GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut qpc)) {
                    break 'outer Err(format!("the sound went: {e}"));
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
                    break 'outer Ok(());
                }
            }
        };
        let _ = client.Stop();
        result
    }
}
