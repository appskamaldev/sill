/* Intel oneVPL's hardware HEVC encoder for the Windows host (sill-encode `vpl`).
 *
 * Media Foundation's Intel HEVC MFT takes one frame at a time and asks for the next only as long
 * after its output as the encode took: a 31 ms cycle at 1920x1200 with motion, 29-34 fps (TESTING
 * 2026-11-28). oneVPL directly keeps up to `depth` frames in flight on the same GPU.
 *
 * libvpl.dll (the dispatcher Intel's driver installs in System32) is loaded at run time, so nothing
 * links against it and a PC without it falls back to Media Foundation. Only the API headers are
 * vendored (vpl/api, MIT, Intel). The frames stay on the GPU: each NV12 texture of ours is copied
 * into a surface VPL allocated on the same D3D11 device.
 */
#define COBJMACROS
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <d3d11.h>
#include <d3d10.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "vpl/mfxdispatcher.h"
#include "vpl/mfxvideo.h"
#include "vpl/mfxmemory.h"

typedef mfxLoader (MFX_CDECL *P_Load)(void);
typedef void (MFX_CDECL *P_Unload)(mfxLoader);
typedef mfxConfig (MFX_CDECL *P_CreateConfig)(mfxLoader);
typedef mfxStatus (MFX_CDECL *P_SetFilter)(mfxConfig, const mfxU8 *, mfxVariant);
typedef mfxStatus (MFX_CDECL *P_CreateSession)(mfxLoader, mfxU32, mfxSession *);
typedef mfxStatus (MFX_CDECL *P_Close)(mfxSession);
typedef mfxStatus (MFX_CDECL *P_QueryIMPL)(mfxSession, mfxIMPL *);
typedef mfxStatus (MFX_CDECL *P_QueryVersion)(mfxSession, mfxVersion *);
typedef mfxStatus (MFX_CDECL *P_SetHandle)(mfxSession, mfxHandleType, mfxHDL);
typedef mfxStatus (MFX_CDECL *P_Sync)(mfxSession, mfxSyncPoint, mfxU32);
typedef mfxStatus (MFX_CDECL *P_EncInit)(mfxSession, mfxVideoParam *);
typedef mfxStatus (MFX_CDECL *P_EncClose)(mfxSession);
typedef mfxStatus (MFX_CDECL *P_EncParam)(mfxSession, mfxVideoParam *);
typedef mfxStatus (MFX_CDECL *P_Encode)(mfxSession, mfxEncodeCtrl *, mfxFrameSurface1 *, mfxBitstream *, mfxSyncPoint *);
typedef mfxStatus (MFX_CDECL *P_Surface)(mfxSession, mfxFrameSurface1 **);

#define MAX_DEPTH 4

typedef struct {
    mfxBitstream bs;
    mfxSyncPoint sync;
    int busy;
} Task;

typedef struct SillVpl {
    HMODULE dll;
    P_Unload unload;
    P_Close close;
    P_Sync sync;
    P_EncClose enc_close;
    P_Encode encode;
    P_Surface surface;
    mfxLoader loader;
    mfxSession session;
    ID3D11Device *device;
    ID3D11DeviceContext *context;
    uint32_t width, height;
    int depth;
    Task tasks[MAX_DEPTH];
    int head; /* oldest task in flight */
    int count;
    int taken; /* the oldest task's bitstream was handed out: reset at the next poll */
    char impl[128];
} SillVpl;

#define ALIGN16(v) (((v) + 15u) & ~15u)

static void say(char *err, int n, const char *fmt, const char *what, int status) {
    if (err && n > 0) _snprintf_s(err, (size_t)n, _TRUNCATE, fmt, what, status);
}

static mfxStatus filter_u32(P_SetFilter set, mfxConfig cfg, const char *name, mfxU32 v) {
    mfxVariant var;
    memset(&var, 0, sizeof var);
    var.Version.Version = MFX_VARIANT_VERSION;
    var.Type = MFX_VARIANT_TYPE_U32;
    var.Data.U32 = v;
    return set(cfg, (const mfxU8 *)name, var);
}

