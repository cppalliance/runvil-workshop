//! The native menu and the SPA's File > Exit row share the `quit` command.
//! The app's `RunEvent::Exit` handler shuts down the in-process server.

use tauri::menu::{MenuBuilder, MenuEvent, MenuItemBuilder, SubmenuBuilder};
use tauri::{App, AppHandle, Wry};

/// The quit item's menu id, matched by the event handler.
const QUIT_MENU_ID: &str = "quit-runvil";

/// The quit item's accelerator. macOS keeps `CmdOrCtrl+Q`, the platform's
/// quit gesture. Windows and Linux have none: Ctrl+Q opens View in the SPA
/// (the Open View... row), so quitting there goes through the SPA's File >
/// Exit row and the `quit` command.
fn quit_accelerator(macos: bool) -> Option<&'static str> {
    macos.then_some("CmdOrCtrl+Q")
}

/// Builds and installs the app menu.
///
/// # Errors
/// Returns an error when the menu cannot be built or installed.
pub(crate) fn install_menu(app: &App) -> tauri::Result<()> {
    let mut quit = MenuItemBuilder::with_id(QUIT_MENU_ID, "Quit Runvil");
    if let Some(accelerator) = quit_accelerator(cfg!(target_os = "macos")) {
        quit = quit.accelerator(accelerator);
    }
    let quit = quit.build(app)?;
    // Setting a menu replaces the stock one wholesale, so macOS
    // re-declares the default layout (app, File, Edit, View, Window) with
    // the stock Quit swapped for our quit item. Windows and
    // Linux get the single File submenu; the Windows window is
    // undecorated, so the menu bar is hidden there, and with no
    // accelerator (Ctrl+Q opens View there) the SPA's File > Exit row is
    // the gesture.
    #[cfg(target_os = "macos")]
    let menu = {
        let app_menu = SubmenuBuilder::new(app, "Runvil")
            .about(None)
            .separator()
            .services()
            .separator()
            .hide()
            .hide_others()
            .show_all()
            .separator()
            .item(&quit)
            .build()?;
        let file = SubmenuBuilder::new(app, "File").close_window().build()?;
        let edit = SubmenuBuilder::new(app, "Edit")
            .undo()
            .redo()
            .separator()
            .cut()
            .copy()
            .paste()
            .select_all()
            .build()?;
        let view = SubmenuBuilder::new(app, "View").fullscreen().build()?;
        let window = SubmenuBuilder::new(app, "Window")
            .minimize()
            .maximize()
            .separator()
            .close_window()
            .build()?;
        MenuBuilder::new(app)
            .items(&[&app_menu, &file, &edit, &view, &window])
            .build()?
    };
    #[cfg(not(target_os = "macos"))]
    let menu = {
        let file = SubmenuBuilder::new(app, "File").item(&quit).build()?;
        MenuBuilder::new(app).item(&file).build()?
    };
    let _previous = app.set_menu(menu)?;
    Ok(())
}

pub(crate) fn handle_menu_event(app: &AppHandle<Wry>, event: MenuEvent) {
    let MenuEvent { id } = event;
    if id == QUIT_MENU_ID {
        quit(app.clone());
    }
}

#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "a Tauri command handler receives the app handle by value"
)]
pub(crate) fn quit(app: AppHandle<Wry>) {
    app.exit(0);
}

#[cfg(test)]
#[path = "quit-tests.rs"]
mod tests;
