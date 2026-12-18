//! Minimal offscreen `wgpu` renderer with CPU readback for the Stage B spike.
//!
//! A fullscreen triangle writes a deterministic gradient into an offscreen
//! texture. The texture is copied into a mappable staging buffer, mapped, and
//! packed row-by-row into a tightly packed BGRA8 buffer. Those bytes can be
//! wrapped into `gpui::RenderImage` by the UI layer without any further channel
//! conversion (see `docs/research/gpui-wgpu-viewport-spike.md`).

use std::fmt;

/// Bytes per pixel of the readback payload (BGRA8).
pub const BYTES_PER_PIXEL: u32 = 4;

/// `wgpu` requires buffer rows to be a multiple of this alignment for texture
/// to buffer copies.
pub const COPY_BYTES_PER_ROW_ALIGNMENT: u32 = 256;

/// Human-readable note repeated in docs: GPUI's D3D11 atlas uploads
/// `RenderImage` bytes as `DXGI_FORMAT_B8G8R8A8_UNORM` without channel
/// swizzling, so `RenderImage` expects BGRA8 byte order.
pub const SWIZZLE_NOTE: &str = "GPU texture is Rgba8Unorm; CPU readback swizzles RGBA->BGRA";

const GRADIENT_SHADER: &str = r#"
struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    let positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let clip = positions[vertex_index];
    var out: VertexOutput;
    out.position = vec4<f32>(clip, 0.0, 1.0);
    // Top-left is uv = (0, 0); clip-space y points up.
    out.uv = vec2<f32>((clip.x + 1.0) * 0.5, (1.0 - clip.y) * 0.5);
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    return vec4<f32>(in.uv.x, in.uv.y, 0.25, 1.0);
}
"#;

/// How the GPU texture was laid out before readback produced BGRA8 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FramePixelFormat {
    /// The render target itself was `Bgra8Unorm`; bytes were copied as-is.
    Bgra8Unorm,
    /// The render target was `Rgba8Unorm`; readback swizzled RGBA to BGRA.
    Rgba8UnormSwizzledToBgra8,
}

impl FramePixelFormat {
    /// `wgpu` format of the offscreen render target.
    pub fn texture_format(self) -> wgpu::TextureFormat {
        match self {
            FramePixelFormat::Bgra8Unorm => wgpu::TextureFormat::Bgra8Unorm,
            FramePixelFormat::Rgba8UnormSwizzledToBgra8 => wgpu::TextureFormat::Rgba8Unorm,
        }
    }

    /// Whether readback performed a CPU RGBA->BGRA swizzle.
    pub fn swizzles_on_cpu(self) -> bool {
        matches!(self, FramePixelFormat::Rgba8UnormSwizzledToBgra8)
    }
}

/// Errors returned while setting up or running the offscreen spike.
#[derive(Debug)]
pub enum OffscreenError {
    /// No `wgpu` adapter matched the request.
    NoAdapter(String),
    /// The adapter could not create a device.
    DeviceRequest(String),
    /// Neither `Bgra8Unorm` nor `Rgba8Unorm` could be used as a render target.
    RenderTargetFormat,
    /// The readback buffer failed to map.
    ReadbackMap(String),
    /// `Device::poll` failed or timed out.
    DevicePoll(String),
    /// A frame with zero width or height was requested.
    InvalidSize,
}

impl fmt::Display for OffscreenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OffscreenError::NoAdapter(message) => write!(f, "no wgpu adapter: {message}"),
            OffscreenError::DeviceRequest(message) => {
                write!(f, "wgpu device request failed: {message}")
            }
            OffscreenError::RenderTargetFormat => {
                write!(f, "no supported offscreen render target format")
            }
            OffscreenError::ReadbackMap(message) => write!(f, "readback map failed: {message}"),
            OffscreenError::DevicePoll(message) => write!(f, "wgpu device poll failed: {message}"),
            OffscreenError::InvalidSize => write!(f, "frame width and height must be non-zero"),
        }
    }
}

impl std::error::Error for OffscreenError {}

/// One complete frame read back from the GPU.
///
/// `pixels_bgra` is tightly packed, top row first, 4 bytes per pixel in
/// `B, G, R, A` order with straight (non-premultiplied on opaque frames) alpha.
/// Wrap it for GPUI with:
///
/// ```ignore
/// let buffer = image::RgbaImage::from_raw(frame.width, frame.height, frame.pixels_bgra)
///     .expect("frame size matches pixel buffer");
/// let render_image = gpui::RenderImage::new([image::Frame::new(buffer)]);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedFrame {
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Tightly packed BGRA8 pixels, `width * height * 4` bytes.
    pub pixels_bgra: Vec<u8>,
    /// Format path used to produce `pixels_bgra`.
    pub pixel_format: FramePixelFormat,
}

