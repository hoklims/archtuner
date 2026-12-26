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

/// Files and folders that are never read.
pub(super) fn skip(name: &str) -> bool {
    name.starts_with('.')
        || matches!(
            name,
            "target"
                | "node_modules"
                | "vendor"
                | "dist"
                | "out"
                | "coverage"
                | "build"
                | "obj"
                | "generated"
                | "venv"
                | "__pycache__"
                | "bower_components"
                | "site-packages"
                | "packages-cache"
                | "secrets"
                | "credentials"
                | "keys"
                | "private_keys"
                | "certs"
                | "bin-debug"
                | "bin-release"
        )
        || name.starts_with("cmake-build-")
        || name.ends_with(".min.js")
        || name.ends_with(".generated.cs")
        || name.ends_with(".g.cs")
        || name.ends_with(".designer.cs")
        || name.ends_with(".pb.go")
        || name.split(['.', '-', '_']).any(|s| {
            matches!(
                s,
                "secret"
                    | "secrets"
                    | "credential"
                    | "credentials"
                    | "privatekey"
                    | "password"
                    | "passwords"
                    | "apikey"
                    | "keystore"
                    | "id_rsa"
                    | "dotenv"
            )
        })
        || name.contains("private_key")
        || name.contains("api_key")
}
