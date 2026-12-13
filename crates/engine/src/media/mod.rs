mod decoder;
mod file;
mod scale;
use crate::paths::Paths;
use anyhow::{Result, bail, ensure};
pub use decoder::H264;
pub use file::{VideoReader, VideoWriter};
pub use scale::Scaler;
use std::ffi::CStr;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use valle_ffmpeg_sys::{abi8 as av, runtime};

const MAX_PIXELS: i64 = 8192 * 4320;
const AGAIN: i32 = -libc::EAGAIN;

pub fn load(paths: &Paths) -> Result<()> {
    static LOADED: OnceLock<Result<(), String>> = OnceLock::new();
    let result = LOADED.get_or_init(|| {
        let open = || -> Result<()> {
            runtime::set_directory(paths.libraries())?;
            let active = runtime::load()?;
            ensure!(
                active.version == runtime::Version::V8,
                "Alyp needs the bundled FFmpeg 8 libraries"
            );
            unsafe {
                av::av_log_set_level(av::AV_LOG_ERROR);
            }
            Ok(())
        };
        open().map_err(|e| format!("Cannot load the video runtime. {e}"))
    });
    if let Err(message) = result {
        bail!("{message}");
    }
    Ok(())
}

pub fn dimensions(w: usize, h: usize, limit: usize) -> Option<[usize; 2]> {
    if limit == 0 || w.max(h) <= limit {
        return None;
    }
    let scale = (limit / 2) as f64 / w.max(h) as f64;
    Some([w, h].map(|n| 2 * ((n as f64 * scale).round_ties_even() as usize).max(1)))
}

fn check(code: i32) -> Result<i32> {
    if code < 0 {
        let mut buf = [0; 160];
        unsafe {
            av::av_strerror(code, buf.as_mut_ptr(), buf.len());
            let text = CStr::from_ptr(buf.as_ptr()).to_string_lossy();
            bail!("Video error ({code}) {text}");
        }
    }
    Ok(code)
}

struct Packet(*mut av::AVPacket);
impl Packet {
    fn new() -> Result<Self> {
        let p = unsafe { av::av_packet_alloc() };
        ensure!(!p.is_null(), "Cannot allocate video packet");
        Ok(Self(p))
    }
}
impl Drop for Packet {
    fn drop(&mut self) {
        unsafe { av::av_packet_free(&mut self.0) }
    }
}

struct Codec(*mut av::AVCodecContext);
impl Codec {
    fn new(codec: *const av::AVCodec) -> Result<Self> {
        ensure!(!codec.is_null(), "No matching video codec");
        let p = unsafe { av::avcodec_alloc_context3(codec) };
        ensure!(!p.is_null(), "Cannot allocate video codec");
        unsafe {
            (*p).max_pixels = MAX_PIXELS;
            (*p).thread_count = 1;
        }
        Ok(Self(p))
    }
}
impl Drop for Codec {
    fn drop(&mut self) {
        unsafe { av::avcodec_free_context(&mut self.0) }
    }
}

pub struct VideoFrame(*mut av::AVFrame);

unsafe impl Send for VideoFrame {}

impl VideoFrame {
    fn new() -> Result<Self> {
        let p = unsafe { av::av_frame_alloc() };
        ensure!(!p.is_null(), "Cannot allocate video frame");
        Ok(Self(p))
    }
    fn image(w: usize, h: usize, format: av::AVPixelFormat) -> Result<Self> {
        ensure!(
            w > 0 && h > 0 && w.saturating_mul(h) <= MAX_PIXELS as usize,
            "Invalid video frame size"
        );
        let frame = Self::new()?;
        unsafe {
            (*frame.0).width = w as i32;
            (*frame.0).height = h as i32;
            (*frame.0).format = format as i32;
            check(av::av_frame_get_buffer(frame.0, 64))?;
        }
        Ok(frame)
    }
    pub fn size(&self) -> [usize; 2] {
        unsafe { [(*self.0).width as usize, (*self.0).height as usize] }
    }
}
impl Drop for VideoFrame {
    fn drop(&mut self) {
        unsafe { av::av_frame_free(&mut self.0) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_reduce_the_long_edge_and_round_to_even() {
        assert_eq!(dimensions(1920, 1080, 960), Some([960, 540]));
        assert_eq!(dimensions(640, 1280, 753), Some([376, 752]));
        assert_eq!(dimensions(800, 450, 960), None);
    }
    #[test]
    #[ignore = "requires local FFmpeg runtime"]
    fn bundled_video_is_loadable() -> Result<()> {
        let _ = H264::new(&crate::test_support::resources())?;
        Ok(())
    }
}
