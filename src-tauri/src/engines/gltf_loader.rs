use base64::Engine;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Component, Path},
};

pub(super) fn resource(uri: &str, directory: &Path) -> Result<(Vec<u8>, Option<String>), String> {
    if let Some(data) = uri.strip_prefix("data:") {
        let (header, body) = data.split_once(',').ok_or("无效 data URI")?;
        let mime = header
            .split(';')
            .next()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let bytes = if header.split(';').any(|part| part == "base64") {
            base64::engine::general_purpose::STANDARD
                .decode(body)
                .map_err(|e| e.to_string())?
        } else {
            percent_encoding::percent_decode_str(body).collect()
        };
        return Ok((bytes, mime));
    }
    let decoded = percent_encoding::percent_decode_str(uri)
        .decode_utf8()
        .map_err(|e| e.to_string())?;
    let relative = Path::new(decoded.as_ref());
    if relative.is_absolute()
        || relative
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
        || decoded.contains(['?', '#', ':', '\\'])
    {
        return Err(format!("不支持的本地资源路径：{uri}"));
    }
    let root = directory.canonicalize().map_err(|e| e.to_string())?;
    let path = root
        .join(relative)
        .canonicalize()
        .map_err(|e| format!("无法读取资源 {uri}：{e}"))?;
    if !path.starts_with(&root) {
        return Err("资源路径超出模型目录".into());
    }
    let mime = match path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => Some("image/png".to_owned()),
        "jpg" | "jpeg" => Some("image/jpeg".to_owned()),
        "webp" => Some("image/webp".to_owned()),
        "ktx2" => Some("image/ktx2".to_owned()),
        _ => None,
    };
    Ok((fs::read(path).map_err(|e| e.to_string())?, mime))
}

fn multiply(a: [[f32; 4]; 4], b: [[f32; 4]; 4]) -> [[f32; 4]; 4] {
    let mut out = [[0.; 4]; 4];
    for c in 0..4 {
        for r in 0..4 {
            for k in 0..4 {
                out[c][r] += a[k][r] * b[c][k];
            }
        }
    }
    out
}

fn visit(
    node: gltf::Node<'_>,
    parent: [[f32; 4]; 4],
    points: &mut Vec<[f32; 3]>,
) -> Result<(), String> {
    let matrix = multiply(parent, node.transform().matrix());
    if let Some(mesh) = node.mesh() {
        for primitive in mesh.primitives() {
            let b = primitive.bounding_box();
            for x in [b.min[0], b.max[0]] {
                for y in [b.min[1], b.max[1]] {
                    for z in [b.min[2], b.max[2]] {
                        let mut p = [0.; 3];
                        for row in 0..3 {
                            p[row] = matrix[0][row] * x
                                + matrix[1][row] * y
                                + matrix[2][row] * z
                                + matrix[3][row];
                        }
                        points.push(p);
                    }
                }
            }
        }
    }
    for child in node.children() {
        visit(child, matrix, points)?;
    }
    Ok(())
}

pub(super) fn load(path: &Path) -> Result<(Vec<u8>, [f32; 3], [f32; 3]), String> {
    let input = fs::read(path).map_err(|e| e.to_string())?;
    load_bytes(path, &input)
}

