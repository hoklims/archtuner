#![forbid(unsafe_code)]
pub mod boundaries;
pub mod evaluate;
pub mod forecast;
pub mod model;
pub mod plan;
pub type J = serde_json::Value;
pub type R<T> = Result<T, String>;
pub fn build_id() -> &'static str {
    env!("ARCH_BUILD_ID")
}
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub fn timestamp(t: u64) -> String {
    chrono::DateTime::from_timestamp(t as i64, 0)
        .unwrap_or_default()
        .to_rfc3339()
}
pub fn hash(tag: &str, input: &impl serde::Serialize) -> String {
    use sha2::{Digest, Sha256};
    let bytes = serde_json_canonicalizer::to_vec(input).expect("serializable model");
    let mut h = Sha256::new();
    h.update(tag);
    h.update([0]);
    h.update(bytes);
    format!("{tag}_{:x}", h.finalize())
}
pub fn read<T: serde::de::DeserializeOwned>(p: &std::path::Path) -> R<T> {
    let b = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
    serde_json::from_slice(&b).map_err(|e| format!("{}: {e}", p.display()))
}
pub fn save(path: &std::path::Path, v: &J) -> R<()> {
    std::fs::write(
        path,
        serde_json::to_vec_pretty(v).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())
}
pub mod service;
pub mod store;
pub mod verify;
