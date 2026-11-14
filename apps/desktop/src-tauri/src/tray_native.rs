//! Native tray icon and menu (Windows and macOS). Thin glue over `tray`: it reads the
//! profile names, the active profile, the token estimate and the session count, shows
//! the menu and routes events. It calls no apply, undo, recover or release function.
use crate::profiles::{run, ProfileState};
use crate::tray::{self, Entry, Event, Inputs, Navigation, Target};
use seiri_core::{activation_apply, session_detect, token_estimate};
use tauri::{
    image::Image,
    menu::{CheckMenuItem, IsMenuItem, Menu, MenuItem, PredefinedMenuItem},
    tray::TrayIconBuilder,
    AppHandle, Manager,
};

const TRAY_ID: &str = "main";
/// The same artwork as the app icon. It does not depend on the window icon
/// that the build embeds, so the tray always has an image.
const ICON_PNG: &[u8] = include_bytes!("../icons/icon.png");

struct Snapshot {
    profiles: Vec<String>,
    active: Option<String>,
    startup_tokens: Option<usize>,
    sessions: session_detect::SessionScan,
}

/// Black glyph on a transparent background: the light parts of the app icon
/// become opaque, the dark tile and the corners become transparent. macOS
/// tints a template image for the light and dark menu bar.
fn template_rgba(rgba: &[u8]) -> Vec<u8> {
    rgba.chunks_exact(4)
        .flat_map(|pixel| {
            let [red, green, blue, alpha] = [pixel[0], pixel[1], pixel[2], pixel[3]].map(u32::from);
            let light = (red * 299 + green * 587 + blue * 114) / 1000;
            [0, 0, 0, (light * alpha / 255) as u8]
        })
        .collect()
}

fn tray_icon(app: &AppHandle) -> Option<Image<'static>> {
    let embedded = Image::from_bytes(ICON_PNG).ok();
    if cfg!(target_os = "macos") {
        let image = embedded?;
        return Some(Image::new_owned(
            template_rgba(image.rgba()),
            image.width(),
            image.height(),
        ));
    }
    // Windows: the colored icon stays readable on a light and a dark taskbar.
    app.default_window_icon()
        .map(|icon| icon.clone().to_owned())
        .or(embedded)
}

/// Creates the tray with a placeholder menu, then fills it. A tray that cannot be
/// created leaves the app fully usable without it.
pub fn install(app: &AppHandle) {
    let Some(icon) = tray_icon(app) else {
        return;
    };
    let placeholder = build_menu(
        app,
        &Inputs {
            profiles: &[],
            active: None,
            startup_tokens: None,
            sessions: session_detect::SessionScan::default(),
        },
    );
    let Ok(menu) = placeholder else { return };
    let built = TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon)
        .tooltip("Seiri")
        .menu(&menu)
        .icon_as_template(cfg!(target_os = "macos"))
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| handle(app, event.id().as_ref()))
        .build(app);
    if built.is_ok() {
        refresh(app);
    }
}

/// Rebuilds the menu from the current files. Runs off the main thread; no polling.
pub fn refresh(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Ok(snapshot) = snapshot(&app).await else {
            return;
        };
        let inputs = Inputs {
            profiles: &snapshot.profiles,
            active: snapshot.active.as_deref(),
            startup_tokens: snapshot.startup_tokens,
            sessions: snapshot.sessions,
        };
        if let (Ok(menu), Some(tray)) = (build_menu(&app, &inputs), app.tray_by_id(TRAY_ID)) {
            // A failed update keeps the previous menu; the next refresh retries.
            let _ = tray.set_menu(Some(menu));
        }
    });
}

