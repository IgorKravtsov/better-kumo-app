//! The drink or food in someone's hand, as the web client draws it at an avatar's bottom left
//! (`SharedSettingsModal`, read 2026-12-02): food is one of six official pictures, a bite
//! more gone in each (`round((1 − remaining) · 5)`), fetched from Kumospace like its sounds;
//! drinks are glasses whose liquid stands at `remaining` of their height. The web client's
//! glasses are drawings inside its code, not files, so Kumo draws its own in the same manner:
//! a black outline with a white rim, the liquid in a top-to-bottom gradient. No animation:
//! a sip only lowers the liquid, as there.

use iced::widget::canvas::path::Builder;
use iced::widget::canvas::{self, Frame, Path, Stroke, gradient};
use iced::{Color, Point, Rectangle, Size, color};

use crate::images::{Images, Key, Shape};

/// The food pictures, by kind, in order of bites (`/assets/01-….png` … `06-….png`).
const FOOD: [(&str, [&str; 6]); 16] = [
    (
        "cookieMitten",
        [
            "01-CtoHgxC7",
            "02-DE5UcX4L",
            "03-Baf6pKEr",
            "04-C-FMWjO4",
            "05-CrRCkDng",
            "06-CVbcgFNN",
        ],
    ),
    (
        "cookieStar",
        [
            "01-Do8IHflW",
            "02-CzKg1PF5",
            "03-CnqgkfQ_",
            "04-jTCm4Nuo",
            "05-BMYsfdYM",
            "06-Bc2NUAe7",
        ],
    ),
    (
        "cookieTree",
        [
            "01-Bl3nkcZf",
            "02-SD3ZsCMG",
            "03-CHfzJIO2",
            "04-Wmcm4DPZ",
            "05-BzTxqpZb",
            "06-Cn7KFACy",
        ],
    ),
    (
        "cupcakeBlue",
        [
            "01-D1gR6ErI",
            "02-GRPIeCaD",
            "03-Bv4XSGVw",
            "04-CeUjkPV-",
            "05-BkkJyZ1B",
            "06-LX_G7SwI",
        ],
    ),
    (
        "cupcakeGreen",
        [
            "01-Dd-4tmJd",
            "02-BxKHbNsF",
            "03-CIGHnTWg",
            "04-zruGF2f6",
            "05-_Ij_GRZJ",
            "06-B2Oxoji7",
        ],
    ),
    (
        "cupcakePink",
        [
            "01-DoKQFxhB",
            "02-CaMBQB6S",
            "03-CTrvUy0v",
            "04-BoicVwYH",
            "05-BiGngpZ7",
            "06-BhZAwPo5",
        ],
    ),
    (
        "cupcakeRed",
        [
            "01-4RpvZAtV",
            "02-Dll1vPm4",
            "03-OqiWfB5Y",
            "04-CbGCAoc5",
            "05-BMGAdTym",
            "06-ao5t4glX",
        ],
    ),
    (
        "donutBlue",
        [
            "01-WRTIGJYX",
            "02-fnEHTotI",
            "03-C01FdRRG",
            "04-Cf3_xWlE",
            "05-BRhJOHGP",
            "06-CZp7EeWH",
        ],
    ),
    (
        "donutChocolate",
        [
            "01-rH5OEsf6",
            "02-DsyjbA5U",
            "03-DYTs_BxQ",
            "04-TJG4L8q6",
            "05-BK59iIgB",
            "06-BGJE75FE",
        ],
    ),
    (
        "donutGlazed",
        [
            "01-D98PgQHD",
            "02-BS505E_B",
            "03-IjpMWaEL",
            "04-BHot-KUf",
            "05-CYrdAHN6",
            "06-bFRRGg2h",
        ],
    ),
    (
        "donutStrawberry",
        [
            "01-Ch5s_iqb",
            "02-Cnp0TyJq",
            "03-BL7tFpL1",
            "04-BNN2NQ-K",
            "05-_MTV0620",
            "06-Bue6MtHg",
        ],
    ),
    (
        "hawaiianPizza",
        [
            "01-9rbP3myC",
            "02-BQ14VK8g",
            "03-D_VQU4aw",
            "04-BvKILkF1",
            "05-BG2jCdu_",
            "06-DKBYiwBm",
        ],
    ),
    (
        "plainPizza",
        [
            "01-BktphR9s",
            "02-DWXZ1eoo",
            "03-Bv_NBhc7",
            "04-6bMThe6T",
            "05-C-TtTz4t",
            "06-B1y5hFCn",
        ],
    ),
    (
        "pepperoniPizza",
        [
            "01-CgX3QA1Z",
            "02-D9bcjJQx",
            "03-bbn7lc1R",
            "04-D8vahmn3",
            "05-BBceKCUy",
            "06-DD-AJXFM",
        ],
    ),
    (
        "supremePizza",
        [
            "01-C2nqFz5C",
            "02-DdEw1UXF",
            "03-B2U6KxpO",
            "04-BB4iNfyT",
            "05-c2Hv8WO-",
            "06-D0uoxvaZ",
        ],
    ),
    (
        "veggiePizza",
        [
            "01-DQuvWSq8",
            "02-Bj-J-RKj",
            "03-k62ETJeG",
            "04-B0lhtofR",
            "05-BgHdmdgl",
            "06-CZT23PS0",
        ],
    ),
];

