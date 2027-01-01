//! The recovery key as a QR code: drawn, written as a picture, and read from a picture or a photo.

use std::io::Write;

/// White around it, in squares. Readers need it.
const BORDER: i32 = 4;

/// Its squares line by line, border included: how many in a line, and '1' for each black one.
pub fn squares(text: &str) -> Option<(usize, String)> {
    let code = qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Medium).ok()?;
    let all = -BORDER..code.size() + BORDER;
    let bits = all.clone().flat_map(|y| all.clone().map(move |x| (x, y))).map(|(x, y)| if code.get_module(x, y) { '1' } else { '0' }).collect();
    Some((all.len(), bits))
}

/// As a PNG, black on white.
pub fn png(text: &str) -> Option<Vec<u8>> {
    const SCALE: usize = 16;
    let (n, bits) = squares(text)?;
    let side = n * SCALE;
    let mut zip = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    for line in bits.as_bytes().chunks(n) {
        let mut row = vec![0u8]; // (not filtered)
        row.extend(line.iter().flat_map(|b| [if *b == b'1' { 0 } else { 255 }; SCALE]));
        for _ in 0..SCALE {
            zip.write_all(&row).ok()?;
        }
    }
    let size = (side as u32).to_be_bytes();
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    // (8 bits of grey)
    for (name, data) in [(b"IHDR", [&size[..], &size, &[8, 0, 0, 0, 0]].concat()), (b"IDAT", zip.finish().ok()?), (b"IEND", vec![])] {
        let mut crc = flate2::Crc::new();
        crc.update(name);
        crc.update(&data);
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(name);
        out.extend_from_slice(&data);
        out.extend_from_slice(&crc.sum().to_be_bytes());
    }
    Some(out)
}

/// What the codes in a picture say. `grey`: a byte for each point, 0 is black. A photo is often
/// read better when it is made smaller, which takes the noise out.
pub fn read(width: usize, height: usize, grey: &[u8]) -> Vec<String> {
    if width < 20 || height < 20 || width > 4000 || height > 4000 || grey.len() != width * height {
        return vec![];
    }
    for by in 1..=4 {
        let (w, h) = (width / by, height / by);
        if w.min(h) < 20 {
            break;
        }
        let at = |x: usize, y: usize| {
            let sum: usize = (0..by * by).map(|i| grey[(y * by + i / by) * width + x * by + i % by] as usize).sum();
            (sum / (by * by)) as u8
        };
        // (Whatever is in the picture, it is no reason to fall over.)
        let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut picture = rqrr::PreparedImage::prepare_from_greyscale(w, h, at);
            picture.detect_grids().iter().filter_map(|g| g.decode().ok()).map(|d| d.1).collect::<Vec<_>>()
        }));
        match found {
            Ok(texts) if !texts.is_empty() => return texts,
            _ => {}
        }
    }
    vec![]
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "0123-4567-89AB-CDEF-GHJK-MNPQ-RSTV-WXYZ-0123-4567-89AB-CDEF-GHJK-MNPQ";

    fn drawn(scale: usize) -> (usize, Vec<u8>) {
        let (n, bits) = squares(KEY).unwrap();
        let side = n * scale;
        (side, (0..side * side).map(|i| if bits.as_bytes()[i / side / scale * n + i % side / scale] == b'1' { 0 } else { 255 }).collect())
    }

    #[test]
    fn what_is_drawn_can_be_read() {
        for scale in [3, 8, 16] {
            let (side, grey) = drawn(scale);
            assert_eq!(read(side, side, &grey), [KEY], "{scale}");
        }
        assert!(png(KEY).unwrap().starts_with(b"\x89PNG"));
    }

    /// Turned, slanted, blurred, badly lit and noisy, on a grey table.
    #[test]
    fn a_photo_can_be_read() {
        let (side, flat) = drawn(8);
        let (w, h) = (1200usize, 900usize);
        for degrees in [0f64, 17., 100., 200.] {
            let (sin, cos) = degrees.to_radians().sin_cos();
            let mut noise = 7u32;
            let sharp: Vec<f64> = (0..w * h).map(|i| {
                let (x, y) = ((i % w) as f64 - w as f64 / 2., (i / w) as f64 - h as f64 / 2.);
                let far = 1. + x * 0.00018 + y * 0.00022; // (the camera is held at an angle)
                let (x, y) = (x * far * 0.6, y * far * 0.6);
                let (x, y) = (x * cos + y * sin + side as f64 / 2., y * cos - x * sin + side as f64 / 2.);
                if x < 0. || y < 0. || x >= side as f64 || y >= side as f64 { 130. } else { flat[y as usize * side + x as usize] as f64 }
            }).collect();
            let photo: Vec<u8> = (0..w * h).map(|i| {
                let (x, y) = ((i % w) as i64, (i / w) as i64);
                let near = (-2..=2).flat_map(|dy| (-2..=2).map(move |dx| (x + dx, y + dy)));
                let sum: f64 = near.map(|(x, y)| sharp[y.clamp(0, h as i64 - 1) as usize * w + x.clamp(0, w as i64 - 1) as usize]).sum();
                noise = noise.wrapping_mul(1664525).wrapping_add(1013904223);
                let light = 0.55 + 0.3 * x as f64 / w as f64;
                (25. + sum / 25. * light + (noise >> 24) as f64 / 12.).clamp(0., 255.) as u8
            }).collect();
            assert_eq!(read(w, h, &photo), [KEY], "{degrees}");
        }
    }

    #[test]
    fn a_picture_without_a_code_says_nothing() {
        let mut n = 1u32;
        let mut noise = |_| { n = n.wrapping_mul(1664525).wrapping_add(1013904223); (n >> 24) as u8 };
        for (w, h) in [(300, 200), (21, 900), (640, 640)] {
            assert!(read(w, h, &(0..w * h).map(&mut noise).collect::<Vec<_>>()).is_empty());
        }
        for (w, h, len) in [(0, 0, 0), (100, 100, 99), (usize::MAX, 2, 0), (5000, 5000, 1)] {
            assert!(read(w, h, &vec![0; len]).is_empty());
        }
    }
}
