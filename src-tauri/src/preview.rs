use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    net::{TcpListener, TcpStream},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
};

pub struct PreviewServer {
    port: u16,
    roots: Arc<Mutex<HashMap<String, PathBuf>>>,
}

impl PreviewServer {
    pub fn start() -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let roots = Arc::new(Mutex::new(HashMap::<String, PathBuf>::new()));
        let registry = roots.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let registry = registry.clone();
                std::thread::spawn(move || {
                    let _ = serve(stream, &registry);
                });
            }
        });
        Ok(Self { port, roots })
    }

    pub fn register(&self, output: &Path) -> Result<String, String> {
        let root = output.canonicalize().map_err(|e| e.to_string())?;
        let token = uuid::Uuid::new_v4().to_string();
        let name = if root.is_dir() {
            String::new()
        } else {
            "/asset".into()
        };
        self.roots.lock().unwrap().insert(token.clone(), root);
        Ok(format!("http://127.0.0.1:{}/{token}{name}", self.port))
    }
}

fn serve(mut stream: TcpStream, roots: &Mutex<HashMap<String, PathBuf>>) -> std::io::Result<()> {
    stream.set_read_timeout(Some(std::time::Duration::from_secs(5)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request = String::new();
    reader.read_line(&mut request)?;
    let mut parts = request.split_whitespace();
    let method = parts.next().unwrap_or("");
    let url = parts.next().unwrap_or("").split('?').next().unwrap_or("");
    let mut range = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("range") {
                range = Some(value.trim().to_string());
            }
        }
    }
    if method == "OPTIONS" {
        return write!(stream,"HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, HEAD, OPTIONS\r\nAccess-Control-Allow-Headers: Range\r\nConnection: close\r\n\r\n");
    }
    if method != "GET" && method != "HEAD" {
        return response(&mut stream, "405 Method Not Allowed", "text/plain", b"");
    }
    let (token, relative) = url
        .trim_start_matches('/')
        .split_once('/')
        .unwrap_or((url.trim_start_matches('/'), ""));
    let Some(root) = roots.lock().unwrap().get(token).cloned() else {
        return response(&mut stream, "404 Not Found", "text/plain", b"");
    };
    let relative = match decode_path(relative) {
        Some(value) => value,
        None => return response(&mut stream, "400 Bad Request", "text/plain", b""),
    };
    let relative = Path::new(&relative);
    if relative
        .components()
        .any(|part| !matches!(part, Component::Normal(_)))
    {
        return response(&mut stream, "403 Forbidden", "text/plain", b"");
    }
    if root.extension().and_then(|v| v.to_str()) == Some("mbtiles")
        && relative != Path::new("asset")
    {
        return serve_mbtiles(&mut stream, &root, relative);
    }
    let target = if root.is_file() {
        if relative != Path::new("asset") {
            return response(&mut stream, "404 Not Found", "text/plain", b"");
        }
        root.clone()
    } else {
        root.join(relative)
    };
    let Ok(target) = target.canonicalize() else {
        return response(&mut stream, "404 Not Found", "text/plain", b"");
    };
    if !target.starts_with(&root) || !target.is_file() {
        return response(&mut stream, "404 Not Found", "text/plain", b"");
    }
    if method == "GET" && range.is_none() && relative == Path::new("tileset.json") {
        if let Ok(bytes) = std::fs::read(&target) {
            if let Some(corrected) = correct_single_tile_error(&bytes) {
                return response(&mut stream, "200 OK", "application/json", &corrected);
            }
        }
    }
    let mut file = File::open(&target)?;
    let length = file.metadata()?.len();
    let mime = match target.extension().and_then(|v| v.to_str()) {
        Some("json") => "application/json",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("pbf" | "mvt") => "application/vnd.mapbox-vector-tile",
        Some("glb") => "model/gltf-binary",
        _ => "application/octet-stream",
    };
    let mut start = 0;
    let mut end = length.saturating_sub(1);
    let mut partial = false;
    if let Some(range) = range {
        if let Some((from, to)) = range
            .strip_prefix("bytes=")
            .and_then(|value| value.split_once('-'))
        {
            if let Ok(value) = from.parse::<u64>() {
                start = value;
                end = to.parse::<u64>().unwrap_or(end).min(end);
                partial = true;
            }
        }
        if !partial || start > end || start >= length {
            return response(&mut stream, "416 Range Not Satisfiable", "text/plain", b"");
        }
    }
    let count = if length == 0 { 0 } else { end - start + 1 };
    let status = if partial {
        "206 Partial Content"
    } else {
        "200 OK"
    };
    write!(stream, "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {count}\r\nAccept-Ranges: bytes\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Expose-Headers: Content-Range, Content-Length, Accept-Ranges\r\nConnection: close\r\n")?;
    if partial {
        write!(stream, "Content-Range: bytes {start}-{end}/{length}\r\n")?;
    }
    if matches!(
        target.extension().and_then(|v| v.to_str()),
        Some("pbf" | "mvt")
    ) {
        let mut magic = [0; 2];
        if file.read_exact(&mut magic).is_ok() && magic == [0x1f, 0x8b] {
            write!(stream, "Content-Encoding: gzip\r\n")?;
        }
    }
    write!(stream, "\r\n")?;
    if method == "GET" {
        file.seek(SeekFrom::Start(start))?;
        std::io::copy(&mut file.take(count), &mut stream)?;
    }
    Ok(())
}

