use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
};

use serde::{Deserialize, Serialize};
use url::Url;

use super::inference;
use crate::{Failure, Result, articles::network};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum HubSource {
    Huggingface,
    Modelscope,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogModel {
    pub id: &'static str,
    pub title: &'static str,
    pub filename: &'static str,
    pub description_key: &'static str,
    pub size_bytes: u64,
    pub huggingface_url: &'static str,
    pub modelscope_url: &'static str,
}

pub const CATALOG: &[CatalogModel] = &[
    CatalogModel {
        id: "qwen2.5-1.5b-q4km",
        title: "Qwen2.5-1.5B",
        filename: "qwen2.5-1.5b-instruct-q4_k_m.gguf",
        description_key: "resources.hub.qwen25_15b_desc",
        size_bytes: 1_117_320_512,
        huggingface_url: "https://huggingface.co/Qwen/Qwen2.5-1.5B-Instruct-GGUF/resolve/main/qwen2.5-1.5b-instruct-q4_k_m.gguf",
        modelscope_url: "https://modelscope.cn/models/Qwen/Qwen2.5-1.5B-Instruct-GGUF/resolve/master/qwen2.5-1.5b-instruct-q4_k_m.gguf",
    },
    CatalogModel {
        id: "qwen2.5-0.5b-q4km",
        title: "Qwen2.5-0.5B",
        filename: "qwen2.5-0.5b-instruct-q4_k_m.gguf",
        description_key: "resources.hub.qwen25_05b_desc",
        size_bytes: 491_400_032,
        huggingface_url: "https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct-GGUF/resolve/main/qwen2.5-0.5b-instruct-q4_k_m.gguf",
        modelscope_url: "https://modelscope.cn/models/Qwen/Qwen2.5-0.5B-Instruct-GGUF/resolve/master/qwen2.5-0.5b-instruct-q4_k_m.gguf",
    },
    CatalogModel {
        id: "qwen3-4b-q4km",
        title: "Qwen3-4B-Instruct-2507",
        filename: "Qwen3-4B-Instruct-2507-Q4_K_M.gguf",
        description_key: "resources.hub.qwen3_4b_desc",
        size_bytes: 2_497_281_120,
        huggingface_url: "https://huggingface.co/unsloth/Qwen3-4B-Instruct-2507-GGUF/resolve/main/Qwen3-4B-Instruct-2507-Q4_K_M.gguf",
        modelscope_url: "https://modelscope.cn/models/unsloth/Qwen3-4B-Instruct-2507-GGUF/resolve/master/Qwen3-4B-Instruct-2507-Q4_K_M.gguf",
    },
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadRequest {
    pub model_id: String,
    pub source: HubSource,
    #[serde(default)]
    pub custom_url: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadStatus {
    pub download_id: String,
    pub model_id: String,
    pub title: String,
    pub source: HubSource,
    pub stage: &'static str,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_id: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogSnapshot {
    pub can_download: bool,
    pub runner_configured: bool,
    pub sources: &'static [HubSource],
    pub models: &'static [CatalogModel],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_download: Option<DownloadStatus>,
}

struct ActiveJob {
    status: DownloadStatus,
    part_path: PathBuf,
    cancelled: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
}

#[derive(Default)]
pub struct Downloader {
    job: Arc<Mutex<Option<ActiveJob>>>,
    counter: AtomicU64,
}

impl Downloader {
    pub fn catalog(&self, data_root: &Path) -> CatalogSnapshot {
        CatalogSnapshot {
            can_download: network::curl().is_some() && inference::supported(),
            runner_configured: inference::local_runner_configured(data_root),
            sources: &[HubSource::Huggingface, HubSource::Modelscope],
            models: CATALOG,
            active_download: self.status(),
        }
    }

    pub fn status(&self) -> Option<DownloadStatus> {
        let mut guard = self.job.lock().ok()?;
        let job = guard.as_mut()?;
        if job.status.stage == "downloading"
            && let Ok(meta) = fs::metadata(&job.part_path)
        {
            job.status.downloaded_bytes = meta.len();
        }
        Some(job.status.clone())
    }

    pub fn cancel(&self) -> Option<DownloadStatus> {
        let mut guard = self.job.lock().ok()?;
        let job = guard.as_mut()?;
        if matches!(job.status.stage, "downloading" | "verifying") {
            job.cancelled.store(true, Ordering::SeqCst);
            if let Ok(mut child_guard) = job.child.lock()
                && let Some(child) = child_guard.as_mut()
            {
                let _ = child.kill();
            }
            let _ = fs::remove_file(&job.part_path);
            job.status.stage = "cancelled";
            job.status.error = None;
        }
        Some(job.status.clone())
    }

    pub fn start(&self, data_root: &Path, request: DownloadRequest) -> Result<DownloadStatus> {
        let curl = network::curl()
            .ok_or_else(|| Failure::missing("model download requires a desktop curl runtime"))?;
        if !inference::supported() {
            return Err(Failure::missing("managed model download on this platform"));
        }
        let (title, filename, total_bytes, url) = resolve_target(&request)?;
        {
            let guard = self.job.lock().map_err(Failure::storage)?;
            if let Some(existing) = guard.as_ref()
                && matches!(existing.status.stage, "downloading" | "verifying")
            {
                return Err(Failure::new(
                    "download_in_progress",
                    true,
                    "another model download is already running",
                ));
            }
        }

        let seq = self.counter.fetch_add(1, Ordering::Relaxed) + 1;
        let download_id = format!("dl-{seq}");
        let download_dir = data_root.join("model-downloads");
        fs::create_dir_all(&download_dir).map_err(Failure::storage)?;
        let part_path = download_dir.join(format!("{filename}.part"));
        let status = DownloadStatus {
            download_id,
            model_id: request.model_id.clone(),
            title: title.clone(),
            source: request.source,
            stage: "downloading",
            downloaded_bytes: fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0),
            total_bytes,
            error: None,
            release_id: None,
        };
        let cancelled = Arc::new(AtomicBool::new(false));
        let child_slot: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
        {
            let mut guard = self.job.lock().map_err(Failure::storage)?;
            *guard = Some(ActiveJob {
                status: status.clone(),
                part_path: part_path.clone(),
                cancelled: Arc::clone(&cancelled),
                child: Arc::clone(&child_slot),
            });
        }

        let job_ref = Arc::clone(&self.job);
        let root = data_root.to_owned();
        let curl_path = curl.to_owned();
        thread::spawn(move || {
            let outcome = run_download(
                &curl_path,
                &root,
                &url,
                &part_path,
                &filename,
                &cancelled,
                &child_slot,
                &job_ref,
            );
            let mut guard = match job_ref.lock() {
                Ok(g) => g,
                Err(_) => return,
            };
            let Some(job) = guard.as_mut() else {
                return;
            };
            if cancelled.load(Ordering::SeqCst) {
                job.status.stage = "cancelled";
                job.status.error = None;
                let _ = fs::remove_file(&part_path);
                return;
            }
            match outcome {
                Ok(installed) => {
                    job.status.stage = "completed";
                    job.status.downloaded_bytes = installed.installed_bytes;
                    job.status.total_bytes = installed.installed_bytes;
                    job.status.release_id = Some(installed.release_id);
                    job.status.error = None;
                }
                Err(error) => {
                    job.status.stage = "failed";
                    job.status.error = Some(error.detail);
                }
            }
        });

        Ok(status)
    }
}

#[allow(clippy::too_many_arguments)]
fn run_download(
    curl: &Path,
    data_root: &Path,
    url: &str,
    part_path: &Path,
    filename: &str,
    cancelled: &AtomicBool,
    child_slot: &Mutex<Option<Child>>,
    job_ref: &Mutex<Option<ActiveJob>>,
) -> Result<inference::Installed> {
    let child = Command::new(curl)
        .args([
            "-fSL",
            "--proto",
            "=https",
            "--tlsv1.2",
            "--retry",
            "2",
            "--retry-delay",
            "2",
            "--connect-timeout",
            "20",
            "-C",
            "-",
            "-o",
        ])
        .arg(part_path)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| Failure::storage(format!("failed to start curl: {err}")))?;

    {
        let mut slot = child_slot.lock().map_err(Failure::storage)?;
        *slot = Some(child);
    }

    let output = loop {
        if cancelled.load(Ordering::SeqCst) {
            if let Ok(mut slot) = child_slot.lock()
                && let Some(mut c) = slot.take()
            {
                let _ = c.kill();
                let _ = c.wait();
            }
            return Err(Failure::new("cancelled", true, "model download cancelled"));
        }
        let finished = {
            let mut slot = child_slot.lock().map_err(Failure::storage)?;
            match slot.as_mut() {
                Some(c) => match c.try_wait().map_err(Failure::storage)? {
                    Some(status) => Some((status, slot.take())),
                    None => None,
                },
                None => return Err(Failure::new("cancelled", true, "model download cancelled")),
            }
        };
        if let Some((status, Some(mut child))) = finished {
            let mut err_buf = String::new();
            if let Some(mut stderr) = child.stderr.take() {
                use std::io::Read;
                let _ = stderr.read_to_string(&mut err_buf);
            }
            break (status, err_buf);
        }
        thread::sleep(std::time::Duration::from_millis(200));
    };

    if !output.0.success() {
        let detail = output.1.trim();
        let message = if detail.is_empty() {
            format!("model download failed (exit {})", output.0)
        } else {
            format!(
                "model download failed: {}",
                detail.lines().last().unwrap_or(detail)
            )
        };
        return Err(Failure::new("download_failed", true, message));
    }

    if let Ok(mut guard) = job_ref.lock()
        && let Some(job) = guard.as_mut()
    {
        if let Ok(meta) = fs::metadata(part_path) {
            job.status.downloaded_bytes = meta.len();
            if job.status.total_bytes == 0 {
                job.status.total_bytes = meta.len();
            }
        }
        job.status.stage = "verifying";
    }

    let installed = inference::install_gguf_file(data_root, part_path, filename)?;
    let _ = fs::remove_file(part_path);
    Ok(installed)
}

fn resolve_target(request: &DownloadRequest) -> Result<(String, String, u64, String)> {
    if let Some(model) = CATALOG.iter().find(|entry| entry.id == request.model_id) {
        let url = match request.source {
            HubSource::Huggingface => model.huggingface_url,
            HubSource::Modelscope => model.modelscope_url,
        };
        return Ok((
            model.title.to_owned(),
            model.filename.to_owned(),
            model.size_bytes,
            url.to_owned(),
        ));
    }
    if let Some(raw) = request.custom_url.as_deref() {
        let parsed =
            Url::parse(raw.trim()).map_err(|_| Failure::invalid("invalid model download URL"))?;
        if parsed.scheme() != "https" {
            return Err(Failure::invalid("model download URL must use HTTPS"));
        }
        let host = parsed.host_str().unwrap_or("");
        let allowed = matches!(
            host,
            "huggingface.co"
                | "hf-mirror.com"
                | "modelscope.cn"
                | "www.modelscope.cn"
                | "github.com"
                | "objects.githubusercontent.com"
        );
        if !allowed {
            return Err(Failure::invalid(
                "model download URL must point to Hugging Face, ModelScope, or GitHub Releases",
            ));
        }
        let filename = parsed
            .path_segments()
            .and_then(|mut s| s.next_back())
            .filter(|name| {
                (6..=100).contains(&name.len())
                    && name.ends_with(".gguf")
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            })
            .ok_or_else(|| Failure::invalid("model download URL must end in a valid .gguf file"))?;
        let title = filename.trim_end_matches(".gguf").to_owned();
        return Ok((title, filename.to_owned(), 0, parsed.to_string()));
    }
    Err(Failure::invalid("unknown model catalog entry"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_resolves_huggingface_and_modelscope_urls() {
        let hf = resolve_target(&DownloadRequest {
            model_id: "qwen2.5-1.5b-q4km".into(),
            source: HubSource::Huggingface,
            custom_url: None,
        })
        .unwrap();
        assert!(hf.3.starts_with("https://huggingface.co/"));
        assert_eq!(hf.1, "qwen2.5-1.5b-instruct-q4_k_m.gguf");

        let ms = resolve_target(&DownloadRequest {
            model_id: "qwen2.5-1.5b-q4km".into(),
            source: HubSource::Modelscope,
            custom_url: None,
        })
        .unwrap();
        assert!(ms.3.starts_with("https://modelscope.cn/"));
    }

    #[test]
    fn custom_url_enforces_https_and_allowlisted_hosts() {
        assert!(
            resolve_target(&DownloadRequest {
                model_id: "custom".into(),
                source: HubSource::Huggingface,
                custom_url: Some("http://huggingface.co/a/b.gguf".into()),
            })
            .is_err()
        );
        assert!(
            resolve_target(&DownloadRequest {
                model_id: "custom".into(),
                source: HubSource::Huggingface,
                custom_url: Some("https://evil.example.com/model.gguf".into()),
            })
            .is_err()
        );
        assert!(
            resolve_target(&DownloadRequest {
                model_id: "custom".into(),
                source: HubSource::Modelscope,
                custom_url: Some(
                    "https://modelscope.cn/models/Qwen/demo/resolve/master/qwen-test.gguf".into()
                ),
            })
            .is_ok()
        );
    }
}
