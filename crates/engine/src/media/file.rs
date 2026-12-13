use super::{
    AGAIN, Codec, Packet, Paths, Scaler, VideoFrame, av, check, decoder::Decoder, load, null,
    null_mut,
};
use crate::frame::Frame;
use anyhow::{Context, Result, bail, ensure};
use std::ffi::CString;
use std::path::Path;

struct Source(*mut av::AVFormatContext);

impl Drop for Source {
    fn drop(&mut self) {
        unsafe { av::avformat_close_input(&mut self.0) }
    }
}

fn as_seconds(r: av::AVRational) -> Option<f64> {
    (r.num > 0 && r.den > 0).then(|| r.num as f64 / r.den as f64)
}

pub struct VideoReader {
    source: Source,
    decoder: Decoder,
    packet: Packet,
    track: i32,
    scale: Scaler,
    finished: bool,
    previous: Option<f64>,
    timestamped: bool,
    base: f64,
    pub fps: f64,
}

impl VideoReader {
    pub fn open(paths: &Paths, file: &Path) -> Result<Self> {
        load(paths)?;
        ensure!(file.is_file(), "Choose a regular file");
        let absolute = dunce::canonicalize(file)?;
        let name = CString::new(absolute.to_str().context("Invalid video path")?)?;
        unsafe {
            let mut source = Source(null_mut());
            check(av::avformat_open_input(
                &mut source.0,
                name.as_ptr(),
                null(),
                null_mut(),
            ))?;
            check(av::avformat_find_stream_info(source.0, null_mut()))?;
            let ic = &mut *source.0;
            ensure!(
                !ic.streams.is_null() && ic.nb_streams != 0,
                "No video track"
            );
            let streams = std::slice::from_raw_parts(ic.streams, ic.nb_streams as usize);
            let video = streams
                .iter()
                .copied()
                .find(|&s| (*(*s).codecpar).codec_type == av::AVMediaType::AVMEDIA_TYPE_VIDEO)
                .context("No video track")?;
            let track = (*video).index;
            let params = (*video).codecpar;
            let decoder = Decoder::new((*params).codec_id, params)?;
            let fps = as_seconds((*video).avg_frame_rate).unwrap_or(25.);
            let base = as_seconds((*video).time_base).unwrap_or(1. / fps);
            Ok(Self {
                source,
                decoder,
                packet: Packet::new()?,
                track,
                scale: Scaler::default(),
                finished: false,
                previous: None,
                timestamped: false,
                base,
                fps,
            })
        }
    }

    pub fn timestamped(&self) -> bool {
        self.timestamped
    }

    pub fn read(&mut self) -> Result<Option<(f64, Frame)>> {
        loop {
            if let Some(frame) = self.decoder.next()? {
                let pts = unsafe { (*frame.0).pts };
                self.timestamped = pts != av::AV_NOPTS_VALUE;
                let mut stamp = if !self.timestamped {
                    self.previous.map_or(0., |p| p + 1. / self.fps)
                } else {
                    pts as f64 * self.base
                };
                if let Some(previous) = self.previous {
                    stamp = stamp.max(previous);
                }
                self.previous = Some(stamp);
                return Ok(Some((stamp, self.scale.bgr(&frame, 0)?)));
            }
            if self.finished {
                return Ok(None);
            }
            loop {
                let result = unsafe { av::av_read_frame(self.source.0, self.packet.0) };
                if result == av::AVERROR_EOF {
                    self.decoder.send(None)?;
                    self.finished = true;
                    break;
                }
                check(result)?;
                let matching = unsafe { (*self.packet.0).stream_index == self.track };
                if matching {
                    self.decoder.send(Some(&self.packet))?;
                }
                unsafe {
                    av::av_packet_unref(self.packet.0);
                }
                if matching {
                    break;
                }
            }
        }
    }
}

struct Sink(*mut av::AVFormatContext);

impl Sink {
    fn close(&mut self) -> Result<()> {
        if !self.0.is_null() {
            unsafe {
                if !(*self.0).pb.is_null() {
                    check(av::avio_closep(&mut (*self.0).pb))?;
                }
            }
        }
        Ok(())
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        let _ = self.close();
        unsafe {
            av::avformat_free_context(self.0);
        }
    }
}

pub struct VideoWriter {
    sink: Sink,
    codec: Codec,
    stream: *mut av::AVStream,
    packet: Packet,
    source: VideoFrame,
    yuv: VideoFrame,
    scale: Scaler,
    pts: i64,
}

