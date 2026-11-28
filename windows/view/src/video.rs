//! The host's picture in the viewer's window (Windows): Media Foundation's HEVC decoder on a
//! D3D11 device (DXVA, so the GPU decodes), its NV12 output through the GPU's video processor
//! (NV12 → BGRA, scaled to fit, letterboxed) straight into the window's flip-model swap chain.
//!
//! Latency over smoothness, as the iOS client: the decoder in low-latency mode, every decoded
//! picture shown at once (no queue), and a frame that does not decode dropped with a keyframe
//! asked for (the caller sends kind 44).

use std::time::Instant;
use windows::core::Interface;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_MULTITHREADED};

type R<T> = Result<T, String>;

fn e<T: std::fmt::Display>(what: &'static str) -> impl Fn(T) -> String {
    move |x| format!("{what}: {x}")
}

pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
}

impl Gpu {
    pub fn new() -> R<Gpu> {
        let mut device = None;
        let mut context = None;
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                Default::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .map_err(e("no D3D11 device"))?;
        }
        let device = device.ok_or("no D3D11 device")?;
        let context = context.ok_or("no D3D11 context")?;
        // The decoder works on its own threads.
        if let Ok(mt) = device.cast::<ID3D11Multithread>() {
            unsafe {
                let _ = mt.SetMultithreadProtected(true);
            }
        }
        Ok(Gpu { device, context })
    }
}

/// A decoded picture: a slice of the decoder's texture, valid while `_sample` lives.
pub struct Picture {
    pub texture: ID3D11Texture2D,
    pub slice: u32,
    pub width: u32,
    pub height: u32,
    _sample: IMFSample,
}

pub struct Decoder {
    mft: IMFTransform,
    _manager: IMFDXGIDeviceManager,
    provides_samples: bool,
    /// The picture's visible size (the decoder's textures are padded to its block size: a
    /// 3600×2338 picture decodes into 3600×2352).
    visible: Option<(u32, u32)>,
    pub name: String,
    at: i64,
}

fn decoders() -> R<Vec<IMFActivate>> {
    let input = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_HEVC };
    let mut list: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0u32;
    unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_DECODER,
            MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&input),
            None,
            &mut list,
            &mut count,
        )
        .map_err(e("no HEVC decoder list"))?;
        let mut out = Vec::new();
        for i in 0..count as usize {
            if let Some(a) = (*list.add(i)).take() {
                out.push(a);
            }
        }
        if !list.is_null() {
            CoTaskMemFree(Some(list as *const _));
        }
        Ok(out)
    }
}

fn name_of(a: &IMFActivate) -> String {
    unsafe {
        let mut p = windows::core::PWSTR::null();
        let mut len = 0u32;
        if a.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut p, &mut len).is_ok() && !p.is_null() {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const _));
            return s;
        }
    }
    "an HEVC decoder".into()
}

