use std::{
    env, io,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use sha2::{Digest, Sha256};

use super::{Asset, MAX_OUTPUT_BYTES, Model, Models, discover_models, find_model, managed_weights};
#[cfg(unix)]
use crate::platform::process::capture;
#[cfg(windows)]
use crate::platform::windows::translation_process::capture;
use crate::{
    Failure, Result,
    resource_install::inference,
    sentence_translation::{MAX_TEXT_BYTES, Translator},
};

const TIMEOUT: Duration = Duration::from_secs(5);

pub(in crate::platform) struct LocalTranslator {
    runner: Asset,
    script: Option<Asset>,
    models: Models,
}

impl LocalTranslator {
    pub(in crate::platform) fn discover(data: &Path) -> Option<Self> {
        let override_dir = env::var_os("TYPOLOGUE_TRANSLATION_DIR").map(PathBuf::from);
        let directory = override_dir
            .clone()
            .unwrap_or_else(|| data.join("translation"));
        let runner = inference::translation_runner(data);
        if !inference::is_companion_executable(&runner) {
            return None;
        }
        match Self::load(
            data,
            &directory,
            runner,
            inference::translation_script(),
            override_dir.is_none(),
        ) {
            Ok(translator) if !translator.models.is_empty() => Some(translator),
            Ok(_) => None,
            Err(error) => {
                eprintln!("load sentence translation companion: {error}");
                None
            }
        }
    }

    fn load(
        data: &Path,
        directory: &Path,
        runner: PathBuf,
        script: Option<PathBuf>,
        managed: bool,
    ) -> io::Result<Self> {
        let mut identity = Sha256::new();
        identity.update(b"typologue-ctranslate2-sentence-v1");
        let runner = Asset::read(absolute_file(&runner)?, &mut identity)?;
        let script = script
            .map(|path| Asset::read(absolute_file(&path)?, &mut identity))
            .transpose()?;
        let mut translator = Self {
            runner,
            script,
            models: Models::new(),
        };
        let mut command = translator.command();
        command.arg("--version");
        let version = capture(command, None, 512, TIMEOUT)?;
        if !version.starts_with(b"CTranslate2 ") {
            return Err(io::Error::other("unexpected translation runner version"));
        }
        identity.update(version);

        translator.models = discover_models(data, &identity, Some(directory), managed);
        Ok(translator)
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.runner.path);
        if let Some(script) = &self.script {
            command.arg("-I").arg(&script.path);
        }
        command
    }

    fn companion_unchanged(&self, model: &Model) -> bool {
        self.runner.unchanged()
            && self.script.as_ref().is_none_or(Asset::unchanged)
            && model.unchanged()
    }
}

fn absolute_file(path: &Path) -> io::Result<PathBuf> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("invalid translation companion path"))?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("invalid translation companion filename"))?;
    // Canonicalize the directory while keeping the final entry available for the regular-file check.
    Ok(parent.canonicalize()?.join(name))
}

impl Translator for LocalTranslator {
    fn identity(&self, source: &str, target: &str) -> Option<&str> {
        find_model(&self.models, source, target).map(|model| model.identity.as_str())
    }

    fn translate(&self, source: &str, target: &str, identity: &str, text: &str) -> Result<String> {
        let model = find_model(&self.models, source, target)
            .filter(|model| model.identity == identity)
            .ok_or_else(|| Failure::missing("sentence translation direction"))?;
        if text.is_empty() || text.len() > MAX_TEXT_BYTES || text.contains('\0') {
            return Err(Failure::invalid("invalid sentence translation text"));
        }
        if !self.companion_unchanged(model) {
            return Err(Failure::inference(
                "translation companion changed; restart Typologue",
            ));
        }
        let mut command = self.command();
        command.arg("--model").arg(&model.directory);
        #[cfg(unix)]
        if let Some(lease) = &model.lease {
            inference::retain_child_lease(&mut command, lease);
        }
        let bytes = capture(command, Some(text.as_bytes()), MAX_OUTPUT_BYTES, TIMEOUT)
            .map_err(Failure::inference)?;
        if !self.companion_unchanged(model) {
            return Err(Failure::inference(
                "translation companion changed while translating",
            ));
        }
        String::from_utf8(bytes).map_err(Failure::inference)
    }

    fn unmanaged_directions(&self) -> Vec<(&str, &str)> {
        self.models
            .iter()
            .filter_map(|(&pair, model)| model.lease.is_none().then_some(pair))
            .collect()
    }

    fn files(&self) -> Vec<&Path> {
        std::iter::once(&self.runner)
            .chain(self.script.iter())
            .chain(
                self.models
                    .values()
                    .filter(|model| model.lease.is_none())
                    .flat_map(|model| &model.files),
            )
            .map(|file| file.path.as_path())
            .collect()
    }

    fn managed_weights(&self) -> Vec<&Path> {
        managed_weights(&self.models)
    }
}
