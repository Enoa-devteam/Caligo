//! Embedded, dependency-free Linux login-console WebUI assets.
//!
//! Only the three whitelisted same-origin `/assets/*` files are served without
//! the bearer credential. No external resources, browser storage or HTML
//! string construction are used.

pub struct Asset {
    pub mime: &'static str,
    pub body: &'static str,
}

const INDEX: &str = include_str!("assets/index.html");
const APP_CSS: &str = include_str!("assets/app.css");
const APP_JS: &str = include_str!("assets/app.js");

pub fn index() -> &'static str {
    INDEX
}

pub fn asset(path: &str) -> Option<Asset> {
    let (mime, body) = match path {
        "/assets/app.css" => ("text/css; charset=utf-8", APP_CSS),
        "/assets/app.js" => ("text/javascript; charset=utf-8", APP_JS),
        _ => return None,
    };
    Some(Asset { mime, body })
}
