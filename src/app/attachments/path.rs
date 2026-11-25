//! Checking the chosen file before anything is sent.

use std::path::Path;

use crate::core::attachments::{PathRefusal, check_size};

/// The file's size when it exists, is a regular file, is readable and fits
/// the server's 100 MiB cap; otherwise why not. Nothing is sent before this
/// passes.
pub(crate) fn check_file(path: &Path) -> Result<u64, PathRefusal> {
    let meta = std::fs::metadata(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => PathRefusal::Missing,
        _ => PathRefusal::Unreadable,
    })?;
    if !meta.is_file() {
        return Err(PathRefusal::NotAFile);
    }
    check_size(meta.len())?;
    std::fs::File::open(path).map_err(|_| PathRefusal::Unreadable)?;
    Ok(meta.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn tree() -> TempDir {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir(dir.path().join("receipts")).unwrap();
        std::fs::write(dir.path().join("receipts/taxi.pdf"), b"x").unwrap();
        std::fs::write(dir.path().join("receipts/taxi-2.pdf"), b"x").unwrap();
        std::fs::write(dir.path().join("notes.txt"), b"x").unwrap();
        std::fs::write(dir.path().join(".secret"), b"x").unwrap();
        dir
    }

    #[test]
    fn a_missing_file_a_directory_and_a_big_file_are_refused() {
        let dir = tree();
        assert_eq!(
            check_file(&dir.path().join("nope.pdf")),
            Err(PathRefusal::Missing)
        );
        assert_eq!(
            check_file(&dir.path().join("receipts")),
            Err(PathRefusal::NotAFile)
        );
        assert_eq!(check_file(&dir.path().join("notes.txt")), Ok(1));

        let big = dir.path().join("big.bin");
        let f = std::fs::File::create(&big).unwrap();
        f.set_len(crate::core::attachments::MAX_ATTACHMENT_BYTES + 1)
            .unwrap();
        assert_eq!(check_file(&big), Err(PathRefusal::TooLarge));
        f.set_len(crate::core::attachments::MAX_ATTACHMENT_BYTES)
            .unwrap();
        assert_eq!(
            check_file(&big),
            Ok(crate::core::attachments::MAX_ATTACHMENT_BYTES)
        );
    }
}
