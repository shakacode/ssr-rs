#[macro_use]
extern crate log;

use std::path::PathBuf;
use std::time::Duration;

use actix_web::{web, web::Data, App, HttpRequest, HttpResponse, HttpServer};
use ssr::{JsRenderer, JsWorkerLog, Ssr, SsrConfig};

#[actix_web::main]
pub async fn main() -> std::io::Result<()> {
    env_logger::init();

    let ssr = Ssr::new(SsrConfig {
        num_workers: 4,
        js_worker_log: JsWorkerLog::Verbose,
        global_js_renderer: Some(PathBuf::from(
            "./examples/actix-web-hello-world/src/renderer.js",
        )),
        cache_size: 1000,
        cache_ttl: None,
        stale_ttl: None,
        render_timeout: Duration::from_secs(30),
        memory_limit: None,
    })
    .await
    .unwrap();

    HttpServer::new(move || {
        App::new()
            .app_data(Data::new(ssr.clone()))
            .route("/", web::get().to(hello_world))
    })
    .bind("127.0.0.1:3000")?
    .run()
    .await
}

pub async fn hello_world(ssr: Data<Ssr>, req: HttpRequest) -> HttpResponse {
    let uri_str = req.uri().to_string();
    let uri: http::Uri = match uri_str.parse() {
        Ok(u) => u,
        Err(_) => return HttpResponse::BadRequest().finish(),
    };
    match ssr.render(&uri, &"Hello, world!", JsRenderer::Global).await {
        Ok(html) => HttpResponse::Ok().body(html),
        Err(error) => {
            error!("Error: {}", error);
            HttpResponse::InternalServerError().finish()
        }
    }
}
