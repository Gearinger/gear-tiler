#[path = "two_d/formats.rs"]
mod formats;
use formats::{vector, xyz_from_mbtiles};

#[path = "two_d/transparency.rs"]
mod transparency;
use transparency::apply_raster_transparency;

use crate::jobs::RasterTransparency;
use std::{
    fs,
    hash::{Hash, Hasher},
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub(super) use crate::runtime::tool;

fn execute(command: &mut Command) -> Result<(), String> {
    let name = command.get_program().to_string_lossy().into_owned();
    println!(
        "执行 {}",
        Path::new(&name)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
    );
    let result = command
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .map_err(|err| format!("无法运行 {name}: {err}"))?;
    if result.success() {
        Ok(())
    } else {
        Err(format!("{name} 执行失败 ({result})，请查看任务日志。"))
    }
}

fn metadata_json(command: &mut Command) -> Result<serde_json::Value, String> {
    let result = command
        .output()
        .map_err(|error| format!("无法启动数据检查工具: {error}"))?;
    if !result.status.success() {
        return Err(format!(
            "无法解析数据: {}",
            String::from_utf8_lossy(&result.stderr).trim()
        ));
    }
    serde_json::from_slice(&result.stdout).map_err(|error| format!("数据元数据解析失败: {error}"))
}

fn source_metadata(kind: &str, input: &Path) -> Result<serde_json::Value, String> {
    if !input.is_file() {
        return Err("输入文件不存在或无法读取。".into());
    }
    match kind {
        "vector" => {
            // Avoid scanning every vector feature during preflight on large sources.
            metadata_json(
                tool("ogrinfo")
                    .args(["-json", "-so", "-al", "-nocount", "-noextent"])
                    .arg(input),
            )
        }
        "raster" => metadata_json(
            tool("gdalinfo")
                .args(["-json", "-nomd", "-noct", "-norat"])
                .arg(input),
        ),
        _ => Err("数据类型不支持二维元数据检查。".into()),
    }
}

pub(super) fn check_crs_override(crs: Option<&str>) -> Result<Option<&str>, String> {
    let Some(value) = crs.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let checked = tool("gdalsrsinfo")
        .args(["-V", "-o", "PROJJSON", value])
        .output()
        .map_err(|error| format!("无法检查坐标系: {error}"))?;
    if !checked.status.success()
        || !String::from_utf8_lossy(&checked.stdout).contains("Validate Succeeds")
    {
        return Err(format!(
            "无效的源坐标系 {value}: {}",
            String::from_utf8_lossy(&checked.stderr).trim()
        ));
    }
    Ok(Some(value))
}

fn coordinate_label(coordinate_system: &serde_json::Value) -> Option<String> {
    if let Some(authority) = coordinate_system
        .pointer("/projjson/id/authority")
        .and_then(|value| value.as_str())
    {
        let code = &coordinate_system["projjson"]["id"]["code"];
        if !code.is_null() {
            return Some(format!(
                "{authority}:{}",
                code.as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| code.to_string())
            ));
        }
    }
    coordinate_system["wkt"]
        .as_str()
        .filter(|value| !value.trim().is_empty())
        .map(|_| "自定义 CRS".to_owned())
}

