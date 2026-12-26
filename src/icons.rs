//! App icons, from the desktop's icon theme and Steam's library.
//!
//! They are found and drawn on a thread of their own, so that the window never
//! waits for the disk.

use crate::rules::same_app;
use eframe::egui::{
    self, Color32, ColorImage, Context, Rect, Sense, Stroke, StrokeKind, TextureHandle,
    TextureOptions, Ui, pos2, vec2,
};
use resvg::{tiny_skia, usvg};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::{env, fs, thread};

/// Width and height in points.
pub const SIZE: f32 = 18.0;
/// Larger files are not icons.
const MAX_FILE: u64 = 4 << 20;
const OWN_ICON: &[u8] = include_bytes!("../contrib/linux-lasso.svg");

/// Helpers that come with an app but are not in the menu themselves.
const HELPERS: &[(&str, &str)] = &[("steamwebhelper", "steam"), ("fossilize_replay", "steam")];
/// Programs that run others, so an entry that starts one says nothing about it.
const RUNNERS: &[&str] = &[
    "bash", "env", "flatpak", "java", "perl", "pkexec", "python", "python3", "sh", "sudo", "wine",
    "xdg-open",
];

/// An icon by the app's name, and by whether a running process was given, as
/// that can lead to icons that the name alone cannot.
type Key = (String, bool);

struct Request {
    key: Key,
    names: Vec<String>,
    pid: Option<i32>,
    pixels: u32,
}

struct Answer {
    key: Key,
    pixels: u32,
    image: Option<ColorImage>,
}

#[derive(Default)]
pub struct Icons {
    /// None while an icon is being looked for, and if there is none.
    known: HashMap<Key, Option<TextureHandle>>,
    /// Size the icons are drawn at, which changes with the screen's scaling.
    pixels: u32,
    worker: Option<(Sender<Request>, Receiver<Answer>)>,
}

impl Icons {
    /// Takes in the icons that are ready. To be called once per frame.
    pub fn update(&mut self, ctx: &Context) {
        let pixels = (SIZE * ctx.pixels_per_point()).round() as u32;
        if pixels != self.pixels {
            self.pixels = pixels;
            self.known.clear();
        }
        let (_, answers) = self.worker.get_or_insert_with(|| start_worker(ctx.clone()));
        for answer in answers.try_iter().filter(|a| a.pixels == pixels) {
            let texture = answer
                .image
                .map(|image| ctx.load_texture(&answer.key.0, image, TextureOptions::LINEAR));
            self.known.insert(answer.key, texture);
        }
    }

    /// Shows the app's icon, or a plain shape until or unless there is one.
    /// `names` are all the names of the process, if it is running.
    pub fn show(&mut self, ui: &mut Ui, app: &str, names: &[String], pid: Option<i32>) {
        let (area, _) = ui.allocate_exact_size(vec2(SIZE, SIZE), Sense::hover());
        let key = (app.to_lowercase(), pid.is_some());
        if !self.known.contains_key(&key) {
            self.known.insert(key.clone(), None);
            let mut all = vec![app.to_string()];
            all.extend(names.iter().cloned());
            if let Some((requests, _)) = &self.worker {
                // Fails only if the thread is gone, which leaves plain shapes.
                let _ = requests.send(Request {
                    key: key.clone(),
                    names: all,
                    pid,
                    pixels: self.pixels,
                });
            }
        }
        // A saved rule can use what was found while its app was running.
        let running = (key.0.clone(), true);
        let known = [&key, &running].map(|k| self.known.get(k));
        match known.into_iter().flatten().flatten().next() {
            Some(texture) => {
                let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                ui.painter()
                    .image(texture.id(), area, whole, Color32::WHITE);
            }
            None => {
                // The outline of a window.
                let shape = area.shrink2(vec2(2.5, 3.5));
                let stroke = Stroke::new(1.0, ui.visuals().weak_text_color().gamma_multiply(0.6));
                let painter = ui.painter();
                painter.rect_stroke(shape, 2.5, stroke, StrokeKind::Inside);
                painter.hline(shape.x_range(), shape.top() + 3.5, stroke);
            }
        }
    }
}

/// Linux Lasso's own icon, for the title bar and task switcher.
pub fn window_icon() -> egui::IconData {
    let size = 128;
    let rgba = draw_svg(OWN_ICON, size).map_or(Vec::new(), |image| {
        let pixels = image.pixels().iter();
        pixels.flat_map(|p| p.to_srgba_unmultiplied()).collect()
    });
    match rgba.is_empty() {
        true => egui::IconData::default(),
        false => egui::IconData {
            rgba,
            width: size,
            height: size,
        },
    }
}

