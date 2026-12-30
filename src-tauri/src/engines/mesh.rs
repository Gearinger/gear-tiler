//! Local mesh conversion to a 3D Tiles 1.1 tileset.
#[path = "fbx_loader.rs"]
mod fbx_loader;
#[path = "gltf_loader.rs"]
mod gltf_loader;
mod lod;
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
};

fn io_error(error: std::io::Error) -> String {
    error.to_string()
}

fn bounds(points: &[[f32; 3]]) -> Result<([f32; 3], [f32; 3]), String> {
    let first = *points.first().ok_or("模型没有顶点")?;
    let mut min = first;
    let mut max = first;
    for point in points {
        for axis in 0..3 {
            if !point[axis].is_finite() {
                return Err("模型含无效坐标".into());
            }
            min[axis] = min[axis].min(point[axis]);
            max[axis] = max[axis].max(point[axis]);
        }
    }
    Ok((min, max))
}

fn create_obj(path: &Path) -> Result<(Vec<u8>, [f32; 3], [f32; 3]), String> {
    let reader = BufReader::new(fs::File::open(path).map_err(io_error)?);
    let mut positions = Vec::new();
    let mut indices = Vec::<u32>::new();
    for line in reader.lines() {
        let line = line.map_err(io_error)?;
        let mut fields = line.split_whitespace();
        match fields.next() {
            Some("v") => {
                let mut position = [0f32; 3];
                for value in &mut position {
                    *value = fields
                        .next()
                        .ok_or("OBJ 顶点缺少坐标")?
                        .parse()
                        .map_err(|_| "无效 OBJ 顶点坐标")?;
                }
                positions.push(position);
            }
            Some("f") => {
                let mut face = Vec::new();
                for field in fields.take_while(|field| !field.starts_with('#')) {
                    let raw: i64 = field
                        .split('/')
                        .next()
                        .unwrap_or_default()
                        .parse()
                        .map_err(|_| "无效 OBJ 面索引")?;
                    let index = if raw < 0 {
                        positions.len() as i64 + raw
                    } else {
                        raw - 1
                    };
                    if index < 0 || index >= positions.len() as i64 || index > u32::MAX as i64 {
                        return Err("OBJ 面索引越界".into());
                    }
                    face.push(index as u32);
                }
                if face.len() < 3 {
                    return Err("OBJ 面至少需要三个顶点".into());
                }
                // Convex polygon fan triangulation.
                for index in 1..face.len() - 1 {
                    indices.extend([face[0], face[index], face[index + 1]]);
                }
            }
            Some("mtllib" | "usemtl") => {
                return Err("当前 OBJ 转换器仅支持无材质几何模型，带材质模型请使用 GLB".into())
            }
            _ => {}
        }
    }
    if indices.is_empty() {
        return Err("OBJ 没有面".into());
    }
    let (min, max) = bounds(&positions)?;
    let mut payload = Vec::new();
    for point in &positions {
        for value in point {
            payload.extend(value.to_le_bytes());
        }
    }
    let position_length = payload.len();
    for value in &indices {
        payload.extend(value.to_le_bytes());
    }
    let document = json!({
        "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0},"indices":1,"mode":4}]}],
        "buffers":[{"byteLength":payload.len()}],
        "bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":position_length,"target":34962},{"buffer":0,"byteOffset":position_length,"byteLength":indices.len()*4,"target":34963}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":positions.len(),"type":"VEC3","min":min,"max":max},{"bufferView":1,"componentType":5125,"count":indices.len(),"type":"SCALAR"}]
    });
    Ok((make_glb(&document, &payload)?, min, max))
}

pub(super) fn make_glb(document: &Value, payload: &[u8]) -> Result<Vec<u8>, String> {
    let mut json_bytes = serde_json::to_vec(document).map_err(|e| e.to_string())?;
    while json_bytes.len() % 4 != 0 {
        json_bytes.push(b' ');
    }
    let mut binary = payload.to_vec();
    while binary.len() % 4 != 0 {
        binary.push(0);
    }
    let size: u32 = (28usize + json_bytes.len() + binary.len())
        .try_into()
        .map_err(|_| "模型超过 GLB 文件大小限制")?;
    let mut glb = Vec::with_capacity(size as usize);
    for value in [0x46546c67u32, 2, size, json_bytes.len() as u32, 0x4e4f534a] {
        glb.extend(value.to_le_bytes());
    }
    glb.extend(json_bytes);
    glb.extend((binary.len() as u32).to_le_bytes());
    glb.extend(0x004e4942u32.to_le_bytes());
    glb.extend(binary);
    Ok(glb)
}

