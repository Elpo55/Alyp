use std::{error::Error, fs};

fn prepare_portraits() -> Result<(), Box<dyn Error>> {
    const EDGE: u32 = 256;
    let folder = "../out/brawlers";
    println!("cargo:rerun-if-changed={folder}");
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "png") || !entry.file_type()?.is_file() {
            continue;
        }
        let (width, height) = image::image_dimensions(&path)?;
        if width.max(height) > EDGE {
            image::open(&path)?
                .resize(EDGE, EDGE, image::imageops::FilterType::Lanczos3)
                .save(&path)?;
        }
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    prepare_portraits()?;
    let icon = "../out/brand.png";
    println!("cargo:rerun-if-changed={icon}");
    let image = image::open(icon)?;
    if image.as_rgba8().is_none() {
        image.into_rgba8().save(icon)?;
    }
    tauri_build::build();
    Ok(())
}
