//! Embedded, dependency-free management WebUI assets.
//!
//! Assets are compiled into `caligo.exe` through an explicit allowlist. The
//! browser never reads files from disk, and only same-origin `/assets/*` paths
//! listed here are served without the management bearer credential.

pub(crate) struct Asset {
    pub mime: &'static str,
    pub body: &'static str,
}

const INDEX: &str = include_str!("index.html");
const APP_CSS: &str = include_str!("app.css");
const API_JS: &str = include_str!("js/api.js");
const UI_JS: &str = include_str!("js/ui.js");
const STORE_JS: &str = include_str!("js/store.js");
const APP_JS: &str = include_str!("js/app.js");
const OVERVIEW_JS: &str = include_str!("js/views/overview.js");
const ACCOUNTS_JS: &str = include_str!("js/views/accounts.js");
const MESSAGES_JS: &str = include_str!("js/views/messages.js");
const CAPABILITIES_JS: &str = include_str!("js/views/capabilities.js");
const SETTINGS_JS: &str = include_str!("js/views/settings.js");
const SYSTEM_JS: &str = include_str!("js/views/system.js");

pub(crate) fn index() -> &'static str {
    INDEX
}

pub(crate) fn asset(path: &str) -> Option<Asset> {
    let (mime, body) = match path {
        "/assets/app.css" => ("text/css; charset=utf-8", APP_CSS),
        "/assets/js/api.js" => ("text/javascript; charset=utf-8", API_JS),
        "/assets/js/ui.js" => ("text/javascript; charset=utf-8", UI_JS),
        "/assets/js/store.js" => ("text/javascript; charset=utf-8", STORE_JS),
        "/assets/js/app.js" => ("text/javascript; charset=utf-8", APP_JS),
        "/assets/js/views/overview.js" => ("text/javascript; charset=utf-8", OVERVIEW_JS),
        "/assets/js/views/accounts.js" => ("text/javascript; charset=utf-8", ACCOUNTS_JS),
        "/assets/js/views/messages.js" => ("text/javascript; charset=utf-8", MESSAGES_JS),
        "/assets/js/views/capabilities.js" => ("text/javascript; charset=utf-8", CAPABILITIES_JS),
        "/assets/js/views/settings.js" => ("text/javascript; charset=utf-8", SETTINGS_JS),
        "/assets/js/views/system.js" => ("text/javascript; charset=utf-8", SYSTEM_JS),
        _ => return None,
    };
    Some(Asset { mime, body })
}
