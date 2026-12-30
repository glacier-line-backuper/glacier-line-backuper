//! What a field of one colour is, and where what was written in a bubble ends.
//!
//! A bubble of text is a field of one colour, and so is a photo of a page of text: a picture
//! of another screen, a scanned letter. And LINE draws what lies behind an address under the
//! text, in the same bubble. Both are told here by how LINE lays a bubble out, before
//! anything is read: the words of a bubble keep clear of its edges and stand as far apart as
//! every other line of the chat, and what lies behind an address stands beside a thin
//! upright bar.

use super::{Colour, Measures, Rect, near, pixel, runs};
use crate::vlm::Picture;

/// How LINE lays out a bubble of text on a phone, in the lengths of [`Measures::phone`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bubble {
    /// The band along the left, upper and lower edge of a bubble that its words keep clear
    /// of: from so far inside the edge, to so far.
    pub clear: [f64; 2],
    /// How far from a corner the band begins: the corners are round.
    pub corner: f64,
    /// The bar beside what lies behind an address: between how far from the left edge of
    /// the bubble it stands, how high it is at least, and how far left and right of it
    /// nothing is drawn.
    pub bar: [f64; 4],
}

impl Bubble {
    /// The bubbles of the chat these lengths are of, where they were measured: on a phone.
    pub fn of(metrics: &Measures) -> Option<Self> {
        // A window on a computer has a field under the list, and bubbles of its own.
        metrics.foot.is_none().then_some(Self {
            clear: [8.0, 22.0],
            corner: 40.0,
            bar: [26.0, 44.0, 70.0, 8.0],
        })
    }
}

/// How much closer than the lines of the chat the lines of a field must stand at most, for
/// it to be a picture of text.
const SMALL: f64 = 0.7;
/// How broad the bar beside what lies behind an address is, at least and at most, in the
/// lengths of [`Measures::phone`].
const BAR: [f64; 2] = [3.0, 10.0];
/// How many lines tell how far the lines of a field are apart.
const LINES: usize = 4;

/// How far the lines drawn on a field are apart, where it shows at least [`LINES`] of them:
/// the middle one of the distances. `step` is how far the lines of the chat are apart.
pub fn lines_apart(picture: &Picture, field: Rect, fill: Colour, step: f64) -> Option<f64> {
    // Past the round corners of the field, and without what runs down most of it (a frame,
    // a bar): the rows something is drawn in. Lines far smaller than those of the chat stay
    // apart, since only a gap as small as that inside a letter is closed, and what is as
    // low as a dot or a stroke under a word is no line.
    let (w, h) = (field.width(), field.height());
    let edge = ((0.8 * step) as usize).max(w / 12);
    if w <= 2 * edge + 8 || h == 0 {
        return None;
    }
    let ink = |x: usize, y: usize| !near(pixel(picture, x, y), fill, 48);
    let columns: Vec<usize> = (field.x0 + edge..field.x1 - edge)
        .filter(|x| (field.y0..field.y1).filter(|y| ink(*x, *y)).count() * 10 <= h * 6)
        .collect();
    let rows = (field.y0..field.y1).map(|y| columns.iter().any(|x| ink(*x, y)));
    let lines: Vec<(usize, usize)> = runs(rows, (0.04 * step) as usize)
        .into_iter()
        .filter(|(from, to)| (to - from) as f64 > 0.12 * step)
        .collect();
    if lines.len() < LINES {
        return None;
    }
    let mut apart: Vec<f64> = lines
        .windows(2)
        .map(|pair| {
            (pair[1].0 as f64 + pair[1].1 as f64 - pair[0].0 as f64 - pair[0].1 as f64) / 2.0
        })
        .collect();
    apart.sort_by(f64::total_cmp);
    Some(apart[apart.len() / 2])
}

/// Whether the lines on a field stand clearly closer than the lines of the chat do: the
/// writing of a bubble is of one size all through a chat, and a picture of text shows its
/// text smaller.
pub fn small_writing(picture: &Picture, field: Rect, fill: Colour, step: f64) -> bool {
    lines_apart(picture, field, fill, step).is_some_and(|apart| apart <= SMALL * step)
}

/// Where something is drawn that the words of a bubble keep clear of: close along its left,
/// its upper and its lower edge, in that order.
pub fn drawn_to_the_edge(
    picture: &Picture,
    frame: Rect,
    fill: Colour,
    bubble: &Bubble,
    unit: f64,
) -> [bool; 3] {
    let px = |length: f64| (length * unit).round() as usize;
    let (from, to, corner) = (px(bubble.clear[0]), px(bubble.clear[1]), px(bubble.corner));
    if frame.width() < 2 * corner + px(30.0) || frame.height() < 2 * to {
        return [false; 3];
    }
    let drawn = |band: Rect| {
        let all = band.width() * band.height();
        if band.x1 <= band.x0 || band.y1 <= band.y0 || all == 0 {
            return false;
        }
        let ink = (band.y0..band.y1)
            .flat_map(|y| (band.x0..band.x1).map(move |x| (x, y)))
            .filter(|(x, y)| !near(pixel(picture, *x, *y), fill, 48))
            .count();
        ink * 5 > all
    };
    let across = |y0: usize| Rect {
        x0: frame.x0 + corner,
        x1: frame.x1 - corner,
        y0,
        y1: y0 + (to - from),
    };
    // Along the left edge only where the field is higher than its corners.
    let left = frame.height() >= 2 * corner + px(12.0)
        && drawn(Rect {
            x0: frame.x0 + from,
            x1: frame.x0 + to,
            y0: frame.y0 + corner,
            y1: frame.y1 - corner,
        });
    [
        left,
        drawn(across(frame.y0 + from)),
        drawn(across(frame.y1 - to)),
    ]
}

