//! Packs the fonts that come with Medu, which makes programs with Medu in them
//! about 1.4 MB smaller.

use std::io::Write;
use std::path::Path;
use std::{env, error::Error, fs};

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=fonts");
    if env::var_os("CARGO_FEATURE_BUNDLED_FONTS").is_none() {
        return Ok(());
    }
    let out = env::var("OUT_DIR")?;
    for file in fs::read_dir("fonts")? {
        let path = file?.path();
        let is_font = |e: &std::ffi::OsStr| e == "otf" || e == "ttf";
        let (true, Some(name)) = (path.extension().is_some_and(is_font), path.file_name()) else {
            continue;
        };
        let level = flate2::Compression::best();
        let mut packer = flate2::write::ZlibEncoder::new(Vec::new(), level);
        packer.write_all(&fs::read(&path)?)?;
        let name = format!("{}.z", name.to_string_lossy());
        fs::write(Path::new(&out).join(name), packer.finish()?)?;
    }
    Ok(())
}
