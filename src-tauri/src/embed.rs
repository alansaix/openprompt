//! Local embeddings for retrieval (fastembed → quantized MiniLM ONNX model).
//!
//! Entirely optional: the model (~45 MB) downloads on first use into
//! `~/.openprompt/models`; offline or a failed init just means ranking runs
//! on BM25 + recency alone. Vectors are L2-normalized f32 stored little-endian
//! in `context_chunks.embedding`, so cosine similarity is a plain dot product.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use fastembed::{EmbeddingModel, InitOptions, TextEmbedding};
use rusqlite::{params, Connection};

/// Expected download size for the quantized MiniLM weights (matches Settings UI).
pub const DOWNLOAD_BYTES: u64 = 45 * 1024 * 1024;

// Auto-init that fails (offline) stays off until an explicit download/retry —
// not every keystroke. `ensure_downloaded` clears the skip flag on success.
static MODEL: Mutex<Option<TextEmbedding>> = Mutex::new(None);
static SKIP_AUTO: AtomicBool = AtomicBool::new(false);

fn try_load() -> Option<TextEmbedding> {
    // MiniLM over the BGE default: no query-prefix convention to get wrong,
    // and the quantized weights are half the download.
    TextEmbedding::try_new(
        InitOptions::new(EmbeddingModel::AllMiniLML6V2Q)
            .with_cache_dir(crate::paths::app_data_dir().join("models"))
            .with_show_download_progress(false),
    )
    .map_err(|e| log(&format!("model unavailable, BM25-only ranking: {e}")))
    .ok()
}

fn with_model<R>(f: impl FnOnce(&mut TextEmbedding) -> R) -> Option<R> {
    let mut g = MODEL.lock().ok()?;
    if g.is_none() {
        if SKIP_AUTO.load(Ordering::Relaxed) {
            return None;
        }
        match try_load() {
            Some(m) => *g = Some(m),
            None => {
                SKIP_AUTO.store(true, Ordering::Relaxed);
                return None;
            }
        }
    }
    Some(f(g.as_mut()?))
}

/// Explicit download/retry from Settings or onboarding. Retries even after a
/// failed auto-init, and reports progress via growing `models/` bytes.
pub fn ensure_downloaded() -> bool {
    let mut g = MODEL.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_some() {
        return true;
    }
    // Interrupted downloads leave a partial cache that looks "installed" but
    // won't load — clear it so fastembed fetches a clean copy.
    clear_incomplete();
    match try_load() {
        Some(m) => {
            *g = Some(m);
            SKIP_AUTO.store(false, Ordering::Relaxed);
            true
        }
        None => false,
    }
}

pub fn models_dir_bytes() -> u64 {
    dir_bytes(&crate::paths::app_data_dir().join("models"))
}

fn dir_bytes(p: &std::path::Path) -> u64 {
    if p.is_file() {
        return std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    }
    std::fs::read_dir(p)
        .map(|rd| rd.flatten().map(|e| dir_bytes(&e.path())).sum())
        .unwrap_or(0)
}

fn model_cache_dir() -> Option<std::path::PathBuf> {
    let models = crate::paths::app_data_dir().join("models");
    std::fs::read_dir(&models).ok()?.flatten().find_map(|e| {
        let name = e.file_name().to_string_lossy().to_lowercase();
        (name.contains("minilm") && e.path().is_dir()).then(|| e.path())
    })
}

fn has_onnx(p: &std::path::Path) -> bool {
    if p.is_file() {
        return p
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("onnx"))
            && std::fs::metadata(p).map(|m| m.len() > 1_000_000).unwrap_or(false);
    }
    std::fs::read_dir(p)
        .map(|rd| rd.flatten().any(|e| has_onnx(&e.path())))
        .unwrap_or(false)
}

/// Folder present is not enough — an interrupted download leaves a MiniLM dir
/// at ~half size with no usable ONNX. Require a real onnx and most of the bytes.
fn model_ready(dir: &std::path::Path) -> bool {
    has_onnx(dir) && dir_bytes(dir) >= DOWNLOAD_BYTES * 4 / 5
}

/// Wipe a half-finished cache so the next download isn't stuck on junk files.
pub fn clear_incomplete() {
    if let Some(dir) = model_cache_dir() {
        if !model_ready(&dir) {
            let _ = std::fs::remove_dir_all(&dir);
            log(&format!("cleared incomplete model cache at {}", dir.display()));
        }
    }
}

fn log(msg: &str) {
    use std::io::Write;
    let p = crate::paths::app_data_dir().join("mcp.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        let _ = writeln!(f, "{} embed: {msg}", crate::store::now_ms());
    }
}