impl Decoder {
    pub fn new(gpu: &Gpu) -> R<Decoder> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET).map_err(e("Media Foundation"))?;
            let list = decoders()?;
            let a = list
                .first()
                .ok_or("this PC has no HEVC decoder (install \"HEVC Video Extensions\" from the Microsoft Store)")?;
            let name = name_of(a);
            let mft: IMFTransform = a.ActivateObject().map_err(e("the HEVC decoder did not start"))?;
            let attrs = mft.GetAttributes().map_err(e("decoder attributes"))?;
            if attrs.GetUINT32(&MF_SA_D3D11_AWARE).unwrap_or(0) == 0 {
                return Err(format!("{name} cannot decode on the GPU"));
            }
            let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);
            let mut token = 0u32;
            let mut manager = None;
            MFCreateDXGIDeviceManager(&mut token, &mut manager).map_err(e("DXGI device manager"))?;
            let manager = manager.ok_or("no DXGI device manager")?;
            manager.ResetDevice(&gpu.device, token).map_err(e("DXGI device manager"))?;
            mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)
                .map_err(e("the decoder refused the GPU"))?;
            let input = MFCreateMediaType().map_err(e("media type"))?;
            input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(e("media type"))?;
            input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_HEVC).map_err(e("media type"))?;
            let _ = input.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32);
            // A provisional size: the decoder offers no output type without one, and announces the
            // stream's own with MF_E_TRANSFORM_STREAM_CHANGE.
            let _ = input.SetUINT64(&MF_MT_FRAME_SIZE, (1920u64 << 32) | 1080);
            let _ = input.SetUINT64(&MF_MT_FRAME_RATE, (60u64 << 32) | 1);
            mft.SetInputType(0, &input, 0).map_err(e("the decoder refused HEVC"))?;
            let mut d = Decoder { mft, _manager: manager, provides_samples: false, visible: None, name, at: 0 };
            if let Err(x) = d.set_output() {
                tracing::debug!("Decoder output before the stream: {x}");
            }
            d.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0).map_err(e("decoder start"))?;
            d.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0).map_err(e("decoder start"))?;
            Ok(d)
        }
    }

    /// NV12 out (after a stream change too).
    fn set_output(&mut self) -> R<()> {
        unsafe {
            let mut i = 0;
            loop {
                let t = self.mft.GetOutputAvailableType(0, i).map_err(e("the decoder offers no NV12"))?;
                if t.GetGUID(&MF_MT_SUBTYPE).ok() == Some(MFVideoFormat_NV12) {
                    self.mft.SetOutputType(0, &t, 0).map_err(e("NV12 output"))?;
                    let mut area = MFVideoArea::default();
                    let mut got = 0u32;
                    let blob = std::slice::from_raw_parts_mut(
                        &mut area as *mut MFVideoArea as *mut u8,
                        std::mem::size_of::<MFVideoArea>(),
                    );
                    self.visible = if t.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, blob, Some(&mut got)).is_ok()
                        && area.Area.cx > 0
                        && area.Area.cy > 0
                    {
                        Some((area.Area.cx as u32, area.Area.cy as u32))
                    } else {
                        t.GetUINT64(&MF_MT_FRAME_SIZE)
                            .ok()
                            .map(|v| ((v >> 32) as u32, v as u32))
                            .filter(|v| v.0 > 0 && v.1 > 0)
                    };
                    break;
                }
                i += 1;
            }
            let info = self.mft.GetOutputStreamInfo(0).map_err(e("output info"))?;
            self.provides_samples = info.dwFlags
                & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32
                != 0;
            Ok(())
        }
    }

    /// One access unit, Annex-B. The pictures it completes, oldest first.
    pub fn decode(&mut self, annexb: &[u8]) -> R<Vec<Picture>> {
        let mut out = Vec::new();
        unsafe {
            let buf = MFCreateMemoryBuffer(annexb.len() as u32).map_err(e("buffer"))?;
            let mut p = std::ptr::null_mut();
            buf.Lock(&mut p, None, None).map_err(e("buffer"))?;
            std::ptr::copy_nonoverlapping(annexb.as_ptr(), p, annexb.len());
            buf.Unlock().map_err(e("buffer"))?;
            buf.SetCurrentLength(annexb.len() as u32).map_err(e("buffer"))?;
            let sample = MFCreateSample().map_err(e("sample"))?;
            sample.AddBuffer(&buf).map_err(e("sample"))?;
            sample.SetSampleTime(self.at).map_err(e("sample"))?;
            self.at += 166_666;
            if let Err(x) = self.mft.ProcessInput(0, &sample, 0) {
                if x.code() == MF_E_NOTACCEPTING {
                    self.drain(&mut out)?;
                    self.mft.ProcessInput(0, &sample, 0).map_err(e("decoder input"))?;
                } else {
                    return Err(format!("decoder input: {x}"));
                }
            }
            self.drain(&mut out)?;
        }
        Ok(out)
    }

    fn drain(&mut self, out: &mut Vec<Picture>) -> R<()> {
        loop {
            let mut buf = [MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: std::mem::ManuallyDrop::new(None),
                dwStatus: 0,
                pEvents: std::mem::ManuallyDrop::new(None),
            }];
            if !self.provides_samples {
                return Err("the decoder wants samples supplied; not supported".into());
            }
            let mut status = 0u32;
            let r = unsafe { self.mft.ProcessOutput(0, &mut buf, &mut status) };
            let sample = unsafe { std::mem::ManuallyDrop::take(&mut buf[0].pSample) };
            let _events = unsafe { std::mem::ManuallyDrop::take(&mut buf[0].pEvents) };
            match r {
                Ok(()) => {
                    if let Some(s) = sample {
                        if let Some(p) = picture(s, self.visible)? {
                            out.push(p);
                        }
                    }
                }
                Err(x) if x.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                Err(x) if x.code() == MF_E_TRANSFORM_STREAM_CHANGE => self.set_output()?,
                Err(x) => return Err(format!("decoder output: {x}")),
            }
        }
    }
}

