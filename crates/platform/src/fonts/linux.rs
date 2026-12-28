//! Ask Fontconfig for the fallback order once, even for text with thousands of different characters.
use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::PathBuf, process::Command, sync::LazyLock};

struct Face {
    path: PathBuf,
    index: u32,
    ranges: Vec<(u32, u32)>,
}

pub(super) fn lookup(ch: char) -> Option<(PathBuf, u32)> {
    static FACES: LazyLock<Vec<Face>> = LazyLock::new(|| {
        let fields = "%{outline}\t%{index}\t%{charset}\t%{file}\n";
        let matches = Command::new("fc-match").args(["--sort", "--format", fields, "sans-serif:outline=true"]).output();
        let Ok(output) = matches else { return Vec::new() };
        output.stdout.split(|&b| b == b'\n').filter_map(face).filter(|font| font.path.is_file()).collect()
    });
    let hit = FACES.iter().find(|font| font.covers(ch))?;
    Some((hit.path.clone(), hit.index))
}

impl Face {
    fn covers(&self, ch: char) -> bool {
        // Fontconfig prints the Unicode ranges in increasing order.
        let code = u32::from(ch);
        let i = self.ranges.partition_point(|&(_, end)| end < code);
        self.ranges.get(i).is_some_and(|&(start, _)| start <= code)
    }
}

fn face(line: &[u8]) -> Option<Face> {
    let mut fields = line.splitn(4, |&b| b == b'\t');
    if fields.next()? != b"True" {
        return None;
    }
    let index = std::str::from_utf8(fields.next()?).ok()?.parse().ok()?;
    let chars = std::str::from_utf8(fields.next()?).ok()?;
    let path = PathBuf::from(OsStr::from_bytes(fields.next()?));
    let range = |part: &str| {
        let (start, end) = part.split_once('-').unwrap_or((part, part));
        Some((u32::from_str_radix(start, 16).ok()?, u32::from_str_radix(end, 16).ok()?))
    };
    let ranges = chars.split_ascii_whitespace().map(range).collect::<Option<_>>()?;
    Some(Face { path, index, ranges })
}

#[test]
fn an_outline_face_in_a_collection_covers_only_its_own_characters() {
    let font = face(b"True\t2\t20-7e 416 4e00-9fff\t/My Fonts/set.ttc").unwrap();
    assert_eq!((font.path.as_os_str(), font.index), (OsStr::new("/My Fonts/set.ttc"), 2));
    for ch in [' ', '~', 'Ж', '一', '中'] {
        assert!(font.covers(ch));
    }
    for ch in ['\n', 'Æ', 'ж', '🦀'] {
        assert!(!font.covers(ch));
    }
    assert!(face(b"False\t0\t20-7e\t/bitmap").is_none());
    assert!(face(b"True\t0\tinvalid\t/font").is_none());
}
