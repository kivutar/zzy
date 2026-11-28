use gpui_kit::{fill, point, px, Bounds, Hsla, PathBuilder, Pixels, Point, Window};

const NONE: u8 = 0;
const LIGHT: u8 = 1;
const HEAVY: u8 = 2;
const DOUBLE: u8 = 3;

#[rustfmt::skip]
const ARMS: [u16; 128] = [
    101, 202, 1010, 2020, 0, 0, 0, 0, 0, 0, 0, 0, 110, 210, 120, 220,
    11, 12, 21, 22, 1100, 1200, 2100, 2200, 1001, 1002, 2001, 2002, 1110, 1210, 2110, 1120,
    2120, 2210, 1220, 2220, 1011, 1012, 2011, 1021, 2021, 2012, 1022, 2022, 111, 112, 211, 212,
    121, 122, 221, 222, 1101, 1102, 1201, 1202, 2101, 2102, 2201, 2202, 1111, 1112, 1211, 1212,
    2111, 1121, 2121, 2112, 2211, 1122, 1221, 2212, 1222, 2122, 2221, 2222, 0, 0, 0, 0,
    303, 3030, 310, 130, 330, 13, 31, 33, 1300, 3100, 3300, 1003, 3001, 3003, 1310, 3130,
    3330, 1013, 3031, 3033, 313, 131, 333, 1303, 3101, 3303, 1313, 3131, 3333, 0, 0, 0,
    0, 0, 0, 0, 1, 1000, 100, 10, 2, 2000, 200, 20, 201, 1020, 102, 2010,
];

pub(crate) fn is_builtin(c: char) -> bool {
    matches!(c, '\u{2500}'..='\u{259f}' | '\u{25a0}' | '\u{2800}'..='\u{28ff}')
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    alpha: f32,
}

fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
    Rect {
        x0,
        y0,
        x1,
        y1,
        alpha: 1.0,
    }
}

fn light_width(width: f32) -> f32 {
    (width / 8.0).round().max(1.0)
}

fn thickness(weight: u8, light: f32) -> f32 {
    match weight {
        NONE => 0.0,
        HEAVY => light * 2.0,
        _ => light,
    }
}

fn extent(weight: u8, light: f32) -> f32 {
    match weight {
        DOUBLE => light * 3.0,
        _ => thickness(weight, light),
    }
}

fn centered(center: f32, size: f32) -> f32 {
    (center - size / 2.0).round()
}

fn line_rects(arms: [u8; 4], width: f32, height: f32, light: f32) -> Vec<Rect> {
    let mut rects = Vec::new();
    for (direction, &weight) in arms.iter().enumerate() {
        if weight == NONE {
            continue;
        }
        let vertical = direction % 2 == 0;
        let (across, along) = if vertical {
            (width, height)
        } else {
            (height, width)
        };
        let (low, high) = if vertical {
            (arms[3], arms[1])
        } else {
            (arms[0], arms[2])
        };
        let opposite = arms[(direction + 2) % 4];
        let from_start = direction == 0 || direction == 3;
        let size = thickness(weight, light);
        let strokes: &[(f32, u8, u8)] = if weight == DOUBLE {
            &[(-1.0, low, high), (1.0, high, low)]
        } else {
            &[(0.0, low, high)]
        };
        for &(side, same, other) in strokes {
            let reach = if weight == DOUBLE {
                if same == DOUBLE {
                    -light + size / 2.0
                } else if other == DOUBLE {
                    light + size / 2.0
                } else {
                    extent(same.max(other), light) / 2.0
                }
            } else if low == DOUBLE || high == DOUBLE {
                if opposite != NONE {
                    0.0
                } else if low == high {
                    -light + light / 2.0
                } else {
                    light + light / 2.0
                }
            } else {
                extent(low.max(high), light) / 2.0
            };
            let a = centered(across / 2.0 + side * light, size);
            let (start, end) = if from_start {
                (0.0, (along / 2.0 + reach).round())
            } else {
                ((along / 2.0 - reach).round(), along)
            };
            rects.push(if vertical {
                rect(a, start, a + size, end)
            } else {
                rect(start, a, end, a + size)
            });
        }
    }
    rects
}

