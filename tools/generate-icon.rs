// Regenerate with: rustc tools/generate-icon.rs -o target/generate-icon.exe
// Then execute target/generate-icon.exe from the project root.
use std::{fs, io};

const BACKGROUND: [u8; 3] = [0x0b, 0x11, 0x19];
const RED: [u8; 3] = [0xf0, 0x5d, 0x6b];

// Angular capital C, in a 256 × 256 coordinate system.
const LETTER: [(f64, f64); 18] = [
    (177., 68.), (194., 85.), (194., 103.), (169., 103.),
    (160., 93.), (99., 93.), (87., 105.), (87., 151.),
    (99., 163.), (160., 163.), (169., 153.), (194., 153.),
    (194., 171.), (177., 188.), (88., 188.), (62., 162.),
    (62., 94.), (88., 68.),
];

fn is_red(x: f64, y: f64) -> bool {
    let inset = x.min(y).min(256. - x).min(256. - y);
    if (8. ..14.).contains(&inset) {
        return true;
    }
    // The final edge forms the upper tip of the C.
    let mut inside = false;
    let mut previous = LETTER[LETTER.len() - 1];
    for current in LETTER {
        if (current.1 > y) != (previous.1 > y)
            && x < (previous.0 - current.0) * (y - current.1)
                / (previous.1 - current.1) + current.0
        {
            inside = !inside;
        }
        previous = current;
    }
    inside
}

fn render_icon(size: usize) -> Vec<u8> {
    let mut pixels = Vec::with_capacity(size * size * 4);
    for y in 0..size {
        for x in 0..size {
            let mut coverage = 0u32;
            for sy in 0..4 {
                for sx in 0..4 {
                    let px = (x as f64 + (sx as f64 + 0.5) / 4.) * 256. / size as f64;
                    let py = (y as f64 + (sy as f64 + 0.5) / 4.) * 256. / size as f64;
                    coverage += u32::from(is_red(px, py));
                }
            }
            let blend = |channel: usize| {
                ((u32::from(BACKGROUND[channel]) * (16 - coverage)
                    + u32::from(RED[channel]) * coverage + 8) / 16) as u8
            };
            pixels.extend_from_slice(&[blend(2), blend(1), blend(0), 255]);
        }
    }
    pixels
}

fn word(out: &mut Vec<u8>, value: u16) { out.extend(value.to_le_bytes()); }
fn dword(out: &mut Vec<u8>, value: u32) { out.extend(value.to_le_bytes()); }

fn dib(size: usize) -> Vec<u8> {
    let pixels = render_icon(size);
    let mask_stride = size.div_ceil(32) * 4;
    let mut out = Vec::new();
    dword(&mut out, 40);
    dword(&mut out, size as u32);
    dword(&mut out, (size * 2) as u32);
    word(&mut out, 1);
    word(&mut out, 32);
    dword(&mut out, 0);
    dword(&mut out, (size * (size * 4 + mask_stride)) as u32);
    for _ in 0..4 { dword(&mut out, 0); }
    for row in pixels.chunks_exact(size * 4).rev() { out.extend_from_slice(row); }
    out.resize(out.len() + mask_stride * size, 0);
    out
}

fn main() -> io::Result<()> {
    let sizes = [16usize, 24, 32, 48, 64, 128, 256];
    let images: Vec<_> = sizes.iter().map(|&size| dib(size)).collect();
    let mut icon = Vec::new();
    word(&mut icon, 0);
    word(&mut icon, 1);
    word(&mut icon, sizes.len() as u16);
    let mut offset = 6 + sizes.len() * 16;
    for (&size, image) in sizes.iter().zip(&images) {
        icon.extend_from_slice(&[size as u8, size as u8, 0, 0]);
        word(&mut icon, 1);
        word(&mut icon, 32);
        dword(&mut icon, image.len() as u32);
        dword(&mut icon, offset as u32);
        offset += image.len();
    }
    for image in images { icon.extend(image); }
    fs::create_dir_all("assets/icons")?;
    fs::write("assets/icons/compressor.ico", icon)
}
