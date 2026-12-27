//! The name a downloaded attachment is saved under. Pure: no I/O.
//!
//! The name comes from the server, so whoever uploaded the file chose it. It
//! may only ever name one plain, visible file in the folder the user picked.

use super::attachment_open::is_reserved_windows_stem;
use super::sanitize::sanitize_line;

/// Used when nothing of the server's name is left.
const FALLBACK: &str = "attachment";

/// The longest name, in bytes: under the 255 most filesystems allow, with
/// room for a number.
const MAX_NAME_BYTES: usize = 200;

/// A longer "extension" is just a name with a dot in it.
const MAX_EXTENSION_BYTES: usize = 16;

/// `filename` as a plain file name: its last path segment, any type and any
/// script. Escape sequences go, and so do characters that only look blank;
/// control and invisible characters and those
/// Windows refuses become `_`; runs of blanks shrink to one space, so an
/// extension can't be pushed out of sight. Never hidden, never a Windows
/// device name, never ending in a dot or a space.
pub(crate) fn save_file_name(filename: Option<&str>) -> String {
    let clean = sanitize_line(filename.unwrap_or_default());
    let last = clean.rsplit(['/', '\\']).next().unwrap_or_default();
    let plain: String = without_blanks(last)
        .chars()
        .map(|c| match c {
            '\u{FFFD}' | '<' | '>' | ':' | '"' | '|' | '?' | '*' => '_',
            c => c,
        })
        .collect();
    let spaced = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    let hidden = |c| {
        matches!(
            c,
            '.' | ' ' | '\u{200C}' | '\u{200D}' | '\u{FE00}'..='\u{FE0F}'
        )
    };
    let name = shorten(
        spaced
            .trim_start_matches(hidden)
            .trim_end_matches(['.', ' ']),
    );
    let device = name.split('.').next().unwrap_or_default();
    if name.is_empty() {
        FALLBACK.to_string()
    } else if is_reserved_windows_stem(device) {
        format!("_{name}")
    } else {
        name
    }
}

/// `name` without characters that take up room but show nothing, or show
/// nothing at all, and aren't needed to write any language. Tags stay where
/// they belong, in the flag of a region such as England.
fn without_blanks(name: &str) -> String {
    const FLAG: char = '\u{1F3F4}';
    const LAST_TAG: char = '\u{E007F}';
    let is_tag = |c: &char| ('\u{E0000}'..=LAST_TAG).contains(c);
    let mut kept = String::with_capacity(name.len());
    let mut chars = name.chars().peekable();
    while let Some(c) = chars.next() {
        // Soft hyphen, Hangul fillers, Braille blank, Mongolian separator,
        // invisible operators.
        let blank = matches!(
            c,
            '\u{AD}'
                | '\u{115F}'
                | '\u{1160}'
                | '\u{2800}'
                | '\u{3164}'
                | '\u{FFA0}'
                | '\u{180E}'
                | '\u{2061}'..='\u{2064}'
        );
        if blank || is_tag(&c) {
            continue;
        }
        kept.push(c);
        if c == FLAG {
            let mut tags = String::new();
            while let Some(tag) = chars.next_if(is_tag) {
                tags.push(tag);
            }
            // A region is up to six letters and digits.
            if tags.ends_with(LAST_TAG) && tags.chars().count() <= 7 {
                kept.push_str(&tags);
            }
        }
    }
    kept
}

/// `name` numbered: `report.pdf` → `report (2).pdf`.
pub(crate) fn numbered(name: &str, n: usize) -> String {
    let (stem, ext) = split_extension(name);
    format!("{stem} ({n}){ext}")
}

/// The name without its extension, and the extension with its dot.
fn split_extension(name: &str) -> (&str, &str) {
    name.rfind('.')
        .filter(|&dot| dot > 0 && name.len() - dot <= MAX_EXTENSION_BYTES)
        .map_or((name, ""), |dot| name.split_at(dot))
}

