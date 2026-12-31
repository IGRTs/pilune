//! Pinyin and romanized Korean from the ICU that ships with Windows. Nothing leaves the PC.

use pilune_core::lyrics::Lyrics;
use windows::{
    Win32::{
        Foundation::{FreeLibrary, HMODULE},
        Globalization::{UErrorCode, UTRANS_FORWARD},
        System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
    },
    core::{s, w},
};

type Open = unsafe extern "C" fn(*const u16, i32, i32, *const u16, i32, *mut u8, *mut UErrorCode) -> *mut u8;
type Convert = unsafe extern "C" fn(*mut u8, *mut u16, *mut i32, i32, i32, *mut i32, *mut UErrorCode);
type Close = unsafe extern "C" fn(*mut u8);

struct Icu {
    dll: HMODULE,
    handle: *mut u8,
    convert: Convert,
    close: Close,
}

impl Icu {
    fn open() -> Option<Self> {
        // SAFETY: Windows' own library. The types match the C declarations of these stable exports.
        unsafe {
            let dll = LoadLibraryExW(w!("icu.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let handle = || {
                let open: Open = std::mem::transmute(GetProcAddress(dll, s!("utrans_openU"))?);
                let convert: Convert = std::mem::transmute(GetProcAddress(dll, s!("utrans_transUChars"))?);
                let close: Close = std::mem::transmute(GetProcAddress(dll, s!("utrans_close"))?);
                let id: Vec<u16> = "Han-Latin; Hangul-Latin".encode_utf16().collect();
                let mut status = UErrorCode(0);
                let handle = open(id.as_ptr(), id.len() as i32, UTRANS_FORWARD.0, std::ptr::null(), 0, std::ptr::null_mut(), &mut status);
                if status.0 <= 0 && !handle.is_null() {
                    Some(Self { dll, handle, convert, close })
                } else {
                    None
                }
            };
            let icu = handle();
            if icu.is_none() {
                let _ = FreeLibrary(dll);
            }
            icu
        }
    }

    fn latin(&self, text: &str) -> Option<String> {
        let mut buf: Vec<u16> = text.encode_utf16().collect();
        let mut len = i32::try_from(buf.len()).ok()?;
        let mut limit = len;
        // The longest syllable is six letters and a space.
        buf.resize(buf.len() * 8, 0);
        let mut status = UErrorCode(0);
        // SAFETY: `buf` holds `len` units of text and its full length is the capacity.
        unsafe { (self.convert)(self.handle, buf.as_mut_ptr(), &mut len, buf.len() as i32, 0, &mut limit, &mut status) };
        (status.0 <= 0).then(|| String::from_utf16(buf.get(..len as usize)?).ok()).flatten()
    }
}

impl Drop for Icu {
    fn drop(&mut self) {
        // SAFETY: Both were opened by `open` and nothing uses them afterwards.
        unsafe {
            (self.close)(self.handle);
            let _ = FreeLibrary(self.dll);
        }
    }
}

fn hangul(c: char) -> bool {
    matches!(c, '\u{ac00}'..='\u{d7a3}')
}

fn han(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}')
}

/// Fills in the pronunciation of Chinese and Korean lines when the source has none.
/// Japanese is left alone: ICU reads kanji as Chinese.
pub(super) fn fill(song: &mut Lyrics) {
    let chars = || song.lines.iter().flat_map(|l| l.text.chars());
    if song.lines.iter().any(|l| l.romanization.is_some())
        || !chars().any(|c| han(c) || hangul(c))
        || chars().any(|c| matches!(c, '\u{3041}'..='\u{30fa}'))
    {
        return;
    }
    let Some(icu) = Icu::open() else { return };
    for line in &mut song.lines {
        if line.text.chars().any(|c| han(c) || hangul(c)) {
            line.romanization = icu.latin(&line.text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pilune_core::lyrics::parse_lrc;

    fn romanized(lrc: &str) -> Vec<Option<String>> {
        let mut song = parse_lrc(lrc);
        fill(&mut song);
        song.lines.into_iter().map(|l| l.romanization).collect()
    }

    #[test]
    fn chinese_and_korean_lines_get_a_pronunciation() {
        let some = |s: &str| Some(s.to_string());
        assert_eq!(
            romanized("[00:01.00]你好\n[00:02.00]Hello\n[00:03.00]Baby 我爱你\n[00:04.00]사랑해"),
            [some("nǐ hǎo"), None, some("Baby wǒ ài nǐ"), some("salanghae")]
        );
        let long = "窗".repeat(200);
        assert_eq!(romanized(&format!("[00:01.00]{long}"))[0].as_ref().unwrap().matches("chuāng").count(), 200);
    }

    #[test]
    fn japanese_and_given_pronunciations_stay() {
        assert_eq!(romanized("[00:01.00]桜\n[00:02.00]さくら"), [None, None]);
        let mut song = parse_lrc("[00:01.00]你好\n[00:02.00]再见");
        song.lines[0].romanization = Some("nei hou".into());
        fill(&mut song);
        assert_eq!(song.lines[0].romanization.as_deref(), Some("nei hou"));
        assert_eq!(song.lines[1].romanization, None);
    }
}
