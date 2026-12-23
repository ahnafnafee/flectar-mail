//! Persist sidebar collapsed/expanded state so accounts don't
//! re-expand on startup. Stored as JSON beside renderer.json / tabs.json.

use crate::InboxState;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct SidebarCollapsedState {
    pub version: u32,
    #[serde(default)]
    pub collapsed_sections: Vec<String>,
    #[serde(default)]
    pub collapsed_folders: Vec<i64>,
    #[serde(default)]
    pub initialized_accounts: Vec<i64>,
    #[serde(default)]
    pub initialized_folders: Vec<i64>,
}

pub(crate) fn path_for(data_dir: &Path) -> PathBuf {
    data_dir.join("sidebar-collapsed.json")
}

pub(crate) fn load(path: &Path) -> SidebarCollapsedState {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Apply saved state into a fresh InboxState. Marks initialized
/// accounts/folders so `collapse_new_account_sections` doesn't
/// re-collapse (or un-collapse) them on first refresh.
pub(crate) fn apply_saved(state: &mut InboxState, path: &Path) {
    let saved = load(path);
    if saved.version == 0 && saved.collapsed_sections.is_empty() {
        return;
    }
    state.collapsed_sidebar_sections = saved.collapsed_sections.into_iter().collect();
    state.collapsed_folder_ids = saved.collapsed_folders.into_iter().collect();
    state.initialized_sidebar_accounts = saved.initialized_accounts.into_iter().collect();
    state.initialized_sidebar_folders = saved.initialized_folders.into_iter().collect();
}

pub(crate) fn save(state: &InboxState, path: &Path) {
    let saved = SidebarCollapsedState {
        version: 1,
        collapsed_sections: state.collapsed_sidebar_sections.iter().cloned().collect(),
        collapsed_folders: state.collapsed_folder_ids.iter().copied().collect(),
        initialized_accounts: state.initialized_sidebar_accounts.iter().copied().collect(),
        initialized_folders: state.initialized_sidebar_folders.iter().copied().collect(),
    };
    if let Ok(json) = serde_json::to_string(&saved) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, json);
    }
}

pub(crate) fn save_from_state(state: &InboxState, data_dir: &Path) {
    save(state, &path_for(data_dir));
}

pub(crate) fn save_current(state: &InboxState) {
    if let Ok(paths) = flectar_mail_core::config::Paths::default_dirs() {
        save(state, &path_for(&paths.data_dir));
    }
}