fn picture(sample: IMFSample, visible: Option<(u32, u32)>) -> R<Option<Picture>> {
    unsafe {
        let buf = sample.GetBufferByIndex(0).map_err(e("output buffer"))?;
        let Ok(dxgi) = buf.cast::<IMFDXGIBuffer>() else { return Ok(None) };
        let mut raw = std::ptr::null_mut();
        dxgi.GetResource(&ID3D11Texture2D::IID, &mut raw).map_err(e("output texture"))?;
        let texture = ID3D11Texture2D::from_raw(raw);
        let slice = dxgi.GetSubresourceIndex().map_err(e("output slice"))?;
        let mut d = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut d);
        let (width, height) = visible.map_or((d.Width, d.Height), |(w, h)| (w.min(d.Width), h.min(d.Height)));
        Ok(Some(Picture { texture, slice, width, height, _sample: sample }))
    }
}

/// The window's swap chain and the video processor that draws a picture into it.
/// The processor, made for one (picture, window) size.
type Processor = (ID3D11VideoProcessorEnumerator, ID3D11VideoProcessor, (u32, u32, u32, u32));

pub struct Presenter {
    _gpu: Gpu,
    vdev: ID3D11VideoDevice,
    vctx: ID3D11VideoContext,
    swap: IDXGISwapChain1,
    size: (u32, u32),
    processor: Option<Processor>,
    output: Option<ID3D11VideoProcessorOutputView>,
    /// The stream is full range (the Mac's 420f; its SPS says).
    pub full_range: bool,
    /// The last picture's size, and where it was drawn in the window (for the pointer).
    pub picture: (u32, u32),
    pub drawn: RECT,
    pub shown: u64,
    pub last_shown: Option<Instant>,
}