fn normalize(mut v: Vec<f32>) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 {
        for x in &mut v {
            *x /= n;
        }
    }
    v
}

fn embed(texts: Vec<String>) -> Option<Vec<Vec<f32>>> {
    with_model(|m| {
        m.embed(texts, None)
            .map_err(|e| log(&format!("embed failed: {e}")))
            .ok()
            .map(|vs| vs.into_iter().map(normalize).collect())
    })?
}

/// Embed a draft for retrieval. None = model unavailable; ranking degrades.
pub fn embed_query(text: &str) -> Option<Vec<f32>> {
    embed(vec![text.to_string()])?.pop()
}

pub fn to_blob(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

pub fn from_blob(b: &[u8]) -> Vec<f32> {
    b.chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

/// Dot product ≡ cosine here (vectors are stored normalized). Mismatched
/// lengths (a model change left old vectors behind) score 0 rather than lying.
pub fn dot(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() {
        return 0.0;
    }
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// Status of the index (embedding) model for the Settings page.
/// `downloaded` means usable — a partial MiniLM folder after an interrupt is
/// reported as incomplete so the UI can offer Retry.
pub fn status() -> serde_json::Value {
    let models = crate::paths::app_data_dir().join("models");
    let dir = model_cache_dir();
    let size_mb = dir.as_deref().map(|d| dir_bytes(d) / (1024 * 1024)).unwrap_or(0);
    let ready = dir.as_deref().is_some_and(model_ready);
    let incomplete = dir.is_some() && !ready;
    serde_json::json!([{
        "which": "index",
        "label": "OpenPrompt index model",
        "detail": "Embeds your indexed code on-device so retrieval understands meaning, not just keywords.",
        "downloaded": ready,
        "incomplete": incomplete,
        "sizeMb": size_mb,
        "downloadMb": DOWNLOAD_BYTES / (1024 * 1024),
        "path": models.to_string_lossy(),
    }])
}

/// Fill in missing chunk embeddings for one project, in batches. Called after
/// a reindex, off the UI thread; the very first call downloads the model.
pub fn embed_missing(conn: &Connection, project_id: &str) {
    loop {
        let batch: Vec<(i64, String)> = conn
            .prepare(
                "SELECT id, content FROM context_chunks
                 WHERE project_id = ?1 AND embedding IS NULL LIMIT 64",
            )
            .and_then(|mut st| {
                let rows = st.query_map([project_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
                rows.collect()
            })
            .unwrap_or_default();
        if batch.is_empty() {
            return;
        }
        let Some(vecs) = embed(batch.iter().map(|(_, c)| c.clone()).collect()) else {
            return; // no model; chunks stay NULL and get picked up next time
        };
        for ((id, _), v) in batch.iter().zip(vecs) {
            let _ = conn.execute(
                "UPDATE context_chunks SET embedding = ?1 WHERE id = ?2",
                params![to_blob(&v), id],
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Blob round-trip and the normalized-dot contract the ranker relies on.
    #[test]
    fn blobs_and_dot() {
        let v = vec![0.6f32, 0.8, -0.5];
        assert_eq!(from_blob(&to_blob(&v)), v);
        assert_eq!(from_blob(b""), Vec::<f32>::new());

        let a = normalize(vec![3.0, 4.0]);
        assert!((a[0] - 0.6).abs() < 1e-6 && (a[1] - 0.8).abs() < 1e-6);
        assert!((dot(&a, &a) - 1.0).abs() < 1e-6, "self-similarity is 1");
        assert_eq!(dot(&a, &[0.0, 0.0, 1.0]), 0.0, "length mismatch scores 0");
        assert_eq!(normalize(vec![0.0, 0.0]), vec![0.0, 0.0], "zero vector survives");
    }

    /// Real model download + inference. Ignored: pulls ~45 MB on first run.
    /// Run once after touching the fastembed setup: `cargo test real_model -- --ignored`
    #[test]
    #[ignore]
    fn real_model_embeds() {
        let v = embed_query("fix the login form validation").expect("model should load");
        assert_eq!(v.len(), 384, "MiniLM is 384-dim");
        assert!((dot(&v, &v) - 1.0).abs() < 1e-4, "normalized");
        let w = embed_query("repair the sign-in form checks").unwrap();
        let x = embed_query("bake a chocolate cake").unwrap();
        assert!(dot(&v, &w) > dot(&v, &x), "paraphrase beats unrelated text");
    }
}
