//! Cargo projects in the folders of a mixed repository. Their Rust is read like the one
//! of a root `Cargo.toml`, and the portable profile reads everything else.
use crate::fingerprint::digest;
use crate::portable::{self, within, Projects};
use crate::{cargo, CaptureCache, Inventory, Room};
use std::collections::BTreeMap as Map;
use std::path::Path;

/// The highest folders with a manifest, tests aside.
fn roots(files: &Map<String, String>) -> Vec<String> {
    let mut found: Vec<String> = files
        .keys()
        .filter(|file| !portable::test_file(file))
        .filter_map(|file| file.strip_suffix("/Cargo.toml"))
        .map(str::to_owned)
        .collect();
    // A folder comes before those that it holds.
    found.sort();
    let mut highest = Vec::new();
    for folder in found {
        if !within(&highest, &folder) {
            highest.push(folder);
        }
    }
    highest
}

/// A project that cannot be read this way does not prevent a report.
pub(crate) fn read(
    cache: &mut CaptureCache,
    root: &Path,
    portable: &portable::Inventory,
    target_os: Option<&str>,
) -> Projects {
    let mut found = Projects::default();
    let mut all = Inventory::default();
    let mut room = Room {
        files: portable::MAX_FILES,
        bytes: portable::MAX_INPUT,
    };
    for folder in roots(&portable.files) {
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
                found.roots.push(folder);
            }
            Err(why) => found.unread.push((folder, why)),
        }
    }
    if found.roots.is_empty() {
        return found;
    }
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
    use std::fs;

    #[test]
    fn a_folder_stops_at_the_limits_that_are_left() {
        let name = format!("arch-nested-room-{}", std::process::id());
        let root = std::env::temp_dir().join(name);
        fs::create_dir_all(root.join("engine")).unwrap();
        for name in ["Cargo.toml", "a.rs", "b.rs"] {
            fs::write(root.join("engine").join(name), "# 10 bytes").unwrap();
        }
        let left = |files, bytes| {
            let mut own = Inventory {
                room: Some(Room { files, bytes }),
                ..Inventory::default()
            };
            let read = own.walk(&root, &root.join("engine"));
            read.map(|()| own.room.map(|room| (room.files, room.bytes)))
        };
        assert_eq!(left(4, 35), Ok(Some((1, 5))));
        assert_eq!(left(3, 30), Ok(Some((0, 0))));
        assert_eq!(left(2, 30), Err(Room::FULL.to_owned()));
        assert_eq!(left(3, 29), Err(Room::FULL.to_owned()));
        fs::remove_dir_all(&root).unwrap();
    }
}
