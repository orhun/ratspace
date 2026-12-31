//! Install TTY-only portal defaults without overriding user configuration.
use crate::config::FileChooserMode;
use std::{
    env,
    ffi::OsStr,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

const ROUTES: &str = include_str!("../../../../../../config/ratspace-portals.conf");
const ROUTES_EXPLORER: &str = concat!(
    include_str!("../../../../../../config/ratspace-portals.conf"),
    "org.freedesktop.impl.portal.FileChooser=ratspace;gtk;kde;lxqt\n",
);
const UPSTREAM_ROUTES: &str =
    "[preferred]\ndefault=gtk;*\norg.freedesktop.impl.portal.ScreenCast=wlr\n";
const OLD_SYSTEM_ROUTES: &str = "[preferred]\ndefault=gtk;kde;lxqt;*\norg.freedesktop.impl.portal.Settings=ratspace;gtk;kde\norg.freedesktop.impl.portal.Screenshot=ratspace\norg.freedesktop.impl.portal.ScreenCast=wlr\n";
const OLD_EXPLORER_ROUTES: &str = "[preferred]\ndefault=gtk;kde;lxqt;*\norg.freedesktop.impl.portal.Settings=ratspace;gtk;kde\norg.freedesktop.impl.portal.Screenshot=ratspace\norg.freedesktop.impl.portal.FileChooser=ratspace;gtk;kde;lxqt;*\norg.freedesktop.impl.portal.ScreenCast=wlr\n";
const LEGACY_ROUTES_P0: &str =
    "[preferred]\ndefault=gtk;kde;lxqt;*\norg.freedesktop.impl.portal.ScreenCast=wlr\n";
const LEGACY_ROUTES_P2: &str = "[preferred]\ndefault=gtk;kde;lxqt;*\norg.freedesktop.impl.portal.Settings=ratspace;gtk;kde;*\norg.freedesktop.impl.portal.Screenshot=ratspace\norg.freedesktop.impl.portal.ScreenCast=wlr\n";
const LEGACY_ROUTES_P3: &str = "[preferred]\ndefault=gtk;kde;lxqt;*\norg.freedesktop.impl.portal.Settings=ratspace;gtk;kde;*\norg.freedesktop.impl.portal.Screenshot=ratspace\norg.freedesktop.impl.portal.FileChooser=ratspace;gtk;kde;lxqt;*\norg.freedesktop.impl.portal.ScreenCast=wlr\n";
const ROUTES_REL: &str = "xdg-desktop-portal/ratspace-portals.conf";

const PORTAL: &str = include_str!("../../../../../../config/ratspace.portal");
const PORTAL_EXPLORER: &str = "[portal]\nDBusName=org.freedesktop.impl.portal.desktop.ratspace\nInterfaces=org.freedesktop.impl.portal.Settings;org.freedesktop.impl.portal.Screenshot;org.freedesktop.impl.portal.FileChooser;\nUseIn=ratspace\n";
const PORTAL_REL: &str = "xdg-desktop-portal/portals/ratspace.portal";

const PICKER: &str =
    "[screencast]\nchooser_type=simple\nchooser_cmd=exec \"$RATSPACE_PICKER\" portal-picker\n";

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Setup {
    pub routes: bool,
    pub created_routes: bool,
    pub portal: bool,
    pub created_portal: bool,
    pub picker: Option<PathBuf>,
}

fn install(path: &Path, contents: &str) -> std::io::Result<bool> {
    if path.exists() {
        return Ok(false);
    }
    let dir = path.parent().unwrap();
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(contents.as_bytes())?;
    match tmp.persist_noclobber(path) {
        Ok(_) => Ok(true),
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e.error),
    }
}

