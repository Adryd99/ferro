// Real spherical harmonics up to band 2 (ADR-0102; Rust: `ferro_render::sh`, same order and
// constants). No bindings: included with `#include "sh.wgsl"`.

// The nine basis functions at the unit direction `d`: Y00, Y1-1 (y), Y10 (z), Y11 (x), Y2-2
// (xy), Y2-1 (yz), Y20 (3z² - 1), Y21 (xz), Y22 (x² - y²).
fn sh_basis(d: vec3<f32>) -> array<f32, 9> {
    return array<f32, 9>(
        0.282095,
        0.488603 * d.y,
        0.488603 * d.z,
        0.488603 * d.x,
        1.092548 * d.x * d.y,
        1.092548 * d.y * d.z,
        0.315392 * (3.0 * d.z * d.z - 1.0),
        1.092548 * d.x * d.z,
        0.546274 * (d.x * d.x - d.y * d.y),
    );
}

// The RGB function of `coefficients` (rgb of each vec4) at the unit direction `d`.
fn sh_evaluate(coefficients: array<vec4<f32>, 9>, d: vec3<f32>) -> vec3<f32> {
    let basis = sh_basis(d);
    var value = vec3<f32>(0.0);
    for (var k = 0u; k < 9u; k++) {
        value += coefficients[k].rgb * basis[k];
    }
    return value;
}
