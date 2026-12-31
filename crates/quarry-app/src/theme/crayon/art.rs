//! Native rendering of the website's paper, wax.js artwork and pencil borders.
//! Layers are absolute children, so they don't change control sizes or text layout.
use std::borrow::Cow;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::*;
use image::Frame;

use crate::theme::{Artwork, PaletteExt as _};

type Picture = Arc<RenderImage>;

struct Materials {
    fonts: bool,
    paper: [Picture; 2],
    wax: Picture,
    grain: Picture,
    frames: [[Picture; 3]; 2],
    rule: [Picture; 2],
    teal: Picture,
    yellow: Picture,
    crayons: Picture,
    carton: Picture,
    pencil: Picture,
}
impl Global for Materials {}

fn picture(bytes: &[u8], invert: bool) -> Picture {
    let mut rgba = image::load_from_memory(bytes).expect("bundled Crayon WebP").into_rgba8();
    for pixel in rgba.pixels_mut() {
        if invert {
            for channel in &mut pixel.0[..3] {
                *channel = 255 - *channel;
            }
        }
        pixel.0.swap(0, 2); // GPUI stores BGRA
    }
    Arc::new(RenderImage::new([Frame::new(rgba)]))
}

/// Register fonts once per application and share a fixed set of GPU sprites.
pub(super) fn load(cx: &mut App) -> bool {
    if let Some(materials) = cx.try_global::<Materials>() {
        return materials.fonts;
    }
    let fonts = cx.text_system().add_fonts(vec![
        Cow::Borrowed(include_bytes!("../../../assets/crayon/shantell-400.ttf")),
        Cow::Borrowed(include_bytes!("../../../assets/crayon/shantell-600.ttf")),
        Cow::Borrowed(include_bytes!("../../../assets/crayon/shantell-800.ttf")),
        Cow::Borrowed(include_bytes!("../../../assets/crayon/comic-mono-400.ttf")),
    ]);
    if let Err(err) = &fonts {
        eprintln!("Could not load Crayon fonts: {err}");
    }
    macro_rules! asset {
        ($name:literal) => {
            include_bytes!(concat!("../../../assets/crayon/", $name, ".webp"))
        };
    }
    let fonts = fonts.is_ok();
    cx.set_global(Materials {
        fonts,
        paper: [picture(asset!("fiber"), false), picture(asset!("fibl"), false)],
        wax: picture(asset!("wax"), false),
        grain: picture(asset!("waxt"), false),
        frames: [false, true].map(|dark| [asset!("f1").as_slice(), asset!("f2"), asset!("f3")].map(|bytes| picture(bytes, dark))),
        rule: [false, true].map(|dark| picture(asset!("rule"), dark)),
        teal: picture(asset!("teal"), false),
        yellow: picture(asset!("swash"), false),
        crayons: picture(asset!("crayons"), false),
        carton: picture(asset!("carton"), false),
        pencil: picture(asset!("pencil"), false),
    });
    fonts
}

fn draw(window: &mut Window, image: &Picture, clip: Bounds<Pixels>, area: Bounds<Pixels>) {
    let _ = window.paint_image(clip, area, Corners::default(), image.clone(), 0, false);
}

fn tile(bounds: Bounds<Pixels>, image: &Picture, step: f32, window: &mut Window) {
    let visible = bounds.intersect(&window.content_mask().bounds);
    if visible.size.width <= px(0.) || visible.size.height <= px(0.) {
        return;
    }
    let step = px(step);
    let first = |v: Pixels, start: Pixels| start + step * ((v - start) / step).floor();
    let mut y = first(visible.top(), bounds.top());
    while y < visible.bottom() {
        let mut x = first(visible.left(), bounds.left());
        while x < visible.right() {
            draw(window, image, bounds, Bounds::new(point(x, y), size(step, step)));
            x += step;
        }
        y += step;
    }
}

// Like border-image on the site, scale the four edges independently so the
// pencil stays the same thickness on both a small button and a wide panel.
fn frame(b: Bounds<Pixels>, image: &Picture, window: &mut Window) {
    let edge = px(6.).min(b.size.width / 2.).min(b.size.height / 2.);
    if edge <= px(0.) {
        return;
    }
    let axis = |lo: Pixels, hi: Pixels, source: f32| {
        let scale = (hi - lo - edge * 2.) / (source - 64.);
        [
            (lo - edge, edge * 2., lo - edge, source * edge / 16.),
            (lo + edge, hi - lo - edge * 2., lo + edge - scale * 32., source * scale),
            (hi - edge, edge * 2., hi + edge - source * edge / 16., source * edge / 16.),
        ]
    };
    for (i, (x, w, left, width)) in axis(b.left(), b.right(), 480.).into_iter().enumerate() {
        for (j, (y, h, top, height)) in axis(b.top(), b.bottom(), 320.).into_iter().enumerate() {
            if i != 1 || j != 1 {
                draw(
                    window,
                    image,
                    Bounds::new(point(x, y), size(w, h)),
                    Bounds::new(point(left, top), size(width, height)),
                );
            }
        }
    }
}

// One short three-frame pencil "boil" per pointer entry, then stop redrawing.
fn hover_frame(window: &mut Window, hovered: bool) -> usize {
    window.with_global_id("crayon-hover".into(), |id, window| {
        window.with_element_state(id, |start: Option<Option<Instant>>, window| {
            let start = hovered.then(|| start.flatten().unwrap_or_else(Instant::now));
            let step = start.map_or(3, |s| s.elapsed().as_millis() / 140);
            if step < 3 {
                window.request_animation_frame();
            }
            ((step % 3) as usize, start)
        })
    })
}

