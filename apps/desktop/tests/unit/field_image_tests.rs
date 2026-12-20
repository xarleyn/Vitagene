use super::*;
use vitagene_render::{FieldRange, FieldScale};

fn layer() -> RenderFieldLayer {
    RenderFieldLayer {
        bounds: WorldRect::new(0.0, 0.0, 2.0, 3.0),
        width: 2,
        height: 3,
        values: vec![0, 1, 2, 3, 4, 255],
        opacity: 0.5,
        range: FieldRange::new(0, 65_536),
        tick: 7,
        ..Default::default()
    }
}

#[test]
fn field_images_reuse_equal_pixels_but_replace_same_tick_edits() {
    let mut shared = SharedViewport::new();
    let mut source = layer();
    let key = (source.field_id, source.layer);
    shared.update_field_images([&source], 7);
    let first = Arc::clone(&shared.field_images[&key].image);
    assert!(!shared.field_legends[0].stale);

    // The frame advanced but the layer is still from tick 7.
    shared.update_field_images([&source], 9);
    assert!(Arc::ptr_eq(&first, &shared.field_images[&key].image));
    assert_eq!(shared.field_images[&key].tick, 7);
    assert!(shared.field_legends[0].stale);

    // A fresh sample can have the same pixels. Update its legend and tick.
    source.tick = 9;
    shared.update_field_images([&source], 9);
    assert!(Arc::ptr_eq(&first, &shared.field_images[&key].image));
    assert_eq!(shared.field_images[&key].tick, 9);
    assert!(!shared.field_legends[0].stale);

    // An edit at this same tick changes only the last normalized byte.
    source.values[5] = 0;
    shared.update_field_images([&source], 9);
    let edited = Arc::clone(&shared.field_images[&key].image);
    assert!(!Arc::ptr_eq(&first, &edited));
    assert_eq!(
        shared.field_images[&key].values.as_ref(),
        &source.values[..]
    );

    source.opacity = 0.25;
    shared.update_field_images([&source], 9);
    let translucent = Arc::clone(&shared.field_images[&key].image);
    assert!(!Arc::ptr_eq(&edited, &translucent));
    source.width = 3;
    source.height = 2;
    shared.update_field_images([&source], 9);
    assert!(!Arc::ptr_eq(&translucent, &shared.field_images[&key].image));
}

#[test]
fn field_images_release_invisible_and_invalid_layers() {
    let mut shared = SharedViewport::new();
    let mut layers = [layer(), layer(), layer()];
    for (id, source) in layers.iter_mut().enumerate() {
        source.field_id = id as u16;
    }
    shared.update_field_images(&layers, 7);
    assert_eq!(shared.field_images.len(), 2);
    assert_eq!(shared.field_skipped_due_to_limit, 1);
    layers[0].scale = FieldScale::Relative;
    shared.update_field_images(&layers, 7);
    assert_eq!(shared.field_images.len(), 2);
    assert!(!shared.field_images.contains_key(&(0, 0)));
    assert!(shared.field_images.contains_key(&(2, 0)));
    assert_eq!(shared.field_unavailable.len(), 1);
    shared.update_field_images([], 7);
    assert!(shared.field_images.is_empty());
    assert!(shared.field_legends.is_empty());
    assert!(shared.field_unavailable.is_empty());
}
