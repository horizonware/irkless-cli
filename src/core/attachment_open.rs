//! How an attachment may be opened (`att-viewers`): read in the app as text,
//! handed to the system viewer, or refused. Pure: no I/O, no spawning.
//!
//! The decision is made from the stored filename's last extension only,
//! lowercased, against two fixed allowlists; anything else (executables,
//! scripts, HTML, no extension, `x.pdf.app`) is refused. The server's MIME
//! type is a guess, and the operating system opens a file by its extension,
//! so the MIME type can only veto the in-app text view (a binary type on a
//! `.txt` name); it never widens what may be opened. Text shown in the app
//! is capped, must be UTF-8, and is stripped of control characters and
//! terminal escape sequences, because the file content is untrusted.

/// Read in the in-app viewer. `svg` is XML that a browser would run script
/// in, so it is shown as text rather than handed to the system viewer.
const TEXT_EXTENSIONS: [&str; 13] = [
    "txt", "text", "md", "markdown", "csv", "tsv", "json", "log", "yaml", "yml", "toml", "xml",
    "svg",
];

/// Handed to the system viewer: documents, images, audio and video that the
/// platform opens in a viewer, never formats that run code (no macro-enabled
/// Office types, no HTML, no scripts, no installers). Left out on purpose:
/// `rtf` and OpenDocument (`odt`/`ods`/`odp`), whose handlers have run
/// embedded content, and `key`, which some Linux desktops hand to a PGP key
/// importer. Files that go out are marked as downloaded (Mark of the Web).
const SYSTEM_EXTENSIONS: [&str; 17] = [
    "pdf", "png", "jpg", "jpeg", "gif", "webp", "heic", "mp3", "m4a", "wav", "mp4", "mov", "docx",
    "xlsx", "pptx", "pages", "numbers",
];

/// The largest file handed to the system viewer: the server's upload cap.
pub(crate) const SYSTEM_CAP_BYTES: usize = 100 * 1024 * 1024;

/// The most text the viewer shows; longer files are cut with a note.
pub(crate) const TEXT_CAP_BYTES: usize = 1024 * 1024;

/// How many leading bytes are checked for NUL, the mark of a binary file.
const BINARY_SNIFF_BYTES: usize = 8 * 1024;

/// Spaces a tab expands to in the viewer.
const TAB_WIDTH: usize = 4;

/// What opening an attachment does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OpenKind {
    /// The in-app read-only text viewer.
    Text,
    /// The system viewer; carries the allowlisted extension (from the table,
    /// never the server's string) the temp file is written with.
    System(&'static str),
    /// Never opened: not on either allowlist.
    Blocked,
}

/// The last extension of `filename`, lowercased: the text after the final
/// `.` of its last path segment. `None` without one, for a dotfile with no
/// other dot (`.bashrc`), a trailing dot, or anything but ASCII letters and
/// digits after the dot (`x.pdf ` with a trailing space).
pub(crate) fn extension(filename: &str) -> Option<String> {
    let name = filename.rsplit(['/', '\\']).next().unwrap_or(filename);
    let (stem, ext) = name.rsplit_once('.')?;
    if stem.trim_start_matches('.').is_empty()
        || ext.is_empty()
        || !ext.chars().all(|c| c.is_ascii_alphanumeric())
    {
        return None;
    }
    Some(ext.to_ascii_lowercase())
}

/// Decide how an attachment named `filename` (MIME type `mime`) opens.
pub(crate) fn classify(filename: Option<&str>, mime: Option<&str>) -> OpenKind {
    let Some(ext) = filename.and_then(extension) else {
        return OpenKind::Blocked;
    };
    if TEXT_EXTENSIONS.contains(&ext.as_str()) {
        return if mime.is_some_and(is_binary_mime) {
            OpenKind::Blocked
        } else {
            OpenKind::Text
        };
    }
    SYSTEM_EXTENSIONS
        .iter()
        .find(|allowed| **allowed == ext)
        .map_or(OpenKind::Blocked, |allowed| OpenKind::System(allowed))
}

/// A MIME type that names binary content, which a text name must not carry.
fn is_binary_mime(mime: &str) -> bool {
    let mime = mime.trim().to_ascii_lowercase();
    if mime.starts_with("image/svg") {
        return false;
    }
    ["image/", "audio/", "video/", "font/"]
        .iter()
        .any(|p| mime.starts_with(p))
        || matches!(
            mime.as_str(),
            "application/pdf"
                | "application/zip"
                | "application/x-msdownload"
                | "application/x-executable"
                | "application/x-mach-binary"
                | "application/vnd.microsoft.portable-executable"
        )
}

