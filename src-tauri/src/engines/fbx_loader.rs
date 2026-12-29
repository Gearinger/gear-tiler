//! FBX to static GLB conversion using pure Rust scene codecs.
use oxideav_mesh3d::{
    ImageData, Indices, MaterialId, Mesh3DDecoder, Mesh3DEncoder, Node, NodeId, Primitive, Scene3D,
    Texture,
};
use std::{fs, path::Path};

pub(super) fn load(path: &Path) -> Result<(Vec<u8>, [f32; 3], [f32; 3]), String> {
    let bytes = fs::read(path).map_err(|error| format!("读取 FBX 失败：{error}"))?;
    let scene = oxideav_fbx::FbxDecoder::new()
        .decode(&bytes)
        .map_err(|error| format!("解析 FBX 失败：{error}"))?;
    let number = |key: &str, default: i64| {
        scene
            .extras
            .get(key)
            .and_then(|v| v.as_i64())
            .unwrap_or(default)
    };
    let right = number("fbx:coord_axis", 0);
    let up = number("fbx:up_axis", 1);
    let right_sign = number("fbx:coord_axis_sign", 1);
    let up_sign = number("fbx:up_axis_sign", 1);
    if !(0..=2).contains(&right)
        || !(0..=2).contains(&up)
        || right == up
        || ![-1, 1].contains(&right_sign)
        || ![-1, 1].contains(&up_sign)
    {
        return Err("FBX 坐标轴定义无效".into());
    }
    let factor = scene
        .extras
        .get("fbx:unit_scale_factor")
        .and_then(|v| v.as_f64())
        .unwrap_or(1.0)
        / 100.0;
    if !factor.is_finite() || factor <= 0.0 {
        return Err("FBX 单位比例无效".into());
    }
    let mut x = [0f32; 3];
    let mut y = [0f32; 3];
    x[right as usize] = right_sign as f32;
    y[up as usize] = up_sign as f32;
    let z = [
        x[1] * y[2] - x[2] * y[1],
        x[2] * y[0] - x[0] * y[2],
        x[0] * y[1] - x[1] * y[0],
    ];
    let convert = |v: [f32; 3]| -> [f32; 3] {
        [
            x[0] * v[0] + x[1] * v[1] + x[2] * v[2],
            y[0] * v[0] + y[1] * v[1] + y[2] * v[2],
            z[0] * v[0] + z[1] * v[1] + z[2] * v[2],
        ]
    };
    let mut out = Scene3D::new();
    out.materials = scene.materials.clone();
    for material in &mut out.materials {
        if matches!(
            material
                .extras
                .get("fbx:shading_model")
                .and_then(|v| v.as_str()),
            Some("phong" | "lambert")
        ) {
            material.metallic = 0.0;
        }
    }
    out.textures = scene.textures.clone();
    for texture in &mut out.textures {
        if let ImageData::External { uri, mime } = &texture.image {
            let filename = uri.rsplit(['/', '\\']).next().ok_or("FBX 纹理路径无效")?;
            let (data, detected) =
                super::gltf_loader::resource(filename, path.parent().unwrap_or(Path::new(".")))?;
            let format = mime.clone().or(detected).ok_or("无法确定 FBX 纹理格式")?;
            if format != "image/png" && format != "image/jpeg" {
                return Err(format!("暂不支持 FBX 纹理格式：{format}"));
            }
            texture.image = Texture::from_encoded(format, data).image;
        }
    }
    // Export the undeformed bind mesh. Skin palettes from FBX require additional
    // coordinate-space conversion before they can be evaluated reliably.
    let mut bind_scene = scene.clone();
    for node in &mut bind_scene.nodes {
        node.skin = None;
    }
    for (index, node) in bind_scene.nodes.iter().enumerate() {
        if node.mesh.is_none() {
            continue;
        }
        let mut mesh = bind_scene
            .world_mesh(NodeId(index as u32))
            .ok_or("无法计算 FBX 网格的静态姿态")?;
        mesh.weights.clear();
        for primitive in &mut mesh.primitives {
            for pos in &mut primitive.positions {
                *pos = convert(*pos).map(|v| v * factor as f32);
            }
            if let Some(normals) = &mut primitive.normals {
                for normal in normals {
                    *normal = convert(*normal);
                }
            }
            if let Some(tangents) = &mut primitive.tangents {
                for tangent in tangents {
                    let v = convert([tangent[0], tangent[1], tangent[2]]);
                    tangent[..3].copy_from_slice(&v);
                }
            }
            primitive.joints = None;
            primitive.weights = None;
            primitive.targets.clear();
        }
        let mut primitives = Vec::new();
        for primitive in mesh.primitives {
            primitives.extend(split_materials(primitive)?);
        }
        mesh.primitives = primitives;
        let mesh_id = out.add_mesh(mesh);
        let node_id = out.add_node(Node::new().with_mesh(mesh_id));
        out.roots.push(node_id);
    }
    if out.meshes.is_empty() {
        return Err("FBX 场景没有可用网格".into());
    }
    let glb = oxideav_gltf::GltfEncoder::new()
        .encode(&out)
        .map_err(|error| format!("生成 GLB 失败：{error}"))?;
    super::gltf_loader::load_bytes(path, &glb)
}