/// Cut the part before the extension until the whole name fits.
fn shorten(name: &str) -> String {
    let (stem, ext) = split_extension(name);
    let mut end = stem.len().min(MAX_NAME_BYTES.saturating_sub(ext.len()));
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{ext}", stem[..end].trim_end())
        .trim_end_matches(['.', ' '])
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::attachments::browser::split_input;

    fn saved(name: &str) -> String {
        save_file_name(Some(name))
    }

    #[test]
    fn ordinary_names_of_any_type_and_script_are_kept() {
        for name in [
            "report.pdf",
            "Ryan's notes (final).docx",
            "archive.tar.gz",
            "Zoë – façade.png",
            "見積書.xlsx",
            "Makefile",
            "run.sh",
        ] {
            assert_eq!(saved(name), name);
        }
    }

    #[test]
    fn a_name_never_leaves_the_folder_or_hides() {
        for (name, expected) in [
            ("../../.ssh/authorized_keys", "authorized_keys"),
            ("/etc/passwd", "passwd"),
            ("C:\\Windows\\evil.dll", "evil.dll"),
            ("C:evil.dll", "C_evil.dll"),
            ("..", "attachment"),
            ("a/..", "attachment"),
            ("dir/", "attachment"),
            (".bashrc", "bashrc"),
            (". .hidden", "hidden"),
            ("~", "~"),
            ("", "attachment"),
            ("   ", "attachment"),
        ] {
            assert_eq!(saved(name), expected, "{name:?}");
        }
        assert_eq!(save_file_name(None), "attachment");
    }

    #[test]
    fn device_names_trailing_dots_and_refused_characters_are_defused() {
        for (name, expected) in [
            ("CON", "_CON"),
            ("nul.txt", "_nul.txt"),
            ("com1.tar.gz", "_com1.tar.gz"),
            ("console.log", "console.log"),
            ("file.txt:stream", "file.txt_stream"),
            ("what?*.txt", "what__.txt"),
            ("setup.exe. .", "setup.exe"),
        ] {
            assert_eq!(saved(name), expected, "{name:?}");
        }
    }

    #[test]
    fn nothing_that_misleads_the_eye_or_the_terminal_survives() {
        for name in [
            "invoice\u{202E}fdp.exe",
            "a\u{1b}[2Jb.txt",
            "a\nb.txt",
            "a\u{0}b.txt",
            "a\u{9b}31mb.txt",
            "a\u{2066}b\u{2069}.txt",
        ] {
            let name = saved(name);
            assert!(
                !name.chars().any(|c| c.is_control()
                    || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')),
                "{name:?}"
            );
        }
        assert_eq!(saved("invoice.pdf          .exe"), "invoice.pdf.exe");
        assert_eq!(saved("a\u{2028}b\u{A0}\u{A0}c.txt"), "a b c.txt");
    }

    #[test]
    fn long_names_are_cut_between_characters_and_keep_their_extension() {
        for name in [
            format!("{}.pdf", "é".repeat(300)),
            format!("{}.pdf", "x".repeat(300)),
            "長".repeat(300),
            format!("a.{}", "x".repeat(300)),
        ] {
            let short = saved(&name);
            assert!(short.len() <= MAX_NAME_BYTES, "{}", short.len());
            assert_eq!(short.ends_with(".pdf"), name.ends_with(".pdf"));
        }
    }

    #[test]
    fn numbers_go_before_the_extension() {
        assert_eq!(numbered("report.pdf", 2), "report (2).pdf");
        assert_eq!(numbered("Makefile", 3), "Makefile (3)");
        assert_eq!(numbered(".env", 2), ".env (2)");
    }

    /// The prompt's text is cleaned like typed text before it is used.
    #[test]
    fn a_name_in_the_prompt_is_read_back_unchanged() {
        for name in ["it's \"x\".txt", "'quoted'", "a\\ b.txt", "~", "$HOME.txt"] {
            let name = saved(name);
            let (dir, segment) = split_input(&format!("~/Downloads/{name}"));
            assert_eq!((dir.as_str(), &segment), ("~/Downloads/", &name));
        }
    }

    #[test]
    fn characters_that_only_look_blank_are_dropped() {
        for blank in [
            '\u{3164}',
            '\u{115F}',
            '\u{1160}',
            '\u{FFA0}',
            '\u{2800}',
            '\u{AD}',
            '\u{180E}',
            '\u{2061}',
            '\u{2063}',
            '\u{2064}',
            '\u{E0041}',
        ] {
            let padded = format!("a.pdf{}.exe", blank.to_string().repeat(40));
            assert_eq!(saved(&padded), "a.pdf.exe", "{blank:?}");
            assert_eq!(saved(&format!("{blank}.zshrc")), "zshrc", "{blank:?}");
            assert_eq!(saved(&blank.to_string()), FALLBACK, "{blank:?}");
        }
        assert_eq!(saved("\u{200D}.zshrc"), "zshrc");
        assert_eq!(saved("\u{FE0F}\u{200C} .zshrc"), "zshrc");
    }

    #[test]
    fn emoji_and_other_scripts_keep_their_invisible_parts() {
        const ENGLAND: &str = "\u{1F3F4}\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}";
        for name in [
            // A flag, a family, a heart, a skin tone, a keycap.
            &format!("{ENGLAND} fixtures.pdf"),
            "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}.jpg",
            "\u{2764}\u{FE0F}.png",
            "\u{1F44B}\u{1F3FD}.txt",
            "1\u{FE0F}\u{20E3}.txt",
            // Persian, Hindi, Korean, French.
            "\u{645}\u{6CC}\u{200C}\u{62E}\u{648}\u{627}\u{647}\u{645}.txt",
            "\u{915}\u{94D}\u{200D}\u{937}.txt",
            "\u{D55C}\u{AE00} \u{1112}\u{1161}\u{11AB}.hwp",
            "r\u{E9}sum\u{E9}.docx",
        ] {
            assert_eq!(saved(name), name);
        }
        // Tags that aren't a whole flag.
        assert_eq!(saved("\u{1F3F4}\u{E0067}\u{E0062}.txt"), "\u{1F3F4}.txt");
        assert_eq!(saved("a\u{E0067}\u{E007F}.txt"), "a.txt");
    }

    #[test]
    fn every_windows_device_name_is_avoided() {
        for name in [
            "CONIN$",
            "conout$.txt",
            "COM\u{B9}",
            "lpt\u{B2}.txt",
            "Com\u{B3}.tar.gz",
        ] {
            assert_eq!(saved(name), format!("_{name}"));
        }
        for name in [
            "CONIN.txt",
            "COM10.txt",
            "COM.txt",
            "LPT\u{2074}.txt",
            "COMB.txt",
        ] {
            assert_eq!(saved(name), name);
        }
    }

    #[test]
    fn a_shortened_name_never_ends_in_a_dot() {
        let long = format!("{}.{}", "x".repeat(MAX_NAME_BYTES - 1), "y".repeat(300));
        assert_eq!(saved(&long), "x".repeat(MAX_NAME_BYTES - 1));
    }
}
