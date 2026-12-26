//! Light or dark: the user's choice, and what the desktop is set to.

use crate::theme;
use eframe::egui::{Context, Theme, ThemePreference, Ui};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;
use std::{fs, thread};
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedValue, Value};

const NAMESPACE: &str = "org.freedesktop.appearance";
const KEY: &str = "color-scheme";
/// How long the window waits to find out, so as not to open in the wrong one.
const WAIT: Duration = Duration::from_millis(300);

const CHOICES: [(ThemePreference, &str); 3] = [
    (ThemePreference::System, "System"),
    (ThemePreference::Light, "Light"),
    (ThemePreference::Dark, "Dark"),
];

/// Settings of the window itself. The rules are kept apart from these, as they
/// are what people share.
#[derive(Default, Deserialize, Serialize)]
struct Settings {
    #[serde(default)]
    theme: String,
}

fn settings_file(rules_path: &Path) -> PathBuf {
    rules_path.with_file_name("window.toml")
}

fn load(rules_path: &Path) -> ThemePreference {
    let text = fs::read_to_string(settings_file(rules_path)).unwrap_or_default();
    let settings: Settings = toml::from_str(&text).unwrap_or_default();
    let same = |c: &&(ThemePreference, &str)| c.1.eq_ignore_ascii_case(&settings.theme);
    let choice = CHOICES.iter().find(same);
    choice.map_or(ThemePreference::System, |c| c.0)
}

fn save(rules_path: &Path, name: &str) -> Result<(), String> {
    let file = settings_file(rules_path);
    let theme = name.to_lowercase();
    let text = toml::to_string(&Settings { theme }).map_err(|e| e.to_string())?;
    let write = || {
        fs::create_dir_all(file.parent().unwrap_or(Path::new(".")))?;
        fs::write(&file, text)
    };
    write().map_err(|e| format!("cannot save the theme in {}: {e}", file.display()))
}

/// Applies the saved choice, and follows the desktop from here on.
pub fn start(ctx: &Context, rules_path: &Path) {
    ctx.set_theme(load(rules_path));
    let (first, known) = channel();
    let ctx = ctx.clone();
    thread::spawn(move || {
        // Without a desktop portal, the window stays dark.
        let _ = follow_desktop(&ctx, &first);
    });
    let _ = known.recv_timeout(WAIT);
}

/// Lets the user choose. Returns an error if the choice could not be saved.
pub fn menu(ui: &mut Ui, rules_path: &Path) -> Option<String> {
    let mut error = None;
    theme::dropdown(ui, None, "Theme", |ui| {
        theme::roomy_menu(ui);
        let current = ui.ctx().options(|o| o.theme_preference);
        for (choice, name) in CHOICES {
            let entry = ui.selectable_label(current == choice, name);
            let entry = match choice {
                ThemePreference::System => entry.on_hover_text("Same as your desktop"),
                _ => entry,
            };
            if entry.clicked() {
                ui.ctx().set_theme(choice);
                error = save(rules_path, name).err();
                ui.close();
            }
        }
    });
    error
}

/// Desktops share this setting through their portal. Only returns if that
/// fails or ends.
fn follow_desktop(ctx: &Context, first: &Sender<()>) -> zbus::Result<()> {
    let connection = Connection::session()?;
    let portal = Proxy::new(
        &connection,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings",
    )?;
    // Listen before asking, so that no change is missed in between.
    let changes = portal.receive_signal_with_args("SettingChanged", &[(0, NAMESPACE), (1, KEY)])?;
    // Older portals only have Read.
    let ask = |method| portal.call::<_, _, OwnedValue>(method, &(NAMESPACE, KEY));
    if let Ok(value) = ask("ReadOne").or_else(|_| ask("Read")) {
        set_desktop_theme(ctx, &value);
    }
    let _ = first.send(());
    for change in changes {
        let body = change.body();
        if let Ok((_, _, value)) = body.deserialize::<(&str, &str, Value)>() {
            set_desktop_theme(ctx, &value);
        }
    }
    Ok(())
}

fn set_desktop_theme(ctx: &Context, value: &Value) {
    if let Some(theme) = desktop_theme(value) {
        // The window library never learns the desktop's theme on Linux, and
        // then uses this one for the System choice.
        ctx.options_mut(|o| o.fallback_theme = theme);
        ctx.request_repaint();
    }
}

fn desktop_theme(value: &Value) -> Option<Theme> {
    match value {
        // Read wraps the value once more than ReadOne.
        Value::Value(inner) => desktop_theme(inner),
        Value::U32(1) => Some(Theme::Dark),
        // 0 is "no preference", which GNOME uses for its light style.
        Value::U32(_) => Some(Theme::Light),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn understands_the_portal() {
        assert_eq!(desktop_theme(&Value::U32(1)), Some(Theme::Dark));
        assert_eq!(desktop_theme(&Value::U32(2)), Some(Theme::Light));
        assert_eq!(desktop_theme(&Value::U32(0)), Some(Theme::Light));
        let nested = Value::Value(Box::new(Value::U32(1)));
        assert_eq!(desktop_theme(&nested), Some(Theme::Dark));
        assert_eq!(desktop_theme(&Value::from("dark")), None);
    }

    #[test]
    fn remembers_the_choice() {
        let folder = std::env::temp_dir().join(format!("lasso-theme-{}", std::process::id()));
        let rules = folder.join("rules.toml");
        assert_eq!(load(&rules), ThemePreference::System);
        for (choice, name) in CHOICES {
            save(&rules, name).unwrap();
            assert_eq!(load(&rules), choice);
        }
        fs::write(settings_file(&rules), "theme = 5").unwrap();
        assert_eq!(load(&rules), ThemePreference::System);
        fs::remove_file(settings_file(&rules)).unwrap();
        fs::remove_dir(folder).unwrap();
    }
}