/// Text ready for the viewer: sanitised lines, and whether it was cut.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TextDoc {
    pub lines: Vec<String>,
    pub truncated: bool,
}

/// Why bytes can't be shown as text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NotText;

/// The first [`TEXT_CAP_BYTES`] of `bytes` as viewer lines. Refuses invalid
/// UTF-8 and files with NUL bytes near the start; a cut that splits a
/// character drops the partial character.
pub(crate) fn prepare_text(bytes: &[u8]) -> Result<TextDoc, NotText> {
    let truncated = bytes.len() > TEXT_CAP_BYTES;
    let shown = &bytes[..bytes.len().min(TEXT_CAP_BYTES)];
    if shown[..shown.len().min(BINARY_SNIFF_BYTES)].contains(&0) {
        return Err(NotText);
    }
    let text = match std::str::from_utf8(shown) {
        Ok(text) => text,
        // Only the cut may end mid-character; anything else is not UTF-8.
        Err(e) if truncated && e.error_len().is_none() => {
            std::str::from_utf8(&shown[..e.valid_up_to()]).map_err(|_| NotText)?
        }
        Err(_) => return Err(NotText),
    };
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    // An empty file has no lines, not one empty line.
    let lines = if text.is_empty() {
        Vec::new()
    } else {
        sanitize(text).split('\n').map(str::to_string).collect()
    };
    Ok(TextDoc { lines, truncated })
}

/// One line of untrusted text (a file name) made safe to draw: line breaks
/// become spaces, the rest as [`sanitize`].
pub(crate) fn sanitize_line(text: &str) -> String {
    sanitize(text).replace('\n', " ")
}

/// Make untrusted text safe to draw in a terminal. Escape sequences (CSI,
/// OSC and two-byte `ESC x`) are dropped whole; CRLF and lone CR become LF;
/// tabs expand to spaces; every other C0/C1 control, DEL and the bidi
/// override/isolate marks (which can reorder what the eye sees) become
/// U+FFFD.
pub(crate) fn sanitize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => {
                if skip_escape(&mut chars) {
                    out.push('\n');
                }
            }
            '\r' => {
                if chars.peek() != Some(&'\n') {
                    out.push('\n');
                }
            }
            '\n' => out.push('\n'),
            '\t' => out.extend(std::iter::repeat_n(' ', TAB_WIDTH)),
            c if c.is_control() || is_bidi_control(c) => out.push('\u{FFFD}'),
            c => out.push(c),
        }
    }
    out
}

/// Consume the rest of an escape sequence whose `ESC` was just read. An
/// unterminated sequence ends at a line break, so a stray `ESC ]` can't
/// swallow the rest of the file; returns true when it ended on one (the
/// caller keeps the break).
fn skip_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> bool {
    match chars.next() {
        // CSI: parameters and intermediates up to a final byte `@`..=`~`.
        Some('[') => {
            for c in chars.by_ref() {
                if c == '\n' {
                    return true;
                }
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
        }
        // OSC / DCS / APC / PM / SOS: up to BEL or the string terminator.
        Some(']' | 'P' | '_' | '^' | 'X') => {
            while let Some(c) = chars.next() {
                if c == '\n' {
                    return true;
                }
                // BEL, or C1 ST (U+009C), ends the string.
                if c == '\u{7}' || c == '\u{9c}' {
                    break;
                }
                if c == '\u{1b}' && chars.peek() == Some(&'\\') {
                    chars.next();
                    break;
                }
            }
        }
        Some('\n') => return true,
        // Two-byte sequences (`ESC c`, `ESC 7`, …): the second char goes too.
        _ => {}
    }
    false
}

/// Invisible marks that can reorder or hide what the eye sees: bidi
/// embeddings, overrides, isolates and marks (LRM, RLM, ALM), and the
/// zero-width space, joiners, word joiner and BOM. (A leading BOM is
/// stripped before this; ZWJ emoji sequences show split.)
const fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            | '\u{200B}'..='\u{200F}'
            | '\u{061C}'
            | '\u{2060}'
            | '\u{FEFF}'
    )
}

/// Windows device names, which can't be a file's stem whatever follows.
pub(crate) fn is_reserved_windows_stem(stem: &str) -> bool {
    let upper = stem.trim().to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.len() == 4
            && matches!(upper.as_bytes()[3], b'1'..=b'9'))
}

