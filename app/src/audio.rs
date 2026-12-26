//! 远程声音同步：Windows 上用 WASAPI 环回采集系统声音，并在观看端通过 WASAPI 播放。
//! 统一传输 48 kHz 立体声 16-bit PCM（每包约 20 ms / 3.8 KB，静音自动省略）。

pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: u16 = 2;
/// 每包 20 ms 立体声 16-bit PCM = 960 帧 = 3840 字节。
pub const CHUNK_BYTES: usize = (SAMPLE_RATE as usize / 50) * CHANNELS as usize * 2;
/// 播放端最多缓存 160 ms，网络卡顿时丢弃最旧声音，避免音画越拖越慢。
#[cfg(windows)]
const MAX_BUFFER_BYTES: usize = CHUNK_BYTES * 8;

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

#[cfg(not(windows))]
pub struct Capturer;
#[cfg(not(windows))]
impl Capturer {
    pub fn start(_send: impl Fn(&[u8]) + Send + 'static) -> Self {
        Self
    }
}

#[cfg(not(windows))]
pub struct Player;
#[cfg(not(windows))]
impl Player {
    pub fn start() -> Self {
        Self
    }
    pub fn push(&self, _pcm: &[u8]) {}
    pub fn set_muted(&self, _muted: bool) {}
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
        pub fn start(send: impl Fn(&[u8]) + Send + 'static) -> Self {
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
}
