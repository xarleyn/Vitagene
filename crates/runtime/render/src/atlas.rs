//! Soft bioluminescent glow sprite atlas (pure data, no GPUI) and a minimal
//! dependency-free PNG encoder so `apps/desktop` can hand the atlas to GPUI as
//! an GPUI `Image` without adding an image dependency to this crate.
//!
//! The atlas is a vertical strip: `variants` square tiles of `tile_px` pixels,
//! RGBA8. Tile `k` is a soft halo + membrane ring + bright core rendered in
//! palette colour `k`. Tile edges fade to fully transparent so scaled sprites
//! never show a bounding-box seam.

/// Default size of one atlas tile in pixels. 128 px keeps glow sprites crisp
/// up to roughly 3x zoom while the whole 8-tile atlas stays small (~512 KiB).
pub const GLOW_TILE_PX: u32 = 128;

/// 8-bit RGB colour (no alpha), decoupled from any UI colour type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rgb8 {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb8 {
    pub const WHITE: Self = Self::new(255, 255, 255);

    #[inline]
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Builds a colour from a `0xRRGGBB` literal.
    #[inline]
    pub const fn from_rgb_hex(hex: u32) -> Self {
        Self {
            r: ((hex >> 16) & 0xff) as u8,
            g: ((hex >> 8) & 0xff) as u8,
            b: (hex & 0xff) as u8,
        }
    }

    /// Returns the colour as a `0xRRGGBB` integer.
    #[inline]
    pub const fn to_rgb_hex(self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | (self.b as u32)
    }

    #[inline]
    fn as_f32(self) -> [f32; 3] {
        [
            self.r as f32 / 255.0,
            self.g as f32 / 255.0,
            self.b as f32 / 255.0,
        ]
    }
}

/// Default lab palette for the [`crate::PALETTE_SLOTS`] slots.
///
/// Slots 0..=3 are the four design-token accents (cyan, teal, amber, magenta);
/// slots 4..=7 are lighter/deeper companions for additional synthetic kinds.
pub const GLOW_PALETTE: [Rgb8; 8] = [
    Rgb8::from_rgb_hex(0x4DE8FF), // cyan
    Rgb8::from_rgb_hex(0x2AE6B4), // teal
    Rgb8::from_rgb_hex(0xFFC857), // amber
    Rgb8::from_rgb_hex(0xFF5CD6), // magenta
    Rgb8::from_rgb_hex(0x9AF3FF), // pale cyan
    Rgb8::from_rgb_hex(0x1BB894), // deep teal
    Rgb8::from_rgb_hex(0xFFE08A), // light amber
    Rgb8::from_rgb_hex(0xFF9BE9), // light magenta
];

/// Dimensions/configuration of the glow sprite atlas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GlowAtlasSpec {
    /// Side length of one square tile, in pixels.
    pub tile_px: u32,
    /// Number of vertically stacked variants (one per palette slot).
    pub variants: u32,
}

impl Default for GlowAtlasSpec {
    fn default() -> Self {
        Self {
            tile_px: GLOW_TILE_PX,
            variants: u32::from(crate::PALETTE_SLOTS),
        }
    }
}

impl GlowAtlasSpec {
    /// Sanitized copy: tile side at least 8 px, between 1 and 64 variants.
    pub fn sanitized(self) -> Self {
        Self {
            tile_px: self.tile_px.clamp(8, 512),
            variants: self.variants.clamp(1, 64),
        }
    }

    /// Atlas width in pixels.
    pub fn width(self) -> u32 {
        self.tile_px
    }

    /// Atlas height in pixels.
    pub fn height(self) -> u32 {
        self.tile_px.saturating_mul(self.variants)
    }

