//! Pictures of the rows of a chat with what LINE tells of each: what a reader of text can be
//! taught and judged with. Only kept when `GLB_READER_PIECES` names a folder; everything stays
//! in that folder.

use crate::ui::{Frame, Node};
use anyhow::Result;
use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;

/// A picture of the screen or of LINE's window.
pub(crate) struct Shot {
    /// Red, green, blue of every point, row after row.
    pub rgb: Vec<u8>,
    pub width: usize,
    pub height: usize,
    /// Where on the screen its top left corner is, in the measure the rows are told in.
    pub left: f64,
    pub top: f64,
    /// How many points of the picture one step of that measure is.
    pub scale: f64,
}

/// A short name for a text that does not give the text away.
fn mark_of(text: &str) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

pub(crate) struct Pieces {
    folder: PathBuf,
    /// The chat being read, by a mark of its title.
    chat: Option<String>,
    /// The rows kept already.
    known: HashSet<String>,
}

impl Pieces {
    pub(crate) fn from_env() -> Option<Self> {
        let folder = PathBuf::from(std::env::var_os("GLB_READER_PIECES")?);
        std::fs::create_dir_all(folder.join("rows")).ok()?;
        Some(Self {
            folder,
            chat: None,
            known: HashSet::new(),
        })
    }

    /// The chat that is read from now on; none with an empty title.
    pub(crate) fn reading(&mut self, title: &str) {
        self.chat = (!title.is_empty()).then(|| mark_of(title));
    }

    /// Keep the rows that are whole in view, each once. The picture is only taken if there is
    /// a row to keep.
    pub(crate) fn keep(
        &mut self,
        rows: &[Node],
        list: Frame,
        shot: impl FnOnce() -> Result<Shot>,
    ) -> Result<()> {
        use std::io::Write;
        let Some(chat) = self.chat.clone() else {
            return Ok(());
        };
        let wanted: Vec<(&Node, String)> = rows
            .iter()
            .filter(|row| {
                let f = row.frame;
                f.y >= list.y && f.bottom() <= list.bottom() && f.height >= 8.0 && f.width >= 8.0
            })
            .filter_map(|row| {
                let words: Vec<&str> = row
                    .walk()
                    .into_iter()
                    .map(|n| n.text())
                    .filter(|text| !text.trim().is_empty())
                    .collect();
                let words = words.join("\n");
                let name = mark_of(&format!("{chat}|{}|{words}", row.frame.height));
                (!words.is_empty() && !self.known.contains(&name)).then_some((row, name))
            })
            .collect();
        if wanted.is_empty() {
            return Ok(());
        }
        let picture = shot()?;
        let mut index = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.folder.join("rows.jsonl"))?;
        for (row, name) in wanted {
            if !self.known.insert(name.clone()) {
                continue;
            }
            let at = |v: f64, from: f64, most: usize| {
                (((v - from) * picture.scale).round().max(0.0) as usize).min(most)
            };
            let left = at(row.frame.x, picture.left, picture.width);
            let top = at(row.frame.y, picture.top, picture.height);
            let right = at(row.frame.x + row.frame.width, picture.left, picture.width);
            let bottom = at(row.frame.bottom(), picture.top, picture.height);
            if right <= left + 8 || bottom <= top + 8 {
                continue;
            }
            let mut pixels = Vec::with_capacity((right - left) * (bottom - top) * 3);
            for y in top..bottom {
                let line = y * picture.width * 3;
                pixels.extend_from_slice(&picture.rgb[line + left * 3..line + right * 3]);
            }
            let png = crate::vlm::encode(&pixels, (right - left) as u32, (bottom - top) as u32)?;
            std::fs::write(self.folder.join("rows").join(format!("{name}.png")), png)?;
            let parts: Vec<serde_json::Value> = row
                .walk()
                .into_iter()
                .filter(|n| !n.text().trim().is_empty())
                .map(|n| {
                    serde_json::json!({
                        "role": n.native_role,
                        "label": n.label,
                        "value": n.value,
                        "x": (n.frame.x - row.frame.x) * picture.scale,
                        "y": (n.frame.y - row.frame.y) * picture.scale,
                        "width": n.frame.width * picture.scale,
                        "height": n.frame.height * picture.scale,
                    })
                })
                .collect();
            writeln!(
                index,
                "{}",
                serde_json::json!({
                    "file": format!("{name}.png"),
                    "chat": chat,
                    "width": right - left,
                    "height": bottom - top,
                    "scale": picture.scale,
                    "parts": parts,
                })
            )?;
        }
        Ok(())
    }
}