/// The food pictures' size (all 40 × 41), which is also how big the web client shows them on a
/// 160 px avatar.
const FOOD_SIZE: (f32, f32) = (40.0, 41.0);

/// Which of the six pictures shows `remaining` (1 → 0) of a food: the web client's stage.
pub fn food_stage(remaining: f32) -> usize {
    ((1.0 - remaining.clamp(0.0, 1.0)) * 5.0).round() as usize
}

/// The picture of a food at `remaining`; `None` for a drink or an unknown kind.
pub fn food_url(kind: &str, remaining: f32) -> Option<String> {
    let (_, stages) = FOOD.iter().find(|(k, _)| *k == kind)?;
    Some(format!(
        "https://www.kumospace.com/assets/{}.png",
        stages[food_stage(remaining).min(5)]
    ))
}

fn food_shape() -> Shape {
    Shape::Fit {
        w: FOOD_SIZE.0 as u32,
        h: FOOD_SIZE.1 as u32,
    }
}

/// The picture to fetch for a drink in hand, if it is food.
pub fn wanted(drink: &kumo_core::space::Drink) -> Option<Key> {
    Some(Key {
        url: food_url(&drink.kind, drink.remaining)?,
        shape: food_shape(),
    })
}

/// A glass: its size in its own units (the web client's at a 160 px avatar), the inside the
/// liquid fills (top to bottom, clockwise), the line the liquid stands at when full, the
/// outline's strokes, and the liquid's colours from top to bottom.
struct Glass {
    size: (f32, f32),
    inside: &'static [(f32, f32)],
    full: f32,
    lines: &'static [&'static [(f32, f32)]],
    liquid: (Color, Color),
}

