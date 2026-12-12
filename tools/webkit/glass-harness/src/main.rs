//! Renders ui/src/shaders/glass.sksl on the CPU raster of Skia over a test picture, the way WebKit's Skia compositor applies a
//! backdrop filter: the backdrop is cut out around the element (outset by the sample radius), run through an image filter built
//! from the runtime effect with a local matrix, and drawn clipped to the rounded rectangle of the element.
//!
//! Usage: glass-harness <out.png> [--backdrop <backdrop.png>] [--scale <layer scale, default 1>]
use skia_safe::{
    image_filters, surfaces, Canvas, ClipOp, Color, Data, EncodedImageFormat, Font, FontMgr, FontStyle, IRect, Image, ImageInfo,
    Matrix, Paint, PaintStyle, RRect, Rect, RuntimeEffect, SamplingOptions, TextBlob,
};
use skia_safe::runtime_effect::RuntimeShaderBuilder;
use std::{env, fs};

const PAGE_W: i32 = 1920;
const PAGE_H: i32 = 1080;

/// The panel of the reference look: the information window, 800x420 at (560, 300), radius 48.
const PANEL: (f32, f32, f32, f32) = (560.0, 300.0, 800.0, 420.0);
const RADIUS: f32 = 48.0;

fn draw_backdrop(canvas: &Canvas) {
    canvas.clear(Color::from_rgb(32, 36, 44));
    let mut paint = Paint::default();
    paint.set_anti_alias(true);
    paint.set_style(PaintStyle::Stroke);
    paint.set_stroke_width(2.0);
    paint.set_color(Color::from_argb(255, 90, 100, 120));
    let mut x = 0.0;
    while x <= PAGE_W as f32 {
        canvas.draw_line((x, 0.0), (x, PAGE_H as f32), &paint);
        x += 40.0;
    }
    let mut y = 0.0;
    while y <= PAGE_H as f32 {
        canvas.draw_line((0.0, y), (PAGE_W as f32, y), &paint);
        y += 40.0;
    }
    paint.set_style(PaintStyle::Fill);
    let colours = [(230, 70, 60), (70, 200, 90), (70, 120, 240), (240, 200, 60), (200, 80, 220), (60, 210, 220)];
    for (i, (r, g, b)) in colours.iter().enumerate() {
        paint.set_color(Color::from_rgb(*r, *g, *b));
        let cx = 300.0 + 280.0 * i as f32;
        canvas.draw_circle((cx, 200.0 + 40.0 * (i % 2) as f32), 70.0, &paint);
        canvas.draw_circle((cx + 60.0, 820.0 - 30.0 * (i % 3) as f32), 55.0, &paint);
    }
    // a big ring that crosses the panel border, and a white bar on the left border
    paint.set_style(PaintStyle::Stroke);
    paint.set_stroke_width(14.0);
    paint.set_color(Color::WHITE);
    canvas.draw_circle((960.0, 510.0), 330.0, &paint);
    paint.set_style(PaintStyle::Fill);
    canvas.draw_rect(Rect::from_xywh(500.0, 330.0, 24.0, 360.0), &paint);
    let font = Font::from_typeface(FontMgr::new().legacy_make_typeface(None, FontStyle::bold()).expect("a typeface"), 64.0);
    paint.set_color(Color::WHITE);
    if let Some(blob) = TextBlob::new("Liquid glass 0123", &font) {
        canvas.draw_text_blob(&blob, (80.0, 1000.0), &paint);
    }
}

