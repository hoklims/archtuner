//! Identical file and tree hashing across capture profiles.
use sha2::{Digest, Sha256};

pub(crate) fn digest(bytes: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