fn split_materials(primitive: Primitive) -> Result<Vec<Primitive>, String> {
    let Some(slots) = primitive
        .extras
        .get("fbx:material_slots")
        .and_then(|v| v.as_array())
    else {
        return Ok(vec![primitive]);
    };
    let faces = primitive
        .extras
        .get("fbx:face_material_slots")
        .and_then(|v| v.as_array())
        .ok_or("FBX 多材质网格缺少面材质索引")?;
    if primitive.indices.is_some()
        || faces.len() != primitive.positions.len()
        || faces.len() % 3 != 0
    {
        return Err("暂不支持此 FBX 多材质网格的索引布局".into());
    }
    let mut groups = vec![Vec::<u32>::new(); slots.len()];
    for (triangle, face) in faces.chunks_exact(3).enumerate() {
        let index = face[0].as_u64().ok_or("FBX 材质索引无效")? as usize;
        if face.iter().any(|v| v.as_u64() != Some(index as u64)) {
            return Err("FBX 三角形材质索引不一致".into());
        }
        let group = groups.get_mut(index).ok_or("FBX 材质索引越界")?;
        for corner in 0..3 {
            group.push(u32::try_from(triangle * 3 + corner).map_err(|_| "FBX 顶点过多")?);
        }
    }
    let mut result = Vec::new();
    for (slot, indices) in slots.iter().zip(groups) {
        if indices.is_empty() {
            continue;
        }
        let id = slot
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or("FBX 材质槽无效")?;
        let mut part = primitive.clone();
        part.material = Some(MaterialId(id));
        part.indices = Some(Indices::U32(indices));
        part.extras.remove("fbx:material_slots");
        part.extras.remove("fbx:face_material_slots");
        result.push(part);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxideav_mesh3d::Topology;
    use serde_json::json;

    #[test]
    fn keeps_each_triangle_in_its_material_slot() {
        let mut primitive = Primitive::new(Topology::Triangles);
        primitive.positions = vec![[0.0; 3]; 6];
        primitive
            .extras
            .insert("fbx:material_slots".into(), json!([2, 5]));
        primitive
            .extras
            .insert("fbx:face_material_slots".into(), json!([0, 0, 0, 1, 1, 1]));
        let result = split_materials(primitive).unwrap();
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].material, Some(MaterialId(2)));
        assert_eq!(result[1].material, Some(MaterialId(5)));
        assert!(matches!(&result[0].indices, Some(Indices::U32(v)) if v == &[0, 1, 2]));
        assert!(matches!(&result[1].indices, Some(Indices::U32(v)) if v == &[3, 4, 5]));
    }
}
