//! Legacy OSGB scene inspection and 3D Tiles conversion.
mod export;
mod geode;
mod geometry;
mod georef;
mod paged_lod;
mod scene;
mod state;
mod tiles;
use std::{
    fs,
    io::Read,
    path::Path,
};
pub(super) use tiles::run;

const MAGIC: [u8; 8] = [0xa1, 0x0e, 0x91, 0x6c, 0x45, 0x45, 0xfb, 0x1a];

#[derive(Debug, PartialEq)]
struct Header {
    kind: u32,
    version: u32,
    attributes: u32,
    compression: String,
}

fn read_string(reader: &mut impl Read) -> Result<String, String> {
    let mut length = [0u8; 4];
    reader
        .read_exact(&mut length)
        .map_err(|e| format!("OSGB 字符串长度不完整: {e}"))?;
    let length = u32::from_le_bytes(length) as usize;
    if length > 4096 {
        return Err("OSGB 字符串长度超出限制".into());
    }
    let mut bytes = vec![0; length];
    reader
        .read_exact(&mut bytes)
        .map_err(|e| format!("OSGB 字符串不完整: {e}"))?;
    String::from_utf8(bytes).map_err(|_| "OSGB 字符串不是有效 UTF-8".into())
}

fn header(file: &mut impl Read) -> Result<Header, String> {
    let mut bytes = [0u8; 20];
    file.read_exact(&mut bytes)
        .map_err(|e| format!("OSGB 文件头不完整: {e}"))?;
    if bytes[..8] != MAGIC {
        return Err("OSGB 文件头不受支持或文件已损坏".into());
    }
    let number = |offset| u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
    if number(16) & 3 != 0 {
        return Err("OSGB 自定义域或内嵌 schema 暂不支持".into());
    }
    Ok(Header {
        kind: number(8),
        version: number(12),
        attributes: number(16),
        compression: read_string(file)?,
    })
}

pub fn inspect(root: &Path) -> Result<String, String> {
    if !root.is_dir() {
        return Err("请选择 OSGB 数据目录。".into());
    }
    let path = tiles::roots(root)?.into_iter().next().ok_or("目录中未找到 OSGB 根瓦片。")?;
    let mut file = fs::File::open(&path).map_err(|e| format!("无法读取 OSGB 文件: {e}"))?;
    let header = header(&mut file)?;
    if header.kind != 1 {
        return Err(format!(
            "首个 OSGB 文件不是场景类型（类型 {}）",
            header.kind
        ));
    }
    let root_class = if header.compression == "0" {
        read_string(&mut file)?
    } else {
        format!("压缩格式 {}（暂不解析）", header.compression)
    };
    let lod_info = if root_class == "osg::PagedLOD" && header.compression == "0" {
        match paged_lod::parse(&mut file, header.version, header.attributes) {
            Ok(lod) => format!(
                "，包围球半径 {:?}，{} 个外部子节点",
                lod.radius,
                lod.files.iter().filter(|f| !f.is_empty()).count()
            ),
            Err(error) => format!("，根节点尚未解析：{error}"),
        }
    } else if root_class == "osg::Geode" && header.compression == "0" {
        match geode::parse(
            &mut file,
            header.version,
            header.attributes,
            &mut geode::Context::default(),
        ) {
            Ok(geode) => format!(
                "，{} 个顶点，{} 个三角形，{}",
                geode.mesh.positions.len(),
                geode.mesh.indices.len() / 3,
                if geode.material.image.is_some() {
                    "含纹理"
                } else {
                    "无纹理"
                }
            ),
            Err(error) => format!("，几何尚未解析：{error}"),
        }
    } else if root_class == "osg::Group" && header.compression == "0" {
        match paged_lod::parse_container(&mut file, header.version, header.attributes) {
            Ok(count) => format!("，包含 {count} 个内嵌对象"),
            Err(error) => format!("，根节点尚未解析：{error}"),
        }
    } else {
        String::new()
    };
    let metadata = if root.join("metadata.xml").is_file() {
        "包含 metadata.xml"
    } else {
        "未找到 metadata.xml"
    };
    Ok(format!("发现 OSGB 场景（版本 {}，根类型 {root_class}{lod_info}，{metadata}）；这里只检查一个文件，完整兼容性将在切片时验证。", header.version))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "set GEAR_OSGB_SAMPLE to a legacy Geode .osgb file"]
    fn real_geode_to_textured_glb() {
        let path = std::env::var_os("GEAR_OSGB_SAMPLE").expect("GEAR_OSGB_SAMPLE");
        let mut file = fs::File::open(path).unwrap();
        let header = header(&mut file).unwrap();
        assert_eq!(read_string(&mut file).unwrap(), "osg::Geode");
        let geode = geode::parse(
            &mut file,
            header.version,
            header.attributes,
            &mut geode::Context::default(),
        )
        .unwrap();
        assert!(geode.material.image.is_some());
        assert!(geode.mesh.texcoords.is_some());
        let (glb, min, max) = export::encode(&geode).unwrap();
        let doc = gltf::Gltf::from_slice(&glb).unwrap();
        assert_eq!(doc.meshes().count(), 1);
        assert_eq!(doc.images().count(), 1);
        assert!((0..3).all(|i| min[i] <= max[i]));
        eprintln!(
            "{} vertices, {} triangles, textured GLB {} bytes",
            geode.mesh.positions.len(),
            geode.mesh.indices.len() / 3,
            glb.len()
        );
    }
    #[test]
    fn rejects_truncated_and_oversized_strings() {
        assert!(read_string(&mut &b"\x05\x00\x00\x00ab"[..]).is_err());
        assert!(read_string(&mut &5000u32.to_le_bytes()[..]).is_err());
    }
    #[test]
    fn detects_valid_and_invalid_headers() {
        let root = std::env::temp_dir().join(format!("gear-osgb-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("Data/tile")).unwrap();
        assert!(inspect(&root).is_err());
        let file = root.join("Data/tile/tile.osgb");
        let mut data = MAGIC.to_vec();
        data.extend(1u32.to_le_bytes());
        data.extend(80u32.to_le_bytes());
        data.extend(0u32.to_le_bytes());
        data.extend(1u32.to_le_bytes());
        data.extend(b"0");
        data.extend(13u32.to_le_bytes());
        data.extend(b"osg::PagedLOD");
        fs::write(&file, &data).unwrap();
        assert!(inspect(&root).unwrap().contains("版本 80"));
        data[0] = 0;
        fs::write(&file, data).unwrap();
        assert!(inspect(&root).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
