//! 远程声音同步：Windows 上用 WASAPI、macOS 上用 ScreenCaptureKit + CoreAudio AudioQueue 采集与播放。
//! 统一 48 kHz 立体声 16-bit PCM，并内置 4:1 IMA-ADPCM 实时压缩（公网/局域网均低带宽流畅传输，静音自动省略）。

pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: u16 = 2;
/// 每包 20 ms 立体声 16-bit PCM = 960 帧 = 3840 字节。
pub const CHUNK_BYTES: usize = (SAMPLE_RATE as usize / 50) * CHANNELS as usize * 2;
/// 播放端最多缓存 160 ms，网络卡顿时丢弃最旧声音，避免音画越拖越慢。
#[cfg(any(windows, target_os = "macos"))]
const MAX_BUFFER_BYTES: usize = CHUNK_BYTES * 8;

#[rustfmt::skip]
const IMA_STEP_TABLE: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];

const IMA_INDEX_TABLE: [i32; 16] = [-1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8];

#[inline]
fn ima_encode_sample(sample: i16, pred: &mut i32, index: &mut i32) -> u8 {
    let step = IMA_STEP_TABLE[*index as usize];
    let mut diff = sample as i32 - *pred;
    let mut code: u8 = 0;
    if diff < 0 {
        code = 8;
        diff = -diff;
    }
    let mut delta = step >> 3;
    if diff >= step {
        code |= 4;
        diff -= step;
        delta += step;
    }
    if diff >= (step >> 1) {
        code |= 2;
        diff -= step >> 1;
        delta += step >> 1;
    }
    if diff >= (step >> 2) {
        code |= 1;
        delta += step >> 2;
    }
    if code & 8 != 0 {
        *pred = (*pred - delta).clamp(-32768, 32767);
    } else {
        *pred = (*pred + delta).clamp(-32768, 32767);
    }
    *index = (*index + IMA_INDEX_TABLE[code as usize]).clamp(0, 88);
    code
}

#[inline]
fn ima_decode_sample(code: u8, pred: &mut i32, index: &mut i32) -> i16 {
    let step = IMA_STEP_TABLE[*index as usize];
    let mut delta = step >> 3;
    if code & 4 != 0 {
        delta += step;
    }
    if code & 2 != 0 {
        delta += step >> 1;
    }
    if code & 1 != 0 {
        delta += step >> 2;
    }
    if code & 8 != 0 {
        *pred = (*pred - delta).clamp(-32768, 32767);
    } else {
        *pred = (*pred + delta).clamp(-32768, 32767);
    }
    *index = (*index + IMA_INDEX_TABLE[(code & 0x0F) as usize]).clamp(0, 88);
    *pred as i16
}

/// 将 48 kHz 立体声 16-bit PCM 压缩为无状态 IMA-ADPCM 块（约 4:1 压缩，3840B -> 967B，单包丢包不串音）。
pub fn adpcm_encode(pcm: &[u8]) -> Vec<u8> {
    let frames = pcm.len() / 4;
    if frames == 0 {
        return Vec::new();
    }
    let read_lr = |f: usize| -> (i16, i16) {
        let base = f * 4;
        (
            i16::from_le_bytes([pcm[base], pcm[base + 1]]),
            i16::from_le_bytes([pcm[base + 2], pcm[base + 3]]),
        )
    };
    let (l0, r0) = read_lr(0);
    let (mut l_pred, mut r_pred) = (l0 as i32, r0 as i32);
    let (mut l_idx, mut r_idx) = (0i32, 0i32);
    let mut out = Vec::with_capacity(8 + frames.saturating_sub(1));
    out.extend_from_slice(&l0.to_le_bytes());
    out.push(l_idx as u8);
    out.push(0);
    out.extend_from_slice(&r0.to_le_bytes());
    out.push(r_idx as u8);
    out.push(0);
    for f in 1..frames {
        let (l, r) = read_lr(f);
        let lc = ima_encode_sample(l, &mut l_pred, &mut l_idx);
        let rc = ima_encode_sample(r, &mut r_pred, &mut r_idx);
        out.push((lc & 0x0F) | ((rc & 0x0F) << 4));
    }
    out
}

