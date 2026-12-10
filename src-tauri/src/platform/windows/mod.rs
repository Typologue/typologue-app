use std::path::Path;

use super::{Platform, desktop};

pub(crate) mod file_id;
pub(super) mod translation_process;

pub fn create(data: &Path) -> Box<dyn Platform> {
    desktop::create(data, "windows")
}
