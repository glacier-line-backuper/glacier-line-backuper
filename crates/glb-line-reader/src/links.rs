//! The line of words LINE for Windows and for Mac draws under a photo, a video or a file: "Save | Save as |
//! Share | ...". LINE tells nothing of it to the system, so it is found in a picture of the
//! window: a line of writing made of words with thin upright strokes between them. Which word
//! is which is told by their order alone, so this holds in every language LINE is set to.

/// A part of a picture: from `left` to `right` and from `top` to `bottom`, the ends left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Band {
    pub left: usize,
    pub right: usize,
    pub top: usize,
    pub bottom: usize,
}

/// How many words the line that offers saving has.
const WORDS: usize = 4;

/// The stretches of `marked` that are set, as (first, one past the last).
fn runs(marked: &[bool]) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut start = None;
    for (at, set) in marked.iter().copied().chain([false]).enumerate() {
        match (set, start) {
            (true, None) => start = Some(at),
            (false, Some(begun)) => {
                found.push((begun, at));
                start = None;
            }
            _ => {}
        }
    }
    found
}

/// A line of writing in a band: where it begins, how high it is, and its parts from left to
/// right (words and strokes), each as (first, one past the last) counted from the band's left.
struct Written {
    top: usize,
    high: usize,
    parts: Vec<(usize, usize)>,
    /// Which of the parts are thin and most of the line high.
    strokes: Vec<bool>,
}

/// The lines of writing in `band`, the lowest first.
fn written(points: &[u8], width: usize, band: Band) -> Vec<Written> {
    let height = points.len() / 4 / width.max(1);
    let band = Band {
        left: band.left.min(width),
        right: band.right.min(width),
        top: band.top.min(height),
        bottom: band.bottom.min(height),
    };
    if band.right < band.left + 40 || band.bottom < band.top + 8 {
        return Vec::new();
    }
    let point = |x: usize, y: usize| {
        let at = (y * width + x) * 4;
        [points[at], points[at + 1], points[at + 2]]
    };
    // What the band is filled with: the colour most of it has.
    let mut counts = std::collections::HashMap::<[u8; 3], usize>::new();
    for y in band.top..band.bottom {
        for x in band.left..band.right {
            *counts.entry(point(x, y)).or_default() += 1;
        }
    }
    let Some((ground, _)) = counts.into_iter().max_by_key(|(_, count)| *count) else {
        return Vec::new();
    };
    let inked = |x: usize, y: usize| {
        let here = point(x, y);
        (0..3).any(|c| here[c].abs_diff(ground[c]) > 24)
    };
    let rows: Vec<bool> = (band.top..band.bottom)
        .map(|y| (band.left..band.right).any(|x| inked(x, y)))
        .collect();
    let mut found = Vec::new();
    for (first, last) in runs(&rows).into_iter().rev() {
        let high = last - first;
        // (A Mac draws two points for one.)
        if !(8..=44).contains(&high) {
            continue;
        }
        let (top, bottom) = (band.top + first, band.top + last);
        let columns: Vec<bool> = (band.left..band.right)
            .map(|x| (top..bottom).any(|y| inked(x, y)))
            .collect();
        // The letters of a word stand closer than a quarter of the line's height.
        let apart = (high / 4).max(2);
        let mut parts: Vec<(usize, usize)> = Vec::new();
        for (from, to) in runs(&columns) {
            match parts.last_mut() {
                Some(part) if from - part.1 < apart => part.1 = to,
                _ => parts.push((from, to)),
            }
        }
        let strokes = parts
            .iter()
            .map(|part| {
                part.1 - part.0 <= (high / 5).max(2)
                    && (top..bottom)
                        .filter(|y| inked(band.left + part.0, *y))
                        .count()
                        * 5
                        >= high * 3
            })
            .collect();
        found.push(Written {
            top,
            high,
            parts,
            strokes,
        });
    }
    found
}

/// What LINE has drawn under a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Links {
    /// The line that offers saving: in the picture, the middles of its first two words, "Save"
    /// and "Save as", and of the line.
    Offered {
        save: usize,
        save_as: usize,
        y: usize,
    },
    /// The line LINE draws instead once it has saved the file: one word fewer, since the two
    /// for saving have become one that opens the folder. LINE does not save such a file
    /// again.
    Saved,
}

/// The line of links in `band` of a picture: the lowest line of writing there that is made
/// as such a line is (word, stroke, word, stroke, ...). The picture is four numbers a point
/// (blue, green, red and one more), row after row, `width` points a row. `None` where there
/// is no such line: then nothing may be pressed.
pub fn links(points: &[u8], width: usize, band: Band) -> Option<Links> {
    let left = band.left.min(width);
    written(points, width, band).into_iter().find_map(|line| {
        let alternates = line.parts.len() % 2 == 1
            && line
                .parts
                .iter()
                .zip(&line.strokes)
                .enumerate()
                .all(|(at, (part, stroke))| {
                    if at % 2 == 1 {
                        *stroke
                    } else {
                        !*stroke && part.1 - part.0 >= line.high
                    }
                });
        if !alternates {
            return None;
        }
        match line.parts.len().div_ceil(2) {
            WORDS => {
                let middle = |part: (usize, usize)| left + (part.0 + part.1) / 2;
                Some(Links::Offered {
                    save: middle(line.parts[0]),
                    save_as: middle(line.parts[2]),
                    y: line.top + line.high / 2,
                })
            }
            words if words + 1 == WORDS => Some(Links::Saved),
            _ => None,
        }
    })
}

