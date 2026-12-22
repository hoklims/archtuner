pub(super) fn dir(file: &str) -> &str {
    file.rsplit_once('/').map_or("", |t| t.0)
}

pub(super) fn join(base: &str, path: &str) -> Option<String> {
    if path.starts_with('/') || path.contains([':', '\\', '\0', '\r', '\n', '?', '#']) {
        return None;
    }
    let mut parts = base
        .split('/')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>();
    for p in path.split('/') {
        match p {
            "" | "." => (),
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(p),
        }
    }
    Some(parts.join("/"))
}