const fn glass(kind: &str) -> Option<Glass> {
    const BEER_IN: &[(f32, f32)] = &[
        (4.0, 2.0),
        (21.0, 2.0),
        (21.0, 25.0),
        (19.5, 28.0),
        (17.0, 29.0),
        (8.0, 29.0),
        (5.5, 28.0),
        (4.0, 25.0),
    ];
    const COFFEE_IN: &[(f32, f32)] = &[
        (3.0, 6.0),
        (27.0, 6.0),
        (26.0, 12.0),
        (24.0, 17.0),
        (21.0, 20.0),
        (9.0, 20.0),
        (6.0, 17.0),
        (4.0, 12.0),
    ];
    const COLA_IN: &[(f32, f32)] = &[(2.0, 4.0), (23.0, 4.0), (21.0, 30.0), (4.0, 30.0)];
    const JUICE_IN: &[(f32, f32)] = &[(4.0, 8.0), (22.0, 8.0), (22.0, 30.0), (4.0, 30.0)];
    const MARGARITA_IN: &[(f32, f32)] = &[(2.0, 7.0), (28.0, 7.0), (18.0, 16.0), (12.0, 16.0)];
    const WINE_IN: &[(f32, f32)] = &[
        (4.0, 2.0),
        (20.0, 2.0),
        (20.0, 9.0),
        (18.5, 14.0),
        (15.0, 17.0),
        (9.0, 17.0),
        (5.5, 14.0),
        (4.0, 9.0),
    ];
    const WATER_IN: &[(f32, f32)] = &[(3.0, 2.0), (27.0, 2.0), (24.0, 30.0), (6.0, 30.0)];
    const WHISKEY_IN: &[(f32, f32)] = &[(3.0, 3.0), (29.0, 3.0), (28.0, 25.0), (4.0, 25.0)];
    const BOBA_IN: &[(f32, f32)] = &[(4.0, 12.0), (26.0, 12.0), (23.0, 38.0), (7.0, 38.0)];
    const FLUTE_IN: &[(f32, f32)] = &[
        (15.0, 2.0),
        (25.0, 2.0),
        (24.5, 16.0),
        (22.0, 22.0),
        (18.0, 22.0),
        (15.5, 16.0),
    ];
    Some(match kind.as_bytes() {
        b"beer" => Glass {
            size: (33.0, 32.0),
            inside: BEER_IN,
            full: 5.0,
            lines: &[
                &[
                    (4.0, 1.0),
                    (4.0, 25.0),
                    (5.5, 28.0),
                    (8.0, 29.0),
                    (17.0, 29.0),
                    (19.5, 28.0),
                    (21.0, 25.0),
                    (21.0, 1.0),
                ],
                &[
                    (21.0, 7.0),
                    (26.0, 7.0),
                    (29.0, 9.0),
                    (29.0, 20.0),
                    (26.0, 22.0),
                    (21.0, 22.0),
                ],
            ],
            liquid: (color!(0xf6b53d), color!(0xd9822b)),
        },
        b"coffee" => Glass {
            size: (36.0, 27.0),
            inside: COFFEE_IN,
            full: 8.0,
            lines: &[
                &[
                    (3.0, 6.0),
                    (4.0, 12.0),
                    (6.0, 17.0),
                    (9.0, 20.0),
                    (21.0, 20.0),
                    (24.0, 17.0),
                    (26.0, 12.0),
                    (27.0, 6.0),
                    (3.0, 6.0),
                ],
                &[
                    (26.5, 9.0),
                    (31.0, 9.0),
                    (33.0, 11.0),
                    (33.0, 13.0),
                    (31.0, 15.0),
                    (25.5, 15.0),
                ],
                &[(1.0, 24.0), (31.0, 24.0)],
            ],
            liquid: (color!(0x8a5a2b), color!(0x5b3716)),
        },
        b"cola" => Glass {
            size: (25.0, 32.0),
            inside: COLA_IN,
            full: 7.0,
            lines: &[&[(2.0, 4.0), (4.0, 30.0), (21.0, 30.0), (23.0, 4.0)]],
            liquid: (color!(0x7a3b12), color!(0x4a2108)),
        },
        b"juice" => Glass {
            size: (27.0, 32.0),
            inside: JUICE_IN,
            full: 10.0,
            lines: &[
                &[
                    (4.0, 8.0),
                    (22.0, 8.0),
                    (22.0, 30.0),
                    (4.0, 30.0),
                    (4.0, 8.0),
                ],
                &[(17.0, 8.0), (17.0, 2.5), (21.0, 1.0)],
            ],
            liquid: (color!(0xffb347), color!(0xf57c00)),
        },
        b"margarita" => Glass {
            size: (30.0, 32.0),
            inside: MARGARITA_IN,
            full: 8.0,
            lines: &[
                &[(2.0, 7.0), (12.0, 16.0), (18.0, 16.0), (28.0, 7.0)],
                &[(15.0, 16.0), (15.0, 29.0)],
                &[(9.0, 30.0), (21.0, 30.0)],
            ],
            liquid: (color!(0xc6f26b), color!(0x7cc520)),
        },
        b"redWine" => Glass {
            size: (24.0, 32.0),
            inside: WINE_IN,
            full: 8.0,
            lines: &[
                &[
                    (4.0, 2.0),
                    (4.0, 9.0),
                    (5.5, 14.0),
                    (9.0, 17.0),
                    (15.0, 17.0),
                    (18.5, 14.0),
                    (20.0, 9.0),
                    (20.0, 2.0),
                ],
                &[(12.0, 17.0), (12.0, 29.0)],
                &[(6.0, 30.0), (18.0, 30.0)],
            ],
            liquid: (color!(0xb3261e), color!(0x6e0f0f)),
        },
        b"water" => Glass {
            size: (30.0, 32.0),
            inside: WATER_IN,
            full: 6.0,
            lines: &[&[(3.0, 2.0), (6.0, 30.0), (24.0, 30.0), (27.0, 2.0)]],
            liquid: (color!(0xbde7fa), color!(0x7cc8ee)),
        },
        b"whiskey" => Glass {
            size: (32.0, 27.0),
            inside: WHISKEY_IN,
            full: 12.0,
            lines: &[&[(3.0, 3.0), (4.0, 25.0), (28.0, 25.0), (29.0, 3.0)]],
            liquid: (color!(0xe0a04a), color!(0xa4621a)),
        },
        b"boba" => Glass {
            size: (30.0, 40.0),
            inside: BOBA_IN,
            full: 14.0,
            lines: &[
                &[(4.0, 12.0), (7.0, 38.0), (23.0, 38.0), (26.0, 12.0)],
                &[(2.0, 12.0), (28.0, 12.0)],
                &[
                    (6.0, 12.0),
                    (8.0, 8.5),
                    (12.0, 7.0),
                    (18.0, 7.0),
                    (22.0, 8.5),
                    (24.0, 12.0),
                ],
                &[(16.0, 7.0), (19.0, 0.5)],
            ],
            liquid: (color!(0xe8c39e), color!(0xc8946a)),
        },
        b"champagne" => Glass {
            size: (40.0, 40.0),
            inside: FLUTE_IN,
            full: 5.0,
            lines: &[
                &[
                    (15.0, 2.0),
                    (15.5, 16.0),
                    (18.0, 22.0),
                    (22.0, 22.0),
                    (24.5, 16.0),
                    (25.0, 2.0),
                ],
                &[(20.0, 22.0), (20.0, 36.0)],
                &[(14.0, 37.0), (26.0, 37.0)],
            ],
            liquid: (color!(0xfce38a), color!(0xe9c04b)),
        },
        _ => return None,
    })
}

