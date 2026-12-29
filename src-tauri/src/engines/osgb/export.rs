//! Encode an OSGB mesh as an embedded glTF 2.0 binary.
use super::geode::Geode;
use serde_json::{json, Value};

fn align(bin: &mut Vec<u8>) {
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
}
fn append(bin: &mut Vec<u8>, bytes: &[u8]) -> (usize, usize) {
    align(bin);
    let start = bin.len();
    bin.extend(bytes);
    (start, bytes.len())
}

pub(super) fn encode(geode: &Geode) -> Result<(Vec<u8>, [f64; 3], [f64; 3]), String> {
    let mesh = &geode.mesh;
    if mesh.positions.is_empty() || mesh.indices.is_empty() {
        return Err("OSGB 几何没有三角形".into());
    }
    if geode.material.image.is_some() && mesh.texcoords.is_none() {
        return Err("OSGB 纹理缺少坐标".into());
    }
    let mut bin = Vec::new();
    let mut views = Vec::<Value>::new();
    let mut accessors = Vec::<Value>::new();
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    let mut vertices = Vec::with_capacity(mesh.positions.len() * 12);
    for p in &mesh.positions {
        let p = [p[0], p[2], -p[1]];
        for i in 0..3 {
            min[i] = min[i].min(p[i]);
            max[i] = max[i].max(p[i]);
            vertices.extend(p[i].to_le_bytes());
        }
    }
    let (off, len) = append(&mut bin, &vertices);
    views.push(json!({"buffer":0,"byteOffset":off,"byteLength":len,"target":34962}));
    accessors.push(json!({"bufferView":0,"componentType":5126,"count":mesh.positions.len(),"type":"VEC3","min":min,"max":max}));
    let mut attrs = json!({"POSITION":0});
    if let Some(normals) = &mesh.normals {
        let mut bytes = Vec::with_capacity(normals.len() * 12);
        for p in normals {
            for v in [p[0], p[2], -p[1]] {
                bytes.extend(v.to_le_bytes());
            }
        }
        let (off, len) = append(&mut bin, &bytes);
        let vi = views.len();
        views.push(json!({"buffer":0,"byteOffset":off,"byteLength":len,"target":34962}));
        let ai = accessors.len();
        accessors.push(
            json!({"bufferView":vi,"componentType":5126,"count":normals.len(),"type":"VEC3"}),
        );
        attrs["NORMAL"] = json!(ai);
    }
    if let Some(uvs) = &mesh.texcoords {
        let mut bytes = Vec::with_capacity(uvs.len() * 8);
        for uv in uvs {
            bytes.extend(uv[0].to_le_bytes());
            bytes.extend((1.0 - uv[1]).to_le_bytes());
        }
        let (off, len) = append(&mut bin, &bytes);
        let vi = views.len();
        views.push(json!({"buffer":0,"byteOffset":off,"byteLength":len,"target":34962}));
        let ai = accessors.len();
        accessors
            .push(json!({"bufferView":vi,"componentType":5126,"count":uvs.len(),"type":"VEC2"}));
        attrs["TEXCOORD_0"] = json!(ai);
    }
    let mut bytes = Vec::with_capacity(mesh.indices.len() * 4);
    for i in &mesh.indices {
        bytes.extend(i.to_le_bytes());
    }
    let (off, len) = append(&mut bin, &bytes);
    let vi = views.len();
    views.push(json!({"buffer":0,"byteOffset":off,"byteLength":len,"target":34963}));
    let indices = accessors.len();
    accessors.push(
        json!({"bufferView":vi,"componentType":5125,"count":mesh.indices.len(),"type":"SCALAR"}),
    );
    let color = geode
        .material
        .diffuse
        .unwrap_or([1.0; 4])
        .map(|v| v.clamp(0.0, 1.0));
    let mut material = json!({"pbrMetallicRoughness":{"baseColorFactor":color,"metallicFactor":0,"roughnessFactor":1},"doubleSided":true,"extensions":{"KHR_materials_unlit":{}}});
    let mut images = Vec::new();
    let mut textures = Vec::new();
    if let Some(image) = &geode.material.image {
        let mime = if image.starts_with(&[0xff, 0xd8, 0xff]) {
            "image/jpeg"
        } else if image.starts_with(b"\x89PNG\r\n\x1a\n") {
            "image/png"
        } else {
            return Err("OSGB 纹理格式不受支持".into());
        };
        let (off, len) = append(&mut bin, image);
        let vi = views.len();
        views.push(json!({"buffer":0,"byteOffset":off,"byteLength":len}));
        images.push(json!({"bufferView":vi,"mimeType":mime}));
        textures.push(json!({"source":0}));
        material["pbrMetallicRoughness"]["baseColorTexture"] = json!({"index":0});
    }
    let doc = json!({"asset":{"version":"2.0"},"extensionsUsed":["KHR_materials_unlit"],"scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],"meshes":[{"primitives":[{"attributes":attrs,"indices":indices,"material":0,"mode":4}]}],"materials":[material],"images":images,"textures":textures,"buffers":[{"byteLength":bin.len()}],"bufferViews":views,"accessors":accessors});
    let glb = crate::engines::mesh::make_glb(&doc, &bin)?;
    // Bounds are returned in the original Z-up scene frame for 3D Tiles.
    let zmin = [min[0] as f64, -(max[2] as f64), min[1] as f64];
    let zmax = [max[0] as f64, -(min[2] as f64), max[1] as f64];
    Ok((glb, zmin, zmax))
}
