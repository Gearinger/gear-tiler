use std::{
    hash::{Hash, Hasher},
    path::Path,
};
pub mod engines;
pub mod jobs;
pub mod preview;
mod runtime;
pub mod splat_options;

pub fn quiet_command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    let mut command = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command
}

pub fn run_job(spec: &jobs::JobSpec) -> Result<String, String> {
    spec.validate()?;
    println!("正在处理 {}", spec.input);
    let input = Path::new(&spec.input);
    let output = Path::new(&spec.output);
    let crs = spec.crs.as_deref();
    if spec.kind == "vector" || spec.kind == "raster" {
        return engines::two_d::run_with_raster_options(
            &spec.kind,
            input,
            output,
            &spec.format,
            spec.min_zoom,
            spec.max_zoom,
            crs,
            spec.raster_bands.as_deref(),
            spec.raster_transparency.as_ref(),
        );
    }
    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let identity = if spec.kind == "osgb" {
        let canonical = input.canonicalize().map_err(|error| error.to_string())?;
        serde_json::to_vec(&(spec, canonical, "osgb-v1")).map_err(|e| e.to_string())?
    } else if matches!(spec.kind.as_str(), "pointcloud" | "splat") {
        let metadata = input.metadata().map_err(|error| error.to_string())?;
        let canonical = input.canonicalize().map_err(|error| error.to_string())?;
        let modified = metadata
            .modified()
            .map_err(|error| error.to_string())?
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|error| error.to_string())?
            .as_nanos();
        serde_json::to_vec(&(spec, canonical, metadata.len(), modified))
            .map_err(|error| error.to_string())?
    } else {
        uuid::Uuid::new_v4().to_string().into_bytes()
    };
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    identity.hash(&mut hash);
    let stage = parent.join(format!(".gear-partial-{:016x}", hash.finish()));
    std::fs::create_dir_all(&stage).map_err(|error| error.to_string())?;
    if stage
        .symlink_metadata()
        .map_err(|error| error.to_string())?
        .file_type()
        .is_symlink()
    {
        return Err("中间目录不能为符号链接。".into());
    }
    let marker = stage.join("identity.json");
    let lock_path = stage.join(".lock");
    let mut lock_options = std::fs::OpenOptions::new();
    lock_options.read(true).write(true).create(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        lock_options.share_mode(0);
    }
    let lock = lock_options
        .open(&lock_path)
        .map_err(|error| format!("同一切片任务正在运行或无法锁定: {error}"))?;
    #[cfg(not(windows))]
    lock.try_lock().map_err(|e| format!("同一切片任务正在运行或无法锁定: {e}"))?;
    if marker.exists() {
        if std::fs::read(&marker).map_err(|error| error.to_string())? != identity {
            return Err("中间目录不属于当前任务。".into());
        }
    } else {
        std::fs::write(&marker, &identity).map_err(|error| error.to_string())?;
    }
    let staged_output = stage.join("tiles");
    let result = match spec.kind.as_str() {
        "model" | "osgb" => engines::mesh::run_with_options(
            &spec.kind,
            input,
            &staged_output,
            &spec.format,
            crs,
            spec.mesh_options.as_ref(),
        ),
        "pointcloud" | "splat" => engines::points::run_with_splat_options(
            &spec.kind,
            input,
            &staged_output,
            &spec.format,
            crs,
            spec.splat_options.as_ref(),
        ),
        _ => Err("未知切片类型。".into()),
    };
    let message = result.map_err(|error| format!("{error}\n中间数据：{}", stage.display()))?;
    if !staged_output.join("tileset.json").is_file() {
        return Err(format!(
            "未生成 tileset.json，保留中间数据：{}",
            stage.display()
        ));
    }
    if output.exists() {
        return Err("输出位置在处理过程中已存在，保留中间数据。".into());
    }
    let message = message.replace(
        &staged_output.to_string_lossy().to_string(),
        &output.to_string_lossy(),
    );
    std::fs::rename(staged_output, output)
        .map_err(|error| format!("发布输出失败: {error} 中间数据: {}", stage.display()))?;
    drop(lock);
    let _ = std::fs::remove_file(marker);
    let _ = std::fs::remove_file(lock_path);
    let _ = std::fs::remove_dir(stage);
    Ok(message)
}

pub fn probe(kind: &str, path: &Path) -> Result<String, String> {
    let metadata = path
        .metadata()
        .map_err(|error| format!("无法读取输入: {error}"))?;
    if kind == "osgb" {
        return engines::osgb::inspect(path);
    }
    let allowed = match kind {
        "vector" => &["shp", "fgb"][..],
        "raster" => &["tif", "tiff"][..],
        "model" => &["obj", "fbx", "gltf", "glb"][..],
        "pointcloud" => &["las", "laz", "ply"][..],
        "splat" => &["ply", "spz", "splat"][..],
        _ => return Err("未知切片类型。".into()),
    };
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !metadata.is_file() || !allowed.contains(&extension.as_str()) {
        return Err("不支持的输入文件格式。".into());
    }
    Ok(format!(
        "输入路径与扩展名检查通过，文件大小：{} 字节。",
        metadata.len()
    ))
}
