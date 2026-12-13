use super::{MAX_PIXELS, VideoFrame, av, check, dimensions, null, null_mut};
use crate::frame::Frame;
use anyhow::{Result, ensure};
use av::AVPixelFormat::{AV_PIX_FMT_BGR24, AV_PIX_FMT_YUV420P};

pub struct Scaler {
    context: *mut av::SwsContext,
    previous: Option<Frame>,
    held: Option<Frame>,
}

impl Default for Scaler {
    fn default() -> Self {
        Self {
            context: null_mut(),
            previous: None,
            held: None,
        }
    }
}
impl Drop for Scaler {
    fn drop(&mut self) {
        if !self.context.is_null() {
            unsafe {
                av::sws_freeContext(self.context);
            }
        }
    }
}

impl Scaler {
    fn context(
        &mut self,
        [w, h]: [usize; 2],
        format: av::AVPixelFormat,
        [out_w, out_h]: [usize; 2],
        target: av::AVPixelFormat,
    ) -> Result<()> {
        let mode = if (w, h) == (out_w, out_h) {
            av::SwsFlags::SWS_BILINEAR
        } else {
            av::SwsFlags::SWS_AREA
        };
        self.context = unsafe {
            av::sws_getCachedContext(
                self.context,
                w as i32,
                h as i32,
                format,
                out_w as i32,
                out_h as i32,
                target,
                mode as i32,
                null_mut(),
                null_mut(),
                null(),
            )
        };
        ensure!(!self.context.is_null(), "Cannot convert video pixels");
        Ok(())
    }

    pub fn bgr(&mut self, frame: &VideoFrame, limit: usize) -> Result<Frame> {
        let [w, h] = frame.size();
        self.resize(frame, dimensions(w, h, limit).unwrap_or([w, h]))
    }

    fn buffer(&mut self, [w, h]: [usize; 2], stride: usize) -> Vec<u8> {
        let last = self.previous.take();
        let held = self.held.take();
        let available = if last
            .as_ref()
            .is_some_and(|f| f.w == w && f.h == h && f.is_shared())
        {
            self.held = last;
            held
        } else {
            last
        };
        let mut bytes = available
            .and_then(Frame::take_pixels)
            .filter(|v| v.capacity() >= stride * h + 64 && v.capacity() <= stride * h * 2 + 64)
            .unwrap_or_default();
        bytes.resize(stride * h + 64, 0);
        bytes
    }

    pub fn resize(&mut self, src: &VideoFrame, size: [usize; 2]) -> Result<Frame> {
        let [w, h] = size;
        ensure!(
            w > 0 && h > 0 && w.saturating_mul(h) <= MAX_PIXELS as usize,
            "Invalid video frame size"
        );
        let stride = (w * 3).next_multiple_of(64);
        let mut bytes = self.buffer(size, stride);
        let f = unsafe { &*src.0 };
        if f.format == AV_PIX_FMT_YUV420P as i32 {
            self.context(src.size(), AV_PIX_FMT_YUV420P, size, AV_PIX_FMT_BGR24)?;
            let planes = [bytes.as_mut_ptr(), null_mut(), null_mut(), null_mut()];
            let lines = [stride as i32, 0, 0, 0];
            let rows = unsafe {
                av::sws_scale(
                    self.context,
                    f.data.as_ptr().cast(),
                    f.linesize.as_ptr(),
                    0,
                    f.height,
                    planes.as_ptr(),
                    lines.as_ptr(),
                )
            };
            ensure!(check(rows)? == h as i32, "Incomplete video frame");
        } else {
            let target = VideoFrame::image(w, h, AV_PIX_FMT_BGR24)?;
            let ctx = Scaler {
                context: unsafe { av::sws_alloc_context() },
                previous: None,
                held: None,
            };
            ensure!(!ctx.context.is_null(), "Cannot convert video pixels");
            unsafe {
                (*ctx.context).flags = av::SwsFlags::SWS_AREA as u32;
                (*ctx.context).threads = 1;
                check(av::sws_scale_frame(ctx.context, target.0, src.0))?;
                let output = &*target.0;
                ensure!(output.linesize[0] >= w as i32 * 3, "Invalid video stride");
                for y in 0..h {
                    let row = output.data[0].add(y * output.linesize[0] as usize);
                    std::ptr::copy_nonoverlapping(row, bytes.as_mut_ptr().add(y * stride), w * 3);
                }
            }
        }
        bytes.truncate(stride * h);
        let frame = Frame::rows(w, h, stride, bytes)?;
        self.previous = Some(frame.clone());
        Ok(frame)
    }
}

impl Scaler {
    pub(super) fn yuv(
        &mut self,
        source: &Frame,
        input: &mut VideoFrame,
        target: &mut VideoFrame,
    ) -> Result<()> {
        let size = [source.w, source.h];
        ensure!(
            size == input.size() && size == target.size(),
            "Video dimensions changed"
        );
        self.context(size, AV_PIX_FMT_BGR24, size, AV_PIX_FMT_YUV420P)?;
        unsafe {
            check(av::av_frame_make_writable(input.0))?;
            check(av::av_frame_make_writable(target.0))?;
            let src = &mut *input.0;
            let dst = &mut *target.0;
            ensure!(
                src.linesize[0] >= source.w as i32 * 3,
                "Invalid video stride"
            );
            for y in 0..source.h {
                let line = src.data[0].add(y * src.linesize[0] as usize);
                std::ptr::copy_nonoverlapping(source.row(y).as_ptr(), line, source.w * 3);
            }
            let rows = av::sws_scale(
                self.context,
                src.data.as_ptr().cast(),
                src.linesize.as_ptr(),
                0,
                src.height,
                dst.data.as_ptr(),
                dst.linesize.as_ptr(),
            );
            ensure!(check(rows)? == dst.height, "Incomplete video frame");
        }
        Ok(())
    }
}