fn start_worker(ctx: Context) -> (Sender<Request>, Receiver<Answer>) {
    let (requests, incoming) = channel::<Request>();
    let (outgoing, answers) = channel();
    thread::spawn(move || {
        let finder = Finder::new();
        for request in incoming {
            let own = same_app(&request.names[0], env!("CARGO_PKG_NAME"));
            let image = match own {
                true => draw_svg(OWN_ICON, request.pixels),
                false => finder
                    .find(&request.names, request.pid)
                    .and_then(|file| draw(&file, request.pixels)),
            };
            let found = image.is_some();
            let answer = Answer {
                key: request.key,
                pixels: request.pixels,
                image,
            };
            if outgoing.send(answer).is_err() {
                return;
            }
            if found {
                ctx.request_repaint();
            }
        }
    });
    (requests, answers)
}

struct Finder {
    /// Icon names or paths from the app menu, by lower-case program name.
    menu: HashMap<String, String>,
    /// Folders with app icons, best first.
    folders: Vec<PathBuf>,
}

impl Finder {
    fn new() -> Self {
        let data = data_folders();
        Self {
            menu: read_menu(&data),
            folders: icon_folders(&data),
        }
    }

    fn find(&self, names: &[String], pid: Option<i32>) -> Option<PathBuf> {
        // A game may share its program name with something in the menu.
        if let Some(icon) = pid.and_then(steam_game) {
            return Some(icon);
        }
        let exact = names.iter().find_map(|n| self.menu.get(&n.to_lowercase()));
        let icon = exact.or_else(|| {
            let helper = |name: &String| HELPERS.iter().find(|h| same_app(h.0, name));
            self.menu.get(names.iter().find_map(helper)?.1)
        });
        // Some programs have a longer name in the menu, such as brave-browser.
        let icon = icon.or_else(|| {
            let longer = |name: &String| {
                let start = format!("{}-", name.to_lowercase());
                let keys = self.menu.keys().filter(|k| k.starts_with(&start));
                keys.min_by_key(|k| (k.len(), *k))
            };
            let long_enough = names.iter().filter(|n| n.len() >= 4);
            self.menu.get(long_enough.filter_map(longer).next()?)
        });
        if let Some(file) = icon.and_then(|i| self.file(i)) {
            return Some(file);
        }
        let named = names.iter().find_map(|n| self.file(&n.to_lowercase()));
        let windows = || names.iter().any(|n| n.to_lowercase().ends_with(".exe"));
        named.or_else(|| windows().then(|| self.file("wine")).flatten())
    }

    fn file(&self, icon: &str) -> Option<PathBuf> {
        if icon.starts_with('/') {
            return Some(PathBuf::from(icon)).filter(|f| f.is_file());
        }
        // Names come from processes, so do not let one point somewhere else.
        if icon.is_empty() || icon.contains('/') {
            return None;
        }
        let files = self
            .folders
            .iter()
            .flat_map(|folder| ["svg", "png"].map(|kind| folder.join(format!("{icon}.{kind}"))));
        files.into_iter().find(|f| f.is_file())
    }
}

fn home() -> PathBuf {
    env::home_dir().unwrap_or_default()
}

/// Where apps and icons are installed, most important first.
fn data_folders() -> Vec<PathBuf> {
    let own = env::var_os("XDG_DATA_HOME").map(PathBuf::from);
    let own = own.unwrap_or_else(|| home().join(".local/share"));
    let shared = env::var("XDG_DATA_DIRS").unwrap_or_default();
    let shared = shared.split(':').filter(|d| !d.is_empty());
    let mut folders = vec![own.clone()];
    folders.extend(shared.map(PathBuf::from));
    folders.extend(["/usr/local/share", "/usr/share"].map(PathBuf::from));
    // Not everything that starts this program knows about Flatpak.
    folders.push(own.join("flatpak/exports/share"));
    folders.push(PathBuf::from("/var/lib/flatpak/exports/share"));
    let mut seen = Vec::new();
    folders.retain(|f| {
        !seen.contains(f) && {
            seen.push(f.clone());
            true
        }
    });
    folders
}

