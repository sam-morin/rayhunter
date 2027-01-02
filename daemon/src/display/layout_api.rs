//! The web API to choose and make the screen's pages

use std::sync::Arc;
use std::time::Instant;

use axum::Json;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use serde::{Deserialize, Serialize};

use crate::display::layout::{OwnPage, ScreenLayout, Slot};
use crate::display::pages::{Area, Page, ScreenData, render, render_own};
use crate::display::settings::ScreenSettings;
use crate::server::ServerState;

#[cfg_attr(feature = "apidocs", utoipa::path(
    get,
    path = "/api/screen-layout",
    tag = "Configuration",
    responses((status = StatusCode::OK, description = "Success", body = ScreenLayout)),
    summary = "Get the screen's pages",
    description = "Show the order of the pages on the device's screen, which ones are hidden, and the user's own pages."
))]
pub async fn get_layout(State(state): State<Arc<ServerState>>) -> Json<ScreenLayout> {
    Json((*state.screen_settings.layout.get()).clone())
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/screen-layout",
    tag = "Configuration",
    request_body = ScreenLayout,
    responses(
        (status = StatusCode::OK, description = "Success", body = ScreenLayout),
        (status = StatusCode::INTERNAL_SERVER_ERROR, description = "Failed to save it")
    ),
    summary = "Set the screen's pages",
    description = "Change which pages the device's screen shows. It applies within a second. Returns what's really used, as the settings page always shows, and missing pages are added. An empty object brings back the default."
))]
pub async fn set_layout(
    State(state): State<Arc<ServerState>>,
    Json(layout): Json<ScreenLayout>,
) -> Result<Json<ScreenLayout>, (StatusCode, String)> {
    match state.screen_settings.layout.set(layout).await {
        Ok(layout) => Ok(Json((*layout).clone())),
        Err(e) => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("couldn't save the pages: {e}"),
        )),
    }
}

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct ShowPage {
    page: Page,
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/screen-layout/show",
    tag = "Configuration",
    request_body = ShowPage,
    responses((status = StatusCode::OK, description = "Success")),
    summary = "Show a page now",
    description = "Turn the device's screen on and show this page for a minute, even if it's hidden. Does nothing in stealth mode."
))]
pub async fn show_page(State(state): State<Arc<ServerState>>, Json(wanted): Json<ShowPage>) {
    state.screen_settings.layout.show(wanted.page);
}

#[derive(Deserialize)]
#[cfg_attr(feature = "apidocs", derive(utoipa::ToSchema))]
pub struct Preview {
    /// One of the pages that are always there, or a saved one
    page: Option<Page>,
    /// One that isn't saved yet
    own: Option<OwnPage>,
    /// The order of the pages, for the dots at the bottom
    pages: Option<Vec<Slot>>,
    /// Instead of the saved ones, such as for other colors
    settings: Option<ScreenSettings>,
    /// Counts up to move things
    #[serde(default)]
    frame: u32,
}

/// The pixels as red, green and blue, and after them JSON with the area of each
/// block.
fn draw(preview: Preview, mut data: ScreenData) -> Vec<u8> {
    if let Some(settings) = preview.settings {
        data.settings = settings;
    }
    if let Some(pages) = preview.pages {
        // not cleaned, as some of the user's pages may not be saved yet
        let own = data.layout.own.clone();
        data.layout = Arc::new(ScreenLayout { pages, own });
    }
    let (canvas, areas): (_, Vec<Area>) = match preview.own {
        Some(own) => {
            let mut layout = ScreenLayout::clone(&data.layout);
            layout.own.retain(|page| page.id != own.id);
            layout.own.insert(0, own);
            let own = layout.own[0].id;
            let pages = layout.pages.clone();
            let mut layout = layout.clean();
            if pages.iter().any(|slot| slot.page == Page::Own(own)) {
                layout.pages = pages;
            }
            data.layout = Arc::new(layout);
            render_own(&data.layout.own[0], &data, preview.frame)
        }
        None => {
            let page = preview.page.unwrap_or(Page::Home);
            match page {
                Page::Own(id) if data.layout.own_page(id).is_some() => {
                    render_own(data.layout.own_page(id).unwrap(), &data, preview.frame)
                }
                _ => (render(page, &data, preview.frame), vec![]),
            }
        }
    };
    let pixels = canvas.pixels.iter().flat_map(|p| [p.0, p.1, p.2]);
    let mut body: Vec<u8> = pixels.collect();
    body.extend(serde_json::to_vec(&areas).unwrap_or_default());
    body
}

