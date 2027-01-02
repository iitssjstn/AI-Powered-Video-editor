use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct Config {
    pub data: PathBuf,
    pub bind: String,
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    /// Program and leading arguments of the machine-learning worker. Empty when not installed.
    pub worker: Vec<String>,
    /// Program that runs Cutline's own editor (llama-server), and what that editor learned.
    pub llama: Option<PathBuf>,
    pub editor: Option<PathBuf>,
    /// What it learned about the moments viewers like.
    pub taste: Option<PathBuf>,
    /// The model it builds on, when it is already somewhere. Otherwise it is downloaded.
    pub editor_base: Option<PathBuf>,
    /// Folder whose files may be used in place instead of being uploaded.
    pub import_dir: Option<PathBuf>,
    /// Files may be opened by path. Only for the desktop app, where the user owns the machine.
    pub local_files: bool,
    pub allow_registration: bool,
    pub allow_private_webhooks: bool,
    /// Mark cookies as HTTPS-only.
    pub secure_cookies: bool,
    pub threads: usize,
    pub media_jobs: usize,
    pub render_jobs: usize,
    pub render_parallel: usize,
    pub proxy_height: u32,
    pub max_upload_bytes: u64,
    pub requests_per_minute: u32,
}

impl Default for Config {
    fn default() -> Self {
        let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
        Self {
            data: "data".into(),
            bind: "127.0.0.1:8080".into(),
            ffmpeg: "ffmpeg".into(),
            ffprobe: "ffprobe".into(),
            worker: vec![],
            llama: None,
            editor: None,
            taste: None,
            editor_base: None,
            import_dir: None,
            local_files: false,
            allow_registration: false,
            allow_private_webhooks: false,
            secure_cookies: false,
            // Leave a core for the interface.
            threads: cores.saturating_sub(1).max(1),
            media_jobs: (cores / 4).clamp(1, 3),
            render_jobs: 1,
            render_parallel: (cores / 4).clamp(1, 4),
            proxy_height: 540,
            max_upload_bytes: 200 << 30,
            requests_per_minute: 1200,
        }
    }
}

impl Config {
    pub fn from_env() -> Self {
        let mut c = Self::default();
        let var = |k: &str| std::env::var(format!("CUTLINE_{k}")).ok().filter(|v| !v.is_empty());
        fn num<T: std::str::FromStr>(v: Option<String>, target: &mut T) {
            if let Some(v) = v.and_then(|v| v.parse().ok()) {
                *target = v;
            }
        }
        if let Some(v) = var("DATA") {
            c.data = v.into();
        }
        if let Some(v) = var("BIND") {
            c.bind = v;
        }
        if let Some(v) = var("FFMPEG") {
            c.ffmpeg = v.into();
        }
        if let Some(v) = var("FFPROBE") {
            c.ffprobe = v.into();
        }
        if let Some(v) = var("WORKER") {
            c.worker = v.split_whitespace().map(String::from).collect();
        }
        c.llama = var("LLAMA").map(Into::into);
        c.taste = var("TASTE").map(Into::into);
        c.editor = var("EDITOR").map(Into::into);
        c.editor_base = var("EDITOR_BASE").map(Into::into);
        c.import_dir = var("IMPORT_DIR").map(Into::into);
        num(var("ALLOW_REGISTRATION"), &mut c.allow_registration);
        num(var("ALLOW_PRIVATE_WEBHOOKS"), &mut c.allow_private_webhooks);
        num(var("SECURE_COOKIES"), &mut c.secure_cookies);
        num(var("THREADS"), &mut c.threads);
        num(var("MEDIA_JOBS"), &mut c.media_jobs);
        num(var("RENDER_JOBS"), &mut c.render_jobs);
        num(var("RENDER_PARALLEL"), &mut c.render_parallel);
        num(var("PROXY_HEIGHT"), &mut c.proxy_height);
        num(var("MAX_UPLOAD_BYTES"), &mut c.max_upload_bytes);
        num(var("REQUESTS_PER_MINUTE"), &mut c.requests_per_minute);
        c
    }

    pub fn dir(&self, name: &str) -> PathBuf {
        self.data.join(name)
    }
}