/// 将 IMA-ADPCM 块还原为 48 kHz 立体声 16-bit PCM。
pub fn adpcm_decode(pkt: &[u8]) -> Vec<u8> {
    if pkt.len() < 8 {
        return Vec::new();
    }
    let l0 = i16::from_le_bytes([pkt[0], pkt[1]]);
    let mut l_idx = (pkt[2] as i32).clamp(0, 88);
    let r0 = i16::from_le_bytes([pkt[4], pkt[5]]);
    let mut r_idx = (pkt[6] as i32).clamp(0, 88);
    let (mut l_pred, mut r_pred) = (l0 as i32, r0 as i32);
    let body = &pkt[8..];
    let mut out = Vec::with_capacity((1 + body.len()) * 4);
    out.extend_from_slice(&l0.to_le_bytes());
    out.extend_from_slice(&r0.to_le_bytes());
    for &byte in body {
        let l = ima_decode_sample(byte & 0x0F, &mut l_pred, &mut l_idx);
        let r = ima_decode_sample((byte >> 4) & 0x0F, &mut r_pred, &mut r_idx);
        out.extend_from_slice(&l.to_le_bytes());
        out.extend_from_slice(&r.to_le_bytes());
    }
    out
}

/// 把任意采样率/声道数的浮点或 16 位 PCM 转为 48 kHz 立体声 16-bit PCM 字节流。
pub fn to_stereo_48k_i16(
    src_rate: u32,
    src_channels: usize,
    is_float: bool,
    raw: &[u8],
    out: &mut Vec<u8>,
) {
    if src_channels == 0 || src_rate == 0 {
        return;
    }
    let sample_bytes = if is_float { 4 } else { 2 };
    let frame_bytes = src_channels * sample_bytes;
    let src_frames = raw.len() / frame_bytes;
    if src_frames == 0 {
        return;
    }
    let read_lr = |frame: usize| -> (f32, f32) {
        let base = frame * frame_bytes;
        let sample = |ch: usize| -> f32 {
            let off = base + ch * sample_bytes;
            if is_float {
                f32::from_le_bytes(raw[off..off + 4].try_into().unwrap())
            } else {
                i16::from_le_bytes(raw[off..off + 2].try_into().unwrap()) as f32 / 32768.0
            }
        };
        if src_channels == 1 {
            let m = sample(0);
            (m, m)
        } else {
            (sample(0), sample(1))
        }
    };
    let push_sample = |v: f32, dst: &mut Vec<u8>| {
        let clamped = (v * 32767.0).clamp(-32768.0, 32767.0) as i16;
        dst.extend_from_slice(&clamped.to_le_bytes());
    };
    if src_rate == SAMPLE_RATE {
        out.reserve(src_frames * 4);
        for f in 0..src_frames {
            let (l, r) = read_lr(f);
            push_sample(l, out);
            push_sample(r, out);
        }
    } else {
        let dst_frames = ((src_frames as u64 * SAMPLE_RATE as u64) / src_rate as u64).max(1) as usize;
        out.reserve(dst_frames * 4);
        let ratio = src_frames as f64 / dst_frames as f64;
        for i in 0..dst_frames {
            let pos = i as f64 * ratio;
            let idx = (pos as usize).min(src_frames - 1);
            let next = (idx + 1).min(src_frames - 1);
            let frac = (pos - idx as f64) as f32;
            let (l0, r0) = read_lr(idx);
            let (l1, r1) = read_lr(next);
            push_sample(l0 + (l1 - l0) * frac, out);
            push_sample(r0 + (r1 - r0) * frac, out);
        }
    }
}

pub fn is_silent_pcm(pcm: &[u8]) -> bool {
    pcm.chunks_exact(2).all(|b| i16::from_le_bytes([b[0], b[1]]).unsigned_abs() < 4)
}

#[cfg(windows)]
pub use win::{Capturer, Player};

#[cfg(target_os = "macos")]
pub use mac::{Capturer, Player};