impl VideoWriter {
    pub fn new(paths: &Paths, path: &Path, [w, h]: [usize; 2], fps: f64) -> Result<Self> {
        load(paths)?;
        ensure!(fps.is_finite() && fps > 0., "Invalid frame rate");
        let extension = path
            .extension()
            .and_then(|v| v.to_str())
            .unwrap_or_default();
        let kind = match extension.to_ascii_lowercase().as_str() {
            "mp4" | "m4v" => c"mp4",
            "mkv" => c"matroska",
            "mov" => c"mov",
            "avi" => c"avi",
            _ => bail!("Choose an MP4, MOV, MKV or AVI file"),
        };
        let absolute = std::path::absolute(path)?;
        let name = CString::new(absolute.to_str().context("Invalid output path")?)?;
        let source = VideoFrame::image(w, h, av::AVPixelFormat::AV_PIX_FMT_BGR24)?;
        let yuv = VideoFrame::image(w, h, av::AVPixelFormat::AV_PIX_FMT_YUV420P)?;
        unsafe {
            let mut sink = Sink(null_mut());
            check(av::avformat_alloc_output_context2(
                &mut sink.0,
                null(),
                kind.as_ptr(),
                name.as_ptr(),
            ))?;
            ensure!(!sink.0.is_null(), "Cannot open video output");
            let encoder = av::avcodec_find_encoder(av::AVCodecID::AV_CODEC_ID_MPEG4);
            let codec = Codec::new(encoder)?;
            let stream = av::avformat_new_stream(sink.0, null());
            ensure!(!stream.is_null(), "Cannot create video stream");
            let ctx = &mut *codec.0;
            ctx.width = w as i32;
            ctx.height = h as i32;
            ctx.pix_fmt = av::AVPixelFormat::AV_PIX_FMT_YUV420P;
            ctx.time_base = av::AVRational { num: 1, den: 1000 };
            ctx.framerate = av::av_d2q(fps, 1_000_000);
            (*stream).time_base = ctx.time_base;
            (*stream).avg_frame_rate = ctx.framerate;
            if (*(*sink.0).oformat).flags & av::AVFMT_GLOBALHEADER != 0 {
                ctx.flags |= av::AV_CODEC_FLAG_GLOBAL_HEADER as i32;
            }
            check(av::avcodec_open2(codec.0, encoder, null_mut()))?;
            check(av::avcodec_parameters_from_context(
                (*stream).codecpar,
                codec.0,
            ))?;
            check(av::avio_open(
                &mut (*sink.0).pb,
                name.as_ptr(),
                av::AVIO_FLAG_WRITE,
            ))?;
            check(av::avformat_write_header(sink.0, null_mut()))?;
            Ok(Self {
                sink,
                codec,
                stream,
                packet: Packet::new()?,
                source,
                yuv,
                scale: Scaler::default(),
                pts: -1,
            })
        }
    }

    pub fn size(&self) -> [usize; 2] {
        self.source.size()
    }

    fn mux(&mut self, finish: bool) -> Result<()> {
        unsafe {
            check(av::avcodec_send_frame(
                self.codec.0,
                if finish { null() } else { self.yuv.0 },
            ))?;
            loop {
                let p = self.packet.0;
                match av::avcodec_receive_packet(self.codec.0, p) {
                    AGAIN | av::AVERROR_EOF => return Ok(()),
                    code => {
                        check(code)?;
                    }
                }
                av::av_packet_rescale_ts(p, (*self.codec.0).time_base, (*self.stream).time_base);
                (*p).stream_index = (*self.stream).index;
                check(av::av_interleaved_write_frame(self.sink.0, p))?;
            }
        }
    }

    pub fn write(&mut self, elapsed: f64, frame: &Frame) -> Result<()> {
        ensure!(elapsed.is_finite(), "Invalid video timestamp");
        self.scale.yuv(frame, &mut self.source, &mut self.yuv)?;
        let pts = (elapsed * 1000.).round_ties_even() as i64;
        self.pts = pts.max(
            self.pts
                .checked_add(1)
                .context("Video timestamp overflow")?,
        );
        unsafe {
            (*self.yuv.0).pts = self.pts;
        }
        self.mux(false)
    }

    pub fn finish(mut self) -> Result<()> {
        self.mux(true)?;
        unsafe {
            check(av::av_write_trailer(self.sink.0))?;
        }
        self.sink.close()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires local FFmpeg runtime"]
    fn export_preserves_variable_frame_timing() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let paths = crate::test_support::resources();
        let video = directory.path().join("test é.mp4");
        let mut writer = VideoWriter::new(&paths, &video, [352, 196], 30.)?;
        let times = [0., 0.035, 0.07, 0.405, 1.];
        for (i, &time) in times.iter().enumerate() {
            let color = 32 * i as u8;
            let frame = Frame::bgr(352, 196, vec![color; 352 * 196 * 3])?;
            writer.write(time, &frame)?;
        }
        writer.finish()?;
        let mut reader = VideoReader::open(&paths, &video)?;
        for (i, &time) in times.iter().enumerate() {
            let (stamp, f) = reader.read()?.unwrap();
            assert!(reader.timestamped());
            assert!((stamp - time).abs() < 0.001);
            assert_eq!([f.w, f.h], [352, 196]);
            assert!(f.row(12)[52].abs_diff(i as u8 * 32) <= 4);
        }
        assert!(reader.read()?.is_none());
        Ok(())
    }
}
