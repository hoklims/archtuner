//! Cargo projects in the folders of a mixed repository. Their Rust is read like the one
//! of a root `Cargo.toml`, and the portable profile reads everything else.
use crate::fingerprint::digest;
use crate::portable::{self, within, Projects};
use crate::{cargo, CaptureCache, Inventory, Room};
use std::collections::{BTreeMap as Map, BTreeSet as Set};
use std::path::Path;

/// The highest folders with a manifest, tests aside.
fn roots(files: &Map<String, String>) -> Set<String> {
    let found = files.keys().filter(|file| !portable::test_file(file));
    let found = found.filter_map(|file| file.strip_suffix("/Cargo.toml"));
    // A folder comes before those that it holds.
    let mut highest = Set::new();
    for folder in found.collect::<Set<_>>() {
        if !within(&highest, folder) {
            highest.insert(folder.to_owned());
        }
    }
    highest
}

/// The files of these folders, read one by one with what is left of `room`.
fn gather<'a>(root: &Path, folders: Set<String>, mut room: Room<'a>) -> (Inventory<'a>, Projects) {
    let mut found = Projects::default();
    let mut all = Inventory::default();
    for folder in folders {
        let mut own = Inventory {
            room: Some(room),
            ..Inventory::default()
        };
        let read = own
            .walk(root, &root.join(&folder))
            .and_then(|()| cargo::packages(&own.manifests, &own.files));
        room = own.room.unwrap_or(room);
        match read {
            Ok(_) => {
                all.files.append(&mut own.files);
                all.rust.append(&mut own.rust);
                all.manifests.append(&mut own.manifests);
                found.roots.insert(folder);
            }
            Err(why) => found.unread.push((folder, why)),
        }
    }
    (all, found)
}

