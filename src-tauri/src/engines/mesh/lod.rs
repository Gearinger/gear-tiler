use crate::jobs::LodLevel;
use oxideav_mesh3d::{
    Indices, Mesh, Mesh3DDecoder, Mesh3DEncoder, Node, Primitive, Scene3D, Topology,
};
use serde_json::json;
use std::{fs, path::Path};

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn animated_model_keeps_skin_and_animation_only_at_full_detail() {
        let input = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../test-data/gltf-khronos/CesiumMan/glTF-Binary/CesiumMan.glb");
        let output = std::env::temp_dir().join(format!("gear-lod-{}", uuid::Uuid::new_v4()));
        let options = crate::jobs::MeshOptions {
            levels: vec![LodLevel::Sphere, LodLevel::Faces { value: 2336 }],
            ..Default::default()
        };
        super::super::run_with_options("model", &input, &output, "3D Tiles 1.1", None, Some(&options)).unwrap();
        let doc: serde_json::Value = serde_json::from_slice(&fs::read(output.join("tileset.json")).unwrap()).unwrap();
        let mut tile = &doc["root"];
        for (index, name) in ["lod-0.glb", "lod-1.glb", "model.glb"].iter().enumerate() {
            assert_eq!(tile["content"]["uri"], *name);
            let model = gltf::Gltf::from_slice(&fs::read(output.join(name)).unwrap()).unwrap();
            assert_eq!(model.animations().count(), usize::from(index == 2));
            assert_eq!(model.skins().count(), usize::from(index == 2));
            if index == 1 {
                let primitive = model.meshes().next().unwrap().primitives().next().unwrap();
                assert_eq!(primitive.indices().unwrap().count() / 3, 2336);
                assert_eq!(model.images().count(), 1);
            }
            tile = &tile["children"][0];
        }
        fs::remove_dir_all(output).unwrap();
    }
}

fn proxy(center: [f32; 3], half: [f32; 3], sphere: bool) -> Primitive {
    let mut primitive = Primitive::new(Topology::Triangles);
    let mut indices = Vec::new();
    if sphere {
        let radius = half[0].hypot(half[1]).hypot(half[2]);
        const SLICES: u32 = 16;
        const RINGS: u32 = 8;
        for ring in 0..=RINGS {
            let phi = std::f32::consts::PI * ring as f32 / RINGS as f32;
            for slice in 0..SLICES {
                let theta = std::f32::consts::TAU * slice as f32 / SLICES as f32;
                let direction = [phi.sin() * theta.cos(), phi.cos(), phi.sin() * theta.sin()];
                primitive
                    .positions
                    .push(std::array::from_fn(|i| center[i] + radius * direction[i]));
                if ring == RINGS {
                    continue;
                }
                let a = ring * SLICES + slice;
                let b = ring * SLICES + (slice + 1) % SLICES;
                if ring > 0 {
                    indices.extend([a, b, a + SLICES]);
                }
                if ring + 1 < RINGS {
                    indices.extend([b, b + SLICES, a + SLICES]);
                }
            }
        }
    } else {
        for corner in 0..8 {
            primitive.positions.push(std::array::from_fn(|i| {
                center[i]
                    + if corner & (1 << i) == 0 {
                        -half[i]
                    } else {
                        half[i]
                    }
            }));
        }
        for [a, b, c, d] in [
            [0, 2, 3, 1],
            [4, 5, 7, 6],
            [0, 1, 5, 4],
            [2, 6, 7, 3],
            [0, 4, 6, 2],
            [1, 3, 7, 5],
        ] {
            indices.extend([a, b, c, a, c, d]);
        }
    }
    primitive.indices = Some(Indices::U32(indices));
    primitive
}

fn encode(scene: &Scene3D) -> Result<Vec<u8>, String> {
    let bytes = oxideav_gltf::GltfEncoder::new()
        .encode(scene)
        .map_err(|e| e.to_string())?;
    gltf::Gltf::from_slice(&bytes).map_err(|e| format!("LOD GLB 校验失败: {e}"))?;
    Ok(bytes)
}