async fn snapshot(app: &AppHandle) -> Result<Snapshot, String> {
    let home = crate::activation::home(app)?;
    let state = app.state::<ProfileState>();
    run(&state, move |store| {
        let seiri = home.join(".seiri");
        let claude = home.join(".claude");
        let profiles = store
            .list()
            .map_err(|error| error.to_string())?
            .profiles
            .into_iter()
            .map(|profile| profile.name)
            .collect();
        // Read-only: the activation state file only; no plan, token or keyring access.
        let active = activation_apply::active_profile(&seiri, &claude, None)
            .ok()
            .flatten();
        let startup_tokens = active.as_deref().and_then(|name| {
            let document = store.load(name).ok()?;
            token_estimate::estimate(&store.library(), document.summary())
                .ok()
                .map(|estimate| estimate.startup)
        });
        Ok(Snapshot {
            profiles,
            active,
            startup_tokens,
            sessions: session_detect::scan(&claude),
        })
    })
    .await
}

fn build_menu(app: &AppHandle, inputs: &Inputs) -> tauri::Result<Menu<tauri::Wry>> {
    let mut items: Vec<Box<dyn IsMenuItem<tauri::Wry>>> = Vec::new();
    for entry in tray::menu(inputs) {
        match entry {
            Entry::Header(text) | Entry::Footer(text) => {
                items.push(Box::new(MenuItem::new(app, text, false, None::<&str>)?));
            }
            Entry::Profile { id, label, checked } => {
                items.push(Box::new(CheckMenuItem::with_id(
                    app,
                    id,
                    label,
                    true,
                    checked,
                    None::<&str>,
                )?));
            }
            Entry::Action { id, label } => {
                items.push(Box::new(MenuItem::with_id(
                    app,
                    id,
                    label,
                    true,
                    None::<&str>,
                )?));
            }
            Entry::Separator => items.push(Box::new(PredefinedMenuItem::separator(app)?)),
        }
    }
    let refs: Vec<&dyn IsMenuItem<tauri::Wry>> = items.iter().map(|item| item.as_ref()).collect();
    Menu::with_items(app, &refs)
}

fn handle(app: &AppHandle, id: &str) {
    match tray::parse_event(id) {
        None => {}
        Some(Event::Quit) => app.exit(0),
        Some(Event::Open) => show_main(app),
        Some(Event::Doctor) => navigate(app, Target::Doctor),
        Some(Event::Profile(name)) => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                // The id is untrusted: the store confirms the profile before it is used.
                let state = app.state::<ProfileState>();
                let found = run(&state, move |store| {
                    store
                        .load(&name)
                        .map(|document| document.summary().name.clone())
                        .map_err(|error| error.to_string())
                })
                .await;
                match found {
                    Ok(name) => navigate(&app, Target::Profile { name }),
                    Err(_) => refresh(&app),
                }
            });
        }
    }
}

fn navigate(app: &AppHandle, target: Target) {
    app.state::<Navigation>().set(target);
    show_main(app);
}

fn show_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        // Best effort: a window that cannot be focused stays where it is.
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedded_icon_decodes() {
        let image = Image::from_bytes(ICON_PNG).expect("icons/icon.png decodes");
        assert_eq!((image.width(), image.height()), (512, 512));
        assert_eq!(image.rgba().len(), 512 * 512 * 4);
    }

    #[test]
    fn the_template_keeps_the_light_glyph_and_drops_the_dark_tile() {
        let glyph = [255, 255, 255, 255];
        let tile = [23, 24, 27, 255];
        let corner = [0, 0, 0, 0];
        let out = template_rgba(&[glyph, tile, corner].concat());
        assert_eq!(out[..3], [0, 0, 0]);
        assert_eq!(out[3], 255);
        assert!(out[7] < 30);
        assert_eq!(out[11], 0);
    }

    #[test]
    fn the_template_of_the_app_icon_has_visible_and_transparent_pixels() {
        let image = Image::from_bytes(ICON_PNG).unwrap();
        let out = template_rgba(image.rgba());
        let opaque = out.chunks_exact(4).filter(|p| p[3] > 200).count();
        let clear = out.chunks_exact(4).filter(|p| p[3] < 30).count();
        assert!(opaque > 5_000, "glyph pixels: {opaque}");
        assert!(clear > opaque, "background pixels: {clear}");
    }
}