impl Presenter {
    pub fn new(gpu: Gpu, hwnd: HWND, width: u32, height: u32) -> R<Presenter> {
        unsafe {
            let vdev: ID3D11VideoDevice = gpu.device.cast().map_err(e("no video device"))?;
            let vctx: ID3D11VideoContext = gpu.context.cast().map_err(e("no video context"))?;
            let dxgi: IDXGIDevice = gpu.device.cast().map_err(e("DXGI"))?;
            let factory: IDXGIFactory2 = dxgi.GetAdapter().and_then(|a| a.GetParent()).map_err(e("DXGI factory"))?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: width.max(1),
                Height: height.max(1),
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                Scaling: DXGI_SCALING_NONE,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                ..Default::default()
            };
            let swap = factory.CreateSwapChainForHwnd(&gpu.device, hwnd, &desc, None, None).map_err(e("swap chain"))?;
            let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
            Ok(Presenter {
                _gpu: gpu,
                vdev,
                vctx,
                swap,
                size: (width.max(1), height.max(1)),
                processor: None,
                output: None,
                full_range: true,
                picture: (0, 0),
                drawn: RECT::default(),
                shown: 0,
                last_shown: None,
            })
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) -> R<()> {
        let (w, h) = (width.max(1), height.max(1));
        if (w, h) == self.size {
            return Ok(());
        }
        self.output = None;
        self.processor = None;
        unsafe {
            self.swap
                .ResizeBuffers(0, w, h, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))
                .map_err(e("resizing the swap chain"))?;
        }
        self.size = (w, h);
        Ok(())
    }

    /// Where a `pw`×`ph` picture goes in the window: as large as fits, centred.
    pub fn fit(&self, pw: u32, ph: u32) -> RECT {
        let (ww, wh) = (self.size.0 as f64, self.size.1 as f64);
        let s = (ww / pw.max(1) as f64).min(wh / ph.max(1) as f64);
        let (w, h) = ((pw as f64 * s).round(), (ph as f64 * s).round());
        let l = ((ww - w) / 2.0).round();
        let t = ((wh - h) / 2.0).round();
        RECT { left: l as i32, top: t as i32, right: (l + w) as i32, bottom: (t + h) as i32 }
    }

    pub fn show(&mut self, p: &Picture) -> R<()> {
        unsafe {
            let key = (p.width, p.height, self.size.0, self.size.1);
            if self.processor.as_ref().map(|x| x.2) != Some(key) {
                self.output = None;
                let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                    InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                    InputWidth: p.width,
                    InputHeight: p.height,
                    OutputWidth: self.size.0,
                    OutputHeight: self.size.1,
                    Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
                    ..Default::default()
                };
                let en = self.vdev.CreateVideoProcessorEnumerator(&desc).map_err(e("video processor"))?;
                let vp = self.vdev.CreateVideoProcessor(&en, 0).map_err(e("video processor"))?;
                self.processor = Some((en, vp, key));
            }
            let (en, vp, _) = self.processor.as_ref().ok_or("no video processor")?;
            if self.output.is_none() {
                let back: ID3D11Texture2D = self.swap.GetBuffer(0).map_err(e("back buffer"))?;
                let od = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 } },
                };
                let mut v = None;
                self.vdev.CreateVideoProcessorOutputView(&back, en, &od, Some(&mut v)).map_err(e("output view"))?;
                self.output = v;
            }
            let output = self.output.as_ref().ok_or("no output view")?;
            let id = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0,
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: p.slice },
                },
            };
            let mut iv = None;
            self.vdev.CreateVideoProcessorInputView(&p.texture, en, &id, Some(&mut iv)).map_err(e("input view"))?;
            let src = RECT { left: 0, top: 0, right: p.width as i32, bottom: p.height as i32 };
            let dst = self.fit(p.width, p.height);
            let all = RECT { left: 0, top: 0, right: self.size.0 as i32, bottom: self.size.1 as i32 };
            self.vctx.VideoProcessorSetStreamFrameFormat(vp, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            self.vctx.VideoProcessorSetStreamAutoProcessingMode(vp, 0, false);
            self.vctx.VideoProcessorSetStreamSourceRect(vp, 0, true, Some(&src));
            self.vctx.VideoProcessorSetStreamDestRect(vp, 0, true, Some(&dst));
            self.vctx.VideoProcessorSetOutputTargetRect(vp, true, Some(&all));
            let black = D3D11_VIDEO_COLOR {
                Anonymous: D3D11_VIDEO_COLOR_0 { RGBA: D3D11_VIDEO_COLOR_RGBA { R: 0.0, G: 0.0, B: 0.0, A: 1.0 } },
            };
            self.vctx.VideoProcessorSetOutputBackgroundColor(vp, false, &black);
            if let Ok(v1) = self.vctx.cast::<ID3D11VideoContext1>() {
                let input = if self.full_range {
                    DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P709
                } else {
                    DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709
                };
                v1.VideoProcessorSetStreamColorSpace1(vp, 0, input);
                v1.VideoProcessorSetOutputColorSpace1(vp, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
            }
            let stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: std::mem::ManuallyDrop::new(iv),
                ..Default::default()
            };
            let r = self.vctx.VideoProcessorBlt(vp, output, 0, std::slice::from_ref(&stream));
            drop(std::mem::ManuallyDrop::into_inner(stream.pInputSurface));
            r.map_err(e("drawing the picture"))?;
            // No wait for the display's refresh: the newest picture now.
            let _ = self.swap.Present(0, DXGI_PRESENT(0));
            self.picture = (p.width, p.height);
            self.drawn = dst;
            self.shown += 1;
            self.last_shown = Some(Instant::now());
        }
        Ok(())
    }
}
