//! Renders the app icon from its SVG sources:
//!
//! ```sh
//! cargo run -p trebuchet-app --example render_icon
//! ```
//!
//! Writes `assets/icon/trebuchet.ico` (16 to 256 px, the small sizes from `trebuchet-small.svg`),
//! `assets/icon/trebuchet-256.png` (window icon) and `docs/rust-port/design/icon.png` (preview).

use image::ExtendedColorType;
use image::codecs::ico::{IcoEncoder, IcoFrame};
use resvg::{tiny_skia, usvg};
use std::path::{Path, PathBuf};

fn render(svg: &Path, size: u32) -> Vec<u8> {
    let data = std::fs::read(svg).unwrap_or_else(|e| panic!("{}: {e}", svg.display()));
    let tree = usvg::Tree::from_data(&data, &usvg::Options::default(), &usvg::Resolvers::default()).expect("valid SVG");
    let mut pixmap = tiny_skia::Pixmap::new(size, size).expect("size > 0");
    let scale = size as f32 / tree.size().width();
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    // tiny-skia keeps premultiplied alpha; PNG and ICO want it straight.
    pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect()
}

fn save_png(path: &Path, size: u32, rgba: &[u8]) {
    image::save_buffer(path, rgba, size, size, ExtendedColorType::Rgba8).expect("PNG written");
    println!("{}", path.display());
}

fn main() {
    let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let icon_dir = crate_dir.join("assets/icon");
    let large = icon_dir.join("trebuchet.svg");
    let small = icon_dir.join("trebuchet-small.svg");

    let sizes = [16u32, 24, 32, 48, 64, 128, 256];
    let images: Vec<(u32, Vec<u8>)> =
        sizes.iter().map(|&s| (s, render(if s <= 32 { &small } else { &large }, s))).collect();
    let frames: Vec<IcoFrame<'_>> = images
        .iter()
        .map(|(s, rgba)| IcoFrame::as_png(rgba, *s, *s, ExtendedColorType::Rgba8).expect("ICO frame"))
        .collect();
    let ico = icon_dir.join("trebuchet.ico");
    IcoEncoder::new(std::fs::File::create(&ico).expect("ICO file")).encode_images(&frames).expect("ICO written");
    println!("{}", ico.display());

    save_png(&icon_dir.join("trebuchet-256.png"), 256, &images.last().expect("256").1);

    // Preview: the large icon and the small sizes side by side.
    let docs = crate_dir.join("../../docs/rust-port/design/icon.png");
    let preview = render(&large, 512);
    save_png(&docs, 512, &preview);
}