fn source_summary(
    kind: &str,
    data: &serde_json::Value,
    override_crs: Option<&str>,
) -> Result<(String, bool), String> {
    if kind == "vector" {
        let layers = data["layers"].as_array().ok_or("未找到矢量图层")?;
        let mut summary = format!("矢量图层: {}", layers.len());
        let mut count = 0usize;
        let mut known = true;
        for layer in layers {
            if let Some(fields) = layer["geometryFields"].as_array() {
                for field in fields {
                    count += 1;
                    let label = coordinate_label(&field["coordinateSystem"]);
                    known &= label.is_some();
                    summary.push_str(&format!(
                        "\n{} ({})：{}",
                        layer["name"].as_str().unwrap_or("未命名图层"),
                        field["type"].as_str().unwrap_or("未知几何类型"),
                        override_crs.or(label.as_deref()).unwrap_or("缺少坐标系统")
                    ));
                }
            }
        }
        if count == 0 {
            return Err("输入中没有可切片的几何图层。".into());
        }
        Ok((summary, known || override_crs.is_some()))
    } else {
        let size = data["size"].as_array().ok_or("无法获取栅格尺寸")?;
        let bands = data["bands"].as_array().ok_or("未找到栅格波段")?;
        if size.len() != 2 || bands.is_empty() {
            return Err("输入中没有可切片的影像像素。".into());
        }
        let label = data
            .pointer("/stac/proj:epsg")
            .and_then(|value| value.as_u64())
            .map(|code| format!("EPSG:{code}"))
            .or_else(|| coordinate_label(&data["coordinateSystem"]))
            .or_else(|| coordinate_label(&data["gcps"]["coordinateSystem"]));
        Ok((
            format!(
                "影像尺寸: {} × {}\n波段: {}\n坐标系统: {}",
                size[0],
                size[1],
                bands.len(),
                override_crs.or(label.as_deref()).unwrap_or("缺少坐标系统")
            ),
            label.is_some() || override_crs.is_some(),
        ))
    }
}

pub fn inspect(kind: &str, input: &Path, crs: Option<&str>) -> Result<String, String> {
    let data = source_metadata(kind, input)?;
    let override_crs = check_crs_override(crs)?;
    let (mut summary, known) = source_summary(kind, &data, override_crs)?;
    if !known {
        summary.push_str("\n缺少源坐标系，请在高级参数中指定 CRS 后再切片。");
    }
    Ok(summary)
}

pub fn raster_profile(input: &Path) -> Result<serde_json::Value, String> {
    raster_profile_with_crs(input, None)
}