void sill_vpl_close(SillVpl *v) {
    if (!v) return;
    if (v->session) {
        for (int i = 0; i < v->count; i++) {
            Task *t = &v->tasks[(v->head + i) % v->depth];
            if (t->busy && t->sync) v->sync(v->session, t->sync, 1000);
        }
        v->enc_close(v->session);
        v->close(v->session);
    }
    if (v->loader) v->unload(v->loader);
    for (int i = 0; i < MAX_DEPTH; i++) free(v->tasks[i].bs.Data);
    if (v->context) ID3D11DeviceContext_Release(v->context);
    if (v->device) ID3D11Device_Release(v->device);
    if (v->dll) FreeLibrary(v->dll);
    free(v);
}

/* Opens the encoder on `device` (the capture's D3D11 device). Returns NULL and the reason in `err`
 * when this PC has no oneVPL HEVC encoder (another GPU, an old driver). */
SillVpl *sill_vpl_open(ID3D11Device *device, uint32_t width, uint32_t height, uint32_t fps, uint32_t kbps,
                       uint32_t depth, char *err, int errlen) {
    SillVpl *v = (SillVpl *)calloc(1, sizeof *v);
    if (!v) return NULL;
    v->dll = LoadLibraryExW(L"libvpl.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!v->dll) {
        say(err, errlen, "%s (%d)", "no libvpl.dll in System32", (int)GetLastError());
        sill_vpl_close(v);
        return NULL;
    }
#define SYM(var, type, name)                                              \
    type var = (type)(void *)GetProcAddress(v->dll, name);                \
    if (!var) {                                                           \
        say(err, errlen, "libvpl.dll has no %s (%d)", name, 0);           \
        sill_vpl_close(v);                                                \
        return NULL;                                                      \
    }
    SYM(load, P_Load, "MFXLoad")
    SYM(unload, P_Unload, "MFXUnload")
    SYM(create_config, P_CreateConfig, "MFXCreateConfig")
    SYM(set_filter, P_SetFilter, "MFXSetConfigFilterProperty")
    SYM(create_session, P_CreateSession, "MFXCreateSession")
    SYM(close, P_Close, "MFXClose")
    SYM(query_impl, P_QueryIMPL, "MFXQueryIMPL")
    SYM(query_version, P_QueryVersion, "MFXQueryVersion")
    SYM(set_handle, P_SetHandle, "MFXVideoCORE_SetHandle")
    SYM(sync, P_Sync, "MFXVideoCORE_SyncOperation")
    SYM(enc_init, P_EncInit, "MFXVideoENCODE_Init")
    SYM(enc_close, P_EncClose, "MFXVideoENCODE_Close")
    SYM(enc_param, P_EncParam, "MFXVideoENCODE_GetVideoParam")
    SYM(encode, P_Encode, "MFXVideoENCODE_EncodeFrameAsync")
    SYM(surface, P_Surface, "MFXMemory_GetSurfaceForEncode")
#undef SYM
    v->unload = unload;
    v->close = close;
    v->sync = sync;
    v->enc_close = enc_close;
    v->encode = encode;
    v->surface = surface;

    v->loader = load();
    if (!v->loader) {
        say(err, errlen, "%s (%d)", "MFXLoad failed", 0);
        sill_vpl_close(v);
        return NULL;
    }
    mfxConfig cfg = create_config(v->loader);
    mfxStatus s = filter_u32(set_filter, cfg, "mfxImplDescription.Impl", MFX_IMPL_TYPE_HARDWARE);
    if (s == MFX_ERR_NONE)
        s = filter_u32(set_filter, cfg, "mfxImplDescription.AccelerationMode", MFX_ACCEL_MODE_VIA_D3D11);
    mfxConfig cfg2 = create_config(v->loader);
    if (s == MFX_ERR_NONE)
        s = filter_u32(set_filter, cfg2, "mfxImplDescription.mfxEncoderDescription.encoder.CodecID", MFX_CODEC_HEVC);
    if (s != MFX_ERR_NONE) {
        say(err, errlen, "%s (%d)", "MFXSetConfigFilterProperty", s);
        sill_vpl_close(v);
        return NULL;
    }
    s = create_session(v->loader, 0, &v->session);
    if (s != MFX_ERR_NONE) {
        v->session = NULL;
        say(err, errlen, "%s (%d)", "no oneVPL hardware HEVC encoder", s);
        sill_vpl_close(v);
        return NULL;
    }
    mfxIMPL impl = 0;
    mfxVersion ver = {0};
    query_impl(v->session, &impl);
    query_version(v->session, &ver);
    _snprintf_s(v->impl, sizeof v->impl, _TRUNCATE, "oneVPL %u.%u, impl 0x%x", ver.Major, ver.Minor, impl);

    /* The runtime uses the device from its own threads. */
    ID3D10Multithread *mt = NULL;
    if (SUCCEEDED(ID3D11Device_QueryInterface(device, &IID_ID3D10Multithread, (void **)&mt)) && mt) {
        ID3D10Multithread_SetMultithreadProtected(mt, TRUE);
        ID3D10Multithread_Release(mt);
    }
    v->device = device;
    ID3D11Device_AddRef(device);
    ID3D11Device_GetImmediateContext(device, &v->context);
    s = set_handle(v->session, MFX_HANDLE_D3D11_DEVICE, (mfxHDL)device);
    if (s != MFX_ERR_NONE) {
        say(err, errlen, "%s (%d)", "SetHandle D3D11", s);
        sill_vpl_close(v);
        return NULL;
    }

    mfxVideoParam p;
    memset(&p, 0, sizeof p);
    p.mfx.CodecId = MFX_CODEC_HEVC;
    p.mfx.CodecProfile = MFX_PROFILE_HEVC_MAIN;
    p.mfx.TargetUsage = MFX_TARGETUSAGE_BEST_SPEED;
    p.mfx.GopPicSize = (mfxU16)(fps * 4);
    p.mfx.GopRefDist = 1; /* no B frames */
    p.mfx.IdrInterval = 1; /* every I an IDR (HEVC: 1) */
    p.mfx.NumRefFrame = 1;
    p.mfx.RateControlMethod = MFX_RATECONTROL_CBR;
    p.mfx.TargetKbps = (mfxU16)(kbps > 65535 ? 65535 : kbps);
    p.mfx.MaxKbps = p.mfx.TargetKbps;
    p.mfx.FrameInfo.FourCC = MFX_FOURCC_NV12;
    p.mfx.FrameInfo.ChromaFormat = MFX_CHROMAFORMAT_YUV420;
    p.mfx.FrameInfo.PicStruct = MFX_PICSTRUCT_PROGRESSIVE;
    p.mfx.FrameInfo.Width = (mfxU16)ALIGN16(width);
    p.mfx.FrameInfo.Height = (mfxU16)ALIGN16(height);
    p.mfx.FrameInfo.CropW = (mfxU16)width;
    p.mfx.FrameInfo.CropH = (mfxU16)height;
    p.mfx.FrameInfo.FrameRateExtN = fps;
    p.mfx.FrameInfo.FrameRateExtD = 1;
    p.IOPattern = MFX_IOPATTERN_IN_VIDEO_MEMORY;
    p.AsyncDepth = (mfxU16)depth;
    /* The capture's video processor writes full-range BT.709 NV12 (sill-capture Converter): say so
     * in the SPS's VUI, as Media Foundation's does from the input type. */
    mfxExtVideoSignalInfo vsi;
    memset(&vsi, 0, sizeof vsi);
    vsi.Header.BufferId = MFX_EXTBUFF_VIDEO_SIGNAL_INFO;
    vsi.Header.BufferSz = sizeof vsi;
    vsi.VideoFormat = 5; /* unspecified */
    vsi.VideoFullRange = 1;
    vsi.ColourDescriptionPresent = 1;
    vsi.ColourPrimaries = 1;         /* BT.709 */
    vsi.TransferCharacteristics = 1; /* BT.709 */
    vsi.MatrixCoefficients = 1;      /* BT.709 */
    mfxExtBuffer *ext[1] = {&vsi.Header};
    p.ExtParam = ext;
    p.NumExtParam = 1;
    s = enc_init(v->session, &p);
    if (s < MFX_ERR_NONE) {
        say(err, errlen, "%s (%d)", "MFXVideoENCODE_Init", s);
        sill_vpl_close(v);
        return NULL;
    }
    mfxVideoParam got;
    memset(&got, 0, sizeof got);
    enc_param(v->session, &got);
    uint32_t buf = (uint32_t)got.mfx.BufferSizeInKB * 1000u * (got.mfx.BRCParamMultiplier ? got.mfx.BRCParamMultiplier : 1);
    if (buf < 2u * 1024 * 1024) buf = 2u * 1024 * 1024;
    v->depth = depth < 1 ? 1 : (depth > MAX_DEPTH ? MAX_DEPTH : (int)depth);
    for (int i = 0; i < v->depth; i++) {
        v->tasks[i].bs.Data = (mfxU8 *)malloc(buf);
        v->tasks[i].bs.MaxLength = buf;
        if (!v->tasks[i].bs.Data) {
            say(err, errlen, "%s (%d)", "out of memory", 0);
            sill_vpl_close(v);
            return NULL;
        }
    }
    v->width = width;
    v->height = height;
    return v;
}

