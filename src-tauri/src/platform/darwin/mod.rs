use std::path::Path;

use super::{Platform, desktop};

pub fn create(data: &Path) -> Box<dyn Platform> {
    desktop::create(data, "darwin")
}
