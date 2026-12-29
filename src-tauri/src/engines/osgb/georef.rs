//! Read OSGB georeferencing and derive a local-to-ECEF transform.
use quick_xml::{events::Event, Reader};
use std::{fs, io::Write, path::Path, process::Stdio};

#[derive(Debug)]
struct Metadata {
    srs: String,
    origin: [f64; 3],
}
fn metadata(xml: &str) -> Result<Metadata, String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut srs = None;
    let mut origin = None;
    loop {
        match reader
            .read_event()
            .map_err(|e| format!("metadata.xml 解析失败: {e}"))?
        {
            Event::Start(e) if e.local_name().as_ref() == b"SRS" => {
                if srs.is_some() {
                    return Err("metadata.xml 包含多个 SRS".into());
                }
                srs = Some(
                    reader
                        .read_text(e.name())
                        .map_err(|e| e.to_string())?
                        .into_owned(),
                );
            }
            Event::Start(e) if e.local_name().as_ref() == b"SRSOrigin" => {
                if origin.is_some() {
                    return Err("metadata.xml 包含多个 SRSOrigin".into());
                }
                origin = Some(
                    reader
                        .read_text(e.name())
                        .map_err(|e| e.to_string())?
                        .into_owned(),
                );
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let srs = srs
        .filter(|v| !v.trim().is_empty())
        .ok_or("metadata.xml 缺少 SRS")?;
    let v = origin
        .ok_or("metadata.xml 缺少 SRSOrigin")?
        .split(',')
        .map(|v| {
            v.trim()
                .parse::<f64>()
                .map_err(|_| "SRSOrigin 不是有效数字".to_owned())
        })
        .collect::<Result<Vec<_>, _>>()?;
    let origin: [f64; 3] = v.try_into().map_err(|_| "SRSOrigin 需要三个坐标")?;
    if origin.iter().any(|v| !v.is_finite()) {
        return Err("SRSOrigin 含非有限值".into());
    }
    Ok(Metadata {
        srs: srs.trim().into(),
        origin,
    })
}
fn geographic(lon: f64, lat: f64, height: f64) -> Result<[f64; 16], String> {
    crate::engines::mesh::enu_transform(&format!("ENU:{lon},{lat},{height},0,1")).map(|v| v.0)
}
fn convert_projected(srs: &str, origin: [f64; 3]) -> Result<[f64; 16], String> {
    let mut child = crate::engines::two_d::tool("gdaltransform")
        .args(["-s_srs", srs, "-t_srs", "EPSG:4978"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("无法启动 GDAL 坐标转换: {e}"))?;
    let mut stdin = child.stdin.take().ok_or("无法写入 GDAL 坐标转换")?;
    for point in [
        origin,
        [origin[0] + 1.0, origin[1], origin[2]],
        [origin[0], origin[1] + 1.0, origin[2]],
        [origin[0], origin[1], origin[2] + 1.0],
    ] {
        writeln!(stdin, "{} {} {}", point[0], point[1], point[2]).map_err(|e| e.to_string())?;
    }
    drop(stdin);
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!(
            "OSGB 坐标转换失败: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let points = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|line| {
            line.split_whitespace()
                .take(3)
                .map(str::parse::<f64>)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| "GDAL 输出不是有效坐标".to_owned())
        })
        .collect::<Result<Vec<_>, _>>()?;
    if points.len() != 4
        || points
            .iter()
            .any(|p| p.len() != 3 || p.iter().any(|v| !v.is_finite()))
    {
        return Err("GDAL 未返回四个有效的 ECEF 坐标".into());
    }
    let mut m = [0.0; 16];
    m[15] = 1.0;
    for axis in 0..3 {
        for row in 0..3 {
            m[axis * 4 + row] = points[axis + 1][row] - points[0][row];
        }
        let length = (0..3)
            .map(|row| m[axis * 4 + row].powi(2))
            .sum::<f64>()
            .sqrt();
        if !(0.01..100.0).contains(&length) {
            return Err("OSGB 投影坐标单位不受支持，请检查 metadata.xml".into());
        }
    }
    m[12..15].copy_from_slice(&points[0]);
    Ok(m)
}

pub(super) fn transform(root: &Path) -> Result<Option<[f64; 16]>, String> {
    let file = root.join("metadata.xml");
    if !file.exists() {
        return Ok(None);
    }
    let data = fs::read(&file).map_err(|e| format!("无法读取 metadata.xml: {e}"))?;
    if data.len() > 1024 * 1024 {
        return Err("metadata.xml 过大".into());
    }
    let text = std::str::from_utf8(&data).map_err(|_| "metadata.xml 必须为 UTF-8")?;
    let m = metadata(text)?;
    if m.srs.eq_ignore_ascii_case("EPSG:4978") {
        let mut a = [0.; 16];
        for i in (0..16).step_by(5) {
            a[i] = 1.;
        }
        a[12..15].copy_from_slice(&m.origin);
        return Ok(Some(a));
    }
    if m.srs.eq_ignore_ascii_case("EPSG:4326") {
        return geographic(m.origin[0], m.origin[1], m.origin[2]).map(Some);
    }
    if let Some(v) = m.srs.strip_prefix("ENU:") {
        let coords = v
            .split(',')
            .map(|x| {
                x.trim()
                    .parse::<f64>()
                    .map_err(|_| "ENU 坐标无效".to_owned())
            })
            .collect::<Result<Vec<_>, _>>()?;
        if coords.len() != 2 {
            return Err("ENU 坐标需要纬度、经度".into());
        }
        let mut a = geographic(coords[1], coords[0], 0.)?;
        for row in 0..3 {
            a[12 + row] +=
                a[row] * m.origin[0] + a[4 + row] * m.origin[1] + a[8 + row] * m.origin[2];
        }
        return Ok(Some(a));
    }
    convert_projected(&m.srs, m.origin).map(Some)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_metadata_and_rejects_invalid_origin() {
        let m = metadata(
            "<ModelMetadata><SRS>EPSG:4547</SRS><SRSOrigin>1,2,3</SRSOrigin></ModelMetadata>",
        )
        .unwrap();
        assert_eq!(m.srs, "EPSG:4547");
        assert_eq!(m.origin, [1., 2., 3.]);
        assert!(metadata(
            "<ModelMetadata><SRS>EPSG:1</SRS><SRSOrigin>1,NaN,3</SRSOrigin></ModelMetadata>"
        )
        .is_err());
    }
}