/// A project that cannot be read this way does not prevent a report.
pub(crate) fn read(
    cache: &mut CaptureCache,
    root: &Path,
    portable: &portable::Inventory,
    target_os: Option<&str>,
) -> Projects {
    let room = Room::new(portable::MAX_FILES, portable::MAX_INPUT, &portable.excludes);
    let (all, mut found) = gather(root, roots(&portable.files), room);
    // Together, as one project can use the package of another.
    let report = cargo::packages(&all.manifests, &all.files).and_then(|packages| {
        found.manifests = digest(format!("{packages:?}"));
        for (file, bytes) in &all.rust {
            if std::str::from_utf8(bytes).is_ok_and(|text| portable::generated(file, text)) {
                found.generated.insert(file.clone());
            }
        }
        cache.project(all, &packages, target_os)
    });
    match report {
        Ok(report) => found.report = report,
        Err(why) => {
            let folders = std::mem::take(&mut found.roots).into_iter();
            found.unread.extend(folders.map(|f| (f, why.clone())));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::spend;
    use std::fs;

    #[test]
    fn projects_share_the_limits() {
        let name = format!("arch-nested-room-{}", std::process::id());
        let root = std::env::temp_dir().join(name);
        const MANIFEST: &str = "package.name = 'x'\n";
        for folder in ["one", "two"] {
            fs::create_dir_all(root.join(folder).join("src")).unwrap();
            fs::write(root.join(folder).join("Cargo.toml"), MANIFEST).unwrap();
            fs::write(root.join(folder).join("src/lib.rs"), "// 10 bytes").unwrap();
        }
        let size = (MANIFEST.len() + 11) as u64;
        let excludes = ["two".to_owned()];
        let read = |files, bytes, excludes: &[String]| {
            let folders = Set::from(["one".to_owned(), "two".to_owned()]);
            let (all, found) = gather(&root, folders, Room::new(files, bytes, excludes));
            let unread = found.unread.into_iter().map(|(folder, why)| {
                assert_eq!(why, Room::FULL);
                folder
            });
            let roots: Vec<_> = found.roots.into_iter().collect();
            let unread: Vec<_> = unread.collect();
            (roots.join(" "), unread.join(" "), all.files.len())
        };
        let answer = |a: &str, b: &str, n| (a.to_owned(), b.to_owned(), n);
        assert_eq!(read(4, 2 * size, &[]), answer("one two", "", 4));
        assert_eq!(read(3, 2 * size, &[]), answer("one", "two", 2));
        assert_eq!(read(4, 2 * size - 1, &[]), answer("one", "two", 2));
        assert_eq!(read(4, size - 1, &[]), answer("", "one two", 0));
        // A file that is too large takes nothing either.
        fs::write(root.join("one/src/a.rs"), " ".repeat(4 * 1024 * 1024 + 1)).unwrap();
        assert_eq!(read(4, 2 * size, &[]), answer("one two", "", 4));
        // What is excluded takes nothing from the rest.
        assert_eq!(read(2, size, &excludes), answer("one two", "", 4));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn names_that_modules_pass_on_are_followed_up_to_a_limit() {
        let name = format!("arch-nested-names-{}", std::process::id());
        let root = std::env::temp_dir().join(name);
        fs::create_dir_all(root.join("one/src")).unwrap();
        let put = |file: &str, text: String| fs::write(root.join("one").join(file), text).unwrap();
        put("Cargo.toml", "package.name = 'x'\n".to_owned());
        let names: String = (0..2000).map(|i| format!("pub struct T{i};\n")).collect();
        put("src/names.rs", names);
        let modules: String = (0..100).map(|i| format!("mod m{i};\n")).collect();
        put(
            "src/lib.rs",
            format!("mod names;\n{modules}pub use names::*;\n"),
        );
        for i in 0..100 {
            let text = format!("use super::*;\npub struct M(T{i});\n");
            put(&format!("src/m{i}.rs"), text);
        }
        let read = |compared| {
            let mut cache = CaptureCache {
                compared,
                ..CaptureCache::default()
            };
            cache.capture(&root).unwrap()
        };
        let whole = read(None);
        let passed = whole["coverage"]["passed_names"].as_object().unwrap();
        assert_eq!(passed.len(), 100);
        assert_eq!(passed["one/src/m7.rs"]["one/src/names.rs"]["sure"], true);
        // The 2000 names are not read again for each of the 100 files.
        assert_eq!(read(Some(20_000)), whole);
        let mut cut = read(Some(1000));
        for key in ["module_holders", "passed_names"] {
            assert!(cut["coverage"][key].is_null(), "{key}");
            cut["coverage"][key] = whole["coverage"][key].clone();
        }
        // Nothing else is lost.
        assert_eq!(cut, whole);
        // The words of the files count too.
        let words: String = (0..20_000).map(|i| format!("fn w{i}() {{}}\n")).collect();
        put(
            "src/m0.rs",
            format!("use super::*;\npub struct M(T0);\n{words}"),
        );
        assert!(read(Some(20_000))["coverage"]["passed_names"].is_null());
        assert!(!read(Some(50_000))["coverage"]["passed_names"].is_null());
        // Once it is reached, the work stops.
        let mut left = 3;
        let steps: Vec<_> = (0..4).map(|_| spend(&mut left, 1).is_some()).collect();
        assert_eq!(steps, [true, true, false, false]);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_excluded_file_that_cannot_be_read_does_not_prevent_the_rest() {
        let name = format!("arch-nested-closed-{}", std::process::id());
        let root = std::env::temp_dir().join(name);
        fs::create_dir_all(root.join("one/src")).unwrap();
        let put = |file: &str, text: &str| fs::write(root.join("one").join(file), text).unwrap();
        put("Cargo.toml", "package.name = 'x'\n");
        put("src/lib.rs", "pub mod a;\n");
        put("src/a.rs", "pub struct A;\n");
        put("src/closed.rs", "pub struct Closed;\n");
        let closed = root.join("one/src/closed.rs");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&closed, fs::Permissions::from_mode(0)).unwrap();
        }
        #[cfg(windows)]
        let open = {
            use std::os::windows::fs::OpenOptionsExt;
            let mut options = fs::OpenOptions::new();
            options.read(true).share_mode(0).open(&closed).unwrap()
        };
        // An administrator can read everything.
        if fs::File::open(&closed).is_err() {
            let read = |excludes: &[String]| {
                let folders = Set::from(["one".to_owned()]);
                let (all, found) = gather(&root, folders, Room::new(9, 1000, excludes));
                (found.roots.len(), all.rust.len())
            };
            assert_eq!(read(&["one/src/closed.rs".to_owned()]), (1, 2));
            assert_eq!(read(&[]).0, 0);
        }
        #[cfg(windows)]
        drop(open);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_excluded_folder_that_is_too_large_is_cut_short() {
        let name = format!("arch-nested-cut-{}", std::process::id());
        let root = std::env::temp_dir().join(name);
        fs::create_dir_all(root.join("one/old/more")).unwrap();
        fs::write(root.join("one/Cargo.toml"), "package.name = 'x'\n").unwrap();
        for i in 0..5 {
            fs::write(root.join(format!("one/old/more/{i}.rs")), "").unwrap();
        }
        let read = |excludes: &[String]| {
            let folders = Set::from(["one".to_owned()]);
            let (all, found) = gather(&root, folders, Room::new(2, 100, excludes));
            (found.unread.len(), all.files.len())
        };
        assert_eq!(read(&[]), (1, 0));
        assert_eq!(read(&["one/old".to_owned()]), (0, 3));
        assert_eq!(read(&["**/*.rs".to_owned()]), (0, 3));
        fs::remove_dir_all(&root).unwrap();
    }
}
