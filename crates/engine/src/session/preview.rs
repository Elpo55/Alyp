use crate::{
    frame::Frame,
    overlay::{PREVIEW, render},
    settings::Point,
    vision::Detection,
};
use anyhow::Result;
use once_cell::sync::OnceCell;
use std::sync::Arc;

pub(super) struct Picture {
    pub frame: Frame,
    pub objects: Vec<Detection>,
    pub path: Vec<Point>,
    pub aim: Option<Point>,
}

#[derive(Default)]
struct Encoded {
    full: OnceCell<Arc<[u8]>>,
    preview: OnceCell<Arc<[u8]>>,
}

#[derive(Clone)]
pub(super) struct Preview {
    picture: Option<Arc<Picture>>,
    encoded: Arc<Encoded>,
    compact: bool,
}

impl Preview {
    pub fn new(picture: Picture) -> Self {
        let compact = picture.frame.w > PREVIEW[0] || picture.frame.h > PREVIEW[1];
        Self {
            picture: Some(Arc::new(picture)),
            encoded: Arc::default(),
            compact,
        }
    }

    pub fn matches(&self, new: &Picture) -> bool {
        if Arc::strong_count(&self.encoded) == 1
            && self.encoded.preview.get().is_none()
            && self.encoded.full.get().is_none()
        {
            return false;
        }
        self.picture.as_ref().is_some_and(|p| {
            p.objects == new.objects
                && p.aim == new.aim
                && p.path == new.path
                && p.frame.equals(&new.frame)
        })
    }

    pub fn image(&self, compact: bool) -> Result<Arc<[u8]>> {
        let small = compact && self.compact;
        let slot = if small {
            &self.encoded.preview
        } else {
            &self.encoded.full
        };
        slot.get_or_try_init(|| -> Result<_> {
            let p = self
                .picture
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("No saved frame"))?;
            let frame = render(
                &p.frame,
                &p.objects,
                &p.path,
                p.aim,
                small.then_some(PREVIEW),
            )?;
            frame.jpeg(78)
        })
        .cloned()
    }

    pub fn compress(&mut self) -> Result<()> {
        self.image(true)?;
        self.image(false)?;
        self.picture = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::Barrier, thread};

    fn plain(w: usize, h: usize) -> Result<Picture> {
        Ok(Picture {
            frame: Frame::bgr(w, h, vec![139; w * h * 3])?,
            objects: Vec::new(),
            path: Vec::new(),
            aim: None,
        })
    }

    #[test]
    fn concurrent_reads_share_the_jpeg_and_release_inactive_pixels() -> Result<()> {
        let picture = plain(1600, 900)?;
        let pixels = picture.frame.downgrade();
        let mut preview = Preview::new(picture);
        let gate = Barrier::new(4);
        let images = thread::scope(|scope| {
            let jobs: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        gate.wait();
                        preview.image(true)
                    })
                })
                .collect();
            jobs.into_iter()
                .map(|job| job.join().unwrap())
                .collect::<Result<Vec<_>>>()
        })?;
        let small = &images[0];
        assert!(images.iter().all(|p| Arc::ptr_eq(small, p)));
        let thumbnail = Frame::decode(small)?;
        assert_eq!([thumbnail.w, thumbnail.h], PREVIEW);
        let mut copy = plain(1600, 900)?;
        assert!(preview.matches(&copy));
        copy.aim = Some([0.3, 0.6]);
        assert!(!preview.matches(&copy));
        assert!(pixels.matches(&copy.frame));
        preview.compress()?;
        assert!(!pixels.matches(&copy.frame));
        assert!(Arc::ptr_eq(&preview.image(true)?, small));
        let full = Frame::decode(&preview.image(false)?)?;
        assert_eq!([full.w, full.h], [1600, 900]);
        Ok(())
    }

    #[test]
    fn small_frames_use_a_single_jpeg() -> Result<()> {
        let preview = Preview::new(plain(320, 180)?);
        assert!(Arc::ptr_eq(&preview.image(true)?, &preview.image(false)?));
        Ok(())
    }
}
