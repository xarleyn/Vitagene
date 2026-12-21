//! VIT-221. First run the ignored vitagene-bench test of the same name.
//! Times synchronous uploads, draw and BGRA8 readback. No window is created.
#![forbid(unsafe_code)]

use std::{path::Path, time::Instant};
use vitagene_gpu::OffscreenRenderer;

const SIDE: u32 = 512;
const IMAGE: usize = SIDE as usize * SIDE as usize * 4;
const INSTANCE: usize = 20;
const WARMUP: usize = 30;
const SAMPLES: usize = 300;
const EXTENT: wgpu::Extent3d = wgpu::Extent3d {
    width: SIDE,
    height: SIDE,
    depth_or_array_layers: 1,
};
const FIELD: &str = r#"
@group(0) @binding(0) var field: texture_2d<f32>;
@vertex fn field_vertex(@builtin(vertex_index) n: u32) -> @builtin(position) vec4<f32> {
    let triangle = array<vec2<f32>, 3>(vec2(-1., -1.), vec2(3., -1.), vec2(-1., 3.));
    return vec4(triangle[n], 0., 1.);
}
@fragment fn field_fragment(@builtin(position) pixel: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(field, vec2<i32>(pixel.xy), 0);
}
"#;

fn pipeline(
    target: &OffscreenRenderer,
    source: &str,
    buffers: &[Option<wgpu::VertexBufferLayout<'_>>],
) -> wgpu::RenderPipeline {
    let device = target.device();
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Lagoon"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Lagoon"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: None,
            buffers,
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: None,
            targets: &[Some(wgpu::ColorTargetState {
                format: target.pixel_format().texture_format(),
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    })
}

fn layer(
    target: &OffscreenRenderer,
    pipeline: &wgpu::RenderPipeline,
) -> (wgpu::Texture, wgpu::BindGroup) {
    let device = target.device();
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Gas overlay"),
        size: EXTENT,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = texture.create_view(&Default::default());
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Gas overlay"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(&view),
        }],
    });
    (texture, group)
}

// Independently check straight-alpha blending over opaque black. Allow one
// unit of rounding per layer. Swapping the two uploaded images on alternate
// frames catches stale staging buffers without inventing field values.
fn reference(bottom: &[u8], top: &[u8]) -> Vec<u8> {
    let mut image = vec![0; IMAGE];
    for (i, dst) in image.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        dst[3] = 255;
        for src in [bottom, top] {
            let alpha = u32::from(src[4 * i + 3]);
            for c in 0..3 {
                dst[c] =
                    ((u32::from(src[4 * i + c]) * alpha + u32::from(dst[c]) * (255 - alpha) + 127)
                        / 255) as u8;
            }
        }
    }
    image
}

#[test]
#[ignore = "VIT-221: requires a hardware adapter and generated lagoon-layers-512.bgra"]
fn lagoon_layers() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../target/lagoon-layers-512.bgra");
    let bytes =
        std::fs::read(path).expect("run vitagene-bench --test lagoon_layers -- --ignored first");
    let (hash, rest) = bytes.split_at(64);
    let (oxygen, rest) = rest.split_at(IMAGE);
    let (carbon, instances) = rest.split_at(IMAGE);
    assert!(hash.iter().all(u8::is_ascii_hexdigit));
    assert!(!instances.is_empty() && instances.len().is_multiple_of(INSTANCE));
    let count = u32::try_from(instances.len() / INSTANCE).unwrap();
    let fields = [oxygen, carbon];
    let expected = [reference(oxygen, carbon), reference(carbon, oxygen)];
    let mut target = OffscreenRenderer::new(SIDE, SIDE).unwrap();
    let info = target.adapter_info();
    println!(
        "state_hash={} adapter={:?} type={:?} backend={:?} driver={:?} info={:?} format={:?} warmup={WARMUP} samples={SAMPLES}",
        std::str::from_utf8(hash).unwrap(),
        info.name,
        info.device_type,
        target.backend(),
        info.driver,
        info.driver_info,
        target.pixel_format()
    );
    assert!(
        matches!(
            info.device_type,
            wgpu::DeviceType::DiscreteGpu | wgpu::DeviceType::IntegratedGpu
        ),
        "hardware test unavailable on this adapter"
    );
    let layers = pipeline(&target, FIELD, &[]);
    let overlays = [layer(&target, &layers), layer(&target, &layers)];
    let cells = pipeline(
        &target,
        include_str!("../examples/viewport_cells_readback/cells.wgsl"),
        &[Some(wgpu::VertexBufferLayout {
            array_stride: INSTANCE as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Unorm8x4],
        })],
    );
    let buffer = target.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("Lagoon cells"),
        size: instances.len() as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });

    for visible in [0, count] {
        let mut times = Vec::with_capacity(SAMPLES);
        for frame in 0..WARMUP + SAMPLES {
            let order = frame % 2;
            let start = Instant::now();
            let image = target
                .render_with(|device, queue, view| {
                    for (i, (texture, _)) in overlays.iter().enumerate() {
                        queue.write_texture(
                            texture.as_image_copy(),
                            fields[order ^ i],
                            wgpu::TexelCopyBufferLayout {
                                offset: 0,
                                bytes_per_row: Some(SIDE * 4),
                                rows_per_image: Some(SIDE),
                            },
                            EXTENT,
                        );
                    }
                    if visible > 0 {
                        queue.write_buffer(&buffer, 0, instances);
                    }
                    let mut encoder = device.create_command_encoder(&Default::default());
                    {
                        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("Lagoon layers"),
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view,
                                depth_slice: None,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                    store: wgpu::StoreOp::Store,
                                },
                            })],
                            ..Default::default()
                        });
                        pass.set_pipeline(&layers);
                        for (_, group) in &overlays {
                            pass.set_bind_group(0, group, &[]);
                            pass.draw(0..3, 0..1);
                        }
                        if visible > 0 {
                            pass.set_pipeline(&cells);
                            pass.set_vertex_buffer(0, buffer.slice(..));
                            pass.draw(0..6, 0..visible);
                        }
                    }
                    Ok(encoder)
                })
                .unwrap();
            let elapsed = start.elapsed();
            assert_eq!(image.pixels_bgra.len(), IMAGE);
            if frame == WARMUP || frame == WARMUP + SAMPLES - 1 {
                let changed = image
                    .pixels_bgra
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(expected[order].as_chunks::<4>().0)
                    .filter(|(result, rgb)| (0..4).any(|c| result[c].abs_diff(rgb[c]) > 2))
                    .count();
                if visible == 0 {
                    assert_eq!(changed, 0, "field compositing mismatch");
                } else {
                    assert!(
                        changed > 0 && changed < IMAGE / 4,
                        "missing or obscuring cell pass"
                    );
                }
            }
            if frame >= WARMUP {
                times.push(elapsed);
            }
        }
        times.sort_unstable();
        let ms = |p: usize| times[(p * SAMPLES).div_ceil(100) - 1].as_secs_f64() * 1000.0;
        println!(
            "{SIDE}x{SIDE} fields=2 cells={visible} upload_to_bgra_ms p50={:.3} p95={:.3} max={:.3}",
            ms(50),
            ms(95),
            ms(100)
        );
    }
}