pub(super) const ARTWORK: Artwork = Artwork {
    surface: || paper().into_any_element(),
    tint: |dark| wax(dark).into_any_element(),
    frame: |interactive| pencil(interactive).into_any_element(),
    frame_radius: px(3.),
    active: || marked().into_any_element(),
    divider: |top| rule(top).into_any_element(),
    highlight: || wax_fill().into_any_element(),
    paint_bar: |bounds, window, cx| {
        if bounds.size.width >= px(3.) {
            paint_wax(bounds, window, cx);
        }
    },
    logo: || box_of_crayons().into_any_element(),
    signature: || signature().into_any_element(),
};

fn paper() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |b, _, window, cx| {
            let paper = &cx.global::<Materials>().paper[cx.palette().dark as usize];
            tile(b, paper, 192., window);
        },
    )
    .absolute()
    .inset_0()
    .opacity(0.78)
}

fn wax(dark: bool) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |b, _, window, cx| {
            tile(b, &cx.global::<Materials>().grain, 150., window);
        },
    )
    .absolute()
    .inset_0()
    .opacity(if dark { 0.32 } else { 0.55 })
}

fn pencil(interactive: bool) -> impl IntoElement {
    canvas(
        move |b, window, cx| (interactive && !cx.reduce_motion()).then(|| window.insert_hitbox(b, HitboxBehavior::Normal)),
        |b, hit, window, cx| {
            let variant = (f32::from(b.size.width) as usize / 10) % 3;
            let index = (variant + hit.map_or(0, |h| hover_frame(window, h.is_hovered(window)))) % 3;
            frame(b, &cx.global::<Materials>().frames[cx.palette().dark as usize][index], window);
        },
    )
    .absolute()
    .inset_0()
    .opacity(0.82)
}

fn marked() -> impl IntoElement {
    div().absolute().inset_0().with_animation(
        "crayon-mark",
        Animation::new(Duration::from_millis(260)).with_max_fps(30.),
        |d, t| {
            d.child(
                canvas(
                    |_, _, _| (),
                    move |b, _, window, cx| {
                        let ink = &cx.global::<Materials>().teal;
                        let mut clip = b;
                        clip.size.width *= t;
                        draw(window, ink, clip, b);
                    },
                )
                .absolute()
                .left(px(3.))
                .right(px(3.))
                .bottom_0()
                .h(px(5.)),
            )
        },
    )
}

fn rule(top: Option<Pixels>) -> impl IntoElement {
    let rule = canvas(
        |_, _, _| (),
        |b, _, window, cx| {
            draw(window, &cx.global::<Materials>().rule[cx.palette().dark as usize], b, b);
        },
    )
    .absolute()
    .left_0()
    .right_0()
    .h(px(4.));
    match top {
        Some(y) => rule.top(y - px(2.)),
        None => rule.bottom(px(-1.)),
    }
}

fn paint_wax(b: Bounds<Pixels>, window: &mut Window, cx: &App) {
    let art = cx.global::<Materials>();
    tile(b, if cx.palette().dark { &art.grain } else { &art.wax }, 144., window);
}

fn wax_fill() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |b, _, window, cx| {
            paint_wax(b, window, cx);
        },
    )
    .absolute()
    .inset_0()
    .opacity(0.44)
}

fn box_of_crayons() -> impl IntoElement {
    div().w(px(114.)).h(px(92.)).with_animation(
        "crayon-box",
        Animation::new(Duration::from_millis(660)).with_max_fps(30.),
        |d, t| {
            d.child(
                canvas(
                    |_, _, _| (),
                    move |b, _, window, cx| {
                        let art = cx.global::<Materials>();
                        let lift = 1. - (1. - t).powi(3) + (t * std::f32::consts::PI).sin() * 0.16;
                        let back = Bounds::new(b.origin + point(px(0.), px(30. * (1. - lift))), size(px(114.), px(47.5)));
                        let front = Bounds::new(b.origin + point(px(0.), px(24.5)), size(px(114.), px(67.5)));
                        draw(window, &art.crayons, back, back);
                        draw(window, &art.carton, front, front);
                    },
                )
                .size_full(),
            )
        },
    )
}

fn signature() -> impl IntoElement {
    div()
        .absolute()
        .left(px(-5.))
        .right(px(-5.))
        .bottom(px(-3.))
        .h(px(10.))
        .with_animation(
            "crayon-signature",
            Animation::new(Duration::from_millis(950)).with_max_fps(30.),
            |d, t| {
                d.child(
                    canvas(
                        |_, _, _| (),
                        move |b, _, window, cx| {
                            let art = cx.global::<Materials>();
                            let mut clip = b;
                            clip.size.width *= ((t - 0.20) / 0.66).clamp(0., 1.);
                            draw(window, &art.yellow, clip, b);
                            let line = Bounds::new(b.origin + point(px(0.), px(4.)), size(b.size.width, px(4.)));
                            draw(window, &art.rule[cx.palette().dark as usize], clip, line);
                            if t < 1. {
                                let tip = point(clip.right() - px(4.), b.top() - px(43. + 24. * ((t - 0.86) / 0.14).max(0.)));
                                let pencil = Bounds::new(tip, size(px(66.), px(53.)));
                                draw(window, &art.pencil, pencil, pencil);
                            }
                        },
                    )
                    .size_full(),
                )
            },
        )
}
