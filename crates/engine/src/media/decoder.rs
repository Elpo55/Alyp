use super::{AGAIN, Codec, Packet, Paths, VideoFrame, av, check, load, null, null_mut};
use anyhow::{Result, ensure};

pub(super) struct Decoder {
    codec: Codec,
}

impl Decoder {
    pub(super) fn new(id: av::AVCodecID, parameters: *const av::AVCodecParameters) -> Result<Self> {
        unsafe {
            let decoder = av::avcodec_find_decoder(id);
            let codec = Codec::new(decoder)?;
            if !parameters.is_null() {
                check(av::avcodec_parameters_to_context(codec.0, parameters))?;
            }
            check(av::avcodec_open2(codec.0, decoder, null_mut()))?;
            Ok(Self { codec })
        }
    }
    pub(super) fn send(&mut self, packet: Option<&Packet>) -> Result<()> {
        unsafe {
            check(av::avcodec_send_packet(
                self.codec.0,
                packet.map_or(null(), |p| p.0),
            ))?;
        }
        Ok(())
    }
    pub(super) fn next(&mut self) -> Result<Option<VideoFrame>> {
        let frame = VideoFrame::new()?;
        match unsafe { av::avcodec_receive_frame(self.codec.0, frame.0) } {
            AGAIN | av::AVERROR_EOF => Ok(None),
            code => {
                check(code)?;
                Ok(Some(frame))
            }
        }
    }
}

pub struct H264 {
    decoder: Decoder,
    packet: Packet,
    parser: *mut av::AVCodecParserContext,
    buffer: Vec<u8>,
}

impl Drop for H264 {
    fn drop(&mut self) {
        unsafe {
            av::av_parser_close(self.parser);
        }
    }
}

impl H264 {
    pub fn new(paths: &Paths) -> Result<Self> {
        load(paths)?;
        let id = av::AVCodecID::AV_CODEC_ID_H264;
        let decoder = Decoder::new(id, null())?;
        let packet = Packet::new()?;
        let parser = unsafe { av::av_parser_init(id as i32) };
        ensure!(!parser.is_null(), "Cannot load the H.264 parser");
        Ok(Self {
            decoder,
            parser,
            packet,
            buffer: vec![0; 65536 + av::AV_INPUT_BUFFER_PADDING_SIZE as usize],
        })
    }

    fn drain(&mut self, callback: &mut impl FnMut(VideoFrame) -> Result<()>) -> Result<()> {
        while let Some(frame) = self.decoder.next()? {
            callback(frame)?;
        }
        Ok(())
    }

    pub fn read(
        &mut self,
        stream: &mut impl std::io::Read,
        cancel: &crate::cancel::Cancel,
        mut callback: impl FnMut(VideoFrame) -> Result<()>,
    ) -> Result<bool> {
        let size = stream.read(&mut self.buffer[..65536])?;
        cancel.check()?;
        self.buffer[size..size + av::AV_INPUT_BUFFER_PADDING_SIZE as usize].fill(0);
        let mut start = 0;
        loop {
            unsafe {
                let p = self.packet.0;
                let taken = check(av::av_parser_parse2(
                    self.parser,
                    self.decoder.codec.0,
                    &mut (*p).data,
                    &mut (*p).size,
                    self.buffer.as_ptr().add(start),
                    (size - start) as i32,
                    av::AV_NOPTS_VALUE,
                    av::AV_NOPTS_VALUE,
                    -1,
                ))? as usize;
                ensure!(
                    taken <= size - start && (size == 0 || taken > 0 || (*p).size > 0),
                    "Invalid Android video packet"
                );
                if (*p).size > 0 {
                    self.decoder.send(Some(&self.packet))?;
                    av::av_packet_unref(p);
                    self.drain(&mut callback)?;
                }
                start += taken;
            }
            if start == size {
                break;
            }
        }
        if size == 0 {
            self.decoder.send(None)?;
            self.drain(&mut callback)?;
        }
        Ok(size != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{cancel::Cancel, media::Scaler, test_support};

    #[test]
    #[ignore = "requires cargo xtask prepare"]
    fn streams_color_bars_and_preserves_frame_order() -> Result<()> {
        for (limit, size) in [(0, [1578, 900]), (960, [960, 548])] {
            let mut parser = H264::new(&test_support::resources())?;
            let mut scaler = Scaler::default();
            let mut stream = &include_bytes!("../../tests/fixtures/stripes.h264")[..];
            let mut count = 0;
            let mut last = None::<crate::frame::Frame>;
            let mut addresses = [None; 2];
            let cancel = Cancel::default();
            while parser.read(&mut stream, &cancel, |frame| {
                let bgr = scaler.bgr(&frame, limit)?;
                assert_eq!([bgr.w, bgr.h], size);
                let address = bgr.row(0).as_ptr() as usize;
                let slot = &mut addresses[count as usize % 2];
                assert_eq!(*slot.get_or_insert(address), address);
                if let Some(previous) = &last {
                    let pixel = previous.row(previous.h / 2)[60];
                    assert!(pixel.abs_diff(32 + (count - 1) * 5) <= 6);
                    assert_ne!(previous.row(0).as_ptr() as usize, address);
                }
                let check = |y: usize, pixel: [u8; 3]| {
                    let actual = &bgr.row(y)[60..63];
                    assert!(
                        actual.iter().zip(pixel).all(|(&a, b)| a.abs_diff(b) <= 6),
                        "frame {count}, row {y}: {actual:?} vs {pixel:?}"
                    );
                };
                check(50, [200, 70, 30]);
                check(bgr.h / 2, [32 + count * 5; 3]);
                check(bgr.h - 50, [20, 70, 210]);
                last = Some(bgr);
                count += 1;
                Ok(())
            })? {}
            assert_eq!(count, 36);
        }
        Ok(())
    }
}
