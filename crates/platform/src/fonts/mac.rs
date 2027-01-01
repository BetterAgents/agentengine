use std::{
    ffi::{CStr, OsStr, c_void},
    os::unix::ffi::OsStrExt,
    path::PathBuf,
    ptr,
};

type Ref = *const c_void;
#[repr(C)]
struct Range {
    location: isize,
    length: isize,
}
#[link(name = "CoreText", kind = "framework")]
unsafe extern "C" {
    static kCTFontURLAttribute: Ref;
    static kCTFontNameAttribute: Ref;
    fn CTFontCreateWithName(name: Ref, size: f64, matrix: Ref) -> Ref;
    fn CTFontCreateForStringWithLanguage(font: Ref, text: Ref, range: Range, language: Ref) -> Ref;
    fn CTFontGetGlyphsForCharacters(font: Ref, text: *const u16, glyphs: *mut u16, len: isize) -> bool;
    fn CTFontCopyTable(font: Ref, tag: u32, options: u32) -> Ref;
    fn CTFontCopyAttribute(font: Ref, key: Ref) -> Ref;
    fn CTFontCopyPostScriptName(font: Ref) -> Ref;
    fn CTFontManagerCreateFontDescriptorsFromURL(url: Ref) -> Ref;
    fn CTFontDescriptorCopyAttribute(descriptor: Ref, key: Ref) -> Ref;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(obj: Ref);
    fn CFStringCreateWithCharacters(allocator: Ref, text: *const u16, len: isize) -> Ref;
    fn CFURLGetFileSystemRepresentation(url: Ref, resolve: u8, out: *mut u8, len: isize) -> u8;
    fn CFArrayGetCount(array: Ref) -> isize;
    fn CFArrayGetValueAtIndex(array: Ref, i: isize) -> Ref;
    fn CFEqual(a: Ref, b: Ref) -> u8;
    fn CFStringFind(text: Ref, part: Ref, options: usize) -> Range;
}
// Only own Core Foundation objects returned by Create and Copy functions.
struct Owned(Ref);
impl Owned {
    fn take(p: Ref) -> Option<Self> {
        if p.is_null() { None } else { Some(Self(p)) }
    }
    fn string(text: &[u16]) -> Option<Self> {
        // SAFETY: CF copies the supplied UTF-16 buffer during the call.
        unsafe { Self::take(CFStringCreateWithCharacters(ptr::null(), text.as_ptr(), text.len() as isize)) }
    }
}
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}
/// Fonts of every Mac with outlines that anybody can read, and the languages that they write as their readers expect.
/// The one that the system prefers for Chinese has its outlines in a table of Apple.
const READABLE: [(&str, &str); 4] = [
    ("HiraginoSansGB-W3", "zh-Hans"),
    ("STHeitiTC-Light", "zh-Hant"),
    ("HiraginoSans-W3", "ja"),
    ("AppleSDGothicNeo-Regular", "ko"),
];

fn named(name: &str) -> Option<Owned> {
    let name = Owned::string(&name.encode_utf16().collect::<Vec<_>>())?;
    // SAFETY: The name stays alive for the duration of the call.
    unsafe { Owned::take(CTFontCreateWithName(name.0, 16., ptr::null())) }
}
/// Whether it has this letter as an outline, and not as a picture or in a table that only Apple reads.
fn draws(font: &Owned, letter: &[u16]) -> bool {
    let has = |tag: &[u8; 4]| {
        // SAFETY: The font is alive, and the table is released.
        unsafe { Owned::take(CTFontCopyTable(font.0, u32::from_be_bytes(*tag), 0)) }.is_some()
    };
    let mut glyphs = [0; 2];
    // SAFETY: Both buffers have as many places as the letter has units, which is at most two.
    let known =
        unsafe { CTFontGetGlyphsForCharacters(font.0, letter.as_ptr(), glyphs.as_mut_ptr(), letter.len() as isize) };
    // The last resort of the system has a sign for every code that there is.
    known && !is_called(font, "LastResort") && !has(b"sbix") && (has(b"glyf") || has(b"CFF ") || has(b"CFF2"))
}
pub(super) fn lookup(ch: char, language: &str) -> Option<(PathBuf, u32)> {
    let mut units = [0; 2];
    let letter: &[u16] = ch.encode_utf16(&mut units);
    let base = named("Helvetica")?;
    let text = Owned::string(letter)?;
    let spoken = Owned::string(&language.encode_utf16().collect::<Vec<_>>()).filter(|_| !language.is_empty());
    let range = Range { location: 0, length: letter.len() as isize };
    // SAFETY: All input references stay alive for the duration of the call. The range is in UTF-16 units, including
    // both units of a surrogate pair. Without a language it is that of the player.
    let chosen = unsafe {
        let spoken = spoken.as_ref().map_or(ptr::null(), |spoken| spoken.0);
        Owned::take(CTFontCreateForStringWithLanguage(base.0, text.0, range, spoken))?
    };
    if draws(&chosen, letter) {
        return file(&chosen);
    }
    // Without a language the name of what the system would take tells for whom it is. Hong Kong shares a font with Taiwan.
    let wanted = match language {
        "zh-Hant" | "zh-HK" => "zh-Hant",
        "" if ["TC", "HK", "MO"].iter().any(|part| is_called(&chosen, part)) => "zh-Hant",
        other => other,
    };
    let (first, rest): (Vec<_>, Vec<_>) = READABLE.iter().partition(|(_, language)| *language == wanted);
    let mut fonts = first.into_iter().chain(rest).filter_map(|(name, _)| named(name));
    file(&fonts.find(|font| draws(font, letter))?)
}
fn is_called(font: &Owned, part: &str) -> bool {
    let part = Owned::string(&part.encode_utf16().collect::<Vec<_>>());
    // SAFETY: Both strings stay alive for the duration of the call.
    unsafe {
        let name = Owned::take(CTFontCopyPostScriptName(font.0));
        name.zip(part).is_some_and(|(name, part)| CFStringFind(name.0, part.0, 0).location >= 0)
    }
}
/// The file of a font, and its place in it.
fn file(font: &Owned) -> Option<(PathBuf, u32)> {
    // SAFETY: All input references stay alive for the duration of each call.
    unsafe {
        let url = Owned::take(CTFontCopyAttribute(font.0, kCTFontURLAttribute))?;
        let mut buf = [0u8; 4096];
        if CFURLGetFileSystemRepresentation(url.0, 1, buf.as_mut_ptr(), buf.len() as isize) == 0 {
            return None;
        }
        let path = PathBuf::from(OsStr::from_bytes(CStr::from_bytes_until_nul(&buf).ok()?.to_bytes()));
        let name = Owned::take(CTFontCopyPostScriptName(font.0))?;
        let faces = Owned::take(CTFontManagerCreateFontDescriptorsFromURL(url.0))?;
        for i in 0..CFArrayGetCount(faces.0) {
            let face = CFArrayGetValueAtIndex(faces.0, i);
            if let Some(candidate) = Owned::take(CTFontDescriptorCopyAttribute(face, kCTFontNameAttribute))
                && CFEqual(candidate.0, name.0) != 0
            {
                return Some((path, i as u32));
            }
        }
        Some((path, 0))
    }
}
