use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
};

#[derive(Clone, Serialize, Deserialize)]
pub struct RasterTransparency {
    pub rgb: [u8; 3],
    pub tolerance: u8,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LodLevel {
    Box,
    Sphere,
    Percent { value: u8 },
    Faces { value: usize },
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MeshOptions {
    pub levels: Vec<LodLevel>,
    pub obj_divisions: u8,
    pub obj_lods: u8,
    pub keep_textures: bool,
    pub simplify: bool,
    pub draco: bool,
    pub texture_compress: bool,
    pub lod: bool,
}

impl Default for MeshOptions {
    fn default() -> Self {
        Self {
            levels: Vec::new(),
            obj_divisions: 2,
            obj_lods: 3,
            keep_textures: true,
            simplify: false,
            draco: false,
            texture_compress: false,
            lod: false,
        }
    }
}

impl MeshOptions {
    pub fn validate(&self) -> Result<(), String> {
        if self.levels.len() > 7 {
            return Err("最多配置 7 个简化层及 1 个原始层".into());
        }
        for level in &self.levels {
            match level {
                LodLevel::Percent { value } if !(1..=99).contains(value) => {
                    return Err("剩余面比例须为 1–99%".into())
                }
                LodLevel::Faces { value: 0 } => return Err("剩余面数须大于零".into()),
                _ => {}
            }
        }
        if !(1..=5).contains(&self.obj_divisions) || !(1..=8).contains(&self.obj_lods) {
            return Err("OBJ 划分深度须在 1–5 之间，LOD 数量须在 1–8 之间。".into());
        }
        Ok(())
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct JobSpec {
    pub kind: String,
    pub input: String,
    pub output: String,
    pub format: String,
    pub min_zoom: u8,
    pub max_zoom: u8,
    pub crs: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raster_bands: Option<Vec<u8>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raster_transparency: Option<RasterTransparency>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh_options: Option<MeshOptions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub splat_options: Option<crate::splat_options::SplatOptions>,
}

impl JobSpec {
    pub fn validate(&self) -> Result<(), String> {
        crate::probe(&self.kind, Path::new(&self.input))?;
        if self.kind == "pointcloud" && self.crs.as_deref() == Some("AUTO") {
            crate::engines::point_crs::resolve(Path::new(&self.input), self.crs.as_deref())?;
        }
        if self.kind == "osgb"
            && self.crs.is_none()
            && !Path::new(&self.input).join("metadata.xml").is_file()
        {
            return Err("缺少 metadata.xml，请设置手动定位或选择本地坐标".into());
        }
        if self.output.trim().is_empty() {
            return Err("请选择输出位置。".into());
        }
        if self.min_zoom > self.max_zoom || self.max_zoom > 22 {
            return Err("层级范围须在 0–22 之间。".into());
        }
        if let Some(bands) = &self.raster_bands {
            if self.kind != "raster" || !(1..=4).contains(&bands.len()) || bands.contains(&0) {
                return Err("显示波段必须为 1 至 4 个有效波段。".into());
            }
            if bands
                .iter()
                .enumerate()
                .any(|(index, band)| bands[..index].contains(band))
            {
                return Err("显示波段不能重复。".into());
            }
        }
        if self.raster_transparency.is_some() && self.kind != "raster" {
            return Err("透明色仅适用于栅格切片。".into());
        }
        if let Some(options) = &self.mesh_options {
            if !matches!(self.kind.as_str(), "model" | "osgb") {
                return Err("模型切片参数仅适用于模型和 OSGB。".into());
            }
            options.validate()?;
            if self.kind == "osgb" && !options.levels.is_empty() {
                return Err("OSGB 使用源文件的层级".into());
            }
        }
        if let Some(options) = &self.splat_options {
            if self.kind != "splat" {
                return Err("3DGS 切片参数仅适用于 3DGS 数据。".into());
            }
            options.validate()?;
        }
        if Path::new(&self.output).exists() {
            return Err("输出位置已存在，请指定新的路径。".into());
        }
        Ok(())
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub spec: JobSpec,
    pub status: String,
    pub log: String,
}

pub struct Queue {
    jobs: Mutex<Vec<Job>>,
    running: Mutex<HashMap<String, Child>>,
    concurrency: AtomicUsize,
    store: PathBuf,
}

impl Queue {
    pub fn new(directory: PathBuf) -> Result<Arc<Self>, String> {
        fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
        let store = directory.join("jobs.sqlite");
        let value = sqlite(&store, "CREATE TABLE IF NOT EXISTS state (id INTEGER PRIMARY KEY CHECK(id=1), jobs TEXT NOT NULL); SELECT jobs FROM state WHERE id=1;")?;
        let legacy = directory.join("jobs.json");
        let mut jobs: Vec<Job> = if !value.trim().is_empty() {
            serde_json::from_str(&value).map_err(|e| e.to_string())?
        } else if legacy.exists() {
            serde_json::from_slice(&fs::read(&legacy).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?
        } else {
            Vec::new()
        };
        for job in &mut jobs {
            if job.status == "running" {
                job.status = "failed".into();
                job.log = "应用启动时任务已中断。".into();
            }
        }
        let concurrency = fs::read_to_string(directory.join("concurrency.txt"))
            .ok()
            .and_then(|s| s.trim().parse::<usize>().ok())
            .unwrap_or(1)
            .clamp(1, 8);
        let queue = Arc::new(Self {
            jobs: Mutex::new(jobs),
            running: Mutex::new(HashMap::new()),
            concurrency: AtomicUsize::new(concurrency),
            store,
        });
        queue.save(&queue.jobs.lock().unwrap())?;
        Ok(queue)
    }

    fn save(&self, jobs: &[Job]) -> Result<(), String> {
        let value = serde_json::to_string(jobs)
            .map_err(|e| e.to_string())?
            .replace('\'', "''");
        sqlite(&self.store, &format!("BEGIN IMMEDIATE; INSERT INTO state(id,jobs) VALUES(1,'{value}') ON CONFLICT(id) DO UPDATE SET jobs=excluded.jobs; COMMIT;"))?;
        Ok(())
    }

    pub fn list(&self) -> Vec<Job> {
        let mut jobs = self.jobs.lock().unwrap().clone();
        for job in &mut jobs {
            if job.status == "running" {
                job.log = fs::read_to_string(self.store.with_file_name(format!("{}.log", job.id)))
                    .unwrap_or_default();
            }
        }
        jobs
    }

    pub fn concurrency(&self) -> usize {
        self.concurrency.load(Ordering::Relaxed)
    }
    pub fn set_concurrency(&self, value: usize) -> Result<(), String> {
        if !(1..=8).contains(&value) {
            return Err("并发数量须在 1–8 之间。".into());
        }
        fs::write(
            self.store.with_file_name("concurrency.txt"),
            value.to_string(),
        )
        .map_err(|e| e.to_string())?;
        self.concurrency.store(value, Ordering::Relaxed);
        Ok(())
    }

    pub fn enqueue(&self, spec: JobSpec) -> Result<Job, String> {
        spec.validate()?;
        let job = Job {
            id: uuid::Uuid::new_v4().to_string(),
            spec,
            status: "queued".into(),
            log: String::new(),
        };
        let mut jobs = self.jobs.lock().unwrap();
        if jobs.iter().any(|other| {
            ["queued", "running"].contains(&other.status.as_str())
                && other.spec.output == job.spec.output
        }) {
            return Err("输出位置已被其他任务使用。".into());
        }
        jobs.push(job.clone());
        self.save(&jobs)?;
        Ok(job)
    }

    pub fn cancel(&self, id: &str) -> Result<(), String> {
        let mut running = self.running.lock().unwrap();
        let mut jobs = self.jobs.lock().unwrap();
        let job = jobs.iter_mut().find(|j| j.id == id).ok_or("找不到任务")?;
        if !["running", "queued"].contains(&job.status.as_str()) {
            return Err("任务无法取消。".into());
        }
        if let Some(mut child) = running.remove(id) {
            #[cfg(windows)]
            {
                let _ = crate::quiet_command("taskkill.exe")
                    .args(["/PID", &child.id().to_string(), "/T", "/F"])
                    .output();
            }
            if child.try_wait().map_err(|e| e.to_string())?.is_none() {
                child.kill().map_err(|e| e.to_string())?;
            }
            let _ = child.wait();
        }
        job.status = "cancelled".into();
        self.save(&jobs)
    }

    pub fn retry(&self, id: &str) -> Result<(), String> {
        let mut jobs = self.jobs.lock().unwrap();
        let job = jobs.iter_mut().find(|j| j.id == id).ok_or("找不到任务")?;
        if !["failed", "cancelled"].contains(&job.status.as_str()) {
            return Err("任务无法重试。".into());
        }
        job.spec.validate()?;
        job.status = "queued".into();
        job.log.clear();
        self.save(&jobs)
    }

    pub fn tick(&self) -> Result<(), String> {
        let mut running = self.running.lock().unwrap();
        let mut jobs = self.jobs.lock().unwrap();
        let mut finished = Vec::new();
        for (id, child) in running.iter_mut() {
            if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                if let Some(job) = jobs.iter_mut().find(|j| j.id == *id) {
                    job.status = if status.success() {
                        "completed"
                    } else {
                        "failed"
                    }
                    .into();
                    job.log = fs::read_to_string(self.store.with_file_name(format!("{}.log", id)))
                        .unwrap_or_default();
                }
                finished.push(id.clone());
            }
        }
        if !finished.is_empty() {
            for id in finished {
                running.remove(&id);
            }
            self.save(&jobs)?;
        }
        while running.len() < self.concurrency() {
            if let Some(job) = jobs.iter_mut().find(|job| job.status == "queued") {
                let result = self.spawn(job);
                match result {
                    Ok(child) => {
                        job.status = "running".into();
                        running.insert(job.id.clone(), child);
                    }
                    Err(e) => {
                        job.status = "failed".into();
                        job.log = e;
                    }
                }
                self.save(&jobs)?;
            } else {
                break;
            }
        }
        Ok(())
    }

    fn spawn(&self, job: &Job) -> Result<Child, String> {
        let executable = std::env::current_exe()
            .map_err(|e| e.to_string())?
            .with_file_name(format!("gear-tiler-worker{}", std::env::consts::EXE_SUFFIX));
        if !executable.is_file() {
            return Err("切片 Worker 文件缺失。请完整解压便携包，或重新安装客户端。".into());
        }
        let spec = self.store.with_file_name(format!("{}.json", job.id));
        fs::write(
            &spec,
            serde_json::to_vec(&job.spec).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        let log = fs::File::create(self.store.with_file_name(format!("{}.log", job.id)))
            .map_err(|e| e.to_string())?;
        crate::quiet_command(executable)
            .arg("run")
            .arg(spec)
            .stdout(Stdio::from(log.try_clone().map_err(|e| e.to_string())?))
            .stderr(Stdio::from(log))
            .spawn()
            .map_err(|e| format!("Worker 启动失败: {e}"))
    }
}

fn sqlite(path: &Path, script: &str) -> Result<String, String> {
    let mut child = crate::runtime::tool("sqlite3")
        .arg("-batch")
        .arg("-bail")
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("SQLite 启动失败: {e}"))?;
    child
        .stdin
        .take()
        .ok_or("无法打开 SQLite 输入")?
        .write_all(script.as_bytes())
        .map_err(|e| e.to_string())?;
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    String::from_utf8(output.stdout).map_err(|e| e.to_string())
}