fn read_menu(data: &[PathBuf]) -> HashMap<String, String> {
    let mut entries = Vec::new();
    for folder in data {
        let Ok(files) = fs::read_dir(folder.join("applications")) else {
            continue;
        };
        let mut files: Vec<_> = files.flatten().map(|f| f.path()).collect();
        files.retain(|f| f.extension().is_some_and(|e| e == "desktop"));
        files.sort();
        for file in files {
            let Ok(text) = fs::read_to_string(&file) else {
                continue;
            };
            let id = file.file_stem().unwrap_or_default().to_string_lossy();
            entries.extend(parse_entry(&id, &text));
        }
    }
    let mut menu = HashMap::new();
    // Sure names first, so that a guess never replaces one.
    for sure in [true, false] {
        for entry in &entries {
            let keys = if sure { &entry.sure } else { &entry.guesses };
            for key in keys {
                menu.entry(key.to_lowercase())
                    .or_insert_with(|| entry.icon.clone());
            }
        }
    }
    menu
}

struct Entry {
    icon: String,
    /// Program names that surely belong to it.
    sure: Vec<String>,
    guesses: Vec<String>,
}

fn parse_entry(id: &str, text: &str) -> Option<Entry> {
    // Only the first section describes the app; others are its extra actions.
    let lines = text.lines().skip_while(|l| l.trim() != "[Desktop Entry]");
    let lines: Vec<_> = lines.skip(1).take_while(|l| !l.starts_with('[')).collect();
    let value = |key: &str| {
        let mut pairs = lines.iter().filter_map(|l| l.split_once('='));
        pairs.find(|p| p.0.trim() == key).map(|p| p.1.trim())
    };
    let icon = value("Icon").filter(|i| !i.is_empty())?.to_string();
    let hidden = value("NoDisplay") == Some("true");
    let (mut sure, mut guesses) = (Vec::new(), Vec::new());

    let mut words = value("Exec").unwrap_or_default().split_whitespace();
    let program = words.next().unwrap_or_default().trim_matches('"');
    let program = program.rsplit('/').next().unwrap_or(program);
    let runs_other = RUNNERS.contains(&program);
    // Such as `steam steam://rungameid/730`: that is a game, not Steam.
    let words: Vec<_> = words.filter(|w| !w.starts_with('%')).collect();
    if !program.is_empty() && !runs_other {
        if words.is_empty() && !hidden {
            sure.push(program.to_string());
        } else if words.iter().all(|w| w.starts_with('-')) {
            guesses.push(program.to_string());
        }
    }
    guesses.extend(value("StartupWMClass").map(String::from));
    guesses.push(id.to_string());
    // The last part of a name such as org.kde.dolphin.
    guesses.extend(id.rsplit_once('.').map(|(_, last)| last.to_string()));
    guesses.retain(|g| !g.is_empty() && !RUNNERS.contains(&g.as_str()));
    Some(Entry {
        icon,
        sure,
        guesses,
    })
}

/// Folders with app icons in the current theme, those it builds on, and the
/// ones every desktop has.
fn icon_folders(data: &[PathBuf]) -> Vec<PathBuf> {
    let mut bases = vec![home().join(".icons")];
    bases.extend(data.iter().map(|d| d.join("icons")));

    let mut themes: Vec<String> = Vec::new();
    let mut waiting = Vec::from_iter(current_theme());
    let mut folders = Vec::new();
    // Each theme names the ones to try after it. The rest is for apps that no
    // theme covers.
    let last = ["hicolor", "breeze", "Adwaita"].map(String::from);
    let mut last = last.into_iter();
    loop {
        let theme = match waiting.is_empty() {
            false => waiting.remove(0),
            true => match last.next() {
                Some(theme) => theme,
                None => break,
            },
        };
        if themes.contains(&theme) || theme.contains('/') {
            continue;
        }
        let index = bases.iter().map(|b| b.join(&theme).join("index.theme"));
        let index = index.filter_map(|f| fs::read_to_string(f).ok()).next();
        let (parents, sizes) = parse_theme(&index.unwrap_or_default());
        // hicolor holds what apps bring along, and goes after all real themes.
        waiting.extend(parents.into_iter().filter(|p| p != "hicolor"));
        for size in sizes {
            folders.extend(bases.iter().map(|b| b.join(&theme).join(&size)));
        }
        themes.push(theme);
    }
    folders.retain(|f| f.is_dir());
    folders.extend(data.iter().map(|d| d.join("pixmaps")));
    folders
}