fn override_mercator_points(
    data: &serde_json::Value,
    crs: &str,
    width: f64,
    height: f64,
) -> Option<Vec<[f64; 2]>> {
    let transform: Vec<_> = data["geoTransform"]
        .as_array()?
        .iter()
        .map(|value| value.as_f64())
        .collect::<Option<_>>()?;
    if transform.len() != 6 || check_crs_override(Some(crs)).ok().flatten().is_none() {
        return None;
    }
    let mut child = tool("gdaltransform")
        .args(["-s_srs", crs, "-t_srs", "EPSG:3857"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take()?;
    let mut written = true;
    for row in [0.0, height / 2.0, height] {
        for column in [0.0, width / 2.0, width] {
            let x = transform[0] + column * transform[1] + row * transform[2];
            let y = transform[3] + column * transform[4] + row * transform[5];
            written &= writeln!(stdin, "{x} {y}").is_ok();
        }
    }
    drop(stdin);
    let result = child.wait_with_output().ok()?;
    if !written || !result.status.success() {
        return None;
    }
    let points: Vec<_> = String::from_utf8_lossy(&result.stdout)
        .lines()
        .map(|line| {
            let mut values = line.split_whitespace();
            let x = values.next()?.parse::<f64>().ok()?;
            let y = values.next()?.parse::<f64>().ok()?;
            if !x.is_finite() || !y.is_finite() {
                return None;
            }
            Some([x, y])
        })
        .collect::<Option<_>>()?;
    (points.len() == 9).then_some(points)
}

pub fn raster_profile_with_crs(
    input: &Path,
    crs: Option<&str>,
) -> Result<serde_json::Value, String> {
    let data = source_metadata("raster", input)?;
    let bands = data["bands"].as_array().ok_or("无法读取栅格波段信息")?;
    let descriptions: Vec<_> = bands
        .iter()
        .enumerate()
        .map(|(index, band)| {
            serde_json::json!({
                "band": index + 1,
                "type": band["type"],
                "colorInterpretation": band["colorInterpretation"],
                "noDataValue": band["noDataValue"]
            })
        })
        .collect();
    let size = data["size"].as_array().ok_or("无法获取栅格尺寸")?;
    let dimensions = size
        .first()
        .and_then(|value| value.as_f64())
        .zip(size.get(1).and_then(|value| value.as_f64()));
    let zooms = dimensions.and_then(|(width, height)| {
        let override_crs = crs.map(str::trim).filter(|value| !value.is_empty());
        let mut points: Vec<[f64; 2]> = if let Some(crs) = override_crs {
            override_mercator_points(&data, crs, width, height)?
        } else {
            let radius = 6_378_137.0;
            data.pointer("/wgs84Extent/coordinates/0")?
                .as_array()?
                .iter()
                .map(|point| {
                    let lon = point[0].as_f64()?;
                    let lat = point[1].as_f64()?.clamp(-85.051_128_78, 85.051_128_78);
                    let x = radius * lon.to_radians();
                    let y = radius
                        * ((std::f64::consts::FRAC_PI_4 + lat.to_radians() / 2.0).tan()).ln();
                    Some([x, y])
                })
                .collect::<Option<_>>()?
        };
        let mut bounds = [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ];
        let world = 40_075_016.685_578_49_f64;
        // A local image crossing the antimeridian can have points near both map edges.
        if points.iter().all(|point| point[0].abs() > world * 0.4)
            && points.iter().any(|point| point[0] > 0.0)
            && points.iter().any(|point| point[0] < 0.0)
        {
            for point in &mut points {
                if point[0] < 0.0 {
                    point[0] += world;
                }
            }
        }
        for [x, y] in points {
            bounds[0] = bounds[0].min(x);
            bounds[1] = bounds[1].min(y);
            bounds[2] = bounds[2].max(x);
            bounds[3] = bounds[3].max(y);
        }
        let resolution = ((bounds[2] - bounds[0]) / width).max((bounds[3] - bounds[1]) / height);
        if !resolution.is_finite() || resolution <= 0.0 {
            return None;
        }
        let max_zoom = (156_543.033_928_040_97 / resolution)
            .log2()
            .round()
            .clamp(0.0, 22.0) as u8;
        let pyramid_levels = (width.max(height) / 256.0).log2().ceil().clamp(0.0, 22.0) as u8;
        Some((max_zoom.saturating_sub(pyramid_levels), max_zoom))
    });
    Ok(serde_json::json!({
        "bands": descriptions,
        "size": size,
        "suggestedBands": select_raster_bands(&data, None)?,
        "suggestedMinZoom": zooms.map(|(min,_)| min),
        "suggestedMaxZoom": zooms.map(|(_,max)| max)
    }))
}

fn select_raster_bands(
    metadata: &serde_json::Value,
    requested: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    let bands = metadata["bands"].as_array().ok_or("无法检查栅格波段")?;
    if bands.is_empty() {
        return Err("影像没有可切片波段。".into());
    }
    if let Some(indices) = requested {
        if !(1..=4).contains(&indices.len()) {
            return Err("显示波段应配置 1、2、3 或 4 个波段。".into());
        }
        let mut selected = Vec::new();
        for &index in indices {
            if index == 0 || usize::from(index) > bands.len() {
                return Err(format!(
                    "影像波段编号 {index} 超出 1–{} 范围。",
                    bands.len()
                ));
            }
            if selected.contains(&index) {
                return Err(format!("影像波段编号 {index} 重复。"));
            }
            selected.push(index);
        }
        return Ok(selected);
    }
    let role = |name: &str| {
        bands
            .iter()
            .position(|band| band["colorInterpretation"].as_str() == Some(name))
            .and_then(|index| u8::try_from(index + 1).ok())
    };
    let alpha = role("Alpha");
    if let (Some(red), Some(green), Some(blue)) = (role("Red"), role("Green"), role("Blue")) {
        return Ok([Some(red), Some(green), Some(blue), alpha]
            .into_iter()
            .flatten()
            .collect());
    }
    if let Some(gray) = role("Gray").or_else(|| role("Palette")) {
        if role("Palette") == Some(gray) {
            return Ok(vec![gray]);
        }
        return Ok([Some(gray), alpha].into_iter().flatten().collect());
    }
    // Undefined or multispectral bands are never inferred to be alpha.
    let mut visible: Vec<u8> = (1..=bands.len().min(255) as u8)
        .filter(|index| Some(*index) != alpha)
        .take(3)
        .collect();
    if visible.len() == 2 {
        visible.truncate(1);
    }
    if visible.is_empty() {
        return Err("未找到可显示的颜色或灰度波段。".into());
    }
    if let Some(index) = alpha {
        visible.push(index);
    }
    Ok(visible)
}

fn valid_byte_nodata(band: &serde_json::Value) -> bool {
    band["noDataValue"].as_f64().is_some_and(|value| {
        value.is_finite() && (0.0..=255.0).contains(&value) && value.fract() == 0.0
    })
}

fn display_raster(
    input: &Path,
    staging: &Path,
    metadata: &serde_json::Value,
    selected: &[u8],
) -> Result<PathBuf, String> {
    let bands = metadata["bands"].as_array().ok_or("无法检查栅格波段")?;
    let chosen: Vec<_> = selected
        .iter()
        .map(|&index| &bands[usize::from(index) - 1])
        .collect();
    let roles: &[&str] = match selected.len() {
        1 => &["Gray"],
        2 => &["Gray", "Alpha"],
        3 => &["Red", "Green", "Blue"],
        4 => &["Red", "Green", "Blue", "Alpha"],
        _ => return Err("显示波段数量无效。".into()),
    };
    let palette =
        selected.len() == 1 && chosen[0]["colorInterpretation"].as_str() == Some("Palette");
    let non_byte = chosen
        .iter()
        .any(|band| band["type"].as_str() != Some("Byte"));
    let invalid_byte_nodata = chosen.iter().any(|band| {
        band["type"].as_str() == Some("Byte")
            && !band["noDataValue"].is_null()
            && !valid_byte_nodata(band)
    });
    let ordered = selected.len() == bands.len()
        && selected
            .iter()
            .enumerate()
            .all(|(position, index)| usize::from(*index) == position + 1);
    let matching_roles = chosen
        .iter()
        .zip(roles.iter())
        .all(|(band, role)| band["colorInterpretation"].as_str() == Some(*role));
    if !palette && !non_byte && ordered && matching_roles && !invalid_byte_nodata {
        return Ok(input.to_path_buf());
    }
    let output = staging.join("display.vrt");
    if output.is_file() {
        fs::remove_file(&output).map_err(|error| error.to_string())?;
    }
    let mut command = tool("gdal_translate");
    command.args(["-of", "VRT", "-ot", "Byte"]);
    for index in selected {
        command.args(["-b", &index.to_string()]);
    }
    if !palette {
        command.args([
            "-colorinterp",
            &roles
                .iter()
                .map(|role| role.to_ascii_lowercase())
                .collect::<Vec<_>>()
                .join(","),
        ]);
    }
    if palette {
        command.args(["-expand", "rgba"]);
    } else if non_byte {
        // Only scan approximate statistics for high-bit-depth display data; Byte imagery is unchanged.
        // Disable PAM here to avoid altering source files during the statistics read.
        let stats = metadata_json(
            tool("gdalinfo")
                .env("GDAL_PAM_ENABLED", "NO")
                .args(["-json", "-approx_stats", "-nomd", "-noct", "-norat"])
                .arg(input),
        )?;
        let statistics = stats["bands"].as_array().ok_or("无法读取栅格波段统计")?;
        for (index, &source_index) in selected.iter().enumerate() {
            let band = &statistics[usize::from(source_index) - 1];
            let number = index + 1;
            let mut min = band["minimum"]
                .as_f64()
                .filter(|value| value.is_finite())
                .ok_or("栅格波段最小值无效")?;
            let mut max = band["maximum"]
                .as_f64()
                .filter(|value| value.is_finite())
                .ok_or("栅格波段最大值无效")?;
            if min == max {
                min -= 0.5;
                max += 0.5;
            }
            let is_alpha = roles[index] == "Alpha";
            let (dest_min, dest_max) = if is_alpha { ("0", "255") } else { ("1", "254") };
            if is_alpha {
                min = 0.0;
                max = match band["type"].as_str().unwrap_or_default() {
                    "Byte" => 255.0,
                    "UInt16" => 65535.0,
                    "UInt32" => 4294967295.0,
                    "Int16" => 32767.0,
                    "Int32" => 2147483647.0,
                    _ if max <= 1.0 => 1.0,
                    _ if max <= 255.0 => 255.0,
                    _ => max,
                };
            }
            // Keep zero reserved for NoData; clip values outside approximate source statistics.
            command.args([
                &format!("-scale_{number}"),
                &min.to_string(),
                &max.to_string(),
                dest_min,
                dest_max,
                &format!("-exponent_{number}"),
                "1",
            ]);
        }
        command.args(["-a_nodata", "0"]);
    }
    // Byte GeoTIFFs can contain impossible NoData tags such as -10000. Letting
    // GDAL clamp such tags to 0 would incorrectly turn valid black pixels transparent.
    if invalid_byte_nodata && !non_byte {
        command.args(["-a_nodata", "none"]);
    }
    execute(command.arg(input).arg(&output))?;
    eprintln!("已建立 8 位影像显示 VRT，原始 GeoTIFF 未修改。");
    Ok(output)
}

fn warp_raster_level(
    input: &Path,
    output: &Path,
    staging: &Path,
    zoom: u8,
    crs: Option<&str>,
    resampling: &str,
) -> Result<(), String> {
    let resolution =
        (40_075_016.685_578_49_f64 / (256.0 * 2_f64.powi(i32::from(zoom)))).to_string();
    let mut command = tool("gdalwarp");
    command.env("CPL_TMPDIR", staging);
    command.args([
        "-of",
        "MBTiles",
        "-t_srs",
        "EPSG:3857",
        "-tr",
        &resolution,
        &resolution,
        "-tap",
        "-r",
        resampling,
        "-ot",
        "Byte",
        "-dstalpha",
        "-co",
        "TILE_FORMAT=PNG",
        "-wm",
        "256",
    ]);
    if let Some(value) = crs {
        command.args(["-s_srs", value]);
    }
    execute(command.arg(input).arg(output))
}

fn raster_levels(mbtiles: &Path) -> Result<Vec<u8>, String> {
    let result = tool("sqlite3")
        .args(["-batch", "-noheader", "-readonly"])
        .arg(mbtiles)
        .arg("SELECT DISTINCT zoom_level FROM tiles ORDER BY zoom_level;")
        .output()
        .map_err(|error| error.to_string())?;
    if !result.status.success() {
        return Err(format!(
            "切片层级查询失败: {}",
            String::from_utf8_lossy(&result.stderr)
        ));
    }
    String::from_utf8_lossy(&result.stdout)
        .lines()
        .map(|line| {
            line.trim()
                .parse::<u8>()
                .map_err(|_| "切片层级无效".to_string())
        })
        .collect()
}

fn merge_raster_level(destination: &Path, source: &Path) -> Result<(), String> {
    let source = source.to_string_lossy().replace('\'', "''");
    let sql = format!("ATTACH DATABASE '{source}' AS extra; BEGIN; INSERT OR REPLACE INTO tiles(zoom_level,tile_column,tile_row,tile_data) SELECT zoom_level,tile_column,tile_row,tile_data FROM extra.tiles; COMMIT; DETACH DATABASE extra;");
    execute(
        tool("sqlite3")
            .args(["-batch", "-bail"])
            .arg(destination)
            .arg(sql),
    )
}

fn raster(
    input: &Path,
    output: &Path,
    staging: &Path,
    format: &str,
    min_zoom: u8,
    max_zoom: u8,
    crs: Option<&str>,
    metadata: &serde_json::Value,
    bands: &[u8],
    transparency: Option<&RasterTransparency>,
) -> Result<(), String> {
    let mbtiles = if format == "XYZ" {
        staging.join("intermediate.mbtiles")
    } else {
        output.to_path_buf()
    };
    let warped = staging.join("warp-complete");
    let pyramid = staging.join("pyramid-complete");
    let transparent = staging.join("transparency-complete");
    let completed = |path: &Path| fs::read(path).is_ok_and(|data| data == b"complete");
    let healthy = mbtiles.is_file()
        && tool("sqlite3")
            .args(["-batch", "-bail", "-noheader"])
            .arg(&mbtiles)
            .arg("PRAGMA quick_check;")
            .output()
            .is_ok_and(|result| {
                result.status.success() && String::from_utf8_lossy(&result.stdout).trim() == "ok"
            });
    if !completed(&warped) || !healthy {
        for path in [&mbtiles, &warped, &pyramid, &transparent] {
            if path.exists() {
                fs::remove_file(path).map_err(|e| e.to_string())?;
            }
        }
        for suffix in ["-journal", "-wal", "-shm"] {
            let mut name = mbtiles.as_os_str().to_os_string();
            name.push(suffix);
            let path = PathBuf::from(name);
            if path.exists() {
                fs::remove_file(path).map_err(|e| e.to_string())?;
            }
        }
        let display = display_raster(input, staging, metadata, bands)?;
        warp_raster_level(&display, &mbtiles, staging, max_zoom, crs, "bilinear")?;
        fs::write(&warped, "complete").map_err(|e| e.to_string())?;
    }
    if !completed(&pyramid) {
        if transparent.exists() {
            fs::remove_file(&transparent).map_err(|error| error.to_string())?;
        }
        if min_zoom < max_zoom {
            let mut overviews = tool("gdaladdo");
            overviews.args(["-r", "average"]).arg(&mbtiles);
            for offset in 1..=(max_zoom - min_zoom) {
                overviews.arg((1u32 << offset).to_string());
            }
            execute(&mut overviews)?;
        }
        // GDAL's overview builder can omit useful lower zoom levels for a very small local image.
        // Process such missing levels individually rather than reject otherwise valid results.
        let existing = raster_levels(&mbtiles)?;
        let missing: Vec<_> = (min_zoom..=max_zoom)
            .filter(|zoom| !existing.contains(zoom))
            .collect();
        if !missing.is_empty() {
            let display = display_raster(input, staging, metadata, bands)?;
            let additional = staging.join("level.mbtiles");
            for zoom in missing {
                if additional.exists() {
                    fs::remove_file(&additional).map_err(|error| error.to_string())?;
                }
                warp_raster_level(&display, &additional, staging, zoom, crs, "average")?;
                merge_raster_level(&mbtiles, &additional)?;
            }
            if additional.exists() {
                fs::remove_file(&additional).map_err(|error| error.to_string())?;
            }
        }
        let levels = raster_levels(&mbtiles)?;
        let first = levels.first().ok_or("切片范围内没有有效像素")?;
        let last = levels.last().ok_or("切片范围内没有有效像素")?;
        if *first < min_zoom || *last > max_zoom {
            return Err("切片层级超出请求范围".into());
        }
        if *first != min_zoom || *last != max_zoom {
            eprintln!("影像在部分层级覆盖不足一个有效像素；实际有效层级 {first}–{last}，请求范围 {min_zoom}–{max_zoom}。");
        }
        execute(tool("sqlite3").args(["-batch", "-bail"]).arg(&mbtiles).arg(format!("BEGIN; UPDATE metadata SET value='{first}' WHERE name='minzoom'; UPDATE metadata SET value='{last}' WHERE name='maxzoom'; COMMIT;")))?;
        fs::write(&pyramid, "complete").map_err(|e| e.to_string())?;
    }
    if let Some(transparency) = transparency {
        if !completed(&transparent) {
            apply_raster_transparency(&mbtiles, transparency)?;
            fs::write(&transparent, "complete").map_err(|error| error.to_string())?;
        }
    }
    if format == "XYZ" {
        xyz_from_mbtiles(&mbtiles, output)?;
    }
    Ok(())
}

fn fingerprint(
    input: &Path,
    output: &Path,
    format: &str,
    min_zoom: u8,
    max_zoom: u8,
    crs: Option<&str>,
    bands: &[u8],
    transparency: Option<&RasterTransparency>,
) -> Result<u64, String> {
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    if transparency.is_some() {
        "gear-2d-v3"
    } else {
        "gear-2d-v2"
    }
    .hash(&mut hash);
    let input = input.canonicalize().map_err(|e| e.to_string())?;
    input.hash(&mut hash);
    let metadata = input.metadata().map_err(|e| e.to_string())?;
    metadata.len().hash(&mut hash);
    for suffix in [".aux.xml", ".ovr", ".msk"] {
        let mut name = input.as_os_str().to_os_string();
        name.push(suffix);
        if let Ok(metadata) = Path::new(&name).metadata() {
            suffix.hash(&mut hash);
            metadata.len().hash(&mut hash);
            metadata
                .modified()
                .map_err(|e| e.to_string())?
                .hash(&mut hash);
        }
    }
    metadata
        .modified()
        .map_err(|e| e.to_string())?
        .hash(&mut hash);
    output.hash(&mut hash);
    format.hash(&mut hash);
    min_zoom.hash(&mut hash);
    max_zoom.hash(&mut hash);
    crs.hash(&mut hash);
    bands.hash(&mut hash);
    if let Some(value) = transparency {
        (value.rgb, value.tolerance).hash(&mut hash);
    }
    Ok(hash.finish())
}

// Windows releases the named mutex if the worker exits or is forcibly stopped.
#[cfg(windows)]
struct StageLock(isize);

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn CreateMutexW(attributes: usize, initial_owner: i32, name: *const u16) -> isize;
    fn WaitForSingleObject(handle: isize, timeout: u32) -> u32;
    fn ReleaseMutex(handle: isize) -> i32;
    fn CloseHandle(handle: isize) -> i32;
}

#[cfg(windows)]
impl StageLock {
    fn acquire(key: u64) -> Result<Self, String> {
        let name: Vec<_> = format!("Local\\GearTilerRaster-{key:016x}\0")
            .encode_utf16()
            .collect();
        let handle = unsafe { CreateMutexW(0, 0, name.as_ptr()) };
        if handle == 0 {
            return Err("无法创建切片暂存锁".into());
        }
        let status = unsafe { WaitForSingleObject(handle, 0) };
        if matches!(status, 0 | 128) {
            Ok(Self(handle))
        } else {
            unsafe {
                CloseHandle(handle);
            }
            Err("相同输入及输出的切片正在执行".into())
        }
    }
}

#[cfg(windows)]
impl Drop for StageLock {
    fn drop(&mut self) {
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}

pub fn run(
    kind: &str,
    input: &Path,
    output: &Path,
    format: &str,
    min_zoom: u8,
    max_zoom: u8,
    crs: Option<&str>,
) -> Result<String, String> {
    run_with_bands(kind, input, output, format, min_zoom, max_zoom, crs, None)
}

pub fn run_with_bands(
    kind: &str,
    input: &Path,
    output: &Path,
    format: &str,
    min_zoom: u8,
    max_zoom: u8,
    crs: Option<&str>,
    requested_bands: Option<&[u8]>,
) -> Result<String, String> {
    run_with_raster_options(
        kind,
        input,
        output,
        format,
        min_zoom,
        max_zoom,
        crs,
        requested_bands,
        None,
    )
}

pub fn run_with_raster_options(
    kind: &str,
    input: &Path,
    output: &Path,
    format: &str,
    min_zoom: u8,
    max_zoom: u8,
    crs: Option<&str>,
    requested_bands: Option<&[u8]>,
    transparency: Option<&RasterTransparency>,
) -> Result<String, String> {
    if min_zoom > max_zoom || max_zoom > 22 {
        return Err("切片层级须满足 0 ≤ 最小层级 ≤ 最大层级 ≤ 22。".into());
    }
    if !matches!(
        (kind, format),
        ("vector", "MVT" | "MBTiles" | "PMTiles") | ("raster", "XYZ" | "MBTiles")
    ) {
        return Err("数据类型或输出格式不支持。".into());
    }
    let data = source_metadata(kind, input)?;
    let bands = if kind == "raster" {
        select_raster_bands(&data, requested_bands)?
    } else {
        if requested_bands.is_some() || transparency.is_some() {
            return Err("显示波段与透明色参数仅适用于栅格切片。".into());
        }
        Vec::new()
    };
    let crs = check_crs_override(crs)?;
    let (_, known_crs) = source_summary(kind, &data, crs)?;
    if !known_crs {
        return Err("源数据没有坐标系统，请指定源 CRS 后重试。".into());
    }
    if output.exists() {
        return Err("目标已存在，请选择新的输出路径。".into());
    }
    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let key = fingerprint(
        input,
        &parent
            .canonicalize()
            .map_err(|e| e.to_string())?
            .join(output.file_name().ok_or("输出文件名为空")?),
        format,
        min_zoom,
        max_zoom,
        crs,
        &bands,
        transparency,
    )?;
    #[cfg(windows)]
    let _stage_lock = StageLock::acquire(key)?;
    if output.exists() {
        return Err("目标已存在，请选择新的输出路径。".into());
    }
    let staging = parent.join(format!(".gear-{kind}-{key:016x}"));
    let owner = staging.join("owner");
    #[cfg(not(windows))]
    let _stage_lock = {
        fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
        let lock = fs::File::open(&staging).map_err(|e| e.to_string())?;
        lock.try_lock().map_err(|e| format!("无法锁定切片暂存目录: {e}"))?;
        lock
    };
    if owner.exists() {
        if fs::read_to_string(&owner).ok().as_deref() != Some(&format!("{key:016x}")) {
            return Err("暂存目录存在但不属于此任务".into());
        }
    } else {
        #[cfg(windows)]
        fs::create_dir(&staging).map_err(|e| e.to_string())?;
        #[cfg(not(windows))]
        if staging.read_dir().map_err(|e| e.to_string())?.next().is_some() {
            return Err("暂存目录存在但不属于此任务".into());
        }
        fs::write(&owner, format!("{key:016x}")).map_err(|e| e.to_string())?;
    }
    let name = match format {
        "MBTiles" => "tiles.mbtiles",
        "PMTiles" => "tiles.pmtiles",
        _ => "tiles",
    };
    let staged = staging.join(name);
    let result = if kind == "vector" {
        if staged.is_dir() {
            fs::remove_dir_all(&staged).map_err(|e| e.to_string())?;
        }
        if staged.is_file() {
            fs::remove_file(&staged).map_err(|e| e.to_string())?;
        }
        vector(input, &staged, format, min_zoom, max_zoom, crs)
    } else {
        raster(
            input,
            &staged,
            &staging,
            format,
            min_zoom,
            max_zoom,
            crs,
            &data,
            &bands,
            transparency,
        )
    };
    // The intermediate directory is private to this invocation, and incomplete outputs are never published.
    let result =
        result.and_then(|()| fs::rename(&staged, output).map_err(|e| format!("发布成果失败: {e}")));
    if result.is_ok() || kind == "vector" {
        let _ = fs::remove_dir_all(&staging);
    }
    result?;
    Ok(format!("切片完成: {}", output.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn undefined_fourth_band_is_not_automatically_alpha() {
        let metadata = json!({"bands": [
            {"colorInterpretation":"Red","type":"Byte","noDataValue":-10000},
            {"colorInterpretation":"Green","type":"Byte","noDataValue":-10000},
            {"colorInterpretation":"Blue","type":"Byte","noDataValue":-10000},
            {"colorInterpretation":"Undefined","type":"Byte","noDataValue":-10000}
        ]});
        assert_eq!(select_raster_bands(&metadata, None).unwrap(), [1, 2, 3]);
        assert_eq!(
            select_raster_bands(&metadata, Some(&[4, 2, 1])).unwrap(),
            [4, 2, 1]
        );
        assert_eq!(
            select_raster_bands(&metadata, Some(&[1, 2, 3, 4])).unwrap(),
            [1, 2, 3, 4]
        );
        assert!(!valid_byte_nodata(&metadata["bands"][0]));
        assert!(select_raster_bands(&metadata, Some(&[1, 1, 2])).is_err());
        assert!(select_raster_bands(&metadata, Some(&[1, 2, 5])).is_err());
    }

    #[test]
    fn actual_alpha_is_retained_in_rgb_order() {
        let metadata = json!({"bands": [
            {"colorInterpretation":"Blue"}, {"colorInterpretation":"Green"},
            {"colorInterpretation":"Red"}, {"colorInterpretation":"Alpha"}
        ]});
        assert_eq!(select_raster_bands(&metadata, None).unwrap(), [3, 2, 1, 4]);
    }
}
