use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};

// Resolve web/ against the crate root so `cargo run` works from any directory.
const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/web");

fn main() -> std::io::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:8080")?;
    println!("serving web/ at http://127.0.0.1:8080");
    for stream in listener.incoming().flatten() {
        // Skip failed connections rather than taking the dev server down.
        let _ = handle(stream);
    }
    Ok(())
}

fn handle(mut stream: TcpStream) -> std::io::Result<()> {
    let mut buf = [0u8; 4096];
    let read = stream.read(&mut buf)?;
    let request = String::from_utf8_lossy(&buf[..read]);
    let Some(target) = request
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
    else {
        return respond(&mut stream, "400 Bad Request", "text/plain", b"bad request");
    };
    let Some(path) = resolve(target) else {
        return respond(&mut stream, "404 Not Found", "text/plain", b"not found");
    };
    let Ok(body) = std::fs::read(&path) else {
        return respond(&mut stream, "404 Not Found", "text/plain", b"not found");
    };
    respond(&mut stream, "200 OK", mime(&path), &body)
}

// shortcut: no percent-decoding of the request path; our own asset names are plain ASCII.
fn resolve(target: &str) -> Option<PathBuf> {
    let rel = target.split(['?', '#']).next()?.trim_start_matches('/');
    let rel = if rel.is_empty() { "index.html" } else { rel };
    let root = Path::new(ROOT).canonicalize().ok()?;
    let canonical = root.join(rel).canonicalize().ok()?;
    canonical.starts_with(&root).then_some(canonical)
}

fn mime(path: &Path) -> &'static str {
    match path.extension().and_then(|ext| ext.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript",
        Some("wasm") => "application/wasm",
        Some("css") => "text/css",
        Some("json") => "application/json",
        Some("png") => "image/png",
        Some("woff2") => "font/woff2",
        _ => "application/octet-stream",
    }
}

fn respond(stream: &mut TcpStream, status: &str, mime: &str, body: &[u8]) -> std::io::Result<()> {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(body)
}
