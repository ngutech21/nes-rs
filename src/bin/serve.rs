use axum::Router;
use tower_http::services::ServeDir;

// Resolve web/ against the crate root so `cargo run` works from any directory.
const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/web");

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let app =
        Router::new().fallback_service(ServeDir::new(ROOT).append_index_html_on_directories(true));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:8080").await?;
    println!("serving web/ at http://127.0.0.1:8080");
    axum::serve(listener, app).await
}
