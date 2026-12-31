#[cfg(target_os = "windows")]
use tray_icon::menu::PredefinedMenuItem;
use tray_icon::menu::{MenuId, MenuItem, Submenu};

use crate::daemon::DaemonController;

/// Lists the sites viadns leaves alone. Clicking one removes it.
pub struct ExcludedMenu {
    pub submenu: Submenu,
    #[cfg(target_os = "windows")]
    pub add_item: MenuItem,
    entries: Vec<(MenuItem, String)>,
}

impl ExcludedMenu {
    pub fn new(controller: &DaemonController) -> Self {
        let mut menu = Self {
            submenu: Submenu::new("Excluded Sites", true),
            #[cfg(target_os = "windows")]
            add_item: MenuItem::new("Exclude Copied Site", true, None),
            entries: Vec::new(),
        };
        menu.refresh(controller);
        menu
    }

    pub fn refresh(&mut self, controller: &DaemonController) {
        while self.submenu.remove_at(0).is_some() {}
        #[cfg(target_os = "windows")]
        {
            let _ = self.submenu.append(&self.add_item);
            let _ = self.submenu.append(&PredefinedMenuItem::separator());
        }

        self.entries = controller
            .excluded_sites()
            .into_iter()
            .map(|site| (MenuItem::new(format!("Remove {site}"), true, None), site))
            .collect();
        for (item, _) in &self.entries {
            let _ = self.submenu.append(item);
        }
        if self.entries.is_empty() {
            // Linux trays cannot read the clipboard, so sites are added from a terminal there.
            #[cfg(not(target_os = "windows"))]
            let _ = self.submenu.append(&MenuItem::new(
                "Add: viadns exclude add example.com",
                false,
                None,
            ));
            #[cfg(target_os = "windows")]
            let _ = self
                .submenu
                .append(&MenuItem::new("No excluded sites", false, None));
        }
    }

    pub fn site(&self, id: &MenuId) -> Option<&str> {
        self.entries
            .iter()
            .find(|(item, _)| item.id() == id)
            .map(|(_, site)| site.as_str())
    }
}