#[cfg(test)]
fn read_glb(input: &Path) -> Result<(Vec<u8>, Value), String> {
    let bytes = fs::read(input).map_err(io_error)?;
    gltf::Gltf::from_slice(&bytes).map_err(|error| error.to_string())?;
    let length = u32::from_le_bytes(bytes[12..16].try_into().map_err(|_| "无效 GLB")?) as usize;
    let document = serde_json::from_slice(bytes.get(20..20 + length).ok_or("无效 GLB")?)
        .map_err(|error| error.to_string())?;
    Ok((bytes, document))
}

#[cfg(test)]
fn upgrade_b3dm(file: &Path, z_up: bool) -> Result<(), String> {
    let data = fs::read(file).map_err(io_error)?;
    if data.len() < 28 || &data[..4] != b"b3dm" {
        return Err("B3DM 文件头无效".into());
    }
    let u32_at =
        |offset: usize| u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap()) as usize;
    let (feature_json, feature_binary, batch_json, batch_binary) =
        (u32_at(12), u32_at(16), u32_at(20), u32_at(24));
    let glb_start = 28usize
        .checked_add(feature_json)
        .and_then(|x| x.checked_add(feature_binary))
        .and_then(|x| x.checked_add(batch_json))
        .and_then(|x| x.checked_add(batch_binary))
        .filter(|&x| x + 20 <= data.len())
        .ok_or("B3DM 长度错误")?;
    let feature: Value =
        serde_json::from_slice(&data[28..28 + feature_json]).map_err(|error| error.to_string())?;
    if feature.get("RTC_CENTER").is_some() || feature_binary != 0 || batch_binary != 0 {
        return Err("B3DM RTC 或二进制批次属性尚未迁移，不能安全转换为 1.1".into());
    }
    let batch = if batch_json != 0 {
        let start = 28 + feature_json + feature_binary;
        let batch: Value = serde_json::from_slice(&data[start..start + batch_json])
            .map_err(|error| error.to_string())?;
        Some(batch)
    } else {
        None
    };
    let glb = &data[glb_start..];
    if &glb[..4] != b"glTF" || glb[4..8] != [2, 0, 0, 0] {
        return Err("B3DM 内嵌 GLB 无效".into());
    }
    let json_size = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let end = 20usize
        .checked_add(json_size)
        .filter(|&end| end + 8 <= glb.len())
        .ok_or("GLB JSON 长度无效")?;
    let mut doc: Value = serde_json::from_slice(&glb[20..end]).map_err(|e| e.to_string())?;
    let bin_size = u32::from_le_bytes(glb[end..end + 4].try_into().unwrap()) as usize;
    if &glb[end + 4..end + 8] != b"BIN\0" || bin_size > glb.len() - end - 8 {
        return Err("GLB 二进制块无效".into());
    }
    // Preserve legacy Z-up geometry under glTF's standard Y-up convention.
    if z_up {
        let scene_children: Vec<Value> = doc["scenes"]
            .as_array()
            .ok_or("GLB 缺少场景")?
            .iter()
            .map(|scene| scene["nodes"].clone())
            .collect();
        for (index, children) in scene_children.into_iter().enumerate() {
            let nodes = doc["nodes"].as_array_mut().ok_or("GLB 缺少节点")?;
            let wrapper = nodes.len();
            nodes.push(json!({"children":children,"rotation":[-std::f64::consts::FRAC_1_SQRT_2,0,0,std::f64::consts::FRAC_1_SQRT_2]}));
            doc["scenes"][index]["nodes"] = json!([wrapper]);
        }
    }
    let mut has_feature_ids = false;
    let batch_count = feature["BATCH_LENGTH"]
        .as_u64()
        .ok_or("B3DM 缺少 BATCH_LENGTH")?;
    if let Some(meshes) = doc.get_mut("meshes").and_then(Value::as_array_mut) {
        for mesh in meshes {
            if let Some(primitives) = mesh["primitives"].as_array_mut() {
                for primitive in primitives {
                    let attrs = primitive["attributes"]
                        .as_object_mut()
                        .ok_or("GLB primitive 缺少属性")?;
                    if let Some(accessor) = attrs.remove("_BATCHID") {
                        attrs.insert("_FEATURE_ID_0".into(), accessor);
                        if let Some(draco_attributes) = primitive
                            .pointer_mut("/extensions/KHR_draco_mesh_compression/attributes")
                            .and_then(Value::as_object_mut)
                        {
                            if let Some(attribute) = draco_attributes.remove("_BATCHID") {
                                draco_attributes.insert("_FEATURE_ID_0".into(), attribute);
                            }
                        }
                        primitive["extensions"]["EXT_mesh_features"] =
                            json!({"featureIds":[{"featureCount":batch_count,"attribute":0}]});
                        has_feature_ids = true;
                    } else if batch_count > 1 {
                        return Err("B3DM 多个批次缺少批次索引，无法无损迁移".into());
                    }
                }
            }
        }
    }
    if has_feature_ids {
        if doc.get("extensionsUsed").is_none() {
            doc["extensionsUsed"] = json!([]);
        }
        let extensions = doc["extensionsUsed"]
            .as_array_mut()
            .ok_or("无效 GLB 扩展声明")?;
        if !extensions.iter().any(|entry| entry == "EXT_mesh_features") {
            extensions.push(json!("EXT_mesh_features"));
        }
    }
    // Preserve source feature properties even where their legacy types cannot
    // be represented as a typed EXT_structural_metadata property table.
    if let Some(batch) = batch {
        doc["extras"]["gearLegacyBatchTable"] = batch;
    }
    doc["extras"]["gearLegacyFeatureTable"] = feature;
    fs::write(
        file.with_extension("glb"),
        make_glb(&doc, &glb[end + 8..end + 8 + bin_size])?,
    )
    .map_err(io_error)
}

