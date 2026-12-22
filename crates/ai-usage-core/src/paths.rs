//! Where each agent keeps its data, and where our own cache lives.

use std::path::PathBuf;

use crate::agents::AgentConfig;

#[derive(Clone, Debug)]
pub struct Paths {
    pub home: PathBuf,
    pub data_dir: PathBuf,
    /// The folders the paths of the agents are built from.
    pub roots: Roots,
    /// The agents that are read, and where their files are.
    pub agents: AgentConfig,
    /// Why the agent configuration could not be read, when it could not.
    pub config_error: Option<String>,
    pub dsh_price_book: PathBuf,
    pub hermes_price_book: PathBuf,
    pub cache_db: PathBuf,
}

/// The folders a path from the configuration file can be built from.
#[derive(Clone, Debug)]
pub struct Roots {
    /// The home folder of the machine that is read.
    pub home: PathBuf,
    /// The data folder: `%LOCALAPPDATA%` on Windows, `~/.local/share` on a
    /// mirrored home.
    pub data: PathBuf,
    /// The roaming folder: `%APPDATA%` on Windows.
    pub roaming: PathBuf,
}

impl Roots {
    /// The folders of this machine.
    pub fn native(home: PathBuf) -> Roots {
        let data = dirs::data_local_dir()
            .or_else(dirs::data_dir)
            .unwrap_or_else(|| home.join(".local/share"));
        let roaming = dirs::config_dir().unwrap_or_else(|| home.join(".config"));
        Roots {
            home,
            data,
            roaming,
        }
    }

    /// The folders of a mirrored home, laid out the way the collectors expect.
    pub fn mirror(home: PathBuf) -> Roots {
        Roots {
            roaming: home.join(".appdata-mirror"),
            data: home.join(".local/share"),
            home,
        }
    }

    /// Turn a path from the configuration file into a path on disk.
    ///
    /// `~` is the home folder, `%DATA%` the data folder and `%APPDATA%` the
    /// roaming folder. Anything else is used as it is, so an absolute path works.
    pub fn resolve(&self, template: &str) -> PathBuf {
        if let Some(rest) = strip_root(template, "~") {
            return self.home.join(rest);
        }
        if let Some(rest) = strip_root(template, "%DATA%") {
            return self.data.join(rest);
        }
        if let Some(rest) = strip_root(template, "%APPDATA%") {
            return self.roaming.join(rest);
        }
        PathBuf::from(template)
    }

    /// The path a template has under the home folder, when it has one.
    ///
    /// The paths that are not under the home (a folder of another disk, or the
    /// roaming folder of Windows) are not there on the machine that is pulled,
    /// so they are left out.
    ///
    /// A file is named with the folder around it, so that what sits beside it
    /// is pulled as well.
    pub fn under_home(&self, template: &str) -> Option<String> {
        let resolved = self.resolve(template);
        let rest = resolved.strip_prefix(&self.home).ok()?;
        let mut rest = rest.to_string_lossy().replace('\\', "/");
        rest = rest.trim_start_matches('/').to_string();
        if rest.is_empty() {
            return None;
        }
        let last = rest.rsplit('/').next().unwrap_or_default();
        if last.contains('.') {
            rest = rest.rsplit_once('/').map(|(dir, _)| dir.to_string()).unwrap_or_default();
            if rest.is_empty() {
                return None;
            }
        }
        Some(rest)
    }
}

/// The rest of a template after one of the roots, when the template names it.
///
/// The root has to be the whole first part of the path, so `~` is the home
/// folder but `~old` is a folder of its own.
fn strip_root<'a>(template: &'a str, root: &str) -> Option<&'a str> {
    let rest = template.strip_prefix(root)?;
    if rest.is_empty() {
        return Some(rest);
    }
    rest.strip_prefix(['/', '\\'])
}

impl Paths {
    pub fn detect() -> Paths {
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
        Self::from_home(home, None, true)
    }