fn dash_rects(code: u32, width: f32, height: f32, light: f32) -> Vec<Rect> {
    let (count, index) = match code {
        0x2504..=0x2507 => (3, code - 0x2504),
        0x2508..=0x250b => (4, code - 0x2508),
        _ => (2, code - 0x254c),
    };
    let size = thickness(if index % 2 == 0 { LIGHT } else { HEAVY }, light);
    let vertical = index >= 2;
    let (across, along) = if vertical {
        (width, height)
    } else {
        (height, width)
    };
    let a = centered(across / 2.0, size);
    let step = along / count as f32;
    (0..count)
        .map(|i| {
            let start = (i as f32 * step).round();
            let end = (start + (step * 0.6).max(1.0)).round();
            if vertical {
                rect(a, start, a + size, end)
            } else {
                rect(start, a, end, a + size)
            }
        })
        .collect()
}

fn block_rects(code: u32, width: f32, height: f32) -> Vec<Rect> {
    let x = |eighths: u32| (width * eighths as f32 / 8.0).round();
    let y = |eighths: u32| (height * eighths as f32 / 8.0).round();
    let area = |left, top, right, bottom| rect(x(left), y(top), x(right), y(bottom));
    match code {
        0x2580 => vec![area(0, 0, 8, 4)],
        0x2581..=0x2588 => vec![area(0, 8 - (code - 0x2580), 8, 8)],
        0x2589..=0x258f => vec![area(0, 0, 0x2590 - code, 8)],
        0x2590 => vec![area(4, 0, 8, 8)],
        0x2591..=0x2593 => vec![Rect {
            alpha: (code - 0x2590) as f32 * 0.25,
            ..area(0, 0, 8, 8)
        }],
        0x2594 => vec![area(0, 0, 8, 1)],
        0x2595 => vec![area(7, 0, 8, 8)],
        _ => {
            const QUADRANTS: [u8; 10] = [4, 8, 1, 13, 9, 7, 11, 2, 6, 14];
            let bits = QUADRANTS[(code - 0x2596) as usize];
            [(0, 0), (4, 0), (0, 4), (4, 4)]
                .into_iter()
                .enumerate()
                .filter(|(bit, _)| bits & (1 << bit) != 0)
                .map(|(_, (left, top))| area(left, top, left + 4, top + 4))
                .collect()
        }
    }
}

fn braille_rects(code: u32, width: f32, height: f32) -> Vec<Rect> {
    const DOTS: [(f32, f32); 8] = [
        (0., 0.),
        (0., 1.),
        (0., 2.),
        (1., 0.),
        (1., 1.),
        (1., 2.),
        (0., 3.),
        (1., 3.),
    ];
    let size = (width / 4.0).min(height / 8.0).round().max(1.0);
    DOTS.iter()
        .enumerate()
        .filter(|(bit, _)| (code - 0x2800) & (1 << bit) != 0)
        .map(|(_, &(column, row))| {
            let left = centered(width * (1.0 + 2.0 * column) / 4.0, size);
            let top = centered(height * (1.0 + 2.0 * row) / 8.0, size);
            rect(left, top, left + size, top + size)
        })
        .collect()
}

fn square_rects(width: f32, height: f32, light: f32) -> Vec<Rect> {
    let size = (width - light).min(height).max(1.0);
    let left = ((width - size) / 2.0).floor();
    let top = centered(height / 2.0, size);
    vec![rect(left, top, left + size, top + size)]
}

fn rects(c: char, width: f32, height: f32, light: f32) -> Vec<Rect> {
    let code = c as u32;
    match code {
        0x2504..=0x250b | 0x254c..=0x254f => dash_rects(code, width, height, light),
        0x2500..=0x257f => {
            let digits = ARMS[(code - 0x2500) as usize];
            let arms = [1000, 100, 10, 1].map(|place| (digits / place % 10) as u8);
            line_rects(arms, width, height, light)
        }
        0x2580..=0x259f => block_rects(code, width, height),
        0x25a0 => square_rects(width, height, light),
        0x2800..=0x28ff => braille_rects(code, width, height),
        _ => Vec::new(),
    }
}