/// The row a thin upright bar begins at, in a bubble: under it stands what lies behind an
/// address of the text, which is not what was written.
pub fn bar_of_a_card(
    picture: &Picture,
    field: Rect,
    fill: Colour,
    bubble: &Bubble,
    unit: f64,
) -> Option<usize> {
    let px = |length: f64| (length * unit).round() as usize;
    let [from, to, high, clear] = bubble.bar;
    let (high, clear) = (px(high).max(8), px(clear).max(2));
    let broad = (px(BAR[0]).max(2), px(BAR[1]));
    let ground = |x: usize, y: usize| near(pixel(picture, x, y), fill, 6);
    ((field.x0 + px(from))..(field.x0 + px(to) + 1).min(field.x1.saturating_sub(clear)))
        .filter_map(|x| {
            let mut run: Option<(usize, Colour)> = None;
            let mut found = None;
            for y in field.y0..=field.y1 {
                let c = (y < field.y1).then(|| pixel(picture, x, y));
                match (run, c) {
                    (Some((_, of)), Some(c)) if c == of => {}
                    (before, c) => {
                        if let Some((start, _)) = before.filter(|(start, _)| y - start >= high) {
                            // Thin: the ground of the bubble shows left and right of it.
                            let free = (start..y)
                                .filter(|row| ground(x - clear, *row) && ground(x + clear, *row))
                                .count();
                            // And a bar, not a line: the frame of a sign is thinner.
                            let (middle, of) = ((start + y) / 2, pixel(picture, x, start));
                            let same = |x: &usize| pixel(picture, *x, middle) == of;
                            let wide = 1
                                + (field.x0..x).rev().take_while(same).count()
                                + (x + 1..field.x1).take_while(same).count();
                            if free * 10 >= (y - start) * 9 && (broad.0..=broad.1).contains(&wide) {
                                found = Some(start);
                                break;
                            }
                        }
                        run = c.filter(|c| !near(*c, fill, 6)).map(|c| (y, c));
                    }
                }
            }
            found
        })
        .min()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILL: Colour = [42, 42, 42];
    const INK: Colour = [250, 250, 250];

    fn canvas(w: usize, h: usize) -> Picture {
        Picture {
            width: w as u32,
            height: h as u32,
            pixels: FILL.iter().copied().cycle().take(w * h * 3).collect(),
        }
    }

    fn paint(picture: &mut Picture, part: Rect, colour: Colour) {
        let w = picture.width as usize;
        for y in part.y0..part.y1 {
            for x in part.x0..part.x1 {
                picture.pixels[(y * w + x) * 3..(y * w + x) * 3 + 3].copy_from_slice(&colour);
            }
        }
    }

    /// Lines of made-up writing: blocks `high` high, `apart` from one to the next.
    fn written(
        picture: &mut Picture,
        x: (usize, usize),
        from: usize,
        high: usize,
        apart: usize,
        lines: usize,
    ) {
        for line in 0..lines {
            let y0 = from + line * apart;
            for word in (x.0..x.1.saturating_sub(30)).step_by(44) {
                paint(
                    picture,
                    Rect {
                        x0: word,
                        x1: word + 30,
                        y0,
                        y1: y0 + high,
                    },
                    INK,
                );
            }
        }
    }

    const PHONE: Bubble = Bubble {
        clear: [8.0, 22.0],
        corner: 40.0,
        bar: [26.0, 44.0, 70.0, 8.0],
    };

    #[test]
    fn lines_as_far_apart_as_the_chats_are_a_bubble() {
        let mut picture = canvas(600, 400);
        let field = Rect {
            x0: 0,
            y0: 0,
            x1: 600,
            y1: 400,
        };
        written(&mut picture, (34, 560), 30, 36, 56, 6);
        let apart = lines_apart(&picture, field, FILL, 56.0).unwrap();
        assert!((apart - 56.0).abs() < 1.0, "{apart}");
        assert!(!small_writing(&picture, field, FILL, 56.0));
    }

    #[test]
    fn lines_much_closer_than_the_chats_are_a_picture_of_text() {
        let mut picture = canvas(600, 400);
        let field = Rect {
            x0: 0,
            y0: 0,
            x1: 600,
            y1: 400,
        };
        written(&mut picture, (10, 590), 12, 14, 24, 14);
        let apart = lines_apart(&picture, field, FILL, 56.0).unwrap();
        assert!((apart - 24.0).abs() < 1.0, "{apart}");
        assert!(small_writing(&picture, field, FILL, 56.0));
    }

    #[test]
    fn a_few_lines_do_not_tell_how_far_apart_they_are() {
        let mut picture = canvas(600, 200);
        let field = Rect {
            x0: 0,
            y0: 0,
            x1: 600,
            y1: 200,
        };
        written(&mut picture, (10, 590), 12, 14, 24, 3);
        assert_eq!(lines_apart(&picture, field, FILL, 56.0), None);
        assert!(!small_writing(&picture, field, FILL, 56.0));
    }

    #[test]
    fn a_line_under_words_is_no_line_of_its_own() {
        // An address is underlined: the lines under it do not halve the distance.
        let mut picture = canvas(600, 400);
        let field = Rect {
            x0: 0,
            y0: 0,
            x1: 600,
            y1: 400,
        };
        written(&mut picture, (34, 560), 30, 34, 56, 5);
        for line in 0..5 {
            let y0 = 30 + line * 56 + 38;
            paint(
                &mut picture,
                Rect {
                    x0: 34,
                    x1: 540,
                    y0,
                    y1: y0 + 3,
                },
                INK,
            );
        }
        assert!(!small_writing(&picture, field, FILL, 56.0));
    }

    #[test]
    fn the_words_of_a_bubble_keep_clear_of_its_edges() {
        let mut picture = canvas(600, 300);
        let frame = Rect {
            x0: 0,
            y0: 0,
            x1: 600,
            y1: 300,
        };
        written(&mut picture, (34, 560), 29, 36, 56, 4);
        assert_eq!(
            drawn_to_the_edge(&picture, frame, FILL, &PHONE, 1.0),
            [false; 3]
        );
    }

    #[test]
    fn what_is_drawn_up_to_the_edge_is_no_bubble() {
        // A picture of text with its words from the very left.
        let mut picture = canvas(600, 300);
        let frame = Rect {
            x0: 0,
            y0: 0,
            x1: 600,
            y1: 300,
        };
        written(&mut picture, (4, 590), 60, 44, 56, 4);
        paint(
            &mut picture,
            Rect {
                x0: 6,
                x1: 30,
                y0: 40,
                y1: 260,
            },
            INK,
        );
        assert_eq!(
            drawn_to_the_edge(&picture, frame, FILL, &PHONE, 1.0),
            [true, false, false]
        );
        // And one with a heading right under its upper edge.
        let mut picture = canvas(600, 300);
        paint(
            &mut picture,
            Rect {
                x0: 60,
                x1: 540,
                y0: 6,
                y1: 26,
            },
            INK,
        );
        assert_eq!(
            drawn_to_the_edge(&picture, frame, FILL, &PHONE, 1.0),
            [false, true, false]
        );
    }

    #[test]
    fn the_bar_beside_what_lies_behind_an_address_is_found() {
        let mut picture = canvas(700, 400);
        let field = Rect {
            x0: 0,
            y0: 0,
            x1: 700,
            y1: 400,
        };
        written(&mut picture, (34, 660), 29, 36, 56, 3);
        paint(
            &mut picture,
            Rect {
                x0: 32,
                x1: 37,
                y0: 220,
                y1: 330,
            },
            [70, 70, 70],
        );
        written(&mut picture, (60, 500), 226, 34, 54, 2);
        assert_eq!(bar_of_a_card(&picture, field, FILL, &PHONE, 1.0), Some(220));
    }

    #[test]
    fn a_text_without_a_bar_is_all_text() {
        let mut picture = canvas(700, 400);
        let field = Rect {
            x0: 0,
            y0: 0,
            x1: 700,
            y1: 400,
        };
        written(&mut picture, (34, 660), 29, 36, 56, 6);
        assert_eq!(bar_of_a_card(&picture, field, FILL, &PHONE, 1.0), None);
        // A broad field of another colour at the left is no bar: a picture in the bubble.
        paint(
            &mut picture,
            Rect {
                x0: 30,
                x1: 200,
                y0: 120,
                y1: 300,
            },
            [70, 70, 70],
        );
        assert_eq!(bar_of_a_card(&picture, field, FILL, &PHONE, 1.0), None);
        // Nor is the frame of a sign, a line as high as a bar.
        let mut picture = canvas(700, 400);
        paint(
            &mut picture,
            Rect {
                x0: 30,
                x1: 32,
                y0: 60,
                y1: 160,
            },
            [70, 70, 70],
        );
        assert_eq!(bar_of_a_card(&picture, field, FILL, &PHONE, 1.0), None);
        // Nor is a stroke as low as a letter.
        let mut picture = canvas(700, 400);
        paint(
            &mut picture,
            Rect {
                x0: 34,
                x1: 38,
                y0: 30,
                y1: 70,
            },
            INK,
        );
        assert_eq!(bar_of_a_card(&picture, field, FILL, &PHONE, 1.0), None);
    }
}
