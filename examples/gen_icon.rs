#[path = "../src/icon.rs"]
mod icon;

use std::fs;
use std::io::Write;
use std::path::Path;

fn encode_png(size: u32, rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, size, size);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("PNG header failed");
        writer.write_image_data(rgba).expect("PNG encode failed");
    }
    out
}

fn write_ico(path: &Path, frames: &[(u32, Vec<u8>)]) {
    let mut file = fs::File::create(path).expect("Cannot create icon.ico");
    let count = frames.len() as u16;

    // ICONDIR Header
    file.write_all(&0u16.to_le_bytes()).unwrap();
    file.write_all(&1u16.to_le_bytes()).unwrap();
    file.write_all(&count.to_le_bytes()).unwrap();

    // ICONDIRENTRY Table
    let mut offset: u32 = 6 + (16 * count as u32);
    for (size, data) in frames {
        let dim: u8 = if *size >= 256 { 0 } else { *size as u8 };
        file.write_all(&[dim, dim, 0, 0]).unwrap();
        file.write_all(&1u16.to_le_bytes()).unwrap();
        file.write_all(&32u16.to_le_bytes()).unwrap();
        file.write_all(&(data.len() as u32).to_le_bytes()).unwrap();
        file.write_all(&offset.to_le_bytes()).unwrap();
        offset += data.len() as u32;
    }

    // PNG Payloads
    for (_, data) in frames {
        file.write_all(data).unwrap();
    }
}

const LOGO_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" width="256" height="256">
  <defs>
    <linearGradient id="bg" x1="0%" y1="0%" x2="100%" y2="100%">
      <stop offset="0%" stop-color="#131E33"/>
      <stop offset="100%" stop-color="#0A101E"/>
    </linearGradient>
    <linearGradient id="rim" x1="0%" y1="0%" x2="100%" y2="100%">
      <stop offset="0%" stop-color="#73D1FA" stop-opacity="0.45"/>
      <stop offset="100%" stop-color="#34D399" stop-opacity="0.15"/>
    </linearGradient>
    <linearGradient id="leftC" x1="0%" y1="0%" x2="0%" y2="100%">
      <stop offset="0%" stop-color="#61D6FF"/>
      <stop offset="100%" stop-color="#33A3FA"/>
    </linearGradient>
    <linearGradient id="rightC" x1="0%" y1="0%" x2="0%" y2="100%">
      <stop offset="0%" stop-color="#3DEBC2"/>
      <stop offset="100%" stop-color="#29C78F"/>
    </linearGradient>
    <radialGradient id="glow" cx="50%" cy="50%" r="48%">
      <stop offset="0%" stop-color="#38BDF8" stop-opacity="0.28"/>
      <stop offset="100%" stop-color="#38BDF8" stop-opacity="0"/>
    </radialGradient>
  </defs>
  <rect x="14" y="14" width="228" height="228" rx="48" fill="url(#bg)" stroke="url(#rim)" stroke-width="3"/>
  <circle cx="128" cy="128" r="96" fill="url(#glow)"/>
  <path d="M97 95 L59 128 L97 161" fill="none" stroke="url(#leftC)" stroke-width="18" stroke-linecap="round" stroke-linejoin="round"/>
  <path d="M159 95 L197 128 L159 161" fill="none" stroke="url(#rightC)" stroke-width="18" stroke-linecap="round" stroke-linejoin="round"/>
  <path d="M128 87 Q131 124 156 128 Q131 132 128 169 Q125 132 100 128 Q125 124 128 87 Z" fill="#FFFFFF"/>
</svg>
"##;

fn main() {
    let assets_dir = Path::new("assets");
    fs::create_dir_all(assets_dir).expect("Failed to create assets dir");

    let sizes = [16u32, 32, 48, 256];
    let mut frames = Vec::new();

    for size in sizes {
        let rgba = icon::render_icon_rgba(size);
        let png_bytes = encode_png(size, &rgba);
        if size == 256 {
            fs::write(assets_dir.join("icon.png"), &png_bytes).expect("Failed writing icon.png");
        }
        frames.push((size, png_bytes));
    }

    write_ico(&assets_dir.join("icon.ico"), &frames);
    fs::write(assets_dir.join("logo.svg"), LOGO_SVG).expect("Failed writing logo.svg");

    println!("Generated assets/icon.ico, assets/icon.png, and assets/logo.svg successfully!");
}