/// bezel 25 % of the shorter side, strength and frost scale with it (lookFor in liquid-glass.ts, base look of defaultLook)
fn look_for(w: f32, h: f32, radius: f32) -> ([f32; 4], [f32; 4]) {
    let bezel = 0.25 * w.min(h);
    let ratio = bezel / 120.0;
    let radius = radius.min(w.min(h) / 2.0);
    let strength = 170.0 * ratio;
    let frost_edge = 2.0f32.max(12.0 * ratio);
    ([radius, bezel, strength, 0.12], [2.0, frost_edge, 0.24, 0.03])
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.get(1).map(String::as_str) == Some("--compile") {
        // Compile any runtime shader and list its uniforms and children: the check of a port to SkSL.
        let path = args.get(2).expect("usage: glass-harness --compile <file.sksl>");
        let sksl = fs::read_to_string(path).unwrap();
        match RuntimeEffect::make_for_shader(&sksl, None) {
            Ok(effect) => eprintln!("{path} compiles: uniforms {:?}, children {:?}",
                                    effect.uniforms().iter().map(|u| u.name().to_string()).collect::<Vec<_>>(),
                                    effect.children().iter().map(|c| c.name().to_string()).collect::<Vec<_>>()),
            Err(e) => { eprintln!("{path} does not compile:\n{e}"); std::process::exit(1); }
        }
        return;
    }
    if args.get(1).map(String::as_str) == Some("--decode-test") {
        decode_test();
        return;
    }
    let out = args.get(1).expect("usage: glass-harness <out.png> [--backdrop <png>] [--scale <n>]");
    let mut scale = 1.0f32;
    let mut backdrop_png: Option<String> = None;
    let mut probes: Vec<String> = Vec::new();
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--scale" => { scale = args[i + 1].parse().unwrap(); i += 2; }
            "--probe" => { probes.push(args[i + 1].clone()); i += 2; }
            "--backdrop" => { backdrop_png = Some(args[i + 1].clone()); i += 2; }
            other => panic!("unknown argument {other}"),
        }
    }

    let mut page = surfaces::raster_n32_premul((PAGE_W, PAGE_H)).unwrap();
    match &backdrop_png {
        Some(path) => {
            let image = Image::from_encoded(Data::new_copy(&fs::read(path).unwrap())).unwrap();
            page.canvas().draw_image(&image, (0, 0), None);
        }
        None => draw_backdrop(page.canvas()),
    }
    let page_image = page.image_snapshot();
    if backdrop_png.is_none() {
        fs::write(format!("{out}.backdrop.png"), page_image.encode(None, EncodedImageFormat::PNG, 100).unwrap().as_bytes()).unwrap();
    }

    let sksl_path = env::var("GLASS_SKSL").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../../../ui/src/shaders/glass.sksl").to_string());
    let sksl = fs::read_to_string(sksl_path).unwrap();
    let effect = RuntimeEffect::make_for_shader(&sksl, None).unwrap_or_else(|e| panic!("glass.sksl does not compile:\n{e}"));
    eprintln!("glass.sksl compiles: {} uniform bytes, children {:?}", effect.uniform_size(),
              effect.children().iter().map(|c| c.name().to_string()).collect::<Vec<_>>());

    let (px, py, pw, ph) = PANEL;
    let (look, look2) = look_for(pw, ph, RADIUS);
    // how far the effect reaches beyond the element: the largest shift plus the frost
    let reach = (look[2] * (1.0 + look[3]) + look2[1]).ceil();

    // WebKit's paintWithFilter: the surface covers the backdrop rect (here outset by the reach) in layer pixels scaled by `scale`; the
    // filter has the local matrix layer -> surface, so the shader sees layer units
    let layer_bounds = Rect::from_xywh(px - reach, py - reach, pw + 2.0 * reach, ph + 2.0 * reach);
    let layer_to_scaled = Matrix::scale((scale, scale));
    let scaled = layer_to_scaled.map_rect(layer_bounds).0;
    let surface_rect = IRect::from_ltrb(scaled.left.floor() as i32, scaled.top.floor() as i32, scaled.right.ceil() as i32, scaled.bottom.ceil() as i32);
    let mut layer_to_surface = layer_to_scaled;
    layer_to_surface.post_translate((-surface_rect.left as f32, -surface_rect.top as f32));

    let mut surface = surfaces::raster(&ImageInfo::new_n32_premul((surface_rect.width(), surface_rect.height()), None), None, None).unwrap();
    {
        let c = surface.canvas();
        c.clear(Color::TRANSPARENT);
        c.translate((-surface_rect.left as f32, -surface_rect.top as f32));
        c.concat(&layer_to_scaled);
        // the page in layer units at the layer scale: the page is painted from its own picture, so scale it up from the page image
        c.draw_image_rect_with_sampling_options(&page_image, None, Rect::from_xywh(0.0, 0.0, PAGE_W as f32, PAGE_H as f32), SamplingOptions::default(), &Paint::default());
    }
    let source = surface.image_snapshot();

    let mut builder = RuntimeShaderBuilder::new(effect);
    builder.set_uniform_float("origin", &[px, py]).unwrap();
    builder.set_uniform_float("size", &[pw, ph]).unwrap();
    builder.set_uniform_float("look", &look).unwrap();
    builder.set_uniform_float("look2", &look2).unwrap();
    let filter = image_filters::runtime_shader_with_options(&builder, reach, "backdrop", None, false).expect("runtime image filter");
    let filter = filter.with_local_matrix(&layer_to_surface).expect("local matrix");

    // composite: the page, then the filtered backdrop clipped to the rounded rectangle (anti-aliased clip, like WebKit's clipRect()).
    // The skia-safe binding of SkImages::MakeWithFilter always returns None, so the filter runs as the image filter of a paint; the
    // canvas matrix is surface pixels -> page pixels and the local matrix of the filter maps layer units to surface pixels.
    let mut result = surfaces::raster_n32_premul((PAGE_W, PAGE_H)).unwrap();
    {
        let c = result.canvas();
        c.draw_image(&page_image, (0, 0), None);
        c.save();
        c.clip_rrect(RRect::new_rect_xy(Rect::from_xywh(px, py, pw, ph), look[0], look[0]), ClipOp::Intersect, true);
        c.scale((1.0 / scale, 1.0 / scale));
        c.translate((surface_rect.left as f32, surface_rect.top as f32));
        let mut paint = Paint::default();
        paint.set_image_filter(filter);
        c.draw_image_with_sampling_options(&source, (0.0, 0.0), SamplingOptions::default(), Some(&paint));
        c.restore();
    }
    for probe in &probes {
        let (x, y) = probe.split_once(',').unwrap();
        let (x, y): (i32, i32) = (x.parse().unwrap(), y.parse().unwrap());
        let mut px_data = [0u8; 4];
        result.read_pixels(&ImageInfo::new_n32_premul((1, 1), None), &mut px_data, 4, (x, y));
        eprintln!("pixel {x},{y} = {:?} (BGRA)", px_data);
    }
    let png = result.image_snapshot().encode(None, EncodedImageFormat::PNG, 100).unwrap();
    fs::write(out, png.as_bytes()).unwrap();
    eprintln!("wrote {out} (scale {scale}, reach {reach}, surface {}x{})", surface_rect.width(), surface_rect.height());
}