// Older single-model outputs set both errors to zero. Correct the manifest
// served for preview while leaving the user's tileset on disk untouched.
fn correct_single_tile_error(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut doc: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    if doc.get("geometricError")?.as_f64()? != 0.0 {
        return None;
    }
    let root = doc.get("root")?;
    if !root.get("content")?.is_object()
        || root
            .get("children")
            .and_then(|v| v.as_array())
            .is_some_and(|v| !v.is_empty())
    {
        return None;
    }
    let b = root.get("boundingVolume")?.get("box")?.as_array()?;
    if b.len() != 12 {
        return None;
    }
    let mut sum = 0.0;
    for value in &b[3..12] {
        let value = value.as_f64()?;
        sum += value * value;
    }
    let error = (sum.sqrt() * 16.0).max(1.0);
    if !error.is_finite() {
        return None;
    }
    doc["geometricError"] = serde_json::json!(error);
    serde_json::to_vec(&doc).ok()
}

fn decode_path(input: &str) -> Option<String> {
    let mut decoded = Vec::new();
    let bytes = input.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let pair = input.get(index + 1..index + 3)?;
            decoded.push(u8::from_str_radix(pair, 16).ok()?);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

fn serve_mbtiles(stream: &mut TcpStream, path: &Path, relative: &Path) -> std::io::Result<()> {
    if relative == Path::new("metadata.json") {
        let output = crate::runtime::tool("sqlite3")
            .arg("-readonly")
            .arg(path)
            .arg("SELECT json_group_object(name,value) FROM metadata;")
            .output()?;
        return response(
            stream,
            "200 OK",
            "application/json",
            if output.stdout.is_empty() {
                b"{}"
            } else {
                &output.stdout
            },
        );
    }
    let parts: Vec<_> = relative.iter().map(|p| p.to_string_lossy()).collect();
    let [z, x, y] = parts.as_slice() else {
        return response(stream, "404 Not Found", "text/plain", b"");
    };
    let extension = y.split_once('.').map(|v| v.1).unwrap_or("");
    let Some((z, x, y)) = z
        .parse::<u32>()
        .ok()
        .zip(x.parse::<u32>().ok())
        .zip(y.split('.').next().and_then(|v| v.parse::<u32>().ok()))
        .map(|((z, x), y)| (z, x, y))
    else {
        return response(stream, "404 Not Found", "text/plain", b"");
    };
    if z > 22 || x >= (1 << z) || y >= (1 << z) {
        return response(stream, "404 Not Found", "text/plain", b"");
    }
    let row = (1u32 << z) - 1 - y;
    let sql = format!("SELECT hex(tile_data) FROM tiles WHERE zoom_level={z} AND tile_column={x} AND tile_row={row};");
    let output = crate::runtime::tool("sqlite3")
        .arg("-readonly")
        .arg(path)
        .arg(sql)
        .output()?;
    let hex = String::from_utf8_lossy(&output.stdout);
    let hex = hex.trim();
    if !output.status.success() || hex.is_empty() {
        return response(stream, "404 Not Found", "text/plain", b"");
    }
    let bytes: Vec<u8> = (0..hex.len())
        .step_by(2)
        .filter_map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
        .collect();
    if extension == "pbf" && bytes.starts_with(&[0x1f, 0x8b]) {
        write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/vnd.mapbox-vector-tile\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n",bytes.len())?;
        return stream.write_all(&bytes);
    }
    response(
        stream,
        "200 OK",
        if extension == "pbf" {
            "application/vnd.mapbox-vector-tile"
        } else {
            "image/png"
        },
        &bytes,
    )
}

fn response(stream: &mut TcpStream, status: &str, mime: &str, body: &[u8]) -> std::io::Result<()> {
    write!(stream, "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n", body.len())?;
    stream.write_all(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixes_only_legacy_single_tile_manifest() {
        let legacy = br#"{"asset":{"version":"1.1"},"geometricError":0,"root":{"boundingVolume":{"box":[0,0,0,1,0,0,0,1,0,0,0,1]},"geometricError":0,"content":{"uri":"model.glb"}}}"#;
        let corrected: serde_json::Value =
            serde_json::from_slice(&correct_single_tile_error(legacy).unwrap()).unwrap();
        assert!(corrected["geometricError"].as_f64().unwrap() > 0.0);
        assert_eq!(corrected["root"]["geometricError"], 0);
        let tree = br#"{"geometricError":0,"root":{"content":{"uri":"a.glb"},"children":[{}]}}"#;
        assert!(correct_single_tile_error(tree).is_none());
    }

    fn request(url: &str, suffix: &str, headers: &str) -> String {
        let addr = url.strip_prefix("http://").unwrap();
        let (host, path) = addr.split_once('/').unwrap();
        let mut stream = TcpStream::connect(host).unwrap();
        write!(
            stream,
            "GET /{path}{suffix} HTTP/1.1\r\nHost: {host}\r\n{headers}\r\n"
        )
        .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    }

    #[test]
    fn serves_ranges_and_blocks_path_escape() {
        let root = std::env::temp_dir().join(format!("gear-preview-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("a b.txt"), b"0123456789").unwrap();
        let legacy = br#"{"geometricError":0,"root":{"boundingVolume":{"box":[0,0,0,1,0,0,0,1,0,0,0,1]},"geometricError":0,"content":{"uri":"model.glb"}}}"#;
        std::fs::write(root.join("tileset.json"), legacy).unwrap();
        let server = PreviewServer::start().unwrap();
        let url = server.register(&root).unwrap();
        let result = request(&url, "/a%20b.txt", "Range: bytes=2-5\r\n");
        assert!(result.starts_with("HTTP/1.1 206"));
        assert!(result.ends_with("2345"));
        let result = request(&url, "/%2e%2e/secret.txt", "");
        assert!(result.starts_with("HTTP/1.1 403"));
        let result = request(&url, "/tileset.json", "");
        let (_, body) = result.split_once("\r\n\r\n").unwrap();
        let doc: serde_json::Value = serde_json::from_str(body).unwrap();
        assert!(doc["geometricError"].as_f64().unwrap() > 0.0);
        assert_eq!(std::fs::read(root.join("tileset.json")).unwrap(), legacy);
        std::fs::remove_file(root.join("a b.txt")).unwrap();
        std::fs::remove_file(root.join("tileset.json")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