#[cfg(not(any(windows, target_os = "macos")))]
pub struct Capturer;
#[cfg(not(any(windows, target_os = "macos")))]
impl Capturer {
    pub fn start(_send: impl Fn(&[u8]) + Send + 'static) -> Self {
        Self
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub struct Player;
#[cfg(not(any(windows, target_os = "macos")))]
impl Player {
    pub fn start() -> Self {
        Self
    }
    pub fn push(&self, _pcm: &[u8]) {}
    pub fn set_muted(&self, _muted: bool) {}
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use crate::log;
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::ProtocolObject;
    use objc2::{AnyThread, DefinedClass, define_class, msg_send};
    use objc2_core_media::CMSampleBuffer;
    use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol};
    use objc2_screen_capture_kit::*;
    use std::collections::VecDeque;
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::channel;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    // ---- CoreAudio AudioQueue 播放（48 kHz 立体声 16-bit PCM）----

    const K_AUDIO_FORMAT_LINEAR_PCM: u32 = u32::from_be_bytes(*b"lpcm");
    const K_LPCM_SIGNED_PACKED: u32 = 0x0000_0004 | 0x0000_0008;

    #[repr(C)]
    struct AudioStreamBasicDescription {
        sample_rate: f64,
        format_id: u32,
        format_flags: u32,
        bytes_per_packet: u32,
        frames_per_packet: u32,
        bytes_per_frame: u32,
        channels_per_frame: u32,
        bits_per_channel: u32,
        reserved: u32,
    }

    #[repr(C)]
    struct AudioQueueBuffer {
        capacity: u32,
        data: *mut c_void,
        byte_size: u32,
        user_data: *mut c_void,
        packet_desc_capacity: u32,
        packet_descs: *mut c_void,
        packet_desc_count: u32,
    }

    type AudioQueueRef = *mut c_void;
    type AudioQueueCallback = unsafe extern "C" fn(*mut c_void, AudioQueueRef, *mut AudioQueueBuffer);

    #[link(name = "AudioToolbox", kind = "framework")]
    unsafe extern "C" {
        fn AudioQueueNewOutput(
            format: *const AudioStreamBasicDescription,
            callback: AudioQueueCallback,
            user_data: *mut c_void,
            run_loop: *mut c_void,
            run_loop_mode: *mut c_void,
            flags: u32,
            out_aq: *mut AudioQueueRef,
        ) -> i32;
        fn AudioQueueAllocateBuffer(aq: AudioQueueRef, byte_size: u32, out_buf: *mut *mut AudioQueueBuffer) -> i32;
        fn AudioQueueEnqueueBuffer(aq: AudioQueueRef, buf: *mut AudioQueueBuffer, num_descs: u32, descs: *const c_void) -> i32;
        fn AudioQueueStart(aq: AudioQueueRef, start_time: *const c_void) -> i32;
        fn AudioQueueStop(aq: AudioQueueRef, immediate: u8) -> i32;
        fn AudioQueueDispose(aq: AudioQueueRef, immediate: u8) -> i32;
    }

    struct MacPlayQueue {
        buf: VecDeque<u8>,
        muted: bool,
        stopping: bool,
    }

    unsafe extern "C" fn aq_callback(user_data: *mut c_void, aq: AudioQueueRef, buf: *mut AudioQueueBuffer) {
        if user_data.is_null() || buf.is_null() {
            return;
        }
        let shared = unsafe { &*(user_data as *const Mutex<MacPlayQueue>) };
        let b = unsafe { &mut *buf };
        let cap = b.capacity as usize;
        let dst = unsafe { std::slice::from_raw_parts_mut(b.data as *mut u8, cap) };
        let stopping = {
            let mut q = shared.lock().unwrap();
            if q.stopping {
                true
            } else if q.muted || q.buf.is_empty() {
                dst.fill(0);
                false
            } else {
                let take = cap.min(q.buf.len()) & !3;
                for byte in &mut dst[..take] {
                    *byte = q.buf.pop_front().unwrap_or(0);
                }
                dst[take..].fill(0);
                false
            }
        };
        if !stopping {
            b.byte_size = cap as u32;
            unsafe {
                AudioQueueEnqueueBuffer(aq, buf, 0, null());
            }
        }
    }

    pub struct Player {
        shared: *const Mutex<MacPlayQueue>,
        queue: AudioQueueRef,
    }

    unsafe impl Send for Player {}
    unsafe impl Sync for Player {}

    impl Player {
        pub fn start() -> Self {
            let shared = Box::into_raw(Box::new(Mutex::new(MacPlayQueue {
                buf: VecDeque::with_capacity(MAX_BUFFER_BYTES),
                muted: false,
                stopping: false,
            })));
            let fmt = AudioStreamBasicDescription {
                sample_rate: SAMPLE_RATE as f64,
                format_id: K_AUDIO_FORMAT_LINEAR_PCM,
                format_flags: K_LPCM_SIGNED_PACKED,
                bytes_per_packet: 4,
                frames_per_packet: 1,
                bytes_per_frame: 4,
                channels_per_frame: CHANNELS as u32,
                bits_per_channel: 16,
                reserved: 0,
            };
            let mut aq: AudioQueueRef = null_mut();
            let status = unsafe { AudioQueueNewOutput(&fmt, aq_callback, shared.cast(), null_mut(), null_mut(), 0, &mut aq) };
            if status != 0 || aq.is_null() {
                log::warn("audio", format!("macOS AudioQueueNewOutput failed: {status}"));
                return Self { shared, queue: null_mut() };
            }
            unsafe {
                for _ in 0..3 {
                    let mut buf: *mut AudioQueueBuffer = null_mut();
                    if AudioQueueAllocateBuffer(aq, CHUNK_BYTES as u32, &mut buf) == 0 && !buf.is_null() {
                        std::ptr::write_bytes((*buf).data, 0, CHUNK_BYTES);
                        (*buf).byte_size = CHUNK_BYTES as u32;
                        AudioQueueEnqueueBuffer(aq, buf, 0, null());
                    }
                }
                AudioQueueStart(aq, null());
            }
            log::info("audio", "macOS CoreAudio playback started (48 kHz stereo i16)");
            Self { shared, queue: aq }
        }

        pub fn push(&self, pcm: &[u8]) {
            if self.queue.is_null() {
                return;
            }
            let mut q = unsafe { &*self.shared }.lock().unwrap();
            if q.stopping || q.muted {
                return;
            }
            q.buf.extend(pcm);
            if q.buf.len() > MAX_BUFFER_BYTES {
                let excess = (q.buf.len() - MAX_BUFFER_BYTES) & !3;
                q.buf.drain(..excess);
            }
        }

        pub fn set_muted(&self, muted: bool) {
            let mut q = unsafe { &*self.shared }.lock().unwrap();
            q.muted = muted;
            if muted {
                q.buf.clear();
            }
        }
    }

    impl Drop for Player {
        fn drop(&mut self) {
            unsafe {
                (*self.shared).lock().unwrap().stopping = true;
                if !self.queue.is_null() {
                    AudioQueueStop(self.queue, 1);
                    AudioQueueDispose(self.queue, 1);
                }
                drop(Box::from_raw(self.shared as *mut Mutex<MacPlayQueue>));
            }
        }
    }

    // ---- ScreenCaptureKit 系统声音采集（macOS 13+）----

    #[repr(C)]
    struct CoreAudioBuffer {
        number_channels: u32,
        data_byte_size: u32,
        data: *mut c_void,
    }

    #[repr(C)]
    struct CoreAudioBufferList2 {
        number_buffers: u32,
        buffers: [CoreAudioBuffer; 2],
    }

    #[link(name = "CoreMedia", kind = "framework")]
    unsafe extern "C" {
        fn CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(
            sbuf: *const c_void,
            buffer_list_size_needed_out: *mut usize,
            buffer_list_out: *mut CoreAudioBufferList2,
            buffer_list_size: usize,
            block_buffer_structure_allocator: *const c_void,
            block_buffer_memory_allocator: *const c_void,
            flags: u32,
            block_buffer_out: *mut *const c_void,
        ) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: *const c_void);
    }