/// The part of a convex `polygon` below the line `y` (screen y grows downwards).
pub fn below(polygon: &[(f32, f32)], y: f32) -> Vec<(f32, f32)> {
    let mut out = Vec::new();
    for (i, &a) in polygon.iter().enumerate() {
        let b = polygon[(i + 1) % polygon.len()];
        let (a_in, b_in) = (a.1 >= y, b.1 >= y);
        if a_in {
            out.push(a);
        }
        if a_in != b_in {
            let t = (y - a.1) / (b.1 - a.1);
            out.push((a.0 + (b.0 - a.0) * t, y));
        }
    }
    out
}

/// The size a drink or food is drawn at on a 160 px avatar; `None` for an unknown kind.
fn native_size(kind: &str) -> Option<(f32, f32)> {
    if FOOD.iter().any(|(k, _)| *k == kind) {
        Some(FOOD_SIZE)
    } else {
        glass(kind).map(|g| g.size)
    }
}

/// Where a drink or food sits beside an avatar of side `d` centred on `center`: the web
/// client's `left: -5px; bottom: 18px; transform: translate(-25%)` on the 160 px avatar.
pub fn spot(kind: &str, center: Point, d: f32) -> Option<Rectangle> {
    let (w, h) = native_size(kind)?;
    let u = d / super::map::AVATAR_SIZE;
    let (w, h) = (w * u, h * u);
    let left = center.x - d / 2.0 - 5.0 * u - 0.25 * w;
    let bottom = center.y + d / 2.0 - 18.0 * u;
    Some(Rectangle::new(
        Point::new(left, bottom - h),
        Size::new(w, h),
    ))
}

fn polyline(points: &[(f32, f32)], at: impl Fn((f32, f32)) -> Point) -> Path {
    Path::new(|p: &mut Builder| {
        for (i, &q) in points.iter().enumerate() {
            if i == 0 {
                p.move_to(at(q));
            } else {
                p.line_to(at(q));
            }
        }
    })
}

