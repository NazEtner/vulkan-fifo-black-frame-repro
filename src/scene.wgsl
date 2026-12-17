// Both renderers use exactly this shader.
// Pass 1 (fs_load) burns GPU time into an offscreen texture. Pass 2 (fs_present) copies it to the screen.
// The picture is a constant mid blue, so a black screen can never be a correct frame.

struct Varyings {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) iterations: u32,
}

@group(0) @binding(0) var source: texture_2d<f32>;

// The amount of work is passed as the first instance, so no uniform buffer is needed.
@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> Varyings {
    var out: Varyings;
    let uv = vec2<f32>(f32((vertex << 1u) & 2u), f32(vertex & 2u));
    out.position = vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
    out.iterations = instance;
    return out;
}

@fragment
fn fs_load(in: Varyings) -> @location(0) vec4<f32> {
    var x = in.position.x * 0.001 + in.position.y * 0.002;
    for (var i = 0u; i < in.iterations; i++) {
        x = fract(sin(x * 12.9898 + 78.233) * 43.7585);
    }
    // x stays in 0..1, so this only changes the colour by less than one step. It keeps the loop from being removed.
    return vec4<f32>(0.2 + x * 0.001, 0.5, 0.8, 1.0);
}

@fragment
fn fs_present(in: Varyings) -> @location(0) vec4<f32> {
    return textureLoad(source, vec2<i32>(in.position.xy), 0);
}

// A white box drawn over the finished picture, where a game would draw its text.
@fragment
fn fs_overlay() -> @location(0) vec4<f32> {
    return vec4<f32>(1.0);
}
