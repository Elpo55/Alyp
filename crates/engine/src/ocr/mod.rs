mod boxes;
mod crop;
mod model;
mod reader;
pub mod words;
pub use reader::Reader;
pub use words::Word;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        frame::{Frame, Rect},
        runtime::Provider,
        test_support,
    };
    use anyhow::Result;
    use sha2::{Digest, Sha256};

    #[derive(serde::Deserialize)]
    struct Sample {
        boxes: Vec<boxes::Quad>,
        crops: Vec<String>,
        words: Vec<Word>,
    }

    fn samples() -> Result<Vec<(Frame, Sample)>> {
        let rows: Vec<Sample> =
            serde_json::from_str(include_str!("../../tests/fixtures/ocr.json"))?;
        let image = test_support::training()?;
        let mut frames = vec![
            image.resize(1100, 645),
            image.resize(960, 540),
            image
                .view(Rect {
                    x: 0,
                    y: 30,
                    w: 1080,
                    h: 440,
                })
                .resize(736, 288),
        ];
        for file in [
            "loading_logo.png",
            "result-victory.png",
            "exit_match_making.png",
            "result-first.png",
            "trophy_continue.png",
            "daily_wins.png",
        ] {
            let image = Frame::read(&test_support::source().join("assets/menus").join(file))?;
            let source = if image.h < 125 {
                image.resize(2 * image.w, 2 * image.h)
            } else {
                image
            };
            frames.push(source.padded(24, 24));
        }
        assert_eq!(frames.len(), rows.len());
        Ok(frames.into_iter().zip(rows).collect())
    }

    #[test]
    fn text_crops_match_the_reference_pixels() -> Result<()> {
        for (frame, sample) in samples()? {
            assert_eq!(sample.boxes.len(), sample.crops.len());
            for (bounds, hash) in sample.boxes.iter().zip(sample.crops) {
                let actual = crop::crop(&frame, *bounds)?.copy_pixels();
                assert_eq!(format!("{:x}", Sha256::digest(actual)), hash, "{bounds:?}");
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires cargo xtask prepare"]
    fn reference_ocr() -> Result<()> {
        let runtime = test_support::runtime()?;
        let samples = samples()?;
        let mut detector = model::Engine::new(&runtime, Provider::Cpu, 3, true)?;
        for (image, sample) in &samples {
            assert_eq!(detector.regions(image)?, sample.boxes);
        }
        drop(detector);
        for provider in [Provider::Cpu, Provider::DirectML] {
            if provider == Provider::DirectML && !test_support::test_directml() {
                continue;
            }
            let mut reader = Reader::new(runtime.clone(), 3);
            reader.use_provider(provider);
            for (i, (frame, sample)) in samples.iter().enumerate() {
                let words = reader.read(frame)?;
                assert_eq!(reader.provider(), provider);
                assert_eq!(sample.words.len(), words.len(), "{provider:?} sample {i}");
                for (a, b) in sample.words.iter().zip(words.iter()) {
                    assert_eq!(a.text, b.text, "{provider:?} sample {i}");
                    assert!(
                        a.point
                            .iter()
                            .zip(b.point)
                            .all(|(x, y)| (x - y).abs() < 0.00001)
                    );
                }
                assert!(std::sync::Arc::ptr_eq(&words, &reader.read(frame)?));
            }
        }
        Ok(())
    }
}