pub(super) fn load_bytes(
    path: &Path,
    input: &[u8],
) -> Result<(Vec<u8>, [f32; 3], [f32; 3]), String> {
    let parsed = gltf::Gltf::from_slice(&input).map_err(|e| format!("无效 glTF：{e}"))?;
    let mut points = Vec::new();
    let scene = parsed
        .default_scene()
        .or_else(|| parsed.scenes().next())
        .ok_or("模型缺少场景")?;
    let identity = [
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ];
    for node in scene.nodes() {
        visit(node, identity, &mut points)?;
    }
    let (min, max) = super::bounds(&points)?;
    let mut doc: Value = if input.starts_with(b"glTF") {
        let len = u32::from_le_bytes(input[12..16].try_into().map_err(|_| "无效 GLB")?) as usize;
        serde_json::from_slice(input.get(20..20 + len).ok_or("无效 GLB JSON")?)
            .map_err(|e| e.to_string())?
    } else {
        serde_json::from_slice(&input).map_err(|e| e.to_string())?
    };
    if let Some(required) = doc["extensionsRequired"].as_array() {
        if !required.is_empty() {
            return Err(format!("暂不支持必需扩展：{}", doc["extensionsRequired"]));
        }
    }
    let dir = path.parent().unwrap_or(Path::new("."));
    let mut binary = Vec::new();
    let mut offsets = Vec::new();
    for (i, buffer) in doc["buffers"].as_array().into_iter().flatten().enumerate() {
        while binary.len() % 4 != 0 {
            binary.push(0);
        }
        offsets.push(binary.len());
        let bytes = if let Some(uri) = buffer["uri"].as_str() {
            resource(uri, dir)?.0
        } else if i == 0 {
            parsed.blob.clone().ok_or("GLB 缺少二进制数据")?
        } else {
            return Err("缓冲区缺少 URI".into());
        };
        let expected = buffer["byteLength"]
            .as_u64()
            .ok_or("缓冲区缺少 byteLength")? as usize;
        if bytes.len() < expected {
            return Err("缓冲区数据不完整".into());
        }
        binary.extend_from_slice(&bytes[..expected]);
    }
    if let Some(views) = doc["bufferViews"].as_array_mut() {
        for view in views {
            let index = view["buffer"].as_u64().ok_or("bufferView 缺少 buffer")? as usize;
            let base = *offsets.get(index).ok_or("bufferView 缓冲区索引越界")?;
            let offset = view["byteOffset"].as_u64().unwrap_or(0) as usize;
            view["byteOffset"] = json!(base.checked_add(offset).ok_or("bufferView 偏移越界")?);
            view["buffer"] = json!(0);
        }
    }
    let original_views = doc["bufferViews"].as_array().map_or(0, |v| v.len());
    let mut new_views = Vec::new();
    if let Some(images) = doc["images"].as_array_mut() {
        for image in images {
            if let Some(uri) = image["uri"].as_str() {
                let (bytes, mime) = resource(uri, dir)?;
                let mime = image["mimeType"]
                    .as_str()
                    .map(str::to_owned)
                    .or(mime)
                    .ok_or("无法确定纹理格式")?;
                while binary.len() % 4 != 0 {
                    binary.push(0);
                }
                let offset = binary.len();
                binary.extend_from_slice(&bytes);
                let view = json!({"buffer":0,"byteOffset":offset,"byteLength":bytes.len()});
                new_views.push(view);
                let image = image.as_object_mut().ok_or("无效纹理")?;
                image.remove("uri");
                image.insert("mimeType".into(), json!(mime));
                image.insert(
                    "bufferView".into(),
                    json!(original_views + new_views.len() - 1),
                );
            }
        }
    }
    if !new_views.is_empty() {
        if !doc["bufferViews"].is_array() {
            doc["bufferViews"] = json!([]);
        }
        doc["bufferViews"].as_array_mut().unwrap().extend(new_views);
    }
    doc["buffers"] = json!([{ "byteLength": binary.len() }]);
    Ok((super::make_glb(&doc, &binary)?, min, max))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_animated_skinned_glb() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../test-data/gltf-khronos/CesiumMan/glTF-Binary/CesiumMan.glb");
        let original = fs::read(&path).unwrap();
        let source = gltf::Gltf::from_slice(&original).unwrap();
        let (glb, min, max) = load(&path).unwrap();
        let result = gltf::Gltf::from_slice(&glb).unwrap();
        assert!(source.animations().count() > 0 && source.skins().count() > 0);
        assert_eq!(result.animations().count(), source.animations().count());
        assert_eq!(result.skins().count(), source.skins().count());
        assert_eq!(result.animations().next().unwrap().channels().count(), source.animations().next().unwrap().channels().count());
        assert_eq!(result.blob.as_ref().unwrap(), source.blob.as_ref().unwrap());
        assert!((0..3).all(|i| min[i].is_finite() && max[i] >= min[i]));
    }

    #[test]
    fn imports_nested_instances_and_external_resources() {
        let dir = std::env::temp_dir().join(format!("gear-gltf-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let mut vertices = Vec::new();
        for value in [0f32, 0., 0., 2., 0., 0., 0., 1., 0.] {
            vertices.extend(value.to_le_bytes());
        }
        fs::write(dir.join("mesh.bin"), vertices).unwrap();
        fs::write(dir.join("texture.png"), [1, 2, 3, 4]).unwrap();
        let document = json!({
            "asset":{"version":"2.0"}, "scene":0,
            "scenes":[{"nodes":[0,2]}],
            "nodes":[{"translation":[10,0,0],"children":[1]},{"mesh":0,"scale":[2,3,1]},{"mesh":0,"translation":[-3,0,0]}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
            "buffers":[{"uri":"mesh.bin","byteLength":36}],
            "bufferViews":[{"buffer":0,"byteLength":36}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[2,1,0]}],
            "images":[{"uri":"texture.png"}]
        });
        let path = dir.join("model.gltf");
        fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
        let (glb, min, max) = load(&path).unwrap();
        assert_eq!(min, [-3., 0., 0.]);
        assert_eq!(max, [14., 3., 0.]);
        let parsed = gltf::Gltf::from_slice(&glb).unwrap();
        assert_eq!(parsed.buffers().count(), 1);
        assert!(matches!(
            parsed.images().next().unwrap().source(),
            gltf::image::Source::View { .. }
        ));
        let path = dir.join("model.glb");
        fs::write(&path, glb).unwrap();
        let (_, glb_min, glb_max) = load(&path).unwrap();
        assert_eq!((glb_min, glb_max), (min, max));
        fs::remove_dir_all(dir).unwrap();
    }
}