pub(crate) fn paint(c: char, cell: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let scale = window.scale_factor();
    let snap = |value: Pixels| (f32::from(value) * scale).round();
    let (left, top) = (snap(cell.left()), snap(cell.top()));
    let (width, height) = (snap(cell.right()) - left, snap(cell.bottom()) - top);
    let light = light_width(f32::from(cell.size.width) * scale);
    let at =
        |x: f32, y: f32| -> Point<Pixels> { point(px((left + x) / scale), px((top + y) / scale)) };

    if !matches!(c, '\u{256d}'..='\u{2573}') {
        for r in rects(c, width, height, light) {
            window.paint_quad(fill(
                Bounds::from_corners(at(r.x0, r.y0), at(r.x1, r.y1)),
                color.opacity(r.alpha),
            ));
        }
        return;
    }

    let stroke = |points: &dyn Fn(&mut PathBuilder), window: &mut Window| {
        let mut path = PathBuilder::stroke(px(light / scale));
        points(&mut path);
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    };
    let cx = centered(width / 2.0, light) + light / 2.0;
    let cy = centered(height / 2.0, light) + light / 2.0;
    let arc = match c {
        '\u{256d}' => Some((height, width)),
        '\u{256e}' => Some((height, 0.0)),
        '\u{256f}' => Some((0.0, 0.0)),
        '\u{2570}' => Some((0.0, width)),
        _ => None,
    };
    if let Some((end_y, end_x)) = arc {
        let radius = (width / 2.0).min(height / 2.0);
        let toward = |from: f32, to: f32| from + radius.copysign(to - from);
        stroke(
            &|path| {
                path.move_to(at(cx, end_y));
                path.line_to(at(cx, toward(cy, end_y)));
                path.curve_to(at(toward(cx, end_x), cy), at(cx, cy));
                path.line_to(at(end_x, cy));
            },
            window,
        );
        return;
    }
    if c != '\u{2572}' {
        stroke(
            &|path| {
                path.move_to(at(0.0, height));
                path.line_to(at(width, 0.0));
            },
            window,
        );
    }
    if c != '\u{2571}' {
        stroke(
            &|path| {
                path.move_to(at(0.0, 0.0));
                path.line_to(at(width, height));
            },
            window,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: f32 = 11.0;
    const H: f32 = 22.0;

    fn covers(c: char, x: f32, y: f32) -> bool {
        rects(c, W, H, 1.0)
            .iter()
            .any(|r| x >= r.x0 && x < r.x1 && y >= r.y0 && y < r.y1)
    }

    #[test]
    fn lines_reach_the_cell_edges() {
        for y in [0.0, H / 2.0, H - 1.0] {
            assert!(covers('│', 5.0, y), "{y}");
        }
        for x in [0.0, 5.0, W - 1.0] {
            assert!(covers('─', x, 11.0), "{x}");
        }
    }

    #[test]
    fn corners_connect_only_their_sides() {
        assert!(covers('┌', 5.0, 11.0));
        assert!(covers('┌', W - 1.0, 11.0));
        assert!(covers('┌', 5.0, H - 1.0));
        assert!(!covers('┌', 0.0, 11.0));
        assert!(!covers('┌', 5.0, 0.0));
    }

    #[test]
    fn double_crossing_is_open_in_the_middle() {
        assert!(!covers('╬', 5.0, 11.0));
        assert!(covers('╪', 5.0, 11.0));
    }

    #[test]
    fn horizontal_lines_match_across_snapped_cell_widths() {
        let line = |width| {
            let r = rects('─', width, H, 1.0)[0];
            (r.y0, r.y1)
        };
        assert_eq!(line(11.0), line(12.0));
    }

    #[test]
    fn full_block_fills_the_cell() {
        assert_eq!(rects('█', W, H, 1.0), vec![rect(0.0, 0.0, W, H)]);
    }

    #[test]
    fn square_stays_inside_its_cell() {
        let square = rects('■', W, H, 1.0)[0];
        assert!(square.x0 >= 0.0 && square.x1 < W, "{square:?}");
    }

    #[test]
    fn every_builtin_character_draws_something() {
        for code in 0x2500..=0x259f_u32 {
            if (0x256d..=0x2573).contains(&code) {
                continue;
            }
            let c = char::from_u32(code).unwrap();
            assert!(!rects(c, W, H, 1.0).is_empty(), "{c}");
        }
    }
}
