use super::points::Vertex;
use std::{
    io::{BufRead, BufReader, BufWriter, Write},
    path::Path,
    process::Stdio,
};

pub fn detect(path: &Path) -> Result<Option<String>, String> {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("las") || ext.eq_ignore_ascii_case("laz"))
    {
        return Ok(None);
    }
    let reader = las::Reader::from_path(path).map_err(|e| e.to_string())?;
    let records = reader
        .header()
        .all_vlrs()
        .filter(|v| v.user_id.trim_end_matches('\0') == "LASF_Projection");
    let mut projected = None;
    let mut geographic = None;
    let mut vertical = None;
    for record in records {
        if record.record_id == 2112 {
            let wkt = std::str::from_utf8(&record.data)
                .map_err(|_| "LAS 坐标系编码无效")?
                .trim_matches('\0')
                .trim();
            if !wkt.is_empty() {
                return Ok(Some(wkt.to_owned()));
            }
        }
        if record.record_id != 34735 {
            continue;
        }
        let words: Vec<_> = record
            .data
            .chunks_exact(2)
            .map(|v| u16::from_le_bytes([v[0], v[1]]))
            .collect();
        if words.len() < 4 || words.len() < 4 + usize::from(words[3]) * 4 {
            return Err("LAS GeoKey 记录不完整".into());
        }
        for key in words[4..].chunks_exact(4).take(words[3] as usize) {
            if key[1] != 0 || key[2] != 1 {
                continue;
            }
            match key[0] {
                3072 => projected = Some(key[3]),
                2048 => geographic = Some(key[3]),
                4096 => vertical = Some(key[3]),
                _ => {}
            }
        }
    }
    let Some(code) = projected.or(geographic).filter(|&c| c != 0 && c != 32767) else {
        return Ok(None);
    };
    match vertical {
        Some(0 | 32767) => Err("请手动指定包含高程基准的源坐标系".into()),
        Some(v) => Ok(Some(format!("EPSG:{code}+{v}"))),
        None => Ok(Some(format!("EPSG:{code}"))),
    }
}

pub fn resolve(path: &Path, crs: Option<&str>) -> Result<Option<String>, String> {
    match crs.map(str::trim).filter(|v| !v.is_empty()) {
        Some("LOCAL") => Ok(None),
        Some("AUTO") => detect(path)?.map(Some).ok_or_else(|| {
            "未识别到点云坐标系，请手动指定源 CRS、设置 ENU 原点或明确选择本地坐标".into()
        }),
        Some(value) if value.starts_with("ENU:") => Ok(Some(value.to_owned())),
        Some(value) => {
            if value.starts_with('-') || value.contains(['/', '\\']) || Path::new(value).is_file() {
                return Err("请使用 EPSG 代码或 WKT 坐标定义".into());
            }
            Ok(Some(value.to_owned()))
        }
        None => detect(path),
    }
}

pub(super) fn project(points: &mut [Vertex], crs: &str) -> Result<(), String> {
    let mut child = super::two_d::tool("gdaltransform")
        .args(["-s_srs", crs, "-t_srs", "EPSG:4978"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("无法启动 GDAL 坐标转换: {e}"))?;
    let mut input = BufWriter::new(child.stdin.take().unwrap());
    let output = BufReader::new(child.stdout.take().unwrap());
    let source = &*points;
    let (result, status) = std::thread::scope(|scope| {
        let wait = scope.spawn(move || child.wait_with_output());
        let writer = scope.spawn(move || -> std::io::Result<()> {
            for vertex in source {
                let [x, y, z] = vertex.position;
                writeln!(input, "{x} {y} {z}")?;
            }
            input.flush()
        });
        let values = output
            .lines()
            .map(|line| {
                let line = line.map_err(|e| e.to_string())?;
                let mut fields = line.split_whitespace();
                let mut point = [0.; 3];
                for v in &mut point {
                    *v = fields
                        .next()
                        .and_then(|x| x.parse::<f64>().ok())
                        .filter(|x| x.is_finite())
                        .ok_or("GDAL 返回无效坐标")?;
                }
                Ok(point)
            })
            .collect::<Result<Vec<_>, String>>();
        let written = writer
            .join()
            .map_err(|_| "点云写入线程异常".to_owned())
            .and_then(|r| r.map_err(|e| e.to_string()));
        let status = wait.join().map_err(|_| "GDAL 进程等待异常".to_owned())
            .and_then(|result| result.map_err(|e| e.to_string()));
        (written.and(values), status)
    });
    let status = status?;
    if !status.status.success() || !status.stderr.is_empty() {
        return Err(format!(
            "点云坐标转换失败: {}",
            String::from_utf8_lossy(&status.stderr)
        ));
    }
    let values = result?;
    if values
        .iter()
        .any(|p| p.iter().map(|v| v * v).sum::<f64>().sqrt() < 6_000_000.)
    {
        return Err("转换结果距离地心过近，请检查源坐标系".into());
    }
    if values.len() != points.len() {
        return Err("坐标转换失败，输出点数与输入不一致，请检查坐标系及高程基准".into());
    }
    for (vertex, position) in points.iter_mut().zip(values) {
        vertex.position = position;
    }
    Ok(())
}

pub fn inspect(path: &Path, crs: Option<&str>) -> Result<String, String> {
    let source = resolve(path, crs)?;
    let Some(value) = source.as_deref() else {
        return Ok("本地坐标".into());
    };
    if value.starts_with("ENU:") {
        super::mesh::enu_transform(value)?;
    } else if !matches!(value, "EPSG:4326" | "EPSG:4979" | "EPSG:4978") {
        super::two_d::check_crs_override(Some(value))?;
    }
    Ok(value.to_owned())
}