#[cfg(test)]
fn upgrade_node(node: &mut Value, directory: &Path, z_up: bool) -> Result<(), String> {
    if let Some(uri) = node["content"]["uri"].as_str().map(str::to_owned) {
        let relative = Path::new(&uri);
        if relative.is_absolute()
            || relative.components().any(|c| {
                matches!(
                    c,
                    std::path::Component::ParentDir
                        | std::path::Component::Prefix(_)
                        | std::path::Component::RootDir
                )
            })
        {
            return Err("tileset 包含非本地内容 URI".into());
        }
        let file = directory.join(relative);
        match file.extension().and_then(|extension| extension.to_str()) {
            Some("b3dm") => {
                upgrade_b3dm(&file, z_up)?;
                node["content"]["uri"] =
                    json!(uri.strip_suffix(".b3dm").unwrap().to_owned() + ".glb");
            }
            Some("json") => upgrade_tileset(&file)?,
            _ => return Err(format!("尚不支持迁移瓦片：{uri}")),
        }
    }
    if let Some(children) = node.get_mut("children").and_then(Value::as_array_mut) {
        for child in children {
            upgrade_node(child, directory, z_up)?;
        }
    }
    Ok(())
}

#[cfg(test)]
fn upgrade_tileset(file: &Path) -> Result<(), String> {
    let mut doc: Value =
        serde_json::from_slice(&fs::read(file).map_err(io_error)?).map_err(|e| e.to_string())?;
    if doc["asset"]["version"] == "1.1" {
        return Ok(());
    }
    if doc["asset"]["version"] != "1.0" {
        return Err("不支持的 tileset 版本".into());
    }
    let z_up = doc["asset"]["gltfUpAxis"] == "Z";
    upgrade_node(
        &mut doc["root"],
        file.parent().ok_or("tileset 缺少目录")?,
        z_up,
    )?;
    doc["asset"]["version"] = json!("1.1");
    doc["asset"].as_object_mut().unwrap().remove("gltfUpAxis");
    fs::write(
        file,
        serde_json::to_vec_pretty(&doc).map_err(|e| e.to_string())?,
    )
    .map_err(io_error)
}