/// Offscreen renderer that owns its own `wgpu` device and queue.
///
/// This device is separate from GPUI's D3D11 device on Windows by design:
/// `wgpu` 31 on Windows uses DX12/Vulkan/GL backends, while GPUI's Windows
/// renderer uses Direct3D 11.
pub struct OffscreenRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    texture: wgpu::Texture,
    texture_view: wgpu::TextureView,
    staging_buffer: wgpu::Buffer,
    width: u32,
    height: u32,
    padded_bytes_per_row: u32,
    format: FramePixelFormat,
    adapter_info: wgpu::AdapterInfo,
    backend: wgpu::Backend,
}

impl OffscreenRenderer {
    /// Creates a dedicated offscreen `wgpu` device and all render targets for
    /// `width x height` frames.
    pub fn new(width: u32, height: u32) -> Result<Self, OffscreenError> {
        if width == 0 || height == 0 {
            return Err(OffscreenError::InvalidSize);
        }

        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            ..Default::default()
        }))
        .map_err(|error| OffscreenError::NoAdapter(error.to_string()))?;

        let adapter_info = adapter.get_info();
        let backend = adapter_info.backend;

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("vitagene-gpu offscreen spike device"),
            ..Default::default()
        }))
        .map_err(|error| OffscreenError::DeviceRequest(error.to_string()))?;

        let bgra_features = adapter.get_texture_format_features(wgpu::TextureFormat::Bgra8Unorm);
        let format = if bgra_features
            .allowed_usages
            .contains(wgpu::TextureUsages::RENDER_ATTACHMENT)
        {
            FramePixelFormat::Bgra8Unorm
        } else {
            FramePixelFormat::Rgba8UnormSwizzledToBgra8
        };

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("vitagene-gpu gradient shader"),
            source: wgpu::ShaderSource::Wgsl(GRADIENT_SHADER.into()),
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("vitagene-gpu empty pipeline layout"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("vitagene-gpu gradient pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: format.texture_format(),
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("vitagene-gpu offscreen target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: format.texture_format(),
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });

        let texture_view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        let padded_bytes_per_row = padded_bytes_per_row(width, BYTES_PER_PIXEL);
        let staging_size = u64::from(padded_bytes_per_row) * u64::from(height);
        let staging_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("vitagene-gpu readback staging buffer"),
            size: staging_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        Ok(Self {
            device,
            queue,
            pipeline,
            texture,
            texture_view,
            staging_buffer,
            width,
            height,
            padded_bytes_per_row,
            format,
            adapter_info,
            backend,
        })
    }

    /// Adapter info reported by `wgpu` (name, backend, driver, device type).
    pub fn adapter_info(&self) -> &wgpu::AdapterInfo {
        &self.adapter_info
    }

    /// Backend selected by `wgpu` for the offscreen device.
    pub fn backend(&self) -> wgpu::Backend {
        self.backend
    }

    /// Pixel format path used for readback.
    pub fn pixel_format(&self) -> FramePixelFormat {
        self.format
    }

    /// Frame dimensions in pixels.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Renders the gradient offscreen and returns a CPU-readable frame.
    ///
    /// The call is synchronous: it submits the render pass and copy, waits for
    /// the GPU, maps the staging buffer, and packs rows into a new BGRA8
    /// buffer. This includes the full round trip a `RenderImage` readback path
    /// needs per frame, but excludes GPUI's atlas upload and drawing.
    pub fn render_frame(&mut self) -> Result<RenderedFrame, OffscreenError> {
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("vitagene-gpu offscreen encoder"),
            });

        {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("vitagene-gpu gradient pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.texture_view,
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
            render_pass.set_pipeline(&self.pipeline);
            render_pass.draw(0..3, 0..1);
        }

        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &self.staging_buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.padded_bytes_per_row),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );

        let submission = self.queue.submit(Some(encoder.finish()));

        let slice = self.staging_buffer.slice(..);
        let (sender, receiver) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });

        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: submission,
                timeout: None,
            })
            .map_err(|error| OffscreenError::DevicePoll(error.to_string()))?;

        receiver
            .recv()
            .map_err(|error| OffscreenError::ReadbackMap(error.to_string()))?
            .map_err(|error| OffscreenError::ReadbackMap(error.to_string()))?;

        let mapped = slice
            .get_mapped_range()
            .map_err(|error| OffscreenError::ReadbackMap(error.to_string()))?;
        let mut pixels_bgra = Vec::with_capacity(
            (self.width as usize) * (self.height as usize) * BYTES_PER_PIXEL as usize,
        );
        pack_rows(
            &mapped,
            self.width,
            self.height,
            self.padded_bytes_per_row,
            self.format.swizzles_on_cpu(),
            &mut pixels_bgra,
        );
        drop(mapped);
        self.staging_buffer.unmap();

        Ok(RenderedFrame {
            width: self.width,
            height: self.height,
            pixels_bgra,
            pixel_format: self.format,
        })
    }
}