    /// Build paths rooted at `home`. When `data_dir` is None, the local machine's
    /// data dir is used (so cache/price books stay local even when scanning a mirrored home).
    /// `native_os` controls whether Windows-local (roaming/localappdata) agent locations
    /// are resolved from this machine; pass false when scanning a mirrored foreign home.
    pub fn from_home(home: PathBuf, data_dir: Option<PathBuf>, native_os: bool) -> Paths {
        let local_data = dirs::data_local_dir()
            .or_else(dirs::data_dir)
            .unwrap_or_else(|| home.join(".local").join("share"));
        let data_dir = data_dir.unwrap_or(local_data.clone());
        let roots = if native_os {
            Roots::native(home.clone())
        } else {
            Roots::mirror(home.clone())
        };
        // The agent configuration is the same for every machine, so it is read from
        // the data dir of this machine even when a mirrored home is scanned.
        let (agents, config_error) = match AgentConfig::load_or_default(&AgentConfig::config_path(&data_dir)) {
            Ok(config) => (config, None),
            Err(e) => (AgentConfig::defaults(), Some(e)),
        };
        // Price books: prefer the scanned home, but fall back to this machine's copies.
        let local_home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
        let local_local = dirs::data_local_dir().unwrap_or_else(|| local_data.clone());
        let dsh_price_book = {
            let p = home.join(".dsh/storages/dsh-context/price-book.v1.json");
            if p.exists() { p } else { local_home.join(".dsh/storages/dsh-context/price-book.v1.json") }
        };
        let hermes_price_book = {
            let p = roots.data.join("hermes/models_dev_cache.json");
            if p.exists() { p } else { local_local.join("hermes/models_dev_cache.json") }
        };
        let cache_db = data_dir.join("ai-usage-stat/cache.db");
        Paths {
            home,
            data_dir,
            roots,
            agents,
            config_error,
            dsh_price_book,
            hermes_price_book,
            cache_db,
        }
    }

    /// The price books that ship with the agents we read, cheapest to load first.
    pub fn price_books(&self) -> Vec<PathBuf> {
        let mut books = Vec::new();
        for p in [&self.hermes_price_book, &self.dsh_price_book] {
            if p.exists() {
                books.push(p.clone());
            }
        }
        books
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn windows_roots() -> Roots {
        Roots {
            home: PathBuf::from("C:/home/roc"),
            data: PathBuf::from("C:/home/roc/AppData/Local"),
            roaming: PathBuf::from("C:/home/roc/AppData/Roaming"),
        }
    }

    /// A path from the configuration file is built from the roots.
    #[test]
    fn a_path_is_built_from_the_roots() {
        let roots = windows_roots();
        assert_eq!(
            roots.resolve("~/.claude/projects"),
            PathBuf::from("C:/home/roc/.claude/projects")
        );
        assert_eq!(
            roots.resolve("%DATA%/hermes/state.db"),
            PathBuf::from("C:/home/roc/AppData/Local/hermes/state.db")
        );
        assert_eq!(
            roots.resolve("%APPDATA%/qoder/db"),
            PathBuf::from("C:/home/roc/AppData/Roaming/qoder/db")
        );
        // A path that is written as it is is used as it is.
        assert_eq!(roots.resolve("D:/work/.claude"), PathBuf::from("D:/work/.claude"));
        // A folder that only starts like the home folder is not the home folder.
        assert_eq!(roots.resolve("~old/data"), PathBuf::from("~old/data"));
    }

    /// The path under the home folder, which is what a machine is asked for.
    #[test]
    fn the_path_under_the_home_folder() {
        let roots = Roots::mirror(PathBuf::from("C:/mirror/home"));
        assert_eq!(
            roots.under_home("~/.claude/projects").as_deref(),
            Some(".claude/projects")
        );
        // A file is asked for with the folder around it, so nothing beside it
        // is left out.
        assert_eq!(
            roots.under_home("~/.local/share/opencode/opencode.db").as_deref(),
            Some(".local/share/opencode")
        );
        assert_eq!(
            roots.under_home("%DATA%/hermes/state.db").as_deref(),
            Some(".local/share/hermes")
        );
        // A path that is not under the home folder is not there.
        assert_eq!(roots.under_home("D:/work/.claude").as_deref(), None);
    }
}