/// Draws the drink or food in someone's hand; `alpha` fades it in when just taken.
pub fn draw(
    frame: &mut Frame,
    images: &Images,
    drink: &kumo_core::space::Drink,
    center: Point,
    d: f32,
    alpha: f32,
) {
    let Some(r) = spot(&drink.kind, center, d) else {
        return;
    };
    if let Some(url) = food_url(&drink.kind, drink.remaining) {
        if let Some(img) = images.get(&url, food_shape()) {
            frame.draw_image(r, canvas::Image::new(img.handle.clone()).opacity(alpha));
        }
        return;
    }
    let Some(g) = glass(&drink.kind) else {
        return;
    };
    let u = r.width / g.size.0;
    let at = |(x, y): (f32, f32)| Point::new(r.x + x * u, r.y + y * u);
    let fade = |c: Color| Color {
        a: c.a * alpha,
        ..c
    };
    frame.fill(&polyline(g.inside, at), fade(Color::WHITE));
    let bottom = g.inside.iter().map(|p| p.1).fold(f32::MIN, f32::max);
    let level = bottom - drink.remaining.clamp(0.0, 1.0) * (bottom - g.full);
    let liquid = below(g.inside, level);
    if drink.remaining > 0.0 && liquid.len() >= 3 {
        let fill = gradient::Linear::new(at((0.0, level)), at((0.0, bottom)))
            .add_stop(0.0, fade(g.liquid.0))
            .add_stop(1.0, fade(g.liquid.1));
        frame.fill(&polyline(&liquid, at), fill);
    }
    let rim = Stroke::default()
        .with_width(3.6 * u)
        .with_color(fade(Color::WHITE))
        .with_line_cap(canvas::LineCap::Round)
        .with_line_join(canvas::LineJoin::Round);
    let ink = Stroke::default()
        .with_width(1.7 * u)
        .with_color(fade(Color::BLACK))
        .with_line_cap(canvas::LineCap::Round)
        .with_line_join(canvas::LineJoin::Round);
    for stroke in [rim, ink] {
        for line in g.lines {
            frame.stroke(&polyline(line, at), stroke);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DRINKS: [&str; 10] = [
        "beer",
        "boba",
        "champagne",
        "coffee",
        "cola",
        "juice",
        "margarita",
        "redWine",
        "water",
        "whiskey",
    ];

    #[test]
    fn every_drink_and_food_of_the_web_client_is_drawn() {
        for kind in DRINKS {
            assert!(glass(kind).is_some(), "{kind}");
            assert!(food_url(kind, 1.0).is_none(), "{kind}");
        }
        for (kind, _) in FOOD {
            assert!(food_url(kind, 1.0).is_some(), "{kind}");
        }
        assert!(spot("tea", Point::ORIGIN, 160.0).is_none());
    }

    #[test]
    fn food_loses_a_bite_per_fifth() {
        assert_eq!(food_stage(1.0), 0);
        assert_eq!(food_stage(0.8), 1);
        assert_eq!(food_stage(0.2), 4);
        assert_eq!(food_stage(0.0), 5);
        assert_eq!(
            food_url("plainPizza", 0.6).as_deref(),
            Some("https://www.kumospace.com/assets/03-Bv_NBhc7.png")
        );
    }

    #[test]
    fn the_liquid_is_what_lies_below_its_level() {
        let square = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        let half = below(&square, 4.0);
        assert_eq!(
            half,
            vec![(10.0, 4.0), (10.0, 10.0), (0.0, 10.0), (0.0, 4.0)]
        );
        assert_eq!(below(&square, -1.0).len(), 4);
        assert!(below(&square, 11.0).is_empty());
    }

    #[test]
    fn drinks_sit_at_the_avatars_bottom_left_and_scale() {
        let r = spot("beer", Point::ORIGIN, 160.0).unwrap();
        assert!((r.x - (-80.0 - 5.0 - 33.0 / 4.0)).abs() < 1e-3);
        assert!((r.y + r.height - 62.0).abs() < 1e-3);
        let half = spot("beer", Point::ORIGIN, 80.0).unwrap();
        assert!((half.width - r.width / 2.0).abs() < 1e-3);
    }
}