/// What was found in `band`, for diagnosis: of each line of writing how high it is and how
/// wide its parts are (a stroke as `|`). Nothing of what is written.
pub fn told(points: &[u8], width: usize, band: Band) -> String {
    let lines: Vec<String> = written(points, width, band)
        .iter()
        .map(|line| {
            let parts: Vec<String> = line
                .parts
                .iter()
                .zip(&line.strokes)
                .map(|(part, stroke)| {
                    if *stroke {
                        "|".to_string()
                    } else {
                        (part.1 - part.0).to_string()
                    }
                })
                .collect();
            format!("{} high at {}: {}", line.high, line.top, parts.join(" "))
        })
        .collect();
    format!(
        "{}x{}: {}",
        band.right.saturating_sub(band.left),
        band.bottom.saturating_sub(band.top),
        if lines.is_empty() {
            "nothing written".to_string()
        } else {
            lines.join("; ")
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDTH: usize = 400;
    const HEIGHT: usize = 80;

    /// A dark picture with words (blocks of grey with gaps of one point, as letters have) and
    /// strokes at the given places of the row `top`.
    fn picture(top: usize, words: &[(usize, usize)], strokes: &[usize]) -> Vec<u8> {
        let mut points = vec![0u8; WIDTH * HEIGHT * 4];
        for point in points.as_chunks_mut::<4>().0 {
            *point = [48, 46, 45, 255];
        }
        let mut set = |x: usize, y: usize| {
            let at = (y * WIDTH + x) * 4;
            points[at..at + 3].copy_from_slice(&[120, 119, 118]);
        };
        for (from, to) in words {
            for x in (*from..*to).filter(|x| (x - from) % 12 != 11) {
                for y in top..top + 13 {
                    set(x, y);
                }
            }
        }
        for x in strokes {
            for y in top + 1..top + 11 {
                set(*x, y);
            }
        }
        points
    }

    const ALL: Band = Band {
        left: 0,
        right: WIDTH,
        top: 0,
        bottom: HEIGHT,
    };

    #[test]
    fn the_second_of_four_words_is_found() {
        let points = picture(
            50,
            &[(60, 84), (98, 146), (158, 182), (195, 281)],
            &[90, 151, 188],
        );
        assert_eq!(
            links(&points, WIDTH, ALL),
            Some(Links::Offered {
                save: 71,
                save_as: 121,
                y: 56
            })
        );
    }

    /// As LINE for Mac draws them on a screen of two points for one: 29 high, the strokes only
    /// 20 of it.
    #[test]
    fn they_are_found_at_twice_the_size() {
        const WIDE: usize = 660;
        let mut points = [48u8, 46, 45, 255].repeat(WIDE * 128);
        let mut fill = |(left, right): (usize, usize), (top, bottom): (usize, usize)| {
            for at in (top..bottom).flat_map(|y| (left..right).map(move |x| (y * WIDE + x) * 4)) {
                points[at..at + 3].copy_from_slice(&[120, 119, 118]);
            }
        };
        for word in [(120, 168), (194, 290), (316, 364), (390, 566)] {
            fill(word, (50, 79));
        }
        for stroke in [180, 302, 376] {
            fill((stroke, stroke + 2), (50, 70));
        }
        let all = Band {
            left: 0,
            right: WIDE,
            top: 0,
            bottom: 128,
        };
        assert_eq!(
            links(&points, WIDE, all),
            Some(Links::Offered {
                save: 144,
                save_as: 242,
                y: 64
            })
        );
    }

    #[test]
    fn a_line_above_it_does_not_matter() {
        let mut points = picture(
            50,
            &[(60, 84), (98, 146), (158, 182), (195, 281)],
            &[90, 151, 188],
        );
        let above = picture(20, &[(300, 360)], &[]);
        for (at, point) in above.as_chunks::<4>().0.iter().enumerate() {
            if point[0] == 120 {
                points[at * 4..at * 4 + 4].copy_from_slice(point);
            }
        }
        assert_eq!(
            links(&points, WIDTH, ALL),
            Some(Links::Offered {
                save: 71,
                save_as: 121,
                y: 56
            })
        );
    }

    #[test]
    fn one_word_fewer_is_a_file_saved_before() {
        let points = picture(50, &[(60, 119), (132, 156), (169, 255)], &[125, 162]);
        assert_eq!(links(&points, WIDTH, ALL), Some(Links::Saved));
    }

    #[test]
    fn other_numbers_of_words_are_not_links() {
        let points = picture(50, &[(60, 84), (98, 146)], &[90]);
        assert_eq!(links(&points, WIDTH, ALL), None);
        let points = picture(
            50,
            &[(60, 84), (98, 146), (158, 182), (195, 240), (254, 300)],
            &[90, 151, 188, 247],
        );
        assert_eq!(links(&points, WIDTH, ALL), None);
    }

    #[test]
    fn words_without_strokes_are_not_pressed() {
        let points = picture(50, &[(60, 84), (98, 146), (158, 182), (195, 281)], &[]);
        assert_eq!(links(&points, WIDTH, ALL), None);
        // A time beside the photo, alone.
        let points = picture(50, &[(60, 110)], &[]);
        assert_eq!(links(&points, WIDTH, ALL), None);
    }

    #[test]
    fn nothing_written_is_nothing_found() {
        let points = picture(50, &[], &[]);
        assert_eq!(links(&points, WIDTH, ALL), None);
        assert_eq!(
            links(
                &points,
                WIDTH,
                Band {
                    left: 10,
                    right: 20,
                    top: 0,
                    bottom: HEIGHT
                }
            ),
            None
        );
    }
}
