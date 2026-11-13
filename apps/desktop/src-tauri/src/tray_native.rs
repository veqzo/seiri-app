//! Native tray icon and menu (Windows and macOS). Thin glue over `tray`: it reads the
//! profile names, the active profile, the token estimate and the session count, shows
//! the menu and routes events. It calls no apply, undo, recover or release function.
use crate::profiles::{run, ProfileState};
use crate::tray::{self, Entry, Event, Inputs, Navigation, Target};
use seiri_core::{activation_apply, session_detect, token_estimate};
use tauri::{
    menu::{CheckMenuItem, IsMenuItem, Menu, MenuItem, PredefinedMenuItem},
    tray::TrayIconBuilder,
    AppHandle, Manager,
};

const TRAY_ID: &str = "main";

struct Snapshot {
    profiles: Vec<String>,
    active: Option<String>,
    startup_tokens: Option<usize>,
    sessions: session_detect::SessionScan,
}

/// Creates the tray with a placeholder menu, then fills it. A tray that cannot be
/// created leaves the app fully usable without it.
pub fn install(app: &AppHandle) {
    let Some(icon) = app.default_window_icon().cloned() else {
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
