//! What the client of this MCP server has seen. The files can change or disappear between calls.
use crate::compare::{self, Picture};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};

/// Keep recent views, with room for two pictures of 3840x2160.
const MEMORY: usize = 64 * 1024 * 1024;
const VIEWS: usize = 16;
const MARGIN: u32 = 16;

/// What comes back from a script, also one played by the worker of `run` or `restart`.
pub struct Shot {
    pub name: String,
    pub file: PathBuf,
    /// The game folder and everything the game was asked to draw, without the output path.
    pub view: Value,
    pub full: bool,
}

struct Sent {
    view: Value,
    file: PathBuf,
    picture: Picture,
}

#[derive(Default)]
pub struct Seen {
    views: VecDeque<Sent>,
}

impl Seen {
    /// Only for individual shots in an answer that will go to the client. A sheet or a smaller copy
    /// cannot be the starting point of a crop in the pixels of the original.
    pub fn send(
        &mut self,
        shot: &Shot,
        bytes: Vec<u8>,
        smaller: bool,
        most: usize,
        text: &mut String,
    ) -> Option<Vec<u8>> {
        let at = self.views.iter().position(|old| old.view == shot.view);
        let old = at.and_then(|i| self.views.remove(i));
        if smaller || shot.view.is_null() {
            return Some(bytes);
        }
        let Ok(mut picture) = compare::decode(&shot.file, &bytes, MEMORY) else { return Some(bytes) };
        let mut send = bytes;
        if !shot.full
            && let Some(mut old) = old
            && let Ok(change) = compare::changed(&old.picture, &picture)
        {
            let Some(area) = change else {
                *text += &format!("\n{}: same picture as {}", shot.file.display(), old.file.display());
                // Many changes of one step can add up. Keep comparing with what the client saw.
                self.views.push_back(old);
                return None;
            };
            if let Some((crop, [x, y, w, h])) = part(&mut old.picture, &picture, area, most) {
                *text += &format!("\ncrop at {x},{y} ({w}x{h}) in the whole picture {}", shot.file.display());
                send = crop;
                picture = old.picture;
            }
        }
        let mut used = self.views.iter().map(|view| view.picture.pixels.len()).sum::<usize>() + picture.pixels.len();
        while self.views.len() >= VIEWS || used > MEMORY {
            let Some(old) = self.views.pop_front() else { break };
            used -= old.picture.pixels.len();
        }
        self.views.push_back(Sent { view: shot.view.clone(), file: shot.file.clone(), picture });
        Some(send)
    }
}

/// A little around what has changed, unless that takes more than half of the picture.
fn part(before: &mut Picture, after: &Picture, area: [u32; 4], most: usize) -> Option<(Vec<u8>, [u32; 4])> {
    let [left, top, right, bottom] = area;
    let (x, y) = (left.saturating_sub(MARGIN), top.saturating_sub(MARGIN));
    let w = (right + 1 + MARGIN).min(after.width) - x;
    let h = (bottom + 1 + MARGIN).min(after.height) - y;
    if w * h > after.width * after.height / 2 {
        return None;
    }
    let line = |row| {
        let start = ((row * after.width + x) * 4) as usize;
        start..start + w as usize * 4
    };
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for row in y..y + h {
        pixels.extend_from_slice(&after.pixels[line(row)]);
    }
    let mut bytes = Vec::new();
    compare::write(&mut bytes, w, h, &pixels).ok()?;
    if bytes.len() > most {
        return None;
    }
    // Even the small differences outside this rectangle still have to count next time.
    for row in y..y + h {
        before.pixels[line(row)].copy_from_slice(&after.pixels[line(row)]);
    }
    Some((bytes, [x, y, w, h]))
}