/// The file name a downloaded attachment is written under: the stored
/// name's last segment without its extension, reduced to ASCII letters,
/// digits, `-`, `_` and spaces (anything else becomes `_`), at most 60
/// chars, then `.` and the allowlisted `ext`. Never a path component; a
/// Windows device name (`CON`, `COM1`, …) becomes `attachment`.
pub(crate) fn temp_file_name(filename: &str, ext: &str) -> String {
    let name = filename.rsplit(['/', '\\']).next().unwrap_or(filename);
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let cleaned: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ' ') {
                c
            } else {
                '_'
            }
        })
        .take(60)
        .collect();
    let cleaned = cleaned.trim_matches([' ', '_', '-']);
    let stem = if cleaned.is_empty() || is_reserved_windows_stem(cleaned) {
        "attachment"
    } else {
        cleaned
    };
    format!("{stem}.{ext}")
}

/// The macOS quarantine command for a downloaded file, as argv (no
/// shell): `xattr -w com.apple.quarantine "0081;<hex time>;Irkless;" path`.
/// Gatekeeper then treats the file as downloaded. Run on macOS only.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn quarantine_command(path: &str, unix_secs: u64) -> (&'static str, Vec<String>) {
    (
        "/usr/bin/xattr",
        vec![
            "-w".to_string(),
            "com.apple.quarantine".to_string(),
            format!("0081;{unix_secs:x};Irkless;"),
            path.to_string(),
        ],
    )
}

/// The Windows Mark of the Web: the `Zone.Identifier` alternate data stream
/// naming the Internet zone (3). Written on Windows only.
#[cfg(any(windows, test))]
pub(crate) const ZONE_IDENTIFIER: &str = "[ZoneTransfer]\r\nZoneId=3\r\n";