/// The themes one builds on, and its folders with app icons, best size first.
fn parse_theme(index: &str) -> (Vec<String>, Vec<String>) {
    let mut parents = Vec::new();
    let mut sizes: Vec<(u32, String)> = Vec::new();
    let mut section = String::new();
    let (mut size, mut apps, mut scale) = (0, false, 1);
    for line in index.lines().map(str::trim).chain(["[end]"]) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            if apps && scale == 1 {
                sizes.push((size, std::mem::take(&mut section)));
            }
            section = name.to_string();
            (size, apps, scale) = (0, false, 1);
            continue;
        }
        match line.split_once('=') {
            Some(("Inherits", names)) => {
                parents = names.split(',').map(|n| n.trim().to_string()).collect();
            }
            Some(("Size", value)) => size = value.parse().unwrap_or(0),
            Some(("Scale", value)) => scale = value.parse().unwrap_or(1),
            Some(("Context", value)) => apps = value == "Applications",
            _ => {}
        }
    }
    // Shrinking looks better than enlarging, and huge files are slow to read.
    sizes.sort_by_key(|(size, _)| match size {
        32..=64 => (0, *size),
        65.. => (1, *size),
        _ => (2, 32 - size),
    });
    (parents, sizes.into_iter().map(|s| s.1).collect())
}

fn current_theme() -> Option<String> {
    let config = env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let config = config.unwrap_or_else(|| home().join(".config"));
    let setting = |file: PathBuf, section: &str, key: &str| {
        let text = fs::read_to_string(file).ok()?;
        let lines = text.lines().skip_while(|l| l.trim() != section).skip(1);
        let mut lines = lines.take_while(|l| !l.starts_with('['));
        let value = lines.find_map(|l| l.strip_prefix(key)?.trim_start().strip_prefix('='));
        value.map(|v| v.trim().to_string())
    };
    let desktop = env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let theme = if desktop.contains("KDE") {
        let files = [
            config.join("kdeglobals"),
            config.join("kdedefaults/kdeglobals"),
            PathBuf::from("/etc/xdg/kdeglobals"),
        ];
        let theme = files
            .into_iter()
            .find_map(|f| setting(f, "[Icons]", "Theme"));
        theme.or(Some("breeze".to_string()))
    } else {
        let output = Command::new("gsettings")
            .args(["get", "org.gnome.desktop.interface", "icon-theme"])
            .output();
        let text = output.ok().and_then(|o| String::from_utf8(o.stdout).ok());
        text.map(|t| t.trim().trim_matches('\'').to_string())
    };
    let gtk = || {
        let file = config.join("gtk-3.0/settings.ini");
        setting(file, "[Settings]", "gtk-icon-theme-name")
    };
    theme.filter(|t| !t.is_empty()).or_else(gtk)
}

/// The icon Steam keeps for the game a process belongs to, if it is one.
fn steam_game(pid: i32) -> Option<PathBuf> {
    // Wine runs Windows games, and only names them in the command line.
    let command = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    let command = command.split(|b| *b == 0).next().unwrap_or_default();
    let command = String::from_utf8_lossy(command).into_owned();
    let program = fs::read_link(format!("/proc/{pid}/exe")).unwrap_or_default();
    let paths = [command, program.to_string_lossy().into_owned()];
    let (library, folder) = paths.iter().find_map(|p| game_folder(p))?;

    let games = fs::read_dir(library.join("steamapps")).ok()?.flatten();
    let id = games.filter_map(|f| {
        let name = f.file_name().into_string().ok()?;
        let id = name.strip_prefix("appmanifest_")?.strip_suffix(".acf")?;
        let text = fs::read_to_string(f.path()).ok()?;
        let line = text
            .lines()
            .find(|l| l.trim().starts_with("\"installdir\""))?;
        (line.split('"').nth(3) == Some(&folder)).then(|| id.to_string())
    });
    let id = id.into_iter().next()?;
    let steam = [".local/share/Steam", ".steam/steam"].map(|d| home().join(d));
    let flatpak = home().join(".var/app/com.valvesoftware.Steam/.local/share/Steam");
    let caches = steam.into_iter().chain([flatpak]);
    caches
        .map(|s| s.join("appcache/librarycache").join(&id))
        .filter_map(|cache| fs::read_dir(cache).ok())
        .flat_map(|files| files.flatten().map(|f| f.path()))
        // The icon is named by its checksum, and the larger artwork is not.
        .find(|f| {
            let name = f.file_stem().unwrap_or_default().to_string_lossy();
            let checksum = name.len() == 40 && name.bytes().all(|b| b.is_ascii_hexdigit());
            checksum && f.extension().is_some_and(|e| e == "jpg")
        })
}

