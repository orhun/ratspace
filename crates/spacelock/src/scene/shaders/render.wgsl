// One ink sample per ASCII cell. The prompt stays on the CPU.
@compute @workgroup_size(8, 8)
fn render(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= cfg.width || id.y >= cfg.height + INK_ROWS { return; }
    var c: vec3<f32>;
    var index = id.y * cfg.width + id.x;
    if id.y >= cfg.height {
        if id.x >= INK_WIDTH { return; }
        let row = id.y - cfg.height;
        index = cfg.height * cfg.width + row * INK_WIDTH + id.x;
        let u = (f32(id.x) + 0.5) / f32(INK_WIDTH);
        let v = (f32(row) + 0.5) / f32(INK_ROWS);
        let colour = shade_ink(cfg.scene, u, v, cfg.time, row);
        c = mix(hex(0xffe6adu), mixl(colour, WHITE, 0.10 + 0.12 * (1.0 - v)), cfg.ink_fade);
    } else {
        let uv = (vec2<f32>(id.xy) + 0.5) / vec2(f32(cfg.width), f32(cfg.height));
        if cfg.scene <= B_SINGULARITY || cfg.scene >= B_CLIFFORD {
            c = cosmos(uv, id.xy);
        } else {
            let field = backdrop(cfg.scene, uv.x, uv.y, id.x, id.y, cfg.time);
            let vignette = 1.0 - 0.85 * dot(uv - 0.5, uv - 0.5);
            c = mix(background(cfg.scene), field * vignette, cfg.fade);
        }
    }
    image[index] = pack4x8unorm(vec4(c.bgr, 1.0));
}