const char *sill_vpl_impl(SillVpl *v) { return v ? v->impl : ""; }

/* 0: taken; 1: busy (every task in flight, or the device is), try after a poll; < 0: an error. */
int sill_vpl_submit(SillVpl *v, ID3D11Texture2D *nv12, uint64_t pts90k, int keyframe) {
    if (v->count >= v->depth) return 1;
    mfxFrameSurface1 *surf = NULL;
    mfxStatus s = v->surface(v->session, &surf);
    if (s != MFX_ERR_NONE || !surf) return s == MFX_WRN_DEVICE_BUSY ? 1 : -1000 + s;
    mfxHDL res = NULL;
    mfxResourceType type = 0;
    s = surf->FrameInterface->GetNativeHandle(surf, &res, &type);
    if (s != MFX_ERR_NONE || type != MFX_RESOURCE_DX11_TEXTURE || !res) {
        surf->FrameInterface->Release(surf);
        return -2000 + s;
    }
    ID3D11Texture2D *dst = (ID3D11Texture2D *)res;
    UINT sub = 0;
    D3D11_TEXTURE2D_DESC d;
    ID3D11Texture2D_GetDesc(dst, &d);
    if (d.ArraySize > 1 && surf->Data.MemId) {
        /* A slice of a texture array: the pair's second is its index. */
        mfxHDLPair *pair = (mfxHDLPair *)surf->Data.MemId;
        sub = (UINT)(UINT_PTR)pair->second;
    }
    D3D11_BOX box = {0, 0, 0, v->width, v->height, 1};
    ID3D11DeviceContext_CopySubresourceRegion(v->context, (ID3D11Resource *)dst, sub, 0, 0, 0,
                                              (ID3D11Resource *)nv12, 0, &box);
    surf->Data.TimeStamp = pts90k;
    mfxEncodeCtrl ctrl;
    memset(&ctrl, 0, sizeof ctrl);
    if (keyframe) ctrl.FrameType = MFX_FRAMETYPE_I | MFX_FRAMETYPE_REF | MFX_FRAMETYPE_IDR;
    Task *t = &v->tasks[(v->head + v->count) % v->depth];
    t->bs.DataOffset = 0;
    t->bs.DataLength = 0;
    t->sync = NULL;
    for (;;) {
        s = v->encode(v->session, keyframe ? &ctrl : NULL, surf, &t->bs, &t->sync);
        if (s == MFX_WRN_DEVICE_BUSY) {
            Sleep(1);
            continue;
        }
        break;
    }
    surf->FrameInterface->Release(surf);
    if (s < MFX_ERR_NONE && s != MFX_ERR_MORE_DATA) return -3000 + s;
    if (t->sync) {
        t->busy = 1;
        v->count++;
    }
    return 0;
}

/* The oldest frame's access unit: 1 and `data`/`len`/`key` (valid until the next call) when it
 * is out within `wait_ms`; 0 when none is ready; < 0 an error. */
int sill_vpl_poll(SillVpl *v, uint32_t wait_ms, const uint8_t **data, uint32_t *len, int *key) {
    if (v->taken) {
        Task *done = &v->tasks[v->head];
        done->busy = 0;
        done->bs.DataLength = 0;
        v->head = (v->head + 1) % v->depth;
        v->count--;
        v->taken = 0;
    }
    if (v->count == 0) return 0;
    Task *t = &v->tasks[v->head];
    mfxStatus s = v->sync(v->session, t->sync, wait_ms);
    if (s == MFX_WRN_IN_EXECUTION) return 0;
    if (s != MFX_ERR_NONE) return -4000 + s;
    *data = t->bs.Data + t->bs.DataOffset;
    *len = t->bs.DataLength;
    *key = (t->bs.FrameType & MFX_FRAMETYPE_IDR) ? 1 : 0;
    v->taken = 1;
    return 1;
}

int sill_vpl_in_flight(SillVpl *v) { return v ? v->count : 0; }