/// Rounds `bytes_per_row` up to the texture copy alignment.
pub fn padded_bytes_per_row(width: u32, bytes_per_pixel: u32) -> u32 {
    let unpadded = width * bytes_per_pixel;
    let alignment = COPY_BYTES_PER_ROW_ALIGNMENT;
    unpadded.div_ceil(alignment) * alignment
}

/// Packs padded GPU rows into a tight BGRA8 buffer, optionally swizzling
/// RGBA input to BGRA.
pub fn pack_rows(
    source: &[u8],
    width: u32,
    height: u32,
    padded_bytes_per_row: u32,
    swizzle_rgba_to_bgra: bool,
    destination: &mut Vec<u8>,
) {
    let row_bytes = (width * BYTES_PER_PIXEL) as usize;
    let stride = padded_bytes_per_row as usize;
    destination.clear();
    destination.reserve(row_bytes * height as usize);

    for row in 0..height as usize {
        let start = row * stride;
        let row_slice = &source[start..start + row_bytes];
        if !swizzle_rgba_to_bgra {
            destination.extend_from_slice(row_slice);
            continue;
        }
        for pixel in row_slice.as_chunks::<4>().0 {
            destination.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padded_row_stride_aligns_to_256_bytes() {
        assert_eq!(padded_bytes_per_row(1, 4), 256);
        assert_eq!(padded_bytes_per_row(64, 4), 256);
        assert_eq!(padded_bytes_per_row(65, 4), 512);
        assert_eq!(padded_bytes_per_row(1920, 4), 7680);
        assert_eq!(padded_bytes_per_row(2560, 4), 10240);
    }

    #[test]
    fn pack_rows_strips_padding_and_swizzles() {
        let mut source = vec![0u8; 256 * 2];
        // Row 0: pixel (R=1, G=2, B=3, A=4), then padding untouched.
        source[0..4].copy_from_slice(&[1, 2, 3, 4]);
        // Row 1 starts at the padded stride.
        source[256..260].copy_from_slice(&[10, 20, 30, 40]);

        let mut packed = Vec::new();
        pack_rows(&source, 1, 2, 256, true, &mut packed);
        assert_eq!(packed, vec![3, 2, 1, 4, 30, 20, 10, 40]);

        let mut passthrough = Vec::new();
        pack_rows(&source, 1, 2, 256, false, &mut passthrough);
        assert_eq!(passthrough, vec![1, 2, 3, 4, 10, 20, 30, 40]);
    }

    #[test]
    fn gpu_gradient_readback_matches_shader() {
        let mut renderer = match OffscreenRenderer::new(64, 32) {
            Ok(renderer) => renderer,
            Err(OffscreenError::NoAdapter(message))
            | Err(OffscreenError::DeviceRequest(message)) => {
                eprintln!("skipping GPU readback test: {message}");
                return;
            }
            Err(error) => panic!("unexpected renderer setup error: {error}"),
        };

        let frame = renderer.render_frame().expect("readback succeeds");
        assert_eq!(frame.width, 64);
        assert_eq!(frame.height, 32);
        assert_eq!(frame.pixels_bgra.len(), 64 * 32 * 4);

        let pixel = |x: usize, y: usize| -> [u8; 4] {
            let offset = (y * 64 + x) * 4;
            [
                frame.pixels_bgra[offset],
                frame.pixels_bgra[offset + 1],
                frame.pixels_bgra[offset + 2],
                frame.pixels_bgra[offset + 3],
            ]
        };

        // BGRA memory order: blue = 0.25, green = v, red = u, alpha = 1.
        let top_left = pixel(0, 0);
        let bottom_right = pixel(63, 31);
        assert!(
            (top_left[0] as i32 - 64).abs() <= 2,
            "top-left blue {top_left:?}"
        );
        assert!(top_left[1] <= 4, "top-left green {top_left:?}");
        assert!(top_left[2] <= 4, "top-left red {top_left:?}");
        assert_eq!(top_left[3], 255);

        assert!(
            (bottom_right[0] as i32 - 64).abs() <= 2,
            "bottom-right blue {bottom_right:?}"
        );
        assert!(
            (bottom_right[1] as i32 - 251).abs() <= 4,
            "bottom-right green {bottom_right:?}"
        );
        assert!(
            (bottom_right[2] as i32 - 253).abs() <= 4,
            "bottom-right red {bottom_right:?}"
        );
        assert_eq!(bottom_right[3], 255);
    }
}