/// Column-major ECEF transform for a model whose local axes are east/north/up.
/// Heading rotates its north axis clockwise, and scale is metres per model unit.
pub(super) fn enu_transform(value: &str) -> Result<([f64; 16], f64), String> {
    let raw = value
        .trim()
        .strip_prefix("ENU:")
        .ok_or("三维模型定位格式为 ENU:经度,纬度,高程,朝向角,比例")?;
    let numbers: Vec<f64> = raw
        .split(',')
        .map(|field| {
            field
                .trim()
                .parse::<f64>()
                .map_err(|_| "ENU 参数必须为数字".to_owned())
        })
        .collect::<Result<_, _>>()?;
    let [lon, lat, height, heading, scale]: [f64; 5] = numbers
        .try_into()
        .map_err(|_| "ENU 需要经度、纬度、高程、朝向角、比例五项")?;
    if ![lon, lat, height, heading, scale]
        .iter()
        .all(|value| value.is_finite())
        || !(-180.0..=180.0).contains(&lon)
        || !(-90.0..=90.0).contains(&lat)
        || !(-360.0..=360.0).contains(&heading)
        || scale <= 0.0
    {
        return Err(
            "ENU 参数无效：经度 ±180°、纬度 ±90°、朝向 ±360°、比例大于 0，所有值须有限".into(),
        );
    }
    const SEMI_MAJOR: f64 = 6_378_137.0;
    const ECCENTRICITY_SQUARED: f64 = 6.694_379_990_141_316_5e-3;
    let (sin_lon, cos_lon) = lon.to_radians().sin_cos();
    let (sin_lat, cos_lat) = lat.to_radians().sin_cos();
    let (sin_heading, cos_heading) = heading.to_radians().sin_cos();
    let east = [-sin_lon, cos_lon, 0.0];
    let north = [-sin_lat * cos_lon, -sin_lat * sin_lon, cos_lat];
    let up = [cos_lat * cos_lon, cos_lat * sin_lon, sin_lat];
    let radius = SEMI_MAJOR / (1.0 - ECCENTRICITY_SQUARED * sin_lat * sin_lat).sqrt();
    let mut transform = [0.0; 16];
    for axis in 0..3 {
        transform[axis] = (east[axis] * cos_heading - north[axis] * sin_heading) * scale;
        transform[4 + axis] = (east[axis] * sin_heading + north[axis] * cos_heading) * scale;
        transform[8 + axis] = up[axis] * scale;
    }
    transform[12] = (radius + height) * cos_lat * cos_lon;
    transform[13] = (radius + height) * cos_lat * sin_lon;
    transform[14] = (radius * (1.0 - ECCENTRICITY_SQUARED) + height) * sin_lat;
    transform[15] = 1.0;
    if !transform.iter().all(|value| value.is_finite()) {
        return Err("ENU 变换超出数值范围".into());
    }
    Ok((transform, scale))
}

fn apply_enu_placement(output: &Path, placement: [f64; 16], scale: f64) -> Result<(), String> {
    let manifest = output.join("tileset.json");
    let mut doc: Value = serde_json::from_slice(&fs::read(&manifest).map_err(io_error)?)
        .map_err(|error| error.to_string())?;
    let root = doc
        .get_mut("root")
        .and_then(Value::as_object_mut)
        .ok_or("tileset 缺少根瓦片")?;
    let mut existing = [0.0; 16];
    for index in (0..16).step_by(5) {
        existing[index] = 1.0;
    }
    if let Some(transform) = root.get("transform") {
        let values = transform
            .as_array()
            .filter(|values| values.len() == 16)
            .ok_or("原生模型根变换不是 4x4 矩阵")?;
        for (index, value) in values.iter().enumerate() {
            existing[index] = value
                .as_f64()
                .filter(|value| value.is_finite())
                .ok_or("原生模型根变换含无效数值")?;
        }
    }
    let mut composed = [0.0; 16];
    for column in 0..4 {
        for row in 0..4 {
            composed[column * 4 + row] = (0..4)
                .map(|index| placement[index * 4 + row] * existing[column * 4 + index])
                .sum();
        }
    }
    if !composed.iter().all(|value| value.is_finite()) {
        return Err("模型根变换超出数值范围".into());
    }
    root.insert("transform".into(), json!(composed));
    if let Some(error) = doc.get("geometricError").and_then(Value::as_f64) {
        let scaled_error = error * scale;
        if !scaled_error.is_finite() {
            return Err("模型几何误差超出数值范围".into());
        }
        doc["geometricError"] = json!(scaled_error);
    }
    fs::write(
        manifest,
        serde_json::to_vec_pretty(&doc).map_err(|error| error.to_string())?,
    )
    .map_err(io_error)
}

pub fn run(
    kind: &str,
    input: &Path,
    output: &Path,
    format: &str,
    crs: Option<&str>,
) -> Result<String, String> {
    run_with_options(kind, input, output, format, crs, None)
}