/// A terminal sees the full files. Only compare shots of this one command, after its worker has finished.
pub fn notes(shots: &[Shot]) -> Vec<String> {
    let read = |file: &Path| compare::decode(file, &std::fs::read(file).ok()?, MEMORY).ok();
    let mut previous = HashMap::new();
    let mut notes = Vec::new();
    for shot in shots {
        if let Some(file) = previous.insert(&shot.view, shot.file.as_path())
            && !shot.full
            && !shot.view.is_null()
            && let (Some(a), Some(b)) = (read(file), read(&shot.file))
            && matches!(compare::changed(&a, &b), Ok(None))
        {
            notes.push(format!("{}: same picture as {}", shot.file.display(), file.display()));
        }
    }
    notes
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn shot() -> Shot {
        Shot { name: "tick 1".into(), file: "same.png".into(), view: json!(["game", {}]), full: false }
    }

    fn png(width: u32, height: u32, pixels: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        compare::write(&mut bytes, width, height, pixels).unwrap();
        bytes
    }

    #[test]
    fn only_the_pixels_sent_change_the_next_comparison() {
        let mut seen = Seen::default();
        let shot = shot();
        let mut send = |pixels: &[u8]| {
            let mut text = String::new();
            let bytes = seen.send(&shot, png(128, 64, pixels), false, usize::MAX, &mut text);
            (bytes, text)
        };
        let mut pixels = [40, 80, 100, 255].repeat(128 * 64);
        let last = pixels.len() - 1;
        assert_eq!(send(&pixels).0.unwrap(), png(128, 64, &pixels));
        pixels[0] += 3;
        pixels[last] -= 3;
        assert_eq!(send(&pixels).0, None);
        // Overwriting one path cannot change the baseline. Even alpha is compared as in `compare`.
        pixels[last] -= 1;
        let (bytes, text) = send(&pixels);
        assert!(text.contains("crop at 111,47 (17x17) in the whole picture same.png"), "{text}");
        let crop = compare::decode(&shot.file, &bytes.unwrap(), MEMORY).unwrap();
        assert_eq!((crop.width, crop.height, crop.pixels.last()), (17, 17, Some(&251)));
        assert_eq!(send(&pixels).0, None);
        // The first pixel was outside the crop. One more step takes it over the threshold too.
        pixels[0] += 1;
        assert!(send(&pixels).1.contains("crop at 0,0 (17x17)"));
        pixels.fill(100);
        assert_eq!(send(&pixels).0.unwrap(), png(128, 64, &pixels));
    }

    #[test]
    fn a_view_needs_a_whole_picture_of_its_own_size() {
        let mut seen = Seen::default();
        let mut shot = shot();
        let plain = png(96, 64, &vec![127; 96 * 64 * 4]);
        let mut send =
            |shot: &Shot, bytes: &[u8], small| seen.send(shot, bytes.to_vec(), small, 4096, &mut String::new());
        for view in [json!(["game", {}]), json!(["game", {"overlays": ["physics"]}]), json!(["another", {}])] {
            shot.view = view;
            assert_eq!(send(&shot, &plain, false).as_ref(), Some(&plain));
            assert_eq!(send(&shot, &plain, false), None);
        }
        shot.view = json!(["game", {}]);
        assert_eq!(send(&shot, &plain, false), None);
        shot.full = true;
        assert_eq!(send(&shot, &plain, false).as_ref(), Some(&plain));
        shot.full = false;
        let wider = png(128, 64, &vec![127; 128 * 64 * 4]);
        assert_eq!(send(&shot, &wider, false).as_ref(), Some(&wider));
        assert_eq!(send(&shot, &wider, true).as_ref(), Some(&wider));
        assert_eq!(send(&shot, &wider, false).as_ref(), Some(&wider));
    }

    #[test]
    fn old_views_make_room_for_new_ones() {
        let mut seen = Seen::default();
        let mut shot = shot();
        let bytes = png(1, 1, &[32, 64, 80, 255]);
        for view in (0..=VIEWS).chain([0]) {
            shot.view = json!(view);
            assert!(seen.send(&shot, bytes.clone(), false, 4096, &mut String::new()).is_some());
        }
        assert_eq!(seen.views.len(), VIEWS);
        assert!(compare::decode(&shot.file, &bytes, 3).is_err());
    }
}
