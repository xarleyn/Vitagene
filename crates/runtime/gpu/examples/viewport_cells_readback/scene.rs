use vitagene_gpu::{OffscreenRenderer, RenderedFrame};

// Float32x4 (center + half extent in clip space), Unorm8x4 (RGBA).
pub const INSTANCE_BYTES: u64 = 20;
const PALETTE: [[u8; 4]; 4] = [
    [35, 223, 156, 255],
    [242, 180, 51, 255],
    [73, 138, 248, 255],
    [215, 83, 173, 255],
];

#[derive(Clone, Copy)]
pub struct Grid {
    pub width: u32,
    pub height: u32,
    pub cols: u32,
    pub rows: u32,
}

impl Grid {
    pub fn count(self) -> u32 {
        self.cols * self.rows
    }

    fn center(self, index: u32) -> (u32, u32) {
        let x = (2 * (index % self.cols) + 1) * self.width / (2 * self.cols);
        let y = (2 * (index / self.cols) + 1) * self.height / (2 * self.rows);
        (x, y)
    }

    fn rgba(self, index: u32, frame: u32) -> [u8; 4] {
        PALETTE[((index + index / self.cols + frame) as usize) % PALETTE.len()]
    }

    fn pitch(self) -> f32 {
        (self.width as f32 / self.cols as f32).min(self.height as f32 / self.rows as f32)
    }

    // Repack every frame to include the CPU work and exercise the upload path.
    pub fn prepare(self, frame: u32, instances: &mut Vec<u8>) {
        instances.clear();
        let sx = 2.0 / self.width as f32;
        let sy = 2.0 / self.height as f32;
        let pitch = self.pitch();
        for i in 0..self.count() {
            let (x, y) = self.center(i);
            let radius = pitch * (0.36 + 0.02 * (i % 4) as f32);
            let rect = [
                (x as f32 + 0.5) * sx - 1.0,
                1.0 - (y as f32 + 0.5) * sy,
                radius * sx,
                radius * sy,
            ];
            for value in rect {
                instances.extend_from_slice(&value.to_le_bytes());
            }
            instances.extend_from_slice(&self.rgba(i, frame));
        }
    }

    // Probe the pixel centers in screen coordinates, independently of the
    // shader transform and its channel layout. The tint changes every frame.
    pub fn verify(self, frame: u32, image: &RenderedFrame, all: bool) -> Result<(), String> {
        if (image.width, image.height) != (self.width, self.height)
            || image.pixels_bgra.len() != (self.width * self.height * 4) as usize
        {
            return Err(format!("frame {frame} has invalid geometry or row stride"));
        }
        let pixel = |x: u32, y: u32| {
            let offset = ((y * self.width + x) * 4) as usize;
            &image.pixels_bgra[offset..offset + 4]
        };
        if pixel(0, 0) != [0, 0, 0, 255] {
            return Err(format!("frame {frame} has an unexpected background"));
        }
        let check = |i| {
            let (x, y) = self.center(i);
            let [r, g, b, a] = self.rgba(i, frame);
            let expected = [b, g, r, a];
            let actual = pixel(x, y);
            if actual != expected {
                return Err(format!(
                    "frame {frame} cell {i} at ({x}, {y}) expected BGRA {expected:?}, got {actual:?}"
                ));
            }
            Ok(())
        };
        if all {
            for i in 0..self.count() {
                check(i)?;
            }
            // Halfway from the first center towards the membrane, all
            // channels should be lit but dimmer. Reject dots and flat quads.
            let (x, y) = self.center(0);
            let center = pixel(x, y);
            let body = pixel(x + (self.pitch() * 0.18).round() as u32, y);
            if body[3] != 255 || (0..3).any(|c| body[c] == 0 || body[c] >= center[c]) {
                return Err(format!(
                    "frame {frame} invalid cell shading {body:?} vs {center:?}"
                ));
            }
        } else {
            check(frame % self.count())?;
        }
        Ok(())
    }
}

pub fn pipeline(target: &OffscreenRenderer) -> wgpu::RenderPipeline {
    let device = target.device();
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Vitagene cell billboards"),
        source: wgpu::ShaderSource::Wgsl(include_str!("cells.wgsl").into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Vitagene instanced cells"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("cell_vertex"),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: INSTANCE_BYTES,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Unorm8x4],
            })],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("cell_fragment"),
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

pub fn draw(
    encoder: &mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline,
    instances: &wgpu::Buffer,
    count: u32,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("Vitagene visible cell pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(pipeline);
    pass.set_vertex_buffer(0, instances.slice(..));
    pass.draw(0..6, 0..count);
}

#[cfg(test)]
#[path = "../../tests/unit/viewport_cells_readback.rs"]
mod tests;