    /// Pixel-space Y origin of tile `variant` in the atlas.
    pub fn tile_origin_y(self, variant: u32) -> u32 {
        self.tile_px.saturating_mul(variant % self.variants.max(1))
    }
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if edge1 <= edge0 {
        return if x < edge0 { 0.0 } else { 1.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Evaluates one pixel of the glow profile.
///
/// `nx`, `ny` are in `-1.0..=1.0` relative to the tile centre; `radius` is the
/// normalized distance from the centre.
fn glow_pixel(base: Rgb8, nx: f32, ny: f32) -> [u8; 4] {
    let radius = (nx * nx + ny * ny).sqrt();
    if radius >= 1.0 {
        return [0, 0, 0, 0];
    }
    // Wide soft halo fading toward the tile edge.
    let edge_fade = 1.0 - smoothstep(0.84, 1.0, radius);
    let halo = (1.0 - radius).powf(1.8) * 0.60 * edge_fade;
    // Translucent membrane ring around the cell body.
    let ring = (-((radius - 0.42) / 0.055).powi(2)).exp() * 0.62 * edge_fade;
    // Bright bioluminescent core.
    let core = (-(radius / 0.19).powi(2)).exp() * 0.95;

    let base = base.as_f32();
    let mix_white = |amount: f32| {
        [
            base[0] + (1.0 - base[0]) * amount,
            base[1] + (1.0 - base[1]) * amount,
            base[2] + (1.0 - base[2]) * amount,
        ]
    };
    let c_halo = base;
    let c_ring = mix_white(0.15);
    let c_core = mix_white(0.72);

    // "Core over ring over halo" alpha compositing.
    let inv_core = 1.0 - core;
    let inv_ring = 1.0 - ring;
    let alpha = (core + ring * inv_core + halo * inv_core * inv_ring).clamp(0.0, 1.0);
    if alpha <= 1.0e-4 {
        return [0, 0, 0, 0];
    }
    let mut out = [0u8; 4];
    for channel in 0..3 {
        let premultiplied = c_core[channel] * core
            + c_ring[channel] * ring * inv_core
            + c_halo[channel] * halo * inv_core * inv_ring;
        out[channel] = ((premultiplied / alpha).clamp(0.0, 1.0) * 255.0).round() as u8;
    }
    out[3] = (alpha * 255.0).round() as u8;
    out
}

/// Generates the RGBA8 atlas pixel buffer (row-major, width = `tile_px`,
/// height = `tile_px * variants`). Straight (non-premultiplied) alpha.
pub fn glow_atlas_rgba(spec: &GlowAtlasSpec, palette: &[Rgb8]) -> Vec<u8> {
    let spec = spec.sanitized();
    let tile = spec.tile_px;
    let width = tile as usize;
    let height = spec.height() as usize;
    let tile_usize = tile as usize;
    let mut rgba = vec![0u8; width * height * 4];
    let fallback = [Rgb8::WHITE];

    for variant in 0..spec.variants {
        let color = palette
            .get(variant as usize)
            .copied()
            .unwrap_or(fallback[0]);
        for py in 0..tile_usize {
            // Sample at pixel centres so the profile is symmetric.
            let ny = ((py as f32 + 0.5) / tile_usize as f32) * 2.0 - 1.0;
            let row = variant as usize * tile_usize + py;
            for px in 0..tile_usize {
                let nx = ((px as f32 + 0.5) / tile_usize as f32) * 2.0 - 1.0;
                let pixel = glow_pixel(color, nx, ny);
                let offset = (row * width + px) * 4;
                rgba[offset..offset + 4].copy_from_slice(&pixel);
            }
        }
    }
    rgba
}

/// Builds the glow atlas and encodes it as an RGBA PNG.
pub fn glow_atlas_png(spec: &GlowAtlasSpec, palette: &[Rgb8]) -> Vec<u8> {
    let spec = spec.sanitized();
    let rgba = glow_atlas_rgba(&spec, palette);
    encode_png_rgba(spec.width(), spec.height(), &rgba)
}

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

/// Encodes an RGBA8 buffer as a valid PNG using uncompressed deflate blocks.
///
/// This is intentionally simple: no external dependencies, deterministic
/// output, and small enough for a 64x512 atlas. It is not meant for large
/// images.
pub fn encode_png_rgba(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    assert_eq!(
        rgba.len(),
        width as usize * height as usize * 4,
        "RGBA buffer length must match width * height * 4"
    );

    // Raw scanlines with filter type 0 (None) per row.
    let stride = width as usize * 4;
    let mut raw = Vec::with_capacity(height as usize * (stride + 1));
    for row in 0..height as usize {
        raw.push(0);
        raw.extend_from_slice(&rgba[row * stride..(row + 1) * stride]);
    }

    let mut out = Vec::new();
    out.extend_from_slice(&PNG_SIGNATURE);

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(6); // colour type: RGBA
    ihdr.push(0); // compression method
    ihdr.push(0); // filter method
    ihdr.push(0); // interlace method
    write_chunk(&mut out, b"IHDR", &ihdr);

    // zlib stream with stored (uncompressed) deflate blocks.
    let mut zlib = Vec::with_capacity(raw.len() + 64);
    zlib.push(0x78);
    zlib.push(0x01);
    const MAX_BLOCK: usize = 65_535;
    let mut offset = 0;
    while offset < raw.len() {
        let len = (raw.len() - offset).min(MAX_BLOCK);
        let is_final = offset + len >= raw.len();
        zlib.push(if is_final { 0x01 } else { 0x00 });
        let len_u16 = len as u16;
        zlib.extend_from_slice(&len_u16.to_le_bytes());
        zlib.extend_from_slice(&(!len_u16).to_le_bytes());
        zlib.extend_from_slice(&raw[offset..offset + len]);
        offset += len;
    }
    if raw.is_empty() {
        zlib.push(0x01);
        zlib.extend_from_slice(&0u16.to_le_bytes());
        zlib.extend_from_slice(&0xffffu16.to_le_bytes());
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());
    write_chunk(&mut out, b"IDAT", &zlib);

    write_chunk(&mut out, b"IEND", &[]);
    out
}

fn write_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    let mut crc_input = Vec::with_capacity(4 + data.len());
    crc_input.extend_from_slice(chunk_type);
    crc_input.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
}

/// Standard CRC-32 (IEEE 802.3, reflected polynomial `0xEDB88320`).
pub fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (index, slot) in table.iter_mut().enumerate() {
        let mut value = index as u32;
        for _ in 0..8 {
            value = if value & 1 != 0 {
                0xEDB8_8320 ^ (value >> 1)
            } else {
                value >> 1
            };
        }
        *slot = value;
    }
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        let lookup = ((crc ^ u32::from(byte)) & 0xFF) as usize;
        crc = table[lookup] ^ (crc >> 8);
    }
    !crc
}

/// Adler-32 checksum used by zlib.
pub fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65_521;
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in data {
        a = (a + u32::from(byte)) % MOD;
        b = (b + a) % MOD;
    }
    (b << 16) | a
}

#[cfg(test)]
#[path = "../tests/unit/atlas.rs"]
mod tests;
