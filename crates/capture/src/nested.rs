//! Cargo projects in the folders of a mixed repository. Their Rust is read like the one
//! of a root `Cargo.toml`, and the portable profile reads everything else.
use crate::fingerprint::digest;
use crate::portable::{self, within, Projects};
use crate::{cargo, CaptureCache, Inventory};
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
    for folder in roots(&portable.files) {
        let mut own = Inventory {
            nested: true,
            ..Inventory::default()
        };
        let read = own
            .walk(root, &root.join(&folder))
            .and_then(|()| cargo::packages(&own.manifests, &own.files));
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