pub fn run_with_options(
    kind: &str,
    input: &Path,
    output: &Path,
    format: &str,
    crs: Option<&str>,
    options: Option<&crate::jobs::MeshOptions>,
) -> Result<String, String> {
    if format != "3D Tiles 1.1" {
        return Err("三维模型仅支持输出 3D Tiles 1.1".into());
    }
    let crs = crs.map(str::trim).filter(|value| !value.is_empty());
    let placement = crs.filter(|v| *v != "LOCAL").map(enu_transform).transpose()?;
    let defaults = crate::jobs::MeshOptions::default();
    let effective = options.unwrap_or(&defaults);
    effective.validate()?;
    if kind == "osgb" {
        if effective.simplify || effective.draco || effective.texture_compress || effective.lod {
            return Err("OSGB 当前保留原有 LOD，尚不支持重新简化、Draco 或 KTX2 压缩".into());
        }
        if crs.is_none() && !input.join("metadata.xml").is_file() {
            return Err("缺少 metadata.xml，请设置手动定位或选择本地坐标".into());
        }
        return super::osgb::run(input, output, effective.keep_textures, placement.map(|p| p.0), crs == Some("LOCAL"));
    }
    let message = run_local(input, output, effective)?;
    if let Some((transform, scale)) = placement {
        apply_enu_placement(output, transform, scale)?;
        return Ok(format!(
            "{} 已应用 WGS84 ENU 地理定位。",
            message.replace("本地坐标", "")
        ));
    }
    Ok(message)
}

fn run_local(input: &Path, output: &Path, options: &crate::jobs::MeshOptions) -> Result<String, String> {
    let extension = input
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let (glb, min, max) = match extension.as_str() {
        "obj" => create_obj(input)?,
        "glb" | "gltf" => gltf_loader::load(input)?,
        "fbx" => fbx_loader::load(input)?,
        _ => return Err("FBX 转换需要尚未集成的 Assimp 引擎".into()),
    };
    let message = if options.levels.is_empty() {
        write_single_tile(output, glb, min, max)?
    } else {
        lod::write(output, glb, min, max, &options.levels)?
    };
    if extension == "fbx" {
        return Ok(format!(
            "{message} FBX 已转换为静态绑定姿态，动画和蒙皮未输出。"
        ));
    }
    Ok(message)
}

