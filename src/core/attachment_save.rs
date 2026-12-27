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
/// script. Escape sequences go; control and invisible characters and those
/// Windows refuses become `_`; runs of blanks shrink to one space, so an
/// extension can't be pushed out of sight. Never hidden, never a Windows
/// device name, never ending in a dot or a space.
pub(crate) fn save_file_name(filename: Option<&str>) -> String {
    let clean = sanitize_line(filename.unwrap_or_default());
    let last = clean.rsplit(['/', '\\']).next().unwrap_or_default();
    let plain: String = last
        .chars()
        .map(|c| match c {
            '\u{FFFD}' | '<' | '>' | ':' | '"' | '|' | '?' | '*' => '_',
            c => c,
        })
        .collect();
    let spaced = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    let name = shorten(spaced.trim_matches(['.', ' ']));
    let device = name.split('.').next().unwrap_or_default();
    if name.is_empty() {
        FALLBACK.to_string()
    } else if is_reserved_windows_stem(device) {
        format!("_{name}")
    } else {
        name
    }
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
}
