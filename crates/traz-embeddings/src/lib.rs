use anyhow::Result;
use fastembed::{EmbeddingModel, InitOptions, TextEmbedding};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

const MODEL: EmbeddingModel = EmbeddingModel::AllMiniLML6V2;

/// What the model is called where people read it.
pub const MODEL_NAME: &str = "all-MiniLM-L6-v2";

static EMBEDDER: OnceLock<Mutex<TextEmbedding>> = OnceLock::new();

/// Whether this program has loaded the model.
pub fn is_loaded() -> bool {
    EMBEDDER.get().is_some()
}

/// How many threads the model uses: half of the processor's, so that the computer stays
/// usable meanwhile. Many processors have two for each core, and the model gains little
/// from the second: two of four took about as long as all four.
fn threads() -> usize {
    let all = std::thread::available_parallelism().map_or(1, |all| all.get());
    all.div_ceil(2)
}

/// Retrieve or initialize the shared fastembed TextEmbedding model.
/// Downloads the model if it is not there (see [`model_dir`]).
pub fn get_embedder() -> Result<&'static Mutex<TextEmbedding>> {
    if let Some(emb) = EMBEDDER.get() {
        return Ok(emb);
    }
    // A search and the server's own work can both be the first.
    static LOADING: Mutex<()> = Mutex::new(());
    let _one_at_a_time = LOADING.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(emb) = EMBEDDER.get() {
        return Ok(emb);
    }
    let cache_dir = models_dir();
    std::fs::create_dir_all(&cache_dir)?;

    let options = InitOptions::new(MODEL)
        .with_cache_dir(cache_dir)
        .with_show_download_progress(false)
        .with_intra_threads(threads());

    let embedder = TextEmbedding::try_new(options)?;
    let _ = EMBEDDER.set(Mutex::new(embedder));
    Ok(EMBEDDER.get().unwrap())
}

/// Generate a vector embedding for a single string.
pub fn embed_text(text: &str) -> Result<Vec<f32>> {
    match embed_texts(&[text])?.pop() {
        Some(embedding) => Ok(embedding),
        None => anyhow::bail!("Failed to generate embedding: empty result"),
    }
}

/// Generate a vector embedding for each of `texts`, which the model reads together. It
/// fills them up to the length of the longest.
pub fn embed_texts<T: AsRef<str> + Send + Sync>(texts: &[T]) -> Result<Vec<Vec<f32>>> {
    let embedder = get_embedder()?;
    let mut embedder = embedder.lock().unwrap_or_else(PoisonError::into_inner);
    embedder.embed(texts, None)
}

/// Compute cosine similarity between two vector slices.
pub fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.is_empty() || b.is_empty() || a.len() != b.len() {
        return 0.0;
    }
    let dot_product: f32 = a.iter().zip(b.iter()).map(|(x, y)| x * y).sum();
    let norm_a: f32 = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    let norm_b: f32 = b.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm_a == 0.0 || norm_b == 0.0 {
        return 0.0;
    }
    dot_product / (norm_a * norm_b)
}

/// The folder that the models are kept in. The library takes the one that other
/// programs share, if `HF_HOME` names it.
fn models_dir() -> PathBuf {
    models_dir_of(std::env::var("HF_HOME").ok(), dirs::data_dir())
}

fn models_dir_of(shared: Option<String>, data_dir: Option<PathBuf>) -> PathBuf {
    shared.map(PathBuf::from).unwrap_or_else(|| {
        let data_dir = data_dir.unwrap_or_else(|| PathBuf::from("."));
        data_dir.join("traz").join("models")
    })
}

/// The folder of the model itself, whether it is there or not.
pub fn model_dir() -> PathBuf {
    model_dir_in(&models_dir())
}

fn model_dir_in(models: &Path) -> PathBuf {
    let code = TextEmbedding::get_model_info(&MODEL)
        .map(|model| model.model_code.replace('/', "--"))
        .unwrap_or_default();
    models.join(format!("models--{code}"))
}

/// Check if the files of the local embedding model exist.
pub fn is_embedding_model_downloaded() -> bool {
    has_onnx_file(&model_dir())
}

fn has_onnx_file(path: &Path) -> bool {
    if path.is_dir() {
        let mut entries = std::fs::read_dir(path).into_iter().flatten().flatten();
        return entries.any(|entry| has_onnx_file(&entry.path()));
    }
    path.is_file() && path.extension().is_some_and(|ext| ext == "onnx")
}

/// What to know and do about an `error` of [`embed_text`].
pub fn explain(error: &anyhow::Error) -> String {
    if !is_embedding_model_downloaded() {
        return format!(
            "The embedding model is not downloaded ({error:#}). `traz init --with-embeddings` \
             downloads it."
        );
    }
    format!(
        "The embedding model does not work: {error:#}. If its files are damaged, delete {} and run \
         `traz init --with-embeddings`, which downloads them again.",
        model_dir().display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_model_is_looked_for_where_the_library_puts_it() {
        let data = Some(PathBuf::from("data"));
        let usual = Path::new("data").join("traz").join("models");
        assert_eq!(models_dir_of(None, data.clone()), usual);
        assert_eq!(
            models_dir_of(Some("shared".into()), data),
            Path::new("shared")
        );

        let models = std::env::temp_dir().join(format!("traz_models_{}", std::process::id()));
        let model = model_dir_in(&models);
        assert!(model.ends_with("models--Qdrant--all-MiniLM-L6-v2-onnx"));
        assert!(!has_onnx_file(&model));
        // Others share the folder.
        let other = models.join("models--somebody--other").join("snapshots");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("model.onnx"), "").unwrap();
        assert!(!has_onnx_file(&model));

        let files = model.join("snapshots").join("5f1b");
        std::fs::create_dir_all(&files).unwrap();
        std::fs::write(files.join("tokenizer.json"), "").unwrap();
        assert!(!has_onnx_file(&model));
        std::fs::write(files.join("model.onnx"), "").unwrap();
        assert!(has_onnx_file(&model));
        std::fs::remove_dir_all(&models).unwrap();
    }

    #[test]
    fn the_model_leaves_threads_for_others() {
        let all = std::thread::available_parallelism().unwrap().get();
        assert!(threads() >= 1 && (all == 1 || threads() < all));
    }

    #[test]
    fn test_similarity() {
        let a = vec![1.0, 0.0, 0.0];
        let b = vec![1.0, 0.0, 0.0];
        let c = vec![0.0, 1.0, 0.0];

        assert!((cosine_similarity(&a, &b) - 1.0).abs() < 1e-5);
        assert!((cosine_similarity(&a, &c) - 0.0).abs() < 1e-5);

        // Edge Cases
        // 1. Empty slices
        assert_eq!(cosine_similarity(&[], &[]), 0.0);
        // 2. Length mismatch
        assert_eq!(cosine_similarity(&[1.0], &[1.0, 2.0]), 0.0);
        // 3. Zero magnitude vectors
        assert_eq!(cosine_similarity(&[0.0, 0.0], &[1.0, 1.0]), 0.0);
        // 4. Negative correlation
        let d = vec![1.0, 2.0];
        let e = vec![-1.0, -2.0];
        assert!((cosine_similarity(&d, &e) - (-1.0)).abs() < 1e-5);
    }
}
