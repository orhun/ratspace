//! Install TTY-only portal defaults without overriding user configuration.
use std::{
    env,
    ffi::OsStr,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

const ROUTES: &str = include_str!("../../../../../../config/ratspace-portals.conf");
const ROUTES_REL: &str = "xdg-desktop-portal/ratspace-portals.conf";
const PORTAL: &str = include_str!("../../../../../../config/ratspace.portal");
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

pub(super) fn configure() -> Setup {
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
    )
}

fn configure_in(
    config: &Path,
    data: &Path,
    config_dirs: &OsStr,
    data_dirs: &OsStr,
    exe: Option<PathBuf>,
) -> Setup {
    let has_routes = [config.to_path_buf(), data.to_path_buf()]
        .into_iter()
        .chain(env::split_paths(config_dirs))
        .chain(env::split_paths(data_dirs))
        .any(|p| p.join(ROUTES_REL).is_file());
    let (routes, created_routes) = if has_routes {
        (true, false)
    } else {
        let path = data.join(ROUTES_REL);
        match install(&path, ROUTES) {
            Ok(created) => (true, created),
            Err(e) => {
                eprintln!("ratspace: set up {}: {e}", path.display());
                (false, false)
            }
        }
    };
    let has_portal = [data.to_path_buf()]
        .into_iter()
        .chain(env::split_paths(data_dirs))
        .any(|p| p.join(PORTAL_REL).is_file());
    let (portal, created_portal) = if has_portal {
        (true, false)
    } else {
        let path = data.join(PORTAL_REL);
        match install(&path, PORTAL) {
            Ok(created) => (true, created),
            Err(e) => {
                eprintln!("ratspace: set up {}: {e}", path.display());
                (false, false)
            }
        }
    };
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
        );
        assert!(setup.routes);
        assert!(!setup.created_routes);
        assert!(setup.portal);
        assert!(!setup.created_portal);
        assert!(!data.join(ROUTES_REL).exists());
        assert!(!data.join(PORTAL_REL).exists());
    }
}
