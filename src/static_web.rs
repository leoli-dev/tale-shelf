use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use std::path::{Component, Path, PathBuf};

const WEB_ROOT: &str = "/usr/share/taleshelf/web";

// The build output is public, but arbitrary paths and API routes must never resolve
// to its index document. Vite's versioned assets live under /assets/.
fn file_for_path(root: &Path, path: &str) -> Option<(PathBuf, bool)> {
    if path == "/api" || path.starts_with("/api/") || path.contains('%') || path.contains('\\') {
        return None;
    }
    let relative = path.strip_prefix('/')?;
    if !relative.is_empty()
        && (relative.split('/').any(|part| part.is_empty())
            || !Path::new(relative)
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
            || relative.split('/').any(|part| part == "." || part == ".."))
    {
        return None;
    }
    if relative.is_empty() {
        return Some((root.join("index.html"), false));
    }
    let name = relative.rsplit('/').next().unwrap_or("");
    let immutable = relative.starts_with("assets/") || relative.starts_with("fonts/");
    if name.contains('.') || immutable {
        Some((root.join(relative), immutable))
    } else {
        Some((root.join("index.html"), false))
    }
}

// Both canonical paths are compared before opening. The runtime web directory is
// image-owned and not writable by the unprivileged API process.
async fn read_contained(root: &Path, file: &Path) -> std::io::Result<Vec<u8>> {
    let root = tokio::fs::canonicalize(root).await?;
    let file = tokio::fs::canonicalize(file).await?;
    if !file.starts_with(root) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "outside web root",
        ));
    }
    tokio::fs::read(file).await
}

fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|s| s.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("json" | "webmanifest") => "application/json",
        _ => "application/octet-stream",
    }
}

pub async fn fallback(request: Request<Body>) -> Response {
    serve_from(Path::new(WEB_ROOT), request).await
}

async fn serve_from(root: &Path, request: Request<Body>) -> Response {
    let path = request.uri().path();
    let api = path == "/api" || path.starts_with("/api/");
    let mut response =
        if api || (request.method() != Method::GET && request.method() != Method::HEAD) {
            Response::builder()
                .status(StatusCode::NOT_FOUND)
                .body(Body::empty())
                .unwrap()
        } else if let Some((file, immutable)) = file_for_path(root, path) {
            match read_contained(root, &file).await {
                Ok(bytes) => {
                    let length = bytes.len();
                    let body = if request.method() == Method::HEAD {
                        Body::empty()
                    } else {
                        Body::from(bytes)
                    };
                    let cache_control = if immutable {
                        "public, max-age=31536000, immutable"
                    } else {
                        "no-cache"
                    };
                    Response::builder()
                        .header(header::CONTENT_TYPE, content_type(&file))
                        .header(header::CONTENT_LENGTH, length)
                        .header(header::CACHE_CONTROL, cache_control)
                        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
                        .body(body)
                        .unwrap()
                }
                Err(_) => Response::builder()
                    .status(StatusCode::NOT_FOUND)
                    .body(Body::empty())
                    .unwrap(),
            }
        } else {
            Response::builder()
                .status(StatusCode::NOT_FOUND)
                .body(Body::empty())
                .unwrap()
        };
    if api {
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, "private, no-store".parse().unwrap());
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_paths_do_not_cross_api_or_traverse() {
        let root = Path::new("/web");
        for path in [
            "/api",
            "/api/unknown",
            "/%2e%2e/secret",
            "/../secret",
            "/a\\b",
            "//data/state/app.sqlite",
            "///index.html",
            "//books/123",
            "/assets//app.js",
            "/%2fdata/state/app.sqlite",
            "/assets/%2e%2e/secret",
        ] {
            assert!(file_for_path(root, path).is_none(), "{path}");
        }
        assert_eq!(
            file_for_path(root, "/books/123"),
            Some((root.join("index.html"), false))
        );
        assert_eq!(
            file_for_path(root, "/assets/app-123.js"),
            Some((root.join("assets/app-123.js"), true))
        );
        assert_eq!(
            file_for_path(root, "/fonts/noto-serif-sc/latin.woff2"),
            Some((root.join("fonts/noto-serif-sc/latin.woff2"), true))
        );
        assert_eq!(
            file_for_path(root, "/missing.js"),
            Some((root.join("missing.js"), false))
        );
    }

    #[tokio::test]
    async fn cache_control_marks_assets_and_fonts_immutable_and_html_no_cache() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("web");
        std::fs::create_dir_all(root.join("assets")).unwrap();
        std::fs::create_dir_all(root.join("fonts/noto-serif-sc")).unwrap();
        std::fs::create_dir_all(root.join("brand")).unwrap();
        std::fs::write(root.join("index.html"), b"<html></html>").unwrap();
        std::fs::write(root.join("assets/app-123.js"), b"console.log(1)").unwrap();
        std::fs::write(root.join("fonts/noto-serif-sc/latin.woff2"), b"font").unwrap();
        std::fs::write(root.join("brand/icon-192.png"), b"png").unwrap();

        let get = |uri: &str| {
            let root = root.clone();
            let uri = uri.to_string();
            async move {
                let req = Request::builder()
                    .method(Method::GET)
                    .uri(uri)
                    .body(Body::empty())
                    .unwrap();
                serve_from(&root, req).await
            }
        };

        let asset = get("/assets/app-123.js").await;
        assert_eq!(asset.status(), StatusCode::OK);
        assert_eq!(
            asset.headers().get(header::CACHE_CONTROL).unwrap(),
            "public, max-age=31536000, immutable"
        );

        let font = get("/fonts/noto-serif-sc/latin.woff2").await;
        assert_eq!(font.status(), StatusCode::OK);
        assert_eq!(
            font.headers().get(header::CACHE_CONTROL).unwrap(),
            "public, max-age=31536000, immutable"
        );

        let html = get("/books/123").await;
        assert_eq!(html.status(), StatusCode::OK);
        assert_eq!(
            html.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-cache"
        );

        let index = get("/").await;
        assert_eq!(index.status(), StatusCode::OK);
        assert_eq!(
            index.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-cache"
        );

        let brand = get("/brand/icon-192.png").await;
        assert_eq!(brand.status(), StatusCode::OK);
        assert_eq!(
            brand.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-cache"
        );
    }

    #[tokio::test]
    async fn symlinks_cannot_escape_web_root() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("web");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("index.html"), b"public").unwrap();
        std::fs::write(temp.path().join("secret"), b"sentinel").unwrap();
        symlink(temp.path().join("secret"), root.join("leak.js")).unwrap();
        assert_eq!(
            read_contained(&root, &root.join("index.html"))
                .await
                .unwrap(),
            b"public"
        );
        assert!(read_contained(&root, &root.join("leak.js")).await.is_err());
    }
}