fn replace_atomic(path: &Path, contents: &str) -> std::io::Result<()> {
    let dir = path.parent().unwrap();
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(contents.as_bytes())?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

fn is_managed_routes(text: &str) -> bool {
    let trimmed = text.trim();
    trimmed == ROUTES.trim()
        || trimmed == ROUTES_EXPLORER.trim()
        || trimmed == UPSTREAM_ROUTES.trim()
        || trimmed == OLD_SYSTEM_ROUTES.trim()
        || trimmed == OLD_EXPLORER_ROUTES.trim()
        || trimmed == LEGACY_ROUTES_P0.trim()
        || trimmed == LEGACY_ROUTES_P2.trim()
        || trimmed == LEGACY_ROUTES_P3.trim()
}

fn is_managed_portal(text: &str) -> bool {
    let trimmed = text.trim();
    trimmed == PORTAL.trim() || trimmed == PORTAL_EXPLORER.trim()
}

pub(super) fn configure(file_chooser: FileChooserMode) -> Setup {
    let Some(config) = dirs::config_dir() else {
        return Setup::default();
    };
    let Some(data) = dirs::data_dir() else {
        return Setup::default();
    };
    let config_dirs = env::var_os("XDG_CONFIG_DIRS")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/etc/xdg".into());
    let data_dirs = env::var_os("XDG_DATA_DIRS")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    configure_in(
        &config,
        &data,
        &config_dirs,
        &data_dirs,
        env::current_exe().ok(),
        file_chooser,
    )
}

fn sync_managed(
    path: &Path,
    packaged: Option<&str>,
    desired: &str,
    is_managed: fn(&str) -> bool,
) -> (bool, bool) {
    // Keep a user-data override while the installed package ships stale defaults.
    let use_package =
        packaged.is_some_and(|text| text.trim() == desired.trim() || !is_managed(text));
    if let Ok(existing) = fs::read_to_string(path) {
        if !is_managed(&existing) || path.is_symlink() {
            return (true, false);
        }
        if use_package {
            return match fs::remove_file(path) {
                Ok(()) => (true, true),
                Err(e) => {
                    eprintln!("ratspace: remove {}: {e}", path.display());
                    (true, false)
                }
            };
        }
        if existing.trim() == desired.trim() {
            return (true, false);
        }
        return match replace_atomic(path, desired) {
            Ok(()) => (true, true),
            Err(e) => {
                eprintln!("ratspace: update {}: {e}", path.display());
                (true, false)
            }
        };
    }
    if use_package {
        return (true, false);
    }
    match install(path, desired) {
        Ok(created) => (true, created),
        Err(e) => {
            eprintln!("ratspace: set up {}: {e}", path.display());
            (false, false)
        }
    }
}

fn configure_in(
    config: &Path,
    data: &Path,
    config_dirs: &OsStr,
    data_dirs: &OsStr,
    exe: Option<PathBuf>,
    file_chooser: FileChooserMode,
) -> Setup {
    let has_config_routes = [config.to_path_buf()]
        .into_iter()
        .chain(env::split_paths(config_dirs))
        .any(|p| {
            p.join(ROUTES_REL).is_file() || p.join("xdg-desktop-portal/portals.conf").is_file()
        });
    let packaged =
        |rel: &str| env::split_paths(data_dirs).find_map(|p| fs::read_to_string(p.join(rel)).ok());
    let (desired_routes, descriptor) = match file_chooser {
        FileChooserMode::System => (ROUTES, PORTAL),
        FileChooserMode::Explorer => (ROUTES_EXPLORER, PORTAL_EXPLORER),
    };
    let (routes, created_routes) = if has_config_routes {
        (true, false)
    } else {
        sync_managed(
            &data.join(ROUTES_REL),
            packaged(ROUTES_REL).as_deref(),
            desired_routes,
            is_managed_routes,
        )
    };
    let (portal, created_portal) = sync_managed(
        &data.join(PORTAL_REL),
        packaged(PORTAL_REL).as_deref(),
        descriptor,
        is_managed_portal,
    );

    let has_wlr = env::split_paths(data_dirs)
        .chain([data.to_path_buf()])
        .any(|p| p.join("xdg-desktop-portal/portals/wlr.portal").is_file());
    let picker = exe.filter(|_| has_wlr).and_then(|exe| {
        let path = config.join("xdg-desktop-portal-wlr/ratspace");
        match install(&path, PICKER) {
            Ok(_) => Some(exe),
            Err(e) => {
                eprintln!("ratspace: set up {}: {e}", path.display());
                None
            }
        }
    });
    Setup {
        routes,
        created_routes,
        portal,
        created_portal,
        picker,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portal_defaults_preserve_user_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("xdg-desktop-portal-wlr/ratspace");
        assert!(install(&path, "custom").unwrap());
        assert!(!install(&path, PICKER).unwrap());
        assert_eq!(fs::read_to_string(path).unwrap(), "custom");
    }

    #[test]
    fn installs_routes_without_wlr_and_adds_picker_when_wlr_is_present() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config");
        let data = dir.path().join("data");
        let sys_cfg = dir.path().join("etc");
        let sys_data = dir.path().join("share");
        let exe = PathBuf::from("/usr/bin/ratspace");

        let first = configure_in(
            &config,
            &data,
            sys_cfg.as_os_str(),
            sys_data.as_os_str(),
            Some(exe.clone()),
            FileChooserMode::System,
        );
        assert_eq!(
            first,
            Setup {
                routes: true,
                created_routes: true,
                portal: true,
                created_portal: true,
                picker: None,
            }
        );
        assert_eq!(fs::read_to_string(data.join(ROUTES_REL)).unwrap(), ROUTES);
        assert_eq!(fs::read_to_string(data.join(PORTAL_REL)).unwrap(), PORTAL);
        assert!(!config.join("xdg-desktop-portal-wlr/ratspace").exists());

        let second = configure_in(
            &config,
            &data,
            sys_cfg.as_os_str(),
            sys_data.as_os_str(),
            Some(exe.clone()),
            FileChooserMode::System,
        );
        assert!(!second.created_routes);
        assert!(!second.created_portal);

        let wlr = sys_data.join("xdg-desktop-portal/portals/wlr.portal");
        fs::create_dir_all(wlr.parent().unwrap()).unwrap();
        fs::write(&wlr, "[portal]\n").unwrap();
        let third = configure_in(
            &config,
            &data,
            sys_cfg.as_os_str(),
            sys_data.as_os_str(),
            Some(exe.clone()),
            FileChooserMode::System,
        );
        assert_eq!(third.picker, Some(exe));
        assert_eq!(
            fs::read_to_string(config.join("xdg-desktop-portal-wlr/ratspace")).unwrap(),
            PICKER
        );
    }

    #[test]
    fn packaged_routes_are_not_duplicated_into_user_data() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config");
        let data = dir.path().join("data");
        let sys_cfg = dir.path().join("etc");
        let sys_data = dir.path().join("share");
        let packaged = sys_data.join(ROUTES_REL);
        fs::create_dir_all(packaged.parent().unwrap()).unwrap();
        fs::write(&packaged, ROUTES).unwrap();
        let packaged_portal = sys_data.join(PORTAL_REL);
        fs::create_dir_all(packaged_portal.parent().unwrap()).unwrap();
        fs::write(&packaged_portal, PORTAL).unwrap();

        let setup = configure_in(
            &config,
            &data,
            sys_cfg.as_os_str(),
            sys_data.as_os_str(),
            None,
            FileChooserMode::System,
        );
        assert!(setup.routes);
        assert!(!setup.created_routes);
        assert!(setup.portal);
        assert!(!setup.created_portal);
        assert!(!data.join(ROUTES_REL).exists());
        assert!(!data.join(PORTAL_REL).exists());
    }

    #[test]
    fn explorer_file_chooser_toggles_managed_routes_without_clobbering_user_config() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config");
        let data = dir.path().join("data");
        let sys_cfg = dir.path().join("etc");
        let sys_data = dir.path().join("share");
        let packaged = sys_data.join(ROUTES_REL);
        fs::create_dir_all(packaged.parent().unwrap()).unwrap();
        fs::write(&packaged, ROUTES).unwrap();
        let packaged_portal = sys_data.join(PORTAL_REL);
        fs::create_dir_all(packaged_portal.parent().unwrap()).unwrap();
        fs::write(&packaged_portal, PORTAL).unwrap();
        assert!(!PORTAL.contains("FileChooser"));
        assert!(!ROUTES.contains('*'));
        let routes = data.join(ROUTES_REL);
        fs::create_dir_all(routes.parent().unwrap()).unwrap();
        fs::write(&routes, UPSTREAM_ROUTES).unwrap();

        // Opting into Explorer writes a managed $XDG_DATA_HOME override above /usr/share.
        let enabled = configure_in(
            &config,
            &data,
            sys_cfg.as_os_str(),
            sys_data.as_os_str(),
            None,
            FileChooserMode::Explorer,
        );
        assert!(enabled.routes && enabled.created_routes);
        assert_eq!(
            fs::read_to_string(data.join(PORTAL_REL)).unwrap(),
            PORTAL_EXPLORER
        );
        assert_eq!(
            fs::read_to_string(data.join(ROUTES_REL)).unwrap(),
            ROUTES_EXPLORER
        );

        // Switching back to System removes the managed override so packaged routes win again.
        let reverted = configure_in(
            &config,
            &data,
            sys_cfg.as_os_str(),
            sys_data.as_os_str(),
            None,
            FileChooserMode::System,
        );
        assert!(reverted.routes && reverted.created_routes);
        assert!(!data.join(ROUTES_REL).exists());
        assert!(!data.join(PORTAL_REL).exists());

        // An explicit $XDG_CONFIG_HOME override (e.g. termfilechooser) is never overridden.
        let user_cfg = config.join(ROUTES_REL);
        fs::create_dir_all(user_cfg.parent().unwrap()).unwrap();
        fs::write(
            &user_cfg,
            "[preferred]\norg.freedesktop.impl.portal.FileChooser=termfilechooser\n",
        )
        .unwrap();
        let respected = configure_in(
            &config,
            &data,
            sys_cfg.as_os_str(),
            sys_data.as_os_str(),
            None,
            FileChooserMode::Explorer,
        );
        assert!(respected.routes && !respected.created_routes);
        assert!(!data.join(ROUTES_REL).exists());
    }

    #[test]
    fn upgrades_managed_legacy_files_but_keeps_custom_data_files() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config");
        let data = dir.path().join("data");
        let sys_cfg = dir.path().join("etc");
        let sys_data = dir.path().join("share");

        let routes = data.join(ROUTES_REL);
        fs::create_dir_all(routes.parent().unwrap()).unwrap();
        fs::write(&routes, UPSTREAM_ROUTES).unwrap();
        let portal = data.join(PORTAL_REL);
        fs::create_dir_all(portal.parent().unwrap()).unwrap();
        fs::write(&portal, PORTAL_EXPLORER).unwrap();

        let upgraded = configure_in(
            &config,
            &data,
            sys_cfg.as_os_str(),
            sys_data.as_os_str(),
            None,
            FileChooserMode::System,
        );
        assert!(upgraded.created_routes);
        assert!(upgraded.created_portal);
        assert_eq!(fs::read_to_string(&routes).unwrap(), ROUTES);
        assert_eq!(fs::read_to_string(&portal).unwrap(), PORTAL);

        fs::write(&routes, "[preferred]\ndefault=custom\n").unwrap();
        let custom = configure_in(
            &config,
            &data,
            sys_cfg.as_os_str(),
            sys_data.as_os_str(),
            None,
            FileChooserMode::Explorer,
        );
        assert!(!custom.created_routes);
        assert_eq!(
            fs::read_to_string(&routes).unwrap(),
            "[preferred]\ndefault=custom\n"
        );
    }
}
