//! Portrait files shared by the plugin (writes them) and the panel (reads
//! them): one 256x256 PNG per costume in `parentauditor/icons/`.

/// Width and height of a saved portrait.
pub const SIDE: usize = 256;

pub fn file_name(card_id: i32) -> String {
    format!("card_{card_id}.png")
}

/// The costume a file is for: the reverse of [`file_name`].
pub fn card_of(file_name: &str) -> Option<i32> {
    file_name.strip_prefix("card_")?.strip_suffix(".png")?.parse().ok()
}

/// PNG from RGBA pixels as Unity hands them out, bottom row first. None if
/// the size is wrong or nothing is visible (a picture that hadn't loaded).
pub fn encode(bottom_up: &[u8]) -> Option<Vec<u8>> {
    if bottom_up.len() != SIDE * SIDE * 4 || bottom_up.chunks_exact(4).all(|p| p[3] == 0) {
        return None;
    }
    let rows: Vec<u8> = bottom_up.chunks_exact(SIDE * 4).rev().flatten().copied().collect();
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, SIDE as u32, SIDE as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = enc.write_header().ok()?;
    w.write_image_data(&rows).ok()?;
    w.finish().ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip() {
        assert_eq!(card_of(&file_name(100201)), Some(100201));
        assert_eq!(card_of("chr_icon_1002.png"), None);
        assert_eq!(card_of("card_100201.tmp"), None);
    }

    #[test]
    fn encode_flips_rows_and_rejects_blank_pictures() {
        let mut px = vec![0u8; SIDE * SIDE * 4];
        assert!(encode(&px).is_none());
        assert!(encode(&px[4..]).is_none());
        px[..4].copy_from_slice(&[10, 20, 30, 255]); // bottom left
        let png_bytes = encode(&px).unwrap();
        let mut r = png::Decoder::new(std::io::Cursor::new(png_bytes)).read_info().unwrap();
        let mut buf = vec![0; r.output_buffer_size().unwrap()];
        r.next_frame(&mut buf).unwrap();
        let last_row = (SIDE - 1) * SIDE * 4;
        assert_eq!(&buf[last_row..last_row + 4], &[10, 20, 30, 255]);
        assert_eq!(&buf[..4], &[0, 0, 0, 0]);
    }
}