#[cfg_attr(feature = "apidocs", utoipa::path(
    post,
    path = "/api/screen-layout/preview",
    tag = "Configuration",
    request_body = Preview,
    responses(
        (status = StatusCode::OK, description = "Success", content_type = "application/octet-stream"),
        (status = StatusCode::SERVICE_UNAVAILABLE, description = "The device shows no pages")
    ),
    summary = "Draw a page",
    description = "Draw a page with the latest data, without showing it on the device. Returns 128 rows of 128 pixels with a byte each for red, green and blue. After them comes a JSON list with left, top, width and height of each block, for the user's own pages."
))]
pub async fn preview_page(
    State(state): State<Arc<ServerState>>,
    Json(preview): Json<Preview>,
) -> Result<impl IntoResponse, (StatusCode, String)> {
    let latest = state.screen_settings.layout.latest();
    let (Some(live), Some((display, around))) = (&state.live_data, latest) else {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "this needs the UI level \"Pages\"".to_string(),
        ));
    };
    let data = live.lock().snapshot(display, around, Instant::now());
    let body = draw(preview, data);
    Ok(([(header::CONTENT_TYPE, "application/octet-stream")], body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::pages::tests::sample;

    fn preview(json: &str) -> Vec<u8> {
        draw(serde_json::from_str(json).unwrap(), sample())
    }

    #[test]
    fn test_preview() {
        const PIXELS: usize = 128 * 128 * 3;
        assert_eq!(&preview(r#"{"page":"tower"}"#)[PIXELS..], b"[]");
        // one that's gone
        assert_eq!(&preview(r#"{"page":{"own":7}}"#)[PIXELS..], b"[]");
        let own = r##"{"own":{"id":7,"name":"a","background":"#102030","has_header":false,
            "accent":"#000000","has_dots":false,"blocks":[{"kind":"orca","x":5,"y":90}]}}"##;
        let body = preview(own);
        assert_eq!(body[..3], [0x10, 0x20, 0x30]);
        assert_eq!(&body[PIXELS..], b"[[5,90,60,32]]");
    }

    /// Lets the web page be tried without a device, with made-up data:
    /// `PORT=8793 cargo test -p rayhunter-daemon --lib serve_previews -- --ignored`
    #[tokio::test]
    #[ignore]
    async fn serve_previews() {
        use crate::display::layout::LayoutStore;
        use axum::Router;
        use axum::routing::{get, post};

        let folder = tempfile::tempdir().unwrap();
        let store = LayoutStore::load(folder.path().join("layout.json"));
        let (reads, writes) = (store.clone(), store.clone());
        let draws = async move |Json(preview): Json<Preview>| {
            let mut data = sample();
            data.layout = store.get();
            draw(preview, data)
        };
        let read = async move || Json((*reads.get()).clone());
        let write = async move |Json(layout): Json<ScreenLayout>| {
            Json((*writes.set(layout).await.unwrap()).clone())
        };
        let app = Router::new()
            .route("/api/screen-layout", get(read).post(write))
            .route("/api/screen-layout/preview", post(draws))
            .route("/api/screen-layout/show", post(async || {}));
        let port = std::env::var("PORT").unwrap();
        let listener = tokio::net::TcpListener::bind(format!("127.0.0.1:{port}"));
        axum::serve(listener.await.unwrap(), app).await.unwrap();
    }
}
