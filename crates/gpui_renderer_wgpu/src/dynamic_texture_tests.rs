use std::sync::Arc;

use gpui::{
    AtlasKey, Bounds, ContentMask, Corners, DevicePixels, DynamicTextureId, DynamicTextureUpdate,
    PlatformHeadlessRenderer, PolychromeSprite, Scene, point, size,
};

use crate::wgpu_renderer::WgpuHeadlessRenderer;

#[test]
#[cfg_attr(
    target_os = "windows",
    ignore = "requires a wgpu headless adapter; Windows hosted CI uses D3D11"
)]
fn pending_dirty_regions_preserve_order_and_untouched_pixels() -> anyhow::Result<()> {
    let mut renderer = WgpuHeadlessRenderer::new()?;
    let atlas = renderer.sprite_atlas();
    let key = AtlasKey::DynamicTexture(DynamicTextureId(45000));
    let tile = atlas
        .get_or_insert_owned(
            key.clone(),
            size(DevicePixels(3), DevicePixels(1)),
            Arc::new(vec![0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255]),
        )?
        .expect("allocated texture");
    // Multiple patches to one tile must follow the initial upload, in order.
    let updates = [
        (0, [0, 0, 255, 255]),
        (1, [0, 255, 0, 255]),
        (0, [255, 0, 0, 255]),
    ]
    .into_iter()
    .map(|(x, bytes)| DynamicTextureUpdate {
        bounds: Bounds::new(
            point(DevicePixels(x), DevicePixels(0)),
            size(DevicePixels(1), DevicePixels(1)),
        ),
        bytes: Arc::new(bytes),
        bytes_per_row: 4,
    })
    .collect();
    atlas.update_owned_batch(&key, updates)?;
    let bounds = Bounds::new(point(0.0.into(), 0.0.into()), size(3.0.into(), 1.0.into()));
    let mut scene = Scene::default();
    scene.insert_primitive(PolychromeSprite {
        order: 0,
        pad: 0,
        tile,
        grayscale: false.into(),
        opacity: 1.0,
        bounds,
        content_mask: ContentMask { bounds },
        corner_radii: Corners::default(),
        video_height: 0,
        video_matrix: 0,
        video_full_range: 0,
        video_pad: 0,
    });
    scene.finish();
    let image = renderer.render_scene_to_image(&scene, size(DevicePixels(3), DevicePixels(1)))?;
    assert_eq!(image.pixels()[0], [255, 0, 0, 255]);
    assert_eq!(image.pixels()[1], [0, 255, 0, 255]);
    assert_eq!(image.pixels()[2], [0, 0, 0, 255]);
    Ok(())
}
