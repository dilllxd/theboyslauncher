//! Modrinth content links are references to immutable objects. Import only the
//! expected object itself, never a directory or an arbitrary symlink target.
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(super) fn object(root: &Path, relative: &Path) -> Option<PathBuf> {
    let profiles = root.parent()?;
    if profiles.file_name()? != "profiles" {
        return None;
    }
    let app = profiles.parent()?;
    let folder = relative.parent()?.to_str()?;
    let name = relative
        .file_name()?
        .to_str()?
        .trim_end_matches(".disabled");
    let ext = Path::new(name).extension()?.to_str()?;
    match folder {
        "mods" if ext.eq_ignore_ascii_case("jar") => {}
        "resourcepacks" | "shaderpacks" | "datapacks"
            if ext.eq_ignore_ascii_case("jar") || ext.eq_ignore_ascii_case("zip") => {}
        _ => return None,
    }
    let link = root.join(relative);
    let target = fs::read_link(&link).ok()?;
    let hash = target.file_name()?.to_str()?;
    if hash.len() != 128
        || !hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    // The app normally creates relative links. Accept absolute links to the
    // same object too. Do not resolve a chain of links or read another store.
    let object = Path::new("store/content/objects")
        .join(&hash[..2])
        .join(hash);
    let expected = app.join(&object);
    if target != expected && target != Path::new("../../..").join(object) {
        return None;
    }
    if !fs::symlink_metadata(&expected).ok()?.is_file()
        || expected.canonicalize().ok()? != expected
        || link.canonicalize().ok()? != expected
    {
        return None;
    }
    Some(expected)
}