    struct AudioSink {
        send: Box<dyn Fn(&[u8]) + Send + Sync>,
        pending: Mutex<Vec<u8>>,
        stopping: AtomicBool,
    }

    struct Carry<T>(T);
    unsafe impl<T> Send for Carry<T> {}

    define_class!(
        #[unsafe(super(NSObject))]
        #[ivars = Arc<AudioSink>]
        struct AudioReceiver;

        unsafe impl NSObjectProtocol for AudioReceiver {}

        unsafe impl SCStreamOutput for AudioReceiver {
            #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
            unsafe fn output(&self, _stream: &SCStream, sample: &CMSampleBuffer, kind: SCStreamOutputType) {
                if kind != SCStreamOutputType::Audio {
                    return;
                }
                let sink = self.ivars();
                if sink.stopping.load(Ordering::Relaxed) {
                    return;
                }
                let mut abl = CoreAudioBufferList2 {
                    number_buffers: 0,
                    buffers: [
                        CoreAudioBuffer { number_channels: 0, data_byte_size: 0, data: null_mut() },
                        CoreAudioBuffer { number_channels: 0, data_byte_size: 0, data: null_mut() },
                    ],
                };
                let mut block_buf: *const c_void = null();
                let status = unsafe {
                    CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(
                        (sample as *const CMSampleBuffer).cast(),
                        null_mut(),
                        &mut abl,
                        size_of::<CoreAudioBufferList2>(),
                        null(),
                        null(),
                        0,
                        &mut block_buf,
                    )
                };
                if status == 0 && abl.number_buffers >= 1 {
                    let mut pending = sink.pending.lock().unwrap();
                    if abl.number_buffers >= 2
                        && !abl.buffers[0].data.is_null()
                        && !abl.buffers[1].data.is_null()
                    {
                        // ScreenCaptureKit 默认返回左右声道分离的 48 kHz float32 PCM
                        let frames = (abl.buffers[0].data_byte_size as usize / 4)
                            .min(abl.buffers[1].data_byte_size as usize / 4);
                        let left = unsafe { std::slice::from_raw_parts(abl.buffers[0].data as *const f32, frames) };
                        let right = unsafe { std::slice::from_raw_parts(abl.buffers[1].data as *const f32, frames) };
                        pending.reserve(frames * 4);
                        for i in 0..frames {
                            let l = (left[i] * 32767.0).clamp(-32768.0, 32767.0) as i16;
                            let r = (right[i] * 32767.0).clamp(-32768.0, 32767.0) as i16;
                            pending.extend_from_slice(&l.to_le_bytes());
                            pending.extend_from_slice(&r.to_le_bytes());
                        }
                    } else if !abl.buffers[0].data.is_null() && abl.buffers[0].data_byte_size > 0 {
                        let ch = (abl.buffers[0].number_channels as usize).max(1);
                        let raw = unsafe {
                            std::slice::from_raw_parts(abl.buffers[0].data as *const u8, abl.buffers[0].data_byte_size as usize)
                        };
                        to_stereo_48k_i16(SAMPLE_RATE, ch, true, raw, &mut pending);
                    }
                    while pending.len() >= CHUNK_BYTES {
                        let chunk: Vec<u8> = pending.drain(..CHUNK_BYTES).collect();
                        if !is_silent_pcm(&chunk) {
                            (sink.send)(&chunk);
                        }
                    }
                }
                if !block_buf.is_null() {
                    unsafe { CFRelease(block_buf) };
                }
            }
        }
    );