/// Runs ui/src/shaders/vframe.sksl over synthetic planes that were swapped for memory with the endian mask 7, and compares the result with the
/// conversion on the CPU (limited range, BT.709, V first as the stream says).
fn decode_test() {
    use skia_safe::{images, AlphaType, ColorType, FilterMode, MipmapMode, TileMode};
    let (w, h) = (64usize, 32usize);
    let endian = 7usize;
    let swap = |logical: &[u8]| -> Vec<u8> {
        let mut out = vec![0u8; logical.len()];
        for (p, b) in logical.iter().enumerate() {
            out[(p & !7) | ((p & 7) ^ (endian & 7))] = *b;
        }
        out
    };
    let y: Vec<u8> = (0..w * h).map(|i| 16 + ((i % w) * 219 / (w - 1)) as u8).collect();
    let uv: Vec<u8> = (0..w * h / 2).map(|i| if i % 2 == 0 { 128 + ((i / 2 % (w / 2)) as i32 * 3 - 40) as u8 } else { 128 + ((i / w) as i32 * 5 - 40) as u8 }).collect();
    let image_of = |bytes: &[u8], lines: usize| {
        let info = ImageInfo::new((w as i32 / 4, lines as i32), ColorType::RGBA8888, AlphaType::Premul, None);
        let image = images::raster_from_data(&info, Data::new_copy(bytes), w).unwrap();
        image.to_shader((TileMode::Clamp, TileMode::Clamp), skia_safe::SamplingOptions::new(FilterMode::Nearest, MipmapMode::None), None).unwrap()
    };
    let sksl = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../ui/src/shaders/vframe.sksl")).unwrap();
    let effect = RuntimeEffect::make_for_shader(&sksl, None).unwrap_or_else(|e| panic!("vframe.sksl does not compile:\n{e}"));
    let mut builder = RuntimeShaderBuilder::new(effect);
    builder.set_uniform_float("geom", &[w as f32, h as f32, (w / 4) as f32, (h / 2) as f32]).unwrap();
    // swap_uv: the logical pair is (c0, c1) = (U, V) when 0, (V, U) when 1; matrix 1 is BT.709
    builder.set_uniform_float("flags", &[1.0, 0.0, 1.0, endian as f32]).unwrap();
    builder.set_uniform_float("tone", &[0.0]).unwrap();
    builder.set_child("ty", image_of(&swap(&y), h)).unwrap();
    builder.set_child("tuv", image_of(&swap(&uv), h / 2)).unwrap();
    let shader = builder.make_shader(&Matrix::default()).unwrap();
    let mut surface = surfaces::raster_n32_premul((w as i32, h as i32)).unwrap();
    let mut paint = Paint::default();
    paint.set_shader(shader);
    surface.canvas().draw_rect(Rect::from_wh(w as f32, h as f32), &paint);
    let mut px = vec![0u8; w * h * 4];
    surface.read_pixels(&ImageInfo::new_n32_premul((w as i32, h as i32), None), &mut px, w * 4, (0, 0));
    let mut worst = 0i32;
    for row in 0..h {
        for x in 0..w {
            let yy = (f32::from(y[row * w + x]) / 255.0 - 16.0 / 255.0) * (255.0 / 219.0);
            let pair = (row / 2) * w + (x / 2) * 2;
            // flags.x = 1: the stream is V first
            let (cr, cb) = ((f32::from(uv[pair]) / 255.0 - 128.0 / 255.0) * (255.0 / 224.0), (f32::from(uv[pair + 1]) / 255.0 - 128.0 / 255.0) * (255.0 / 224.0));
            let want = [yy + 1.5748 * cr, yy - 0.187324 * cb - 0.468124 * cr, yy + 1.8556 * cb].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as i32);
            // the surface is BGRA or RGBA by platform: the harness reads N32, so compare as a set by position of the channels
            let got = [px[(row * w + x) * 4 + 2], px[(row * w + x) * 4 + 1], px[(row * w + x) * 4]].map(i32::from);
            let got_rgba = [px[(row * w + x) * 4], px[(row * w + x) * 4 + 1], px[(row * w + x) * 4 + 2]].map(i32::from);
            let d = |g: [i32; 3]| g.iter().zip(want).map(|(a, b)| (a - b).abs()).max().unwrap();
            worst = worst.max(d(got).min(d(got_rgba)));
        }
    }
    eprintln!("vframe.sksl on {w}x{h} synthetic planes, endian mask {endian}: largest difference to the CPU conversion {worst} of 255");
    assert!(worst <= 2, "the decode differs from the CPU conversion");
}
