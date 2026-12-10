use std::path::Path;

use super::{Platform, desktop};

pub(super) mod speech;

pub fn create(data: &Path) -> Box<dyn Platform> {
    desktop::create(data, "linux")
}
