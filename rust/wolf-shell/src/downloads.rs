//! Linux and macOS: what a download is called.

use std::path::{Path, PathBuf};

/// `name` in `folder`, or "name (1)" and so on if that is taken.
pub fn free_name(folder: &Path, name: &str) -> PathBuf {
    let name: String = name.rsplit('/').next().unwrap_or("").chars().filter(|c| !c.is_control()).take(180).collect();
    let name = if name.trim_matches(['.', ' ']).is_empty() { "download".to_string() } else { name };
    let (stem, end) = match name.rfind('.').filter(|i| *i > 0) {
        Some(i) => name.split_at(if name[..i].ends_with(".tar") { i - 4 } else { i }),
        None => (name.as_str(), ""),
    };
    let taken = |p: &PathBuf| p.symlink_metadata().is_ok();
    std::iter::once(folder.join(&name)).chain((1..).map(|n| folder.join(format!("{stem} ({n}){end}")))).find(|p| !taken(p)).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_download_never_replaces_a_file() {
        let d = std::env::temp_dir().join(format!("wl-downloads-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let next = |n: &str| {
            let p = free_name(&d, n);
            assert_eq!(p.parent(), Some(&*d), "{n}");
            std::fs::write(&p, "x").unwrap();
            p.file_name().unwrap().to_string_lossy().into_owned()
        };
        assert_eq!([next("a.txt"), next("a.txt"), next("a.txt")], ["a.txt", "a (1).txt", "a (2).txt"]);
        assert_eq!([next("b.tar.gz"), next("b.tar.gz")], ["b.tar.gz", "b (1).tar.gz"]);
        assert_eq!([next(".rc"), next(".rc")], [".rc", ".rc (1)"]);
        assert_eq!([next("../../etc/passwd"), next(".."), next("")], ["passwd", "download", "download (1)"]);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
