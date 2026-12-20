struct CellVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn cell_vertex(
    @builtin(vertex_index) vertex: u32,
    @location(0) center_and_radius: vec4<f32>,
    @location(1) color: vec4<f32>,
) -> CellVertex {
    let corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(-1.0, 1.0),
        vec2<f32>(-1.0, 1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
    );
    let local = corners[vertex];
    let clip = center_and_radius.xy + local * center_and_radius.zw;
    return CellVertex(vec4<f32>(clip, 0.0, 1.0), local, color);
}

@fragment
fn cell_fragment(cell: CellVertex) -> @location(0) vec4<f32> {
    let radius = length(cell.local);
    if radius >= 1.0 {
        discard;
    }
    let body = 1.0 - 0.45 * smoothstep(0.10, 0.65, radius);
    let membrane = 0.35 * smoothstep(0.65, 0.80, radius);
    let alpha = 1.0 - smoothstep(0.80, 1.0, radius);
    return vec4<f32>(cell.color.rgb * (body + membrane), cell.color.a * alpha);
}
