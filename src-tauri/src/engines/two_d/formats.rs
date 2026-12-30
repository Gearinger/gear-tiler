use super::{execute, metadata_json, tool};
use std::{
    fs,
    io::{BufRead, BufReader},
    path::Path,
    process::Stdio,
};

pub(super) fn vector(
    input: &Path,
    output: &Path,
    format: &str,
    min_zoom: u8,
    max_zoom: u8,
    crs: Option<&str>,
) -> Result<(), String> {
    let mut command = tool("ogr2ogr");
    if let Some(parent) = output.parent() {
        command.env("CPL_TMPDIR", parent);
    }
    let driver = if format == "PMTiles" {
        "PMTiles"
    } else {
        "MVT"
    };
    command
        .args(["-progress", "-f", driver])
        .arg(output)
        .arg(input)
        .args([
            "-dsco",
            &format!("MINZOOM={min_zoom}"),
            "-dsco",
            &format!("MAXZOOM={max_zoom}"),
        ]);
    if driver == "MVT" {
        let container = if format == "MBTiles" {
            "FORMAT=MBTILES"
        } else {
            "FORMAT=DIRECTORY"
        };
        command.args(["-dsco", container]);
    }
    if let Some(value) = crs.filter(|value| !value.trim().is_empty()) {
        command.args(["-s_srs", value]);
    }
    command.args(["-t_srs", "EPSG:3857"]);
    execute(&mut command)
}

pub(super) fn xyz_from_mbtiles(input: &Path, output: &Path) -> Result<(), String> {
    fs::create_dir_all(output).map_err(|e| e.to_string())?;
    let mut child = tool("sqlite3")
        .args(["-batch", "-noheader", "-separator", "|"])
        .arg("-readonly")
        .arg(input)
        .arg("SELECT zoom_level, tile_column, tile_row, hex(tile_data) FROM tiles;")
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let stdout = child.stdout.take().ok_or("无法读取瓦片流")?;
    let extraction: Result<(), String> = (|| {
        for line in BufReader::new(stdout).lines() {
            let line = line.map_err(|e| e.to_string())?;
            let mut fields = line.splitn(4, '|');
            let mut number = || {
                fields
                    .next()
                    .ok_or("缺少瓦片坐标")?
                    .parse::<u32>()
                    .map_err(|_| "瓦片坐标无效")
            };
            let z = number()?;
            let x = number()?;
            let row = number()?;
            let limit = 1u32.checked_shl(z).ok_or("瓦片层级无效")?;
            if row >= limit || x >= limit {
                return Err("瓦片坐标越界".into());
            }
            let y = limit - 1 - row;
            let hex = fields.next().ok_or("缺少瓦片数据")?;
            if hex.len() % 2 != 0 {
                return Err("瓦片十六进制编码无效".into());
            }
            let bytes: Result<Vec<u8>, _> = (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16))
                .collect();
            let bytes = bytes.map_err(|_| "瓦片编码无效")?;
            let directory = output.join(z.to_string()).join(x.to_string());
            fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
            let tile = directory.join(format!("{y}.png"));
            if fs::read(&tile).ok().as_deref() == Some(&bytes) {
                continue;
            }
            let partial = directory.join(format!("{y}.partial"));
            fs::write(&partial, bytes).map_err(|e| e.to_string())?;
            if tile.exists() {
                fs::remove_file(&tile).map_err(|e| e.to_string())?;
            }
            fs::rename(partial, tile).map_err(|e| e.to_string())?;
        }
        Ok(())
    })();
    if extraction.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    extraction?;
    if !status.success() {
        return Err("MBTiles 导出 XYZ 失败".into());
    }
    let metadata = metadata_json(
        tool("sqlite3")
            .args(["-batch", "-json", "-readonly"])
            .arg(input)
            .arg("SELECT name,value FROM metadata;"),
    )?;
    let entries = metadata.as_array().ok_or("MBTiles 元数据无效")?;
    let value = |name: &str| {
        entries
            .iter()
            .find(|entry| entry["name"].as_str() == Some(name))
            .and_then(|entry| entry["value"].as_str())
    };
    let bounds: Result<Vec<_>, _> = value("bounds")
        .ok_or("MBTiles 缺少地理范围")?
        .split(',')
        .map(|value| value.parse::<f64>())
        .collect();
    let bounds = bounds.map_err(|_| "MBTiles 地理范围无效")?;
    if bounds.len() != 4 || bounds.iter().any(|number| !number.is_finite()) {
        return Err("MBTiles 地理范围无效".into());
    }
    let min_zoom = value("minzoom")
        .and_then(|value| value.parse::<u8>().ok())
        .ok_or("MBTiles 最小层级无效")?;
    let max_zoom = value("maxzoom")
        .and_then(|value| value.parse::<u8>().ok())
        .ok_or("MBTiles 最大层级无效")?;
    let document = serde_json::json!({
        "tilejson": "2.2.0",
        "name": value("name").unwrap_or("tiles"),
        "scheme": "xyz",
        "format": "png",
        "bounds": bounds,
        "minzoom": min_zoom,
        "maxzoom": max_zoom,
        "tiles": ["{z}/{x}/{y}.png"]
    });
    let metadata = serde_json::to_vec_pretty(&document).map_err(|error| error.to_string())?;
    fs::write(output.join("metadata.json"), metadata).map_err(|error| error.to_string())?;
    Ok(())
}