    impl AudioReceiver {
        fn new(sink: Arc<AudioSink>) -> Retained<Self> {
            let this = Self::alloc().set_ivars(sink);
            unsafe { msg_send![super(this), init] }
        }
    }

    pub struct Capturer {
        sink: Arc<AudioSink>,
        stream: Option<Carry<Retained<SCStream>>>,
        _receiver: Option<Carry<Retained<AudioReceiver>>>,
    }

    impl Capturer {
        pub fn start(send: impl Fn(&[u8]) + Send + Sync + 'static) -> Self {
            let sink = Arc::new(AudioSink {
                send: Box::new(send),
                pending: Mutex::new(Vec::with_capacity(CHUNK_BYTES * 2)),
                stopping: AtomicBool::new(false),
            });
            let (tx, rx) = channel();
            let block = RcBlock::new(move |content: *mut SCShareableContent, _err: *mut NSError| {
                let _ = tx.send(unsafe { Retained::retain(content) }.map(Carry));
            });
            unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&block) };
            let Some(content) = rx.recv_timeout(Duration::from_secs(4)).ok().flatten().map(|c| c.0) else {
                log::warn("audio", "macOS ScreenCaptureKit audio unavailable");
                return Self { sink, stream: None, _receiver: None };
            };
            unsafe {
                let Some(display) = content.displays().firstObject() else {
                    return Self { sink, stream: None, _receiver: None };
                };
                let empty: Vec<Retained<SCWindow>> = vec![];
                let excluded = NSArray::from_retained_slice(&empty);
                let filter = SCContentFilter::initWithDisplay_excludingWindows(SCContentFilter::alloc(), &display, &excluded);
                let config = SCStreamConfiguration::new();
                config.setWidth(2);
                config.setHeight(2);
                let _: () = msg_send![&config, setCapturesAudio: true];
                let _: () = msg_send![&config, setExcludesCurrentProcessAudio: true];
                let _: () = msg_send![&config, setSampleRate: SAMPLE_RATE as isize];
                let _: () = msg_send![&config, setChannelCount: CHANNELS as isize];
                let receiver = AudioReceiver::new(sink.clone());
                let stream = SCStream::initWithFilter_configuration_delegate(SCStream::alloc(), &filter, &config, None);
                let output = ProtocolObject::from_ref(&*receiver);
                if let Err(err) = stream.addStreamOutput_type_sampleHandlerQueue_error(output, SCStreamOutputType::Audio, None) {
                    log::warn("audio", format!("macOS audio output attach failed: {}", err.localizedDescription()));
                    return Self { sink, stream: None, _receiver: None };
                }
                stream.startCaptureWithCompletionHandler(None);
                log::info("audio", "macOS ScreenCaptureKit audio capture started (48 kHz stereo)");
                Self { sink, stream: Some(Carry(stream)), _receiver: Some(Carry(receiver)) }
            }
        }
    }

    impl Drop for Capturer {
        fn drop(&mut self) {
            self.sink.stopping.store(true, Ordering::SeqCst);
            if let Some(stream) = self.stream.take() {
                unsafe { stream.0.stopCaptureWithCompletionHandler(None) };
            }
        }
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use crate::log;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Condvar, Mutex};
    use std::thread::{self, JoinHandle};
    use std::time::Duration;
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::*;

    const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
    const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
    // KSDATAFORMAT_SUBTYPE_IEEE_FLOAT = {00000003-0000-0010-8000-00aa00389b71}
    const SUBTYPE_IEEE_FLOAT: windows::core::GUID =
        windows::core::GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

    unsafe fn format_info(fmt: *const WAVEFORMATEX) -> Option<(u32, usize, bool)> {
        let base = unsafe { *fmt };
        let tag = base.wFormatTag;
        let rate = base.nSamplesPerSec;
        let channels = base.nChannels as usize;
        let bits = base.wBitsPerSample;
        if tag == WAVE_FORMAT_IEEE_FLOAT && bits == 32 {
            Some((rate, channels, true))
        } else if tag == WAVE_FORMAT_PCM as u16 && bits == 16 {
            Some((rate, channels, false))
        } else if tag == WAVE_FORMAT_EXTENSIBLE {
            let ext = unsafe { *(fmt as *const WAVEFORMATEXTENSIBLE) };
            let sub = ext.SubFormat;
            if sub == SUBTYPE_IEEE_FLOAT && bits == 32 {
                Some((rate, channels, true))
            } else if bits == 16 {
                Some((rate, channels, false))
            } else {
                None
            }
        } else {
            None
        }
    }

    pub struct Capturer {
        stopping: Arc<AtomicBool>,
        handle: Option<JoinHandle<()>>,
    }

    impl Capturer {
        pub fn start(send: impl Fn(&[u8]) + Send + Sync + 'static) -> Self {
            let stopping = Arc::new(AtomicBool::new(false));
            let stop = stopping.clone();
            let handle = thread::spawn(move || capture_loop(&stop, send));
            Self { stopping, handle: Some(handle) }
        }
    }

    impl Drop for Capturer {
        fn drop(&mut self) {
            self.stopping.store(true, Ordering::SeqCst);
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }

    fn capture_loop(stopping: &AtomicBool, send: impl Fn(&[u8])) {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            while !stopping.load(Ordering::SeqCst) {
                if let Err(err) = run_capture_once(stopping, &send) {
                    if !stopping.load(Ordering::SeqCst) {
                        log::warn("audio", format!("loopback capture reset: {err}"));
                        thread::sleep(Duration::from_millis(500));
                    }
                }
            }
            CoUninitialize();
        }
    }

    unsafe fn run_capture_once(stopping: &AtomicBool, send: &impl Fn(&[u8])) -> windows::core::Result<()> {
        unsafe {
            let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let mix_ptr = client.GetMixFormat()?;
            let info = format_info(mix_ptr);
            let Some((rate, channels, is_float)) = info else {
                CoTaskMemFree(Some(mix_ptr.cast()));
                log::warn("audio", "unsupported WASAPI loopback mix format");
                thread::sleep(Duration::from_secs(2));
                return Ok(());
            };
            // 100 ms 缓冲
            let init_res = client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, 1_000_000, 0, mix_ptr, None);
            CoTaskMemFree(Some(mix_ptr.cast()));
            init_res?;
            let capture: IAudioCaptureClient = client.GetService()?;
            client.Start()?;
            log::info("audio", format!("loopback capture started ({rate} Hz, {channels} ch, float={is_float})"));

            let frame_bytes = channels * if is_float { 4 } else { 2 };
            let mut pending: Vec<u8> = Vec::with_capacity(CHUNK_BYTES * 2);
            while !stopping.load(Ordering::SeqCst) {
                let mut packet_len = capture.GetNextPacketSize()?;
                if packet_len == 0 {
                    thread::sleep(Duration::from_millis(8));
                    continue;
                }
                while packet_len > 0 && !stopping.load(Ordering::SeqCst) {
                    let mut data_ptr = std::ptr::null_mut();
                    let mut frames = 0u32;
                    let mut flags = 0u32;
                    capture.GetBuffer(&mut data_ptr, &mut frames, &mut flags, None, None)?;
                    let silent = (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0;
                    if !silent && frames > 0 && !data_ptr.is_null() {
                        let raw = std::slice::from_raw_parts(data_ptr, frames as usize * frame_bytes);
                        to_stereo_48k_i16(rate, channels, is_float, raw, &mut pending);
                    }
                    capture.ReleaseBuffer(frames)?;
                    while pending.len() >= CHUNK_BYTES {
                        let chunk: Vec<u8> = pending.drain(..CHUNK_BYTES).collect();
                        if !is_silent_pcm(&chunk) {
                            send(&chunk);
                        }
                    }
                    packet_len = capture.GetNextPacketSize()?;
                }
            }
            let _ = client.Stop();
            Ok(())
        }
    }

    struct PlayQueue {
        buf: VecDeque<u8>,
        muted: bool,
        stopping: bool,
    }

    pub struct Player {
        shared: Arc<(Mutex<PlayQueue>, Condvar)>,
        handle: Option<JoinHandle<()>>,
    }

    impl Player {
        pub fn start() -> Self {
            let shared = Arc::new((
                Mutex::new(PlayQueue { buf: VecDeque::with_capacity(MAX_BUFFER_BYTES), muted: false, stopping: false }),
                Condvar::new(),
            ));
            let worker = shared.clone();
            let handle = thread::spawn(move || play_loop(&worker));
            Self { shared, handle: Some(handle) }
        }

        pub fn push(&self, pcm: &[u8]) {
            let mut q = self.shared.0.lock().unwrap();
            if q.stopping || q.muted {
                return;
            }
            q.buf.extend(pcm);
            if q.buf.len() > MAX_BUFFER_BYTES {
                // 超过 160 ms 时按 4 字节立体声帧对齐丢掉最旧声音
                let excess = (q.buf.len() - MAX_BUFFER_BYTES) & !3;
                q.buf.drain(..excess);
            }
            self.shared.1.notify_one();
        }

        pub fn set_muted(&self, muted: bool) {
            let mut q = self.shared.0.lock().unwrap();
            q.muted = muted;
            if muted {
                q.buf.clear();
            }
        }
    }

    impl Drop for Player {
        fn drop(&mut self) {
            {
                let mut q = self.shared.0.lock().unwrap();
                q.stopping = true;
                q.buf.clear();
            }
            self.shared.1.notify_all();
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }

    fn play_loop(shared: &(Mutex<PlayQueue>, Condvar)) {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            loop {
                if shared.0.lock().unwrap().stopping {
                    break;
                }
                if let Err(err) = run_play_once(shared) {
                    if !shared.0.lock().unwrap().stopping {
                        log::warn("audio", format!("playback reset: {err}"));
                        thread::sleep(Duration::from_millis(500));
                    }
                }
            }
            CoUninitialize();
        }
    }

    unsafe fn run_play_once(shared: &(Mutex<PlayQueue>, Condvar)) -> windows::core::Result<()> {
        unsafe {
            let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let wfx = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_PCM as u16,
                nChannels: CHANNELS,
                nSamplesPerSec: SAMPLE_RATE,
                nAvgBytesPerSec: SAMPLE_RATE * CHANNELS as u32 * 2,
                nBlockAlign: CHANNELS * 2,
                wBitsPerSample: 16,
                cbSize: 0,
            };
            let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 1_000_000, 0, &wfx, None)?;
            let buffer_frames = client.GetBufferSize()?;
            let render: IAudioRenderClient = client.GetService()?;
            client.Start()?;
            log::info("audio", format!("WASAPI playback started (48 kHz stereo i16, buf={buffer_frames} frames)"));

            loop {
                let padding = client.GetCurrentPadding()?;
                let avail = buffer_frames.saturating_sub(padding) as usize;
                let mut to_write = Vec::new();
                {
                    let mut q = shared.0.lock().unwrap();
                    if q.stopping {
                        break;
                    }
                    let want_frames = avail.min(q.buf.len() / 4);
                    if want_frames > 0 {
                        to_write.extend(q.buf.drain(..want_frames * 4));
                    } else {
                        let _ = shared.1.wait_timeout(q, Duration::from_millis(12)).unwrap();
                        continue;
                    }
                }
                let frames = (to_write.len() / 4) as u32;
                if frames > 0 {
                    let dst = render.GetBuffer(frames)?;
                    std::ptr::copy_nonoverlapping(to_write.as_ptr(), dst, to_write.len());
                    render.ReleaseBuffer(frames, 0)?;
                }
            }
            let _ = client.Stop();
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_and_resamples_pcm() {
        let mut raw = Vec::new();
        // 441 帧 44.1 kHz 立体声 float32 (10 ms)
        for i in 0..441 {
            let v = (i as f32 / 441.0).sin() * 0.5;
            raw.extend_from_slice(&v.to_le_bytes());
            raw.extend_from_slice(&(-v).to_le_bytes());
        }
        let mut out = Vec::new();
        to_stereo_48k_i16(44_100, 2, true, &raw, &mut out);
        assert_eq!(out.len(), 480 * 4);
        assert!(!is_silent_pcm(&out));
        assert!(is_silent_pcm(&vec![0u8; 64]));
    }

    #[test]
    fn adpcm_round_trip_compresses_4x_with_high_fidelity() {
        let mut pcm = Vec::with_capacity(CHUNK_BYTES);
        for i in 0..(CHUNK_BYTES / 4) {
            let t = i as f32 / SAMPLE_RATE as f32;
            let l = ((t * 440.0 * std::f32::consts::TAU).sin() * 16000.0) as i16;
            let r = ((t * 880.0 * std::f32::consts::TAU).sin() * 14000.0) as i16;
            pcm.extend_from_slice(&l.to_le_bytes());
            pcm.extend_from_slice(&r.to_le_bytes());
        }
        let encoded = adpcm_encode(&pcm);
        assert_eq!(encoded.len(), 8 + (CHUNK_BYTES / 4 - 1));
        assert!(encoded.len() * 3 < pcm.len());
        let decoded = adpcm_decode(&encoded);
        assert_eq!(decoded.len(), pcm.len());
        // 验证均方根误差远低于信号幅度
        let mut err_sq = 0.0f64;
        let mut sig_sq = 0.0f64;
        for (a, b) in pcm.chunks_exact(2).zip(decoded.chunks_exact(2)) {
            let x = i16::from_le_bytes([a[0], a[1]]) as f64;
            let y = i16::from_le_bytes([b[0], b[1]]) as f64;
            err_sq += (x - y).powi(2);
            sig_sq += x.powi(2);
        }
        let snr_db = 10.0 * (sig_sq / err_sq.max(1.0)).log10();
        assert!(snr_db > 25.0, "expected ADPCM SNR > 25 dB, got {snr_db:.1} dB");
    }
}
