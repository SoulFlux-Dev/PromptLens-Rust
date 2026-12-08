//! Workspace display-name normalization and persistence helpers.

use super::*;

impl ReviewWorkspace {
    // Rule Authority: extract workspace naming into this cohesive ReviewWorkspace implementation.
    // State Authority: extend its catalog; reuse config's filename sanitizer.
    pub fn normalize_image_name(raw: &str) -> Result<String, SmartPngError> {
        let mut name = crate::config::sanitize_filename_component(raw);
        loop {
            if !name
                .get(name.len().saturating_sub(4)..)
                .is_some_and(|suffix| suffix.eq_ignore_ascii_case(".png"))
            {
                break;
            }
            name.truncate(name.len() - 4);
            name = crate::config::sanitize_filename_component(&name);
        }
        if name.is_empty() || name.len() > 120 {
            return Err(error("Use an image name between 1 and 120 bytes."));
        }
        Ok(name)
    }

    pub fn image_name(&self) -> Option<String> {
        self.display_name.as_ref().map(|name| format!("{name}.png"))
    }

    pub fn rename(&mut self, raw: &str) -> Result<(), SmartPngError> {
        let name = Self::normalize_image_name(raw)?;
        if self.display_name.as_ref() == Some(&name) {
            return Ok(());
        }
        let _lock = WorkspaceLock::acquire(self)?;
        self.assert_current()?;
        let mut staged = self.clone();
        staged.display_name = Some(name);
        staged.commit()?;
        *self = staged;
        Ok(())
    }
}
