//! Local embeddings for retrieval (fastembed → quantized MiniLM ONNX model).
//!
//! Entirely optional: the model (~23 MB) downloads on first use into
//! `~/.aipub-agent/models`; offline or a failed init just means ranking runs
//! on BM25 + recency alone. Vectors are L2-normalized f32 stored little-endian
//! in `context_chunks.embedding`, so cosine similarity is a plain dot product.

use std::sync::{Mutex, OnceLock};

use fastembed::{EmbeddingModel, InitOptions, TextEmbedding};
use rusqlite::{params, Connection};

// ponytail: OnceLock<Option<…>> — an init that fails (offline first run)
// stays off until the next launch rather than retrying on every keystroke.
static MODEL: OnceLock<Option<Mutex<TextEmbedding>>> = OnceLock::new();

fn model() -> Option<&'static Mutex<TextEmbedding>> {
    MODEL
        .get_or_init(|| {
            // MiniLM over the BGE default: no query-prefix convention to get
            // wrong, and the quantized weights are half the download.
            TextEmbedding::try_new(
                InitOptions::new(EmbeddingModel::AllMiniLML6V2Q)
                    .with_cache_dir(crate::paths::app_data_dir().join("models"))
                    .with_show_download_progress(false),
            )
            .map(Mutex::new)
            .map_err(|e| log(&format!("model unavailable, BM25-only ranking: {e}")))
            .ok()
        })
        .as_ref()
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
    let m = model()?;
    let mut g = m.lock().ok()?;
    g.embed(texts, None)
        .map_err(|e| log(&format!("embed failed: {e}")))
        .ok()
        .map(|vs| vs.into_iter().map(normalize).collect())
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

    /// Real model download + inference. Ignored: pulls ~23 MB on first run.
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