/// Where [`ZONE_IDENTIFIER`] is written for `path`: `<path>:Zone.Identifier`.
#[cfg(any(windows, test))]
pub(crate) fn zone_identifier_stream(path: &str) -> String {
    format!("{path}:Zone.Identifier")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_types_open_in_the_app() {
        for name in [
            "a.txt", "a.md", "a.csv", "a.json", "a.log", "a.yaml", "a.yml", "a.toml", "a.xml",
            "a.tsv", "logo.svg",
        ] {
            assert_eq!(classify(Some(name), None), OpenKind::Text, "{name}");
        }
    }

    #[test]
    fn allowlisted_types_open_in_the_system_viewer() {
        assert_eq!(classify(Some("Scan.pdf"), None), OpenKind::System("pdf"));
        assert_eq!(
            classify(Some("clip.mov"), Some("video/quicktime")),
            OpenKind::System("mov")
        );
        for ext in SYSTEM_EXTENSIONS {
            assert_eq!(
                classify(Some(&format!("f.{ext}")), None),
                OpenKind::System(ext)
            );
        }
    }

    #[test]
    fn executables_scripts_and_markup_are_refused() {
        for name in [
            "x.app",
            "x.sh",
            "x.command",
            "x.exe",
            "x.bat",
            "x.ps1",
            "x.py",
            "x.js",
            "x.jar",
            "x.dmg",
            "x.pkg",
            "x.html",
            "x.htm",
            "x.terminal",
            "x.webloc",
            "x.docm",
            "x.xlsm",
            "x.scpt",
            "x.workflow",
            "x.desktop",
            "x.lnk",
            "x.url",
            "x.zip",
        ] {
            assert_eq!(classify(Some(name), None), OpenKind::Blocked, "{name}");
        }
    }

    #[test]
    fn the_last_extension_decides_whatever_its_case() {
        assert_eq!(classify(Some("x.pdf.app"), None), OpenKind::Blocked);
        assert_eq!(classify(Some("x.txt.sh"), None), OpenKind::Blocked);
        assert_eq!(classify(Some("x.app.pdf"), None), OpenKind::System("pdf"));
        assert_eq!(classify(Some("REPORT.PDF"), None), OpenKind::System("pdf"));
        assert_eq!(classify(Some("Notes.Md"), None), OpenKind::Text);
        assert_eq!(classify(Some("X.APP"), None), OpenKind::Blocked);
        for name in ["a.rtf", "a.odt", "a.ods", "a.odp", "a.key", "a.KEY"] {
            assert_eq!(classify(Some(name), None), OpenKind::Blocked, "{name}");
        }
    }

    #[test]
    fn no_extension_or_a_malformed_one_is_refused() {
        for name in [
            "README",
            ".bashrc",
            ".pdf",
            "x.",
            "x.pdf ",
            "x.p df",
            "x.pdf\u{0}",
        ] {
            assert_eq!(classify(Some(name), None), OpenKind::Blocked, "{name:?}");
        }
        assert_eq!(classify(None, Some("application/pdf")), OpenKind::Blocked);
        assert_eq!(classify(Some(""), None), OpenKind::Blocked);
    }

    #[test]
    fn a_path_in_the_name_counts_only_its_last_segment() {
        assert_eq!(classify(Some("a.pdf/run.sh"), None), OpenKind::Blocked);
        assert_eq!(
            classify(Some("..\\x.app\\y.pdf"), None),
            OpenKind::System("pdf")
        );
        assert_eq!(extension("dir.d/README"), None);
    }

    #[test]
    fn the_mime_type_only_vetoes_text() {
        // A binary MIME type on a text name: refused, not shown as text.
        assert_eq!(
            classify(Some("a.txt"), Some("image/png")),
            OpenKind::Blocked
        );
        assert_eq!(
            classify(Some("a.txt"), Some("application/x-msdownload")),
            OpenKind::Blocked
        );
        assert_eq!(
            classify(Some("a.svg"), Some("image/svg+xml")),
            OpenKind::Text
        );
        assert_eq!(
            classify(Some("a.md"), Some("text/markdown")),
            OpenKind::Text
        );
        // It never widens: a text MIME type doesn't make a script openable.
        assert_eq!(
            classify(Some("run.sh"), Some("text/plain")),
            OpenKind::Blocked
        );
        assert_eq!(
            classify(Some("README"), Some("text/plain")),
            OpenKind::Blocked
        );
    }

    #[test]
    fn valid_utf8_becomes_lines() {
        let doc = prepare_text("a\r\nb\nc\rd".as_bytes()).unwrap();
        assert_eq!(doc.lines, ["a", "b", "c", "d"]);
        assert!(!doc.truncated);
        let doc = prepare_text("\u{FEFF}héllo".as_bytes()).unwrap();
        assert_eq!(doc.lines, ["héllo"]);
    }

    #[test]
    fn invalid_utf8_or_nul_bytes_are_not_text() {
        assert_eq!(prepare_text(&[b'a', 0xff, b'b']), Err(NotText));
        assert_eq!(prepare_text(b"PK\x03\x04\x00\x00"), Err(NotText));
        assert_eq!(
            prepare_text(&[0xe2, 0x82]),
            Err(NotText),
            "cut short, untruncated"
        );
    }

    #[test]
    fn text_over_the_cap_is_cut_at_a_character_boundary() {
        let mut bytes = vec![b'a'; TEXT_CAP_BYTES - 1];
        bytes.extend("€tail".as_bytes()); // `€` is 3 bytes and straddles the cap.
        let doc = prepare_text(&bytes).unwrap();
        assert!(doc.truncated);
        assert_eq!(doc.lines.len(), 1);
        assert_eq!(doc.lines[0].len(), TEXT_CAP_BYTES - 1);

        let exact = vec![b'b'; TEXT_CAP_BYTES];
        assert!(!prepare_text(&exact).unwrap().truncated);
        // Invalid bytes before the cut still refuse.
        let mut bad = vec![0xff];
        bad.extend(vec![b'a'; TEXT_CAP_BYTES + 5]);
        assert_eq!(prepare_text(&bad), Err(NotText));
    }

    #[test]
    fn escape_sequences_are_dropped_whole() {
        assert_eq!(sanitize("\u{1b}[31mred\u{1b}[0m"), "red");
        assert_eq!(sanitize("\u{1b}[2J\u{1b}[1;1Hx"), "x");
        // OSC 8 hyperlink and OSC 52 clipboard write, BEL- and ST-terminated.
        assert_eq!(
            sanitize("\u{1b}]8;;https://evil\u{7}link\u{1b}]8;;\u{7}"),
            "link"
        );
        assert_eq!(sanitize("a\u{1b}]52;c;Zm9v\u{1b}\\b"), "ab");
        assert_eq!(sanitize("\u{1b}cafter"), "after");
        assert_eq!(sanitize("tail\u{1b}"), "tail");
    }

    #[test]
    fn an_unterminated_escape_ends_at_the_line_break() {
        assert_eq!(sanitize("a\u{1b}]0;title\nrest\nmore"), "a\nrest\nmore");
        assert_eq!(sanitize("a\u{1b}P1;2\nrest"), "a\nrest");
        assert_eq!(sanitize("a\u{1b}[12\nrest"), "a\nrest");
        assert_eq!(sanitize("a\u{1b}\nrest"), "a\nrest");
    }

    #[test]
    fn an_empty_file_has_no_lines() {
        assert_eq!(prepare_text(b"").unwrap().lines, Vec::<String>::new());
        assert_eq!(prepare_text("\u{FEFF}".as_bytes()).unwrap().lines.len(), 0);
    }

    #[test]
    fn other_controls_and_bidi_overrides_become_replacement_chars() {
        assert_eq!(
            sanitize("a\u{7}b\u{8}c\u{7f}d"),
            "a\u{FFFD}b\u{FFFD}c\u{FFFD}d"
        );
        // C1 CSI (U+009B) is a single-char escape on some terminals.
        assert_eq!(sanitize("x\u{9b}31my"), "x\u{FFFD}31my");
        assert_eq!(sanitize("ab\u{202E}cd\u{2066}"), "ab\u{FFFD}cd\u{FFFD}");
        assert_eq!(sanitize("\tx"), "    x");
        assert_eq!(sanitize_line("two\nlines\u{1b}[1m"), "two lines");
    }

    #[test]
    fn invisible_marks_and_zero_width_characters_are_shown() {
        for c in [
            '\u{200E}', '\u{200F}', '\u{061C}', '\u{200B}', '\u{200C}', '\u{200D}', '\u{2060}',
            '\u{FEFF}',
        ] {
            assert_eq!(
                sanitize(&format!("a{c}b")),
                "a\u{FFFD}b",
                "{:04X}",
                c as u32
            );
        }
        // Only a leading BOM is dropped silently.
        assert_eq!(
            prepare_text("\u{FEFF}a\u{FEFF}b".as_bytes()).unwrap().lines,
            ["a\u{FFFD}b"]
        );
    }

    #[test]
    fn an_osc_ends_at_a_c1_string_terminator() {
        assert_eq!(sanitize("a\u{1b}]0;title\u{9c}visible"), "avisible");
        assert_eq!(sanitize("a\u{1b}P1$q\u{9c}b"), "ab");
    }

    #[test]
    fn windows_device_names_never_become_file_names() {
        for name in [
            "CON.pdf",
            "con.pdf",
            "Prn.png",
            "aux.docx",
            "NUL.mp3",
            "com1.pdf",
            "COM9.pdf",
            "lpt1.pdf",
            "LPT9.xlsx",
            "con .pdf",
            "../nul.pdf",
        ] {
            assert_eq!(temp_file_name(name, "pdf"), "attachment.pdf", "{name}");
        }
        assert_eq!(temp_file_name("com10.pdf", "pdf"), "com10.pdf");
        assert_eq!(temp_file_name("console.pdf", "pdf"), "console.pdf");
        assert_eq!(temp_file_name("con.txt.pdf", "pdf"), "con_txt.pdf");
        assert_eq!(temp_file_name("COM0.pdf", "pdf"), "COM0.pdf");
    }

    #[test]
    fn the_mark_of_the_web_is_built_without_a_shell() {
        let (program, args) = quarantine_command("/tmp/x y;rm.pdf", 0x6789_abcd);
        assert_eq!(program, "/usr/bin/xattr");
        assert_eq!(
            args,
            [
                "-w",
                "com.apple.quarantine",
                "0081;6789abcd;Irkless;",
                "/tmp/x y;rm.pdf"
            ]
        );
        assert_eq!(ZONE_IDENTIFIER, "[ZoneTransfer]\r\nZoneId=3\r\n");
        assert_eq!(
            zone_identifier_stream(r"C:\t\a.pdf"),
            r"C:\t\a.pdf:Zone.Identifier"
        );
    }

    #[test]
    fn temp_names_keep_only_the_stem_and_the_allowlisted_extension() {
        assert_eq!(temp_file_name("Q3 report.PDF", "pdf"), "Q3 report.pdf");
        assert_eq!(temp_file_name("../../etc/passwd.pdf", "pdf"), "passwd.pdf");
        assert_eq!(temp_file_name("..\\evil\\x.pdf", "pdf"), "x.pdf");
        assert_eq!(temp_file_name("a.b.c.png", "png"), "a_b_c.png");
        assert_eq!(
            temp_file_name("résumé;rm -rf.docx", "docx"),
            "r_sum__rm -rf.docx"
        );
        assert_eq!(temp_file_name("...pdf", "pdf"), "attachment.pdf");
        assert_eq!(temp_file_name("", "pdf"), "attachment.pdf");
        assert_eq!(temp_file_name("-n.pdf", "pdf"), "n.pdf");
        let long = format!("{}.pdf", "x".repeat(200));
        assert_eq!(temp_file_name(&long, "pdf").len(), 64);
    }
}
