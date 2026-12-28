//! Decoded image store used by layout/rendering when `--features visual` is on.

use std::collections::HashMap;
use std::sync::Arc;

use bareweb_dom::NodeId;

/// RGBA8 image ready to blit into a screenshot buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<[u8]>,
}

/// Images keyed by the `<img>` element that referenced them.
#[derive(Clone, Debug, Default)]
pub struct ImageStore {
    images: HashMap<NodeId, DecodedImage>,
}

impl ImageStore {
    pub fn new() -> Self {
        Self {
            images: HashMap::new(),
        }
    }

    pub fn insert(&mut self, node_id: NodeId, image: DecodedImage) {
        self.images.insert(node_id, image);
    }

    pub fn get(&self, node_id: NodeId) -> Option<&DecodedImage> {
        self.images.get(&node_id)
    }

    pub fn is_empty(&self) -> bool {
        self.images.is_empty()
    }
}

/// Decode PNG/JPEG bytes, plus WebP when `--features visual` was built with libwebp.
/// Always `None` in the default (non-visual) build.
pub fn decode_image_bytes(bytes: &[u8]) -> Option<DecodedImage> {
    #[cfg(feature = "visual")]
    {
        crate::visual::decode_image(bytes).map(|(width, height, rgba)| DecodedImage {
            width,
            height,
            rgba: Arc::from(rgba),
        })
    }
    #[cfg(not(feature = "visual"))]
    {
        let _ = bytes;
        None
    }
}

/// Resolve used CSS/HTML image size, preserving aspect ratio when only one axis is set.
pub fn resolve_image_size(
    attr_w: Option<f32>,
    attr_h: Option<f32>,
    css_w: Option<f32>,
    css_h: Option<f32>,
    intrinsic_w: u32,
    intrinsic_h: u32,
    avail_w: i32,
) -> (i32, i32) {
    let iw = intrinsic_w.max(1) as f32;
    let ih = intrinsic_h.max(1) as f32;
    let mut w = css_w.or(attr_w);
    let mut h = css_h.or(attr_h);
    match (w, h) {
        (Some(ww), None) => {
            h = Some(ww * ih / iw);
        }
        (None, Some(hh)) => {
            w = Some(hh * iw / ih);
        }
        (None, None) => {
            w = Some(iw);
            h = Some(ih);
        }
        _ => {}
    }
    let mut dw = w.unwrap_or(iw).round().max(1.0) as i32;
    let mut dh = h.unwrap_or(ih).round().max(1.0) as i32;
    if avail_w > 0 && dw > avail_w {
        let scale = avail_w as f32 / dw as f32;
        dw = avail_w;
        dh = ((dh as f32) * scale).round().max(1.0) as i32;
    }
    (dw, dh)
}

pub fn parse_dim_attr(value: Option<&str>) -> Option<f32> {
    let raw = value?.trim();
    if raw.is_empty() {
        return None;
    }
    let num = raw.strip_suffix("px").unwrap_or(raw);
    num.parse::<f32>().ok().filter(|n| n.is_finite() && *n > 0.0)
}
