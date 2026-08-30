#[macro_use]
extern crate rocket;
#[macro_use]
extern crate log;

use std::path::PathBuf;
use std::time::Duration;

use rocket::{
    http::{uri::Origin, Status},
    response::status,
    Rocket, State,
};
use ssr::{JsRenderer, JsWorkerLog, Ssr, SsrConfig};

#[launch]
async fn rocket() -> Rocket<rocket::Build> {
    env_logger::init();

    let ssr = Ssr::new(SsrConfig {
        num_workers: 4,
        js_worker_log: JsWorkerLog::Verbose,
        global_js_renderer: Some(PathBuf::from(
            "./examples/rocket-hello-world/src/renderer.js",
        )),
        cache_size: 1000,
        cache_ttl: None,
        stale_ttl: None,
        render_timeout: Duration::from_secs(30),
        memory_limit: None,
    })
    .await
    .unwrap();

    rocket::build()
        .mount("/", routes![hello_world])
        .manage(ssr)
}

#[get("/")]
async fn hello_world(
    ssr: &State<Ssr>,
    origin: &Origin<'_>,
) -> Result<String, status::Custom<String>> {
    let uri = match origin.query() {
        Some(query) => format!("{}?{}", origin.path(), query)
            .parse::<http::Uri>()
            .unwrap(),
        None => origin.path().parse::<http::Uri>().unwrap(),
    };
    match ssr.render(&uri, &"Hello, world!", JsRenderer::Global).await {
        Ok(html) => Ok(html),
        Err(error) => {
            error!("Error: {}", error);
            Err(status::Custom(
                Status::InternalServerError,
                "Render error".to_string(),
            ))
        }
    }
}