/// Splits a program's path into the Steam library and the game's folder in it.
fn game_folder(path: &str) -> Option<(PathBuf, String)> {
    // Wine shows the Linux folders as drive Z.
    let path = path.replace('\\', "/");
    let path = path.strip_prefix("Z:").unwrap_or(&path);
    let (library, rest) = path.split_once("/steamapps/common/")?;
    let (folder, _) = rest.split_once('/')?;
    let tool = folder.starts_with("Proton") || folder.starts_with("SteamLinuxRuntime");
    (!tool).then(|| (PathBuf::from(library), folder.to_string()))
}

fn draw(file: &Path, size: u32) -> Option<ColorImage> {
    if fs::metadata(file).ok()?.len() > MAX_FILE {
        return None;
    }
    let data = fs::read(file).ok()?;
    if file.extension().is_some_and(|e| e == "svg") {
        return draw_svg(&data, size);
    }
    let image = image::load_from_memory(&data).ok()?;
    let image = image.resize(size, size, image::imageops::FilterType::Lanczos3);
    // Center it if it is not square.
    let mut square = image::RgbaImage::new(size, size);
    let (x, y) = (size - image.width(), size - image.height());
    image::imageops::overlay(&mut square, &image.to_rgba8(), x as i64 / 2, y as i64 / 2);
    let side = size as usize;
    Some(ColorImage::from_rgba_unmultiplied([side, side], &square))
}

fn draw_svg(data: &[u8], size: u32) -> Option<ColorImage> {
    let tree =
        usvg::Tree::from_data(data, &usvg::Options::default(), &usvg::Resolvers::default()).ok()?;
    let (width, height) = (tree.size().width(), tree.size().height());
    let scale = size as f32 / width.max(height);
    let center = |length: f32| (size as f32 - length * scale) / 2.0;
    let place = tiny_skia::Transform::from_scale(scale, scale)
        .post_translate(center(width), center(height));
    let mut pixels = tiny_skia::Pixmap::new(size, size)?;
    resvg::render(&tree, place, &mut pixels.as_mut());
    let side = size as usize;
    Some(ColorImage::from_rgba_premultiplied(
        [side, side],
        pixels.data(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_menu_entries() {
        let entry = |exec: &str| {
            let text = format!("[Desktop Entry]\nIcon=x\nExec={exec}\n[Desktop Action a]\nIcon=y");
            parse_entry("org.example.Thing", &text).unwrap()
        };
        let plain = entry("/usr/bin/thing %U");
        assert_eq!(
            (plain.icon.as_str(), &plain.sure[..]),
            ("x", &["thing".to_string()][..])
        );
        assert_eq!(plain.guesses, ["org.example.Thing", "Thing"]);
        // A web app of the browser may only be a guess, and a game is not Steam.
        assert_eq!(entry("brave --app-id=a").guesses[0], "brave");
        let game = entry("steam steam://rungameid/730");
        assert!(game.sure.is_empty() && !game.guesses.contains(&"steam".to_string()));
        assert!(entry("env A=1 thing").sure.is_empty());
        assert!(parse_entry("a", "[Desktop Entry]\nExec=a").is_none());
    }

    #[test]
    fn reads_themes() {
        let index = "[Icon Theme]\nInherits=breeze-dark,hicolor\n\
                     [16x16/apps]\nContext=Applications\nSize=16\n\
                     [48x48/apps]\nContext=Applications\nSize=48\n\
                     [48x48@2x/apps]\nContext=Applications\nSize=48\nScale=2\n\
                     [48x48/places]\nContext=Places\nSize=48\n\
                     [256x256/apps]\nContext=Applications\nSize=256\n";
        let (parents, sizes) = parse_theme(index);
        assert_eq!(parents, ["breeze-dark", "hicolor"]);
        assert_eq!(sizes, ["48x48/apps", "256x256/apps", "16x16/apps"]);
    }

    #[test]
    fn finds_game_folders() {
        let expected = Some((PathBuf::from("/games/Steam"), "Half-Life 2".to_string()));
        let linux = "/games/Steam/steamapps/common/Half-Life 2/bin/hl2";
        assert_eq!(game_folder(linux), expected);
        let windows = r"Z:\games\Steam\steamapps\common\Half-Life 2\hl2.exe";
        assert_eq!(game_folder(windows), expected);
        let proton = "/games/Steam/steamapps/common/Proton 9.0/files/bin/wine64";
        assert_eq!(game_folder(proton), None);
        assert_eq!(game_folder("/usr/bin/cat"), None);
    }

    #[test]
    fn draws_own_icon() {
        let icon = window_icon();
        assert_eq!(icon.rgba.len(), 128 * 128 * 4);
        assert!(icon.rgba.iter().any(|b| *b != 0));
    }
}