fn write_single_tile(
    output: &Path,
    glb: Vec<u8>,
    min: [f32; 3],
    max: [f32; 3],
) -> Result<String, String> {
    // glTF defaults to Y-up; tileset bounding volumes use Z-up.
    let low = [min[0], -max[2], min[1]];
    let high = [max[0], -min[2], max[1]];
    let center: Vec<_> = (0..3)
        .map(|i| (low[i] as f64 + high[i] as f64) / 2.0)
        .collect();
    let half: Vec<_> = (0..3)
        .map(|i| ((high[i] as f64 - low[i] as f64) / 2.0).max(0.001))
        .collect();
    // The tileset-level error describes omitting the root entirely. A zero
    // value makes Cesium skip traversal even when the root contains a model.
    let tileset_error = (half.iter().map(|v| v * v).sum::<f64>().sqrt() * 16.0).max(1.0);
    let tileset = json!({"asset":{"version":"1.1"},"geometricError":tileset_error,"root":{"boundingVolume":{"box":[center[0],center[1],center[2],half[0],0,0,0,half[1],0,0,0,half[2]]},"geometricError":0,"refine":"REPLACE","content":{"uri":"model.glb"}}});
    fs::create_dir_all(output).map_err(io_error)?;
    let model = output.join("model.glb");
    let manifest = output.join("tileset.json");
    if model.exists() || manifest.exists() {
        return Err("目标已存在模型成果，请选择空目录".into());
    }
    fs::File::create(&model)
        .map_err(io_error)?
        .write_all(&glb)
        .map_err(io_error)?;
    fs::write(
        &manifest,
        serde_json::to_vec_pretty(&tileset).map_err(|e| e.to_string())?,
    )
    .map_err(io_error)?;
    Ok("已生成本地坐标单瓦片 3D Tiles 1.1".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_enu_and_composes_native_transform() {
        for input in [
            "EPSG:4326",
            "ENU:181,0,0,0,1",
            "ENU:0,91,0,0,1",
            "ENU:0,0,NaN,0,1",
            "ENU:0,0,0,0,0",
            "ENU:0,0,0,400,1",
            "ENU:0,0,0",
        ] {
            assert!(enu_transform(input).is_err(), "{input}");
        }
        let (placement, scale) = enu_transform("ENU:0,0,10,90,2").unwrap();
        assert!((placement[12] - 6_378_147.0).abs() < 1e-6);
        let directory = std::env::temp_dir().join(format!("gear-enu-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&directory).unwrap();
        let manifest = directory.join("tileset.json");
        fs::write(&manifest,serde_json::to_vec(&json!({"asset":{"version":"1.1"},"geometricError":10,"root":{"transform":[1,0,0,0,0,1,0,0,0,0,1,0,1,2,3,1],"geometricError":5}})).unwrap()).unwrap();
        apply_enu_placement(&directory, placement, scale).unwrap();
        let doc: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
        let matrix = doc["root"]["transform"].as_array().unwrap();
        for (index, expected) in [
            (2, -2.0),
            (5, 2.0),
            (8, 2.0),
            (12, 6_378_153.0),
            (13, 4.0),
            (14, -2.0),
            (15, 1.0),
        ] {
            assert!(
                (matrix[index].as_f64().unwrap() - expected).abs() < 1e-6,
                "matrix[{index}]"
            );
        }
        assert_eq!(doc["geometricError"], 20.0);
        assert_eq!(doc["root"]["geometricError"], 5);
        fs::remove_file(manifest).unwrap();
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn converts_obj_to_glb_and_tileset() {
        let directory = std::env::temp_dir().join(format!("gear-mesh-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&directory).unwrap();
        let input = directory.join("triangle.obj");
        let output = directory.join("output");
        fs::write(&input, "v 0 0 0\nv 1 0 0\nv 0 2 0\nf 1 2 3\n").unwrap();
        let (glb, min, max) = create_obj(&input).unwrap();
        write_single_tile(&output, glb, min, max).unwrap();
        let (_, document) = read_glb(&output.join("model.glb")).unwrap();
        assert_eq!(document["accessors"][1]["count"], 3);
        let tileset: Value =
            serde_json::from_slice(&fs::read(output.join("tileset.json")).unwrap()).unwrap();
        assert_eq!(tileset["asset"]["version"], "1.1");
        assert!(tileset["geometricError"].as_f64().unwrap() > 0.0);
        assert_eq!(tileset["root"]["content"]["uri"], "model.glb");
        assert_eq!(tileset["root"]["boundingVolume"]["box"][2], 1.0);
        // Deliberately keep cleanup restricted to the files created in this test.
        for path in [input, output.join("tileset.json"), output.join("model.glb")] {
            fs::remove_file(path).unwrap();
        }
        fs::remove_dir(output).unwrap();
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn upgrades_synthetic_b3dm_to_direct_glb() {
        let directory = std::env::temp_dir().join(format!("gear-mesh-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&directory).unwrap();
        let input = directory.join("triangle.obj");
        fs::write(&input, "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
        let (glb, _, _) = create_obj(&input).unwrap();
        let feature = b"{\"BATCH_LENGTH\":1}  ";
        let batch = b"{\"batchId\":[0],\"name\":[\"mesh_0\"]}";
        let mut b3dm = b"b3dm".to_vec();
        for field in [
            1u32,
            (28 + feature.len() + batch.len() + glb.len()) as u32,
            feature.len() as u32,
            0,
            batch.len() as u32,
            0,
        ] {
            b3dm.extend(field.to_le_bytes());
        }
        b3dm.extend(feature);
        b3dm.extend(batch);
        b3dm.extend(glb);
        let tile = directory.join("tile.b3dm");
        fs::write(&tile, b3dm).unwrap();
        let manifest = directory.join("tileset.json");
        fs::write(&manifest,r#"{"asset":{"version":"1.0","gltfUpAxis":"Z"},"root":{"content":{"uri":"tile.b3dm"}}}"#).unwrap();
        upgrade_tileset(&manifest).unwrap();
        let (_, doc) = read_glb(&directory.join("tile.glb")).unwrap();
        assert_eq!(doc["nodes"].as_array().unwrap().len(), 2);
        let tileset: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
        assert_eq!(tileset["asset"]["version"], "1.1");
        assert_eq!(tileset["root"]["content"]["uri"], "tile.glb");
        for path in [input, tile, manifest, directory.join("tile.glb")] {
            fs::remove_file(path).unwrap();
        }
        fs::remove_dir(directory).unwrap();
    }
}
