//! Bounded static assets for the optional browser host.

use std::{
    fs::{File, OpenOptions},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

const MAX_ASSET: u64 = 64 * 1024 * 1024;

fn asset(directory: &Path, path: &str) -> Option<PathBuf> {
    let path = if path == "/" {
        "index.html"
    } else {
        path.strip_prefix('/')?
    };
    if path.is_empty()
        || !path.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        })
    {
        return None;
    }
    let resolved = directory.join(path).canonicalize().ok()?;
    resolved.starts_with(directory).then_some(resolved)
}

fn open_asset(directory: &Path, path: &str) -> Option<(PathBuf, File, u64)> {
    let path = asset(directory, path)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(&path)
        .ok()?;
    let metadata = file.metadata().ok()?;
    (metadata.is_file() && metadata.len() <= MAX_ASSET).then_some((path, file, metadata.len()))
}

/// Serve validated assets with bounded streaming; filesystem waits stay off the IO loop.
pub(super) async fn response(
    path: &str,
    directory: Option<&Path>,
    view_config: Option<&[u8]>,
    colormaps: &[Vec<u8>],
    authenticated: bool,
) -> axum::response::Response {
    use crate::server::{response, status};
    use axum::{body::Body, http::StatusCode};
    use tokio::io::AsyncReadExt;
    if path == "/view-config.yaml" || path.starts_with("/view-colormap/") {
        if !authenticated {
            return status(StatusCode::FORBIDDEN);
        }
        let bytes = if path == "/view-config.yaml" {
            view_config
        } else {
            path.strip_prefix("/view-colormap/")
                .and_then(|value| value.strip_suffix(".yaml"))
                .and_then(|value| value.parse::<usize>().ok())
                .and_then(|index| colormaps.get(index))
                .map(Vec::as_slice)
        };
        return match bytes {
            Some(bytes) => response(
                StatusCode::OK,
                "text/plain; charset=utf-8",
                bytes.to_vec(),
                "no-store",
            ),
            None => status(StatusCode::NOT_FOUND),
        };
    }
    if let Some(directory) = directory {
        let directory = directory.to_owned();
        let path = path.to_owned();
        // Check the opened descriptor. Nonblocking open also lets shutdown join
        // this job when an asset path points to a FIFO without a writer.
        if let Ok(Some((path, file, length))) =
            tokio::task::spawn_blocking(move || open_asset(&directory, &path)).await
        {
            let mime = match path.extension().and_then(|s| s.to_str()) {
                Some("html") => "text/html; charset=utf-8",
                Some("js") => "text/javascript; charset=utf-8",
                Some("wasm") => "application/wasm",
                Some("css") => "text/css; charset=utf-8",
                Some("ico") => "image/x-icon",
                _ => "application/octet-stream",
            };
            let file = tokio::fs::File::from_std(file);
            let stream = tokio_util::io::ReaderStream::with_capacity(file.take(length), 64 * 1024);
            let mut result = response(StatusCode::OK, mime, Body::from_stream(stream), "no-cache");
            result.headers_mut().insert("Content-Length", length.into());
            return result;
        }
    } else if path == "/" {
        return response(
            StatusCode::OK,
            "text/plain; charset=utf-8",
            "PipeWireAO bridge\nRead-only binary WebSockets: /events and /samples\nBuild browser/ and supply --assets browser/dist to open the GUI.\n",
            "no-cache",
        );
    }
    status(StatusCode::NOT_FOUND)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn serves_regular_assets_and_rejects_nonregular_entries() {
        use axum::{body::to_bytes, http::StatusCode};
        use std::os::fd::AsRawFd;

        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        std::fs::write(root.join("index.html"), "browser").unwrap();
        std::fs::create_dir(root.join("directory")).unwrap();
        let (_, file, _) = open_asset(&root, "/").unwrap();
        // SAFETY: F_GETFL reads the status flags of this live file descriptor.
        let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
        assert_ne!(flags, -1);
        assert_ne!(flags & libc::O_NONBLOCK, 0);

        let regular = response("/", Some(&root), None, &[], false).await;
        assert_eq!(regular.status(), StatusCode::OK);
        assert_eq!(
            regular.headers()["Content-Type"],
            "text/html; charset=utf-8"
        );
        assert_eq!(regular.headers()["Content-Length"], "7");
        assert_eq!(to_bytes(regular.into_body(), 7).await.unwrap(), "browser");
        let rejected = response("/directory", Some(&root), None, &[], false).await;
        assert_eq!(rejected.status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn rejects_traversal_encoded_paths_and_symlinks_outside_asset_root() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        std::fs::write(root.join("index.html"), "browser").unwrap();
        assert_eq!(asset(&root, "/"), Some(root.join("index.html")));
        for path in [
            "/../Cargo.toml",
            "/%2e%2e/Cargo.toml",
            "/a//b",
            "/./index.html",
            "/index.html?secret",
            "/index.html\\x",
        ] {
            assert!(asset(&root, path).is_none(), "{path}");
        }
        let outside = tempfile::NamedTempFile::new().unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join("outside")).unwrap();
        assert!(asset(&root, "/outside").is_none());
    }
}
