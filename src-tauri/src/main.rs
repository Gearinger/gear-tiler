#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use gear_3dtiler::jobs::{Job, JobSpec, Queue};
use gear_3dtiler::preview::PreviewServer;
use std::{path::Path, sync::Arc, time::Duration};
use tauri::{Manager, State};
use tauri_plugin_dialog::DialogExt;

#[tauri::command]
async fn probe_input(kind: String, path: String, crs: Option<String>) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let result = gear_3dtiler::probe(&kind, Path::new(&path))?;
        if kind == "vector" || kind == "raster" {
            gear_3dtiler::engines::two_d::inspect(&kind, Path::new(&path), crs.as_deref())
        } else if kind == "pointcloud" {
            let label = gear_3dtiler::engines::point_crs::inspect(Path::new(&path), crs.as_deref())?;
            Ok(format!("{result}\n定位：{label}"))
        } else if kind == "osgb" && crs.is_none() && !Path::new(&path).join("metadata.xml").is_file() {
            Err("缺少 metadata.xml，请设置手动定位或选择本地坐标".into())
        } else {
            Ok(result)
        }
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn raster_profile(path: String, crs: Option<String>) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        gear_3dtiler::engines::two_d::raster_profile_with_crs(Path::new(&path), crs.as_deref())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
fn enqueue_job(spec: JobSpec, queue: State<'_, Arc<Queue>>) -> Result<Job, String> {
    queue.enqueue(spec)
}
#[tauri::command]
fn list_jobs(queue: State<'_, Arc<Queue>>) -> Vec<Job> {
    queue.list()
}
#[tauri::command]
fn cancel_job(id: String, queue: State<'_, Arc<Queue>>) -> Result<(), String> {
    queue.cancel(&id)
}
#[tauri::command]
fn retry_job(id: String, queue: State<'_, Arc<Queue>>) -> Result<(), String> {
    queue.retry(&id)
}
#[tauri::command]
fn get_concurrency(queue: State<'_, Arc<Queue>>) -> usize {
    queue.concurrency()
}
#[tauri::command]
fn set_concurrency(value: usize, queue: State<'_, Arc<Queue>>) -> Result<(), String> {
    queue.set_concurrency(value)
}
#[tauri::command]
async fn select_inputs(kind: String, app: tauri::AppHandle) -> Vec<String> {
    let picker = app.dialog().file().set_title("选择源数据");
    let files = if kind == "osgb" {
        picker.blocking_pick_folders()
    } else {
        let picker = match kind.as_str() {
            "vector" => picker.add_filter("矢量数据", &["shp", "fgb"]),
            "raster" => picker.add_filter("GeoTIFF 影像", &["tif", "tiff"]),
            "model" => picker.add_filter("三维模型", &["obj", "fbx", "gltf", "glb"]),
            "pointcloud" => picker.add_filter("点云", &["las", "laz", "ply"]),
            "splat" => picker.add_filter("3DGS", &["ply", "spz", "splat"]),
            _ => picker,
        };
        picker.blocking_pick_files()
    };
    files
        .unwrap_or_default()
        .into_iter()
        .filter_map(|file| file.into_path().ok())
        .map(|path| path.to_string_lossy().into_owned())
        .collect()
}
#[tauri::command]
async fn select_output(app: tauri::AppHandle) -> Option<String> {
    app.dialog()
        .file()
        .set_title("选择成果保存目录")
        .blocking_pick_folder()
        .and_then(|file| file.into_path().ok())
        .map(|path| path.to_string_lossy().into_owned())
}
#[tauri::command]
fn preview_job(
    id: String,
    queue: State<'_, Arc<Queue>>,
    server: State<'_, PreviewServer>,
) -> Result<String, String> {
    let job = queue
        .list()
        .into_iter()
        .find(|job| job.id == id && job.status == "completed")
        .ok_or("找不到已完成任务")?;
    server.register(Path::new(&job.spec.output))
}

#[tauri::command]
fn open_devtools(window: tauri::WebviewWindow) {
    window.open_devtools();
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let queue = Queue::new(app.path().app_data_dir()?).map_err(std::io::Error::other)?;
            app.manage(queue.clone());
            app.manage(PreviewServer::start()?);
            std::thread::spawn(move || loop {
                if let Err(error) = queue.tick() {
                    eprintln!("任务队列错误: {error}");
                }
                std::thread::sleep(Duration::from_millis(500));
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            probe_input,
            raster_profile,
            enqueue_job,
            list_jobs,
            cancel_job,
            retry_job,
            preview_job,
            open_devtools,
            get_concurrency,
            set_concurrency,
            select_inputs,
            select_output
        ])
        .run(tauri::generate_context!())
        .expect("Gear 3D Tiler 启动失败");
}
