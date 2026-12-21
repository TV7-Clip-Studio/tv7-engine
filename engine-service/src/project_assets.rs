//! Verified managed media. Routes accept bytes and checksums, never filesystem paths.
use super::*;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
const MAX_BYTES: u64 = 512 * 1024 * 1024;
fn valid_hash(hash: &str) -> Result<(), ApiError> {
    if hash.len() != 64
        || !hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "INVALID_CHECKSUM",
            "Expected a lowercase SHA-256",
        ));
    }
    Ok(())
}
fn missing() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "PROJECT_MEDIA_MISSING",
        "Connect the project media folder to play this render",
    )
}
fn io_error(_: impl std::fmt::Display) -> ApiError {
    ApiError::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "PROJECT_MEDIA_IO",
        "Could not store project media",
    )
}
fn media_path(state: &AppState, hash: &str) -> Result<PathBuf, ApiError> {
    valid_hash(hash)?;
    let root = fs::canonicalize(state.setup_context.asset_dir.join("project-assets"))
        .map_err(|_| missing())?;
    let path = fs::canonicalize(root.join(format!("{hash}.mp4"))).map_err(|_| missing())?;
    if !path.starts_with(&root) || !path.is_file() {
        return Err(missing());
    }
    Ok(path)
}
struct PartialFile(PathBuf);
impl Drop for PartialFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub async fn import(
    State(state): State<AppState>,
    axum::extract::Path(hash): axum::extract::Path<String>,
    mut multipart: Multipart,
) -> Result<Json<serde_json::Value>, ApiError> {
    valid_hash(&hash)?;
    let invalid = || {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "INVALID_UPLOAD",
            "Expected exactly one nonempty MP4 or M4V file",
        )
    };
    let mut field = multipart
        .next_field()
        .await
        .map_err(|_| invalid())?
        .ok_or_else(invalid)?;
    let ext = Path::new(field.file_name().unwrap_or(""))
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if field.name() != Some("file") || !matches!(ext.as_str(), "mp4" | "m4v") {
        return Err(invalid());
    }
    let root = state.setup_context.asset_dir.join("project-assets");
    tokio::fs::create_dir_all(&root).await.map_err(io_error)?;
    let partial = PartialFile(root.join(format!(".{}.partial", Uuid::new_v4())));
    let mut file = tokio::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&partial.0)
        .await
        .map_err(io_error)?;
    let mut digest = Sha256::new();
    let mut size = 0;
    while let Some(chunk) = field.chunk().await.map_err(|_| invalid())? {
        size = checked_upload_size(size, chunk.len(), MAX_BYTES)?;
        digest.update(&chunk);
        file.write_all(&chunk).await.map_err(io_error)?;
    }
    drop(field);
    if size == 0
        || multipart
            .next_field()
            .await
            .map_err(|_| invalid())?
            .is_some()
    {
        return Err(invalid());
    }
    if format!("{:x}", digest.finalize()) != hash {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "CHECKSUM_MISMATCH",
            "File does not match the packaged render",
        ));
    }
    file.sync_all().await.map_err(io_error)?;
    drop(file);
    match tokio::fs::hard_link(&partial.0, root.join(format!("{hash}.mp4"))).await {
        Ok(()) => (),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            use tokio::io::AsyncReadExt;
            let path = media_path(&state, &hash)?;
            let mut stored = tokio::fs::File::open(path).await.map_err(io_error)?;
            let mut digest = Sha256::new();
            let mut buffer = vec![0; 65536];
            let mut seen = 0;
            while seen <= size {
                let n = stored.read(&mut buffer).await.map_err(io_error)?;
                if n == 0 {
                    break;
                }
                digest.update(&buffer[..n]);
                seen += n as u64;
            }
            if seen != size || format!("{:x}", digest.finalize()) != hash {
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    "CHECKSUM_MISMATCH",
                    "Stored media failed integrity verification",
                ));
            }
        }
        Err(error) => return Err(io_error(error)),
    }
    Ok(Json(serde_json::json!({"sha256":hash,"size_bytes":size})))
}
pub async fn preview(
    State(state): State<AppState>,
    axum::extract::Path(hash): axum::extract::Path<String>,
    headers: axum::http::HeaderMap,
) -> Result<Response, ApiError> {
    stream_video_file(media_path(&state, &hash)?, headers, "video/mp4", None).await
}
pub async fn info(
    State(state): State<AppState>,
    axum::extract::Path(hash): axum::extract::Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let path = media_path(&state, &hash)?;
    let size = tokio::fs::metadata(&path).await.map_err(io_error)?.len();
    Ok(Json(
        serde_json::json!({"sha256":hash,"media_path":path,"size_bytes":size}),
    ))
}
pub async fn thumbnail(
    State(state): State<AppState>,
    axum::extract::Path(hash): axum::extract::Path<String>,
) -> Result<Response, ApiError> {
    let source = media_path(&state, &hash)?;
    let target = source.with_file_name(format!("{hash}-poster-v1.jpg"));
    if !target.is_file() {
        let temporary = PartialFile(source.with_file_name(format!(".{}.jpg", Uuid::new_v4())));
        let generator = state.thumbnail_generator.clone();
        let probe = state.media_probe.clone();
        let output = temporary.0.to_string_lossy().to_string();
        tokio::task::spawn_blocking(move || {
            let timestamp = probe
                .probe_path(&source)
                .ok()
                .and_then(|m| m.duration_seconds)
                .filter(|d| d.is_finite() && *d > 0.0)
                .map(|d| (d * 0.15).min(1.0))
                .unwrap_or(0.0);
            generator.generate_thumbnail(&ThumbnailRequest {
                source_path: source.to_string_lossy().into(),
                output_path: output,
                timestamp_seconds: Some(timestamp),
            })
        })
        .await
        .map_err(io_error)?
        .map_err(ApiError::from)?;
        match tokio::fs::hard_link(&temporary.0, &target).await {
            Ok(()) => (),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && target.is_file() => {
            }
            Err(error) => return Err(io_error(error)),
        }
    }
    let bytes = tokio::fs::read(target).await.map_err(io_error)?;
    Ok((
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::CACHE_CONTROL, "private, max-age=3600"),
        ],
        bytes,
    )
        .into_response())
}
