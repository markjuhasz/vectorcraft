//! The edit mask: the size of the artboard's render, 255 inside every region and 0 outside,
//! optionally feathered, as a grayscale PNG.

use image::{GrayImage, ImageEncoder, Luma, imageops};

use crate::regions::EditRegions;
use crate::{Error, Result};

/// The largest feather radius in pixels.
pub const MAX_FEATHER: f64 = 256.0;

/// The mask of `regions` feathered by `feather` pixels (a Gaussian blur of that sigma; 0 keeps
/// hard edges).
pub fn mask(regions: &EditRegions, feather: f64) -> GrayImage {
    let (w, h) = (regions.resolution.width, regions.resolution.height);
    let mut img = GrayImage::new(w, h);
    for r in &regions.regions {
        let [x0, y0, x1, y1] = r.bbox_xyxy;
        for y in y0..y1.min(h) {
            for x in x0..x1.min(w) {
                img.put_pixel(x, y, Luma([255]));
            }
        }
    }
    let feather = feather.clamp(0.0, MAX_FEATHER);
    if feather > 0.0 { imageops::blur(&img, feather as f32) } else { img }
}

/// `img` as PNG bytes.
pub fn png(img: &GrayImage) -> Result<Vec<u8>> {
    let mut out = vec![];
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(img.as_raw(), img.width(), img.height(), image::ExtendedColorType::L8)
        .map_err(|e| Error::Invalid(format!("could not write the mask: {e}")))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::regions::{Region, Resolution};

    fn one_region() -> EditRegions {
        EditRegions {
            artboard_id: "ab_1".into(),
            artboard_name: "A".into(),
            model_preset: "p".into(),
            resolution: Resolution { width: 40, height: 20 },
            global_prompt: String::new(),
            regions: vec![Region {
                id: "region_1".into(),
                comment: String::new(),
                bbox_xyxy: [10, 5, 20, 15],
                bbox_xywh: [10, 5, 10, 10],
                bbox_norm: [0.0; 4],
            }],
        }
    }

    #[test]
    fn the_mask_edits_inside_the_regions_only() {
        let m = mask(&one_region(), 0.0);
        assert_eq!((m.width(), m.height()), (40, 20));
        assert_eq!(m.get_pixel(15, 10).0[0], 255);
        assert_eq!(m.get_pixel(9, 10).0[0], 0);
        assert_eq!(m.get_pixel(20, 10).0[0], 0, "the right edge is exclusive");
    }

    #[test]
    fn a_feather_softens_the_edge_but_keeps_far_pixels() {
        let m = mask(&one_region(), 2.0);
        let edge = m.get_pixel(10, 10).0[0];
        assert!(edge > 0 && edge < 255, "the edge is blended");
        assert_eq!(m.get_pixel(0, 0).0[0], 0, "far outside stays kept");
    }
}
