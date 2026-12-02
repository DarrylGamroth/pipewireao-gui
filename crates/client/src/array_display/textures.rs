use std::{
    collections::VecDeque,
    sync::{Arc, Weak},
};

use super::{RenderKey, ScalarFrame};
use crate::client::SampleBytes;

#[derive(Clone)]
struct RenderedTexture {
    sample: Weak<SampleBytes>,
    plane: Option<usize>,
    dimensions: [u32; 2],
    format: String,
    settings: RenderKey,
    texture: Weak<egui::TextureHandle>,
}

pub(super) fn shared_texture(
    context: &egui::Context,
    frame: &dyn ScalarFrame,
    settings: &RenderKey,
    render: impl FnOnce() -> Result<Arc<egui::TextureHandle>, String>,
) -> Result<Arc<egui::TextureHandle>, String> {
    let Some((sample, plane)) = frame.shared_sample() else {
        return render();
    };
    const CAPACITY: usize = 64;
    let id = egui::Id::unique("scalar-image-textures");
    let sample = Arc::downgrade(sample);
    let dimensions = [frame.columns(), frame.rows()];
    let format = frame.format_label();
    let hit = context.data_mut(|data| {
        let textures = data.get_temp_mut_or_default::<VecDeque<RenderedTexture>>(id);
        textures
            .retain(|entry| entry.sample.strong_count() > 0 && entry.texture.strong_count() > 0);
        textures.iter().find_map(|entry| {
            (entry.sample.ptr_eq(&sample)
                && entry.plane == plane
                && entry.dimensions == dimensions
                && entry.format == format
                && entry.settings == *settings)
                .then(|| entry.texture.upgrade())
                .flatten()
        })
    });
    if let Some(texture) = hit {
        return Ok(texture);
    }
    let texture = render()?;
    context.data_mut(|data| {
        let textures = data.get_temp_mut_or_default::<VecDeque<RenderedTexture>>(id);
        if textures.len() == CAPACITY {
            textures.pop_front();
        }
        textures.push_back(RenderedTexture {
            sample,
            plane,
            dimensions,
            format,
            settings: settings.clone(),
            texture: Arc::downgrade(&texture),
        });
    });
    Ok(texture)
}
