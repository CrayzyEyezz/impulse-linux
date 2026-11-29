//! Installed games from Steam's Linux records, and desktop launches.

use std::{
    collections::HashSet,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, ensure};
use model::{Failure, FailureKind, Origin};

use crate::{
    App, same_path,
    vdf::{self, Node},
};

const FULLY_INSTALLED: u32 = 4;

pub fn apps() -> Vec<App> {
    let Some(root) = install_dir() else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    libraries(&root).iter().flat_map(|library| manifests(library)).filter(|app| seen.insert(app.store_id.clone())).collect()
}

pub(crate) fn install_dir() -> Option<PathBuf> {
    let home = env::var_os("HOME").map(PathBuf::from);
    let data = env::var_os("XDG_DATA_HOME").map(PathBuf::from);
    [
        env::var_os("STEAM_HOME").map(PathBuf::from),
        data.map(|dir| dir.join("Steam")),
        home.as_ref().map(|dir| dir.join(".steam").join("steam")),
        home.as_ref().map(|dir| dir.join(".local").join("share").join("Steam")),
        home.as_ref().map(|dir| dir.join(".steam").join("root")),
        home.as_ref().map(|dir| dir.join(".var/app/com.valvesoftware.Steam/.local/share/Steam")),
        home.as_ref().map(|dir| dir.join(".var/app/com.valvesoftware.Steam/.steam/steam")),
        home.as_ref().map(|dir| dir.join("snap/steam/common/.local/share/Steam")),
        home.map(|dir| dir.join("snap/steam/common/.steam/root")),
    ]
    .into_iter()
    .flatten()
    .find(|dir| dir.is_dir())
}

fn libraries(root: &Path) -> Vec<PathBuf> {
    let mut libraries = vec![root.to_path_buf()];
    let text = fs::read_to_string(root.join("steamapps").join("libraryfolders.vdf")).unwrap_or_default();
    let Some(file) = vdf::parse(&text) else {
        return libraries;
    };
    let Some(folders) = file.get("libraryfolders") else {
        return libraries;
    };
    for (key, folder) in folders.entries() {
        if !key.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        let path = match folder {
            Node::Str(path) => Some(path.as_str()),
            Node::Map(_) => folder.str("path"),
        };
        if let Some(path) = path.map(PathBuf::from)
            && path.is_dir()
            && !libraries.iter().any(|library| same_path(library, &path))
        {
            libraries.push(path);
        }
    }
    libraries
}

fn manifests(library: &Path) -> Vec<App> {
    let apps = library.join("steamapps");
    let Ok(dir) = fs::read_dir(&apps) else {
        return Vec::new();
    };
    dir.flatten()
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            name.starts_with("appmanifest_") && name.ends_with(".acf")
        })
        .filter_map(|entry| manifest(&apps, &entry.path()))
        .collect()
}

fn manifest(apps: &Path, file: &Path) -> Option<App> {
    let root = vdf::parse(&fs::read_to_string(file).ok()?)?;
    let state = root.get("AppState")?;
    let flags: u32 = state.str("StateFlags")?.parse().ok()?;
    if flags & FULLY_INSTALLED == 0 {
        return None;
    }
    let id: u32 = state.str("appid")?.parse().ok()?;
    let app = App::new(format!("steam:{id}"), apps.join("common").join(state.str("installdir")?));
    Some(app.named(state.str("name")))
}

/// Starts a picked executable in its folder, or a Steam game through the client, directly or over the desktop.
pub fn start(origin: &Origin, _location: &Path, _app: Option<&str>, arguments: Option<&str>) -> Result<bool> {
    let kind = match origin {
        Origin::Picked(_) => FailureKind::GameNotFound,
        Origin::Launcher(_) => FailureKind::LaunchFailed,
    };
    let launched = match origin {
        Origin::Picked(exe) => {
            ensure!(exe.is_file(), "{} is not a file", exe.display());
            let args = passed(arguments)?;
            let mut command = Command::new(exe);
            if let Some(dir) = exe.parent() {
                command.current_dir(dir);
            }
            command.args(args.split_whitespace()).spawn().context("cannot start the game")
        }
        Origin::Launcher(id) if id.store() == "steam" => {
            let app = id.steam_app().context("unexpected Steam app id")?;
            let args = passed(arguments)?;
            if args.is_empty() {
                Command::new("xdg-open").arg(format!("steam://rungameid/{app}")).spawn().context("cannot open the Steam URI")
            } else if let Some(client) = install_dir().and_then(|root| steam_client(&root)) {
                let mut command = Command::new(client);
                command.arg(format!("-applaunch {app}")).args(args.split_whitespace());
                command.spawn().context("cannot start Steam")
            } else {
                Command::new("xdg-open").arg(format!("steam://rungameid/{app}")).spawn().context("cannot open the Steam URI")
            }
        }
        _ => return Ok(false),
    };
    launched.context(Failure::new(kind))?;
    Ok(true)
}

fn steam_client(root: &Path) -> Option<PathBuf> {
    [root.join("steamrt64/steam"), root.join("steam.sh"), root.join("steam")].into_iter().find(|path| path.is_file())
}

/// The trainer's arguments as a command line: remote text, so no control character.
fn passed(arguments: Option<&str>) -> Result<&str> {
    let Some(arguments) = arguments else {
        return Ok("");
    };
    ensure!(!arguments.contains(char::is_control), "unexpected start arguments");
    Ok(arguments)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_installed_manifests_become_apps() {
        let root = env::temp_dir().join(format!("impulse-steam-{}", std::process::id()));
        let apps = root.join("steamapps");
        fs::create_dir_all(apps.join("common").join("Game")).unwrap();
        let manifest = |id, flags| {
            format!("\"AppState\"\n{{\n\"appid\" \"{id}\"\n\"StateFlags\" \"{flags}\"\n\"installdir\" \"Game\"\n\"name\" \"A Game\"\n}}\n")
        };
        fs::write(apps.join("appmanifest_7.acf"), manifest(7, 4)).unwrap();
        fs::write(apps.join("appmanifest_8.acf"), manifest(8, 2)).unwrap();
        let found = manifests(&root);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].store_id, "steam:7");
        assert_eq!(found[0].location, apps.join("common").join("Game"));
        assert_eq!(found[0].name, ["a", "game"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn control_characters_do_not_reach_a_command_line() {
        assert_eq!(passed(None).unwrap(), "");
        assert_eq!(passed(Some("-windowed")).unwrap(), "-windowed");
        assert!(passed(Some("-x\ncalc")).is_err());
    }
}