fn simplify(source: &Scene3D, target: usize, total: usize) -> Result<(Vec<u8>, usize), String> {
    let mut scene = source.clone();
    scene.animations.clear();
    scene.skins.clear();
    for node in &mut scene.nodes {
        node.skin = None;
        node.weights.clear();
    }
    let mut count = 0;
    for mesh in &mut scene.meshes {
        mesh.weights.clear();
        for primitive in &mut mesh.primitives {
            if primitive.topology != Topology::Triangles {
                return Err("LOD 简化仅支持三角网格".into());
            }
            primitive.joints = None;
            primitive.weights = None;
            primitive.targets.clear();
            let faces = primitive.triangle_count();
            let budget = ((faces as f64 * target as f64 / total as f64).round() as usize).max(1);
            if budget < faces {
                *primitive = primitive.simplify_quadric(budget);
            }
            if primitive.triangle_count() == 0 {
                return Err("简化后网格为空，请提高剩余面数".into());
            }
            count += primitive.triangle_count();
        }
    }
    Ok((encode(&scene)?, count))
}

pub(super) fn write(
    output: &Path,
    original: Vec<u8>,
    min: [f32; 3],
    max: [f32; 3],
    levels: &[LodLevel],
) -> Result<String, String> {
    let center = std::array::from_fn(|i| (min[i] + max[i]) * 0.5);
    let half = std::array::from_fn(|i| ((max[i] - min[i]) * 0.5).max(0.001));
    let radius = half[0].hypot(half[1]).hypot(half[2]);
    let mut extent = half;
    let mut scene = None;
    let mut last_target = 0;
    let mut last_count = 0;
    let mut files = Vec::new();
    for (index, level) in levels.iter().enumerate() {
        let bytes = match level {
            LodLevel::Box | LodLevel::Sphere => {
                if index != 0 {
                    return Err("外包框或外包球只能作为最远层".into());
                }
                let sphere = matches!(level, LodLevel::Sphere);
                if sphere {
                    extent = [radius; 3];
                }
                let mut scene = Scene3D::new();
                let mut mesh = Mesh::new(None);
                mesh.primitives.push(proxy(center, half, sphere));
                let mesh_id = scene.add_mesh(mesh);
                let node = scene.add_node(Node::new().with_mesh(mesh_id));
                scene.roots.push(node);
                encode(&scene)?
            }
            LodLevel::Percent { .. } | LodLevel::Faces { .. } => {
                if scene.is_none() {
                    scene = Some(
                        oxideav_gltf::GltfDecoder::new()
                            .decode(&original)
                            .map_err(|e| format!("LOD 读取失败: {e}"))?,
                    );
                }
                let source = scene.as_ref().unwrap();
                let total: usize = source
                    .meshes
                    .iter()
                    .flat_map(|m| &m.primitives)
                    .map(Primitive::triangle_count)
                    .sum();
                let target = match level {
                    LodLevel::Percent { value } => (total * usize::from(*value) / 100).max(1),
                    LodLevel::Faces { value } => *value,
                    _ => unreachable!(),
                };
                if target <= last_target || target >= total {
                    return Err(format!(
                        "LOD{index} 剩余面数须逐层增加且小于原始面数 {total}"
                    ));
                }
                let (bytes, count) = simplify(source, target, total)?;
                if count <= last_count || count >= total {
                    return Err(format!("LOD{index} 无法继续简化，请调整面数或使用包围体"));
                }
                println!("LOD{index} 目标 {target} 面，实际 {count} 面，原始 {total} 面");
                last_target = target;
                last_count = count;
                bytes
            }
        };
        files.push((format!("lod-{index}.glb"), bytes));
    }
    files.push(("model.glb".to_owned(), original));
    let bounds =
        json!({"box":[center[0],-center[2],center[1],extent[0],0,0,0,extent[2],0,0,0,extent[1]]});
    let mut root = None;
    for (index, (name, _)) in files.iter().enumerate().rev() {
        let error = if index == levels.len() {
            0.
        } else {
            f64::from(radius) / 2f64.powi(index as i32)
        };
        let mut tile = json!({"boundingVolume":bounds,"geometricError":error,"refine":"REPLACE","content":{"uri":name}});
        if let Some(child) = root.take() {
            tile["children"] = json!([child]);
        }
        root = Some(tile);
    }
    let doc = json!({"asset":{"version":"1.1"},"geometricError":(radius*16.).max(1.),"root":root});
    fs::create_dir_all(output).map_err(super::io_error)?;
    for (name, bytes) in files {
        use std::io::Write;
        fs::File::create_new(output.join(name))
            .and_then(|mut file| file.write_all(&bytes))
            .map_err(super::io_error)?;
    }
    fs::write(
        output.join("tileset.json"),
        serde_json::to_vec_pretty(&doc).map_err(|e| e.to_string())?,
    )
    .map_err(super::io_error)?;
    Ok(format!(
        "已生成本地坐标 3D Tiles 1.1，共 {} 层 LOD",
        levels.len() + 1
    ))
}
