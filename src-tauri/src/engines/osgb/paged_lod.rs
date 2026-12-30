//! Reader for uncompressed, unbracketed OSG 3.0–3.3 PagedLOD headers.
//! Geometry follows this header and must be parsed separately.
use super::read_string;
use std::io::Read;

#[derive(Debug, PartialEq)]
pub(super) struct PagedLod {
    pub center: Option<[f64; 3]>,
    pub radius: Option<f64>,
    pub range_mode: u32,
    pub ranges: Vec<[f32; 2]>,
    pub files: Vec<String>,
    pub embedded_children: u32,
}

fn read<const N: usize>(r: &mut impl Read) -> Result<[u8; N], String> {
    let mut data = [0; N];
    r.read_exact(&mut data)
        .map_err(|e| format!("OSGB 节点数据不完整: {e}"))?;
    Ok(data)
}
fn u32le(r: &mut impl Read) -> Result<u32, String> {
    Ok(u32::from_le_bytes(read(r)?))
}
fn f32le(r: &mut impl Read) -> Result<f32, String> {
    Ok(f32::from_le_bytes(read(r)?))
}
fn f64le(r: &mut impl Read) -> Result<f64, String> {
    Ok(f64::from_le_bytes(read(r)?))
}
fn boolean(r: &mut impl Read) -> Result<bool, String> {
    match read::<1>(r)?[0] {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err("OSGB 布尔字段无效".into()),
    }
}
fn absent(r: &mut impl Read, name: &str) -> Result<(), String> {
    if boolean(r)? {
        Err(format!("OSGB 节点包含尚不支持的 {name}"))
    } else {
        Ok(())
    }
}
fn count(r: &mut impl Read) -> Result<u32, String> {
    let n = u32le(r)?;
    if n > 100_000 {
        return Err("OSGB 节点列表长度异常".into());
    }
    Ok(n)
}

fn validate_version(version: u32, attributes: u32) -> Result<(), String> {
    if !(77..112).contains(&version) || attributes & 4 != 0 {
        return Err("当前仅解析无长度标记的 OSGB 版本 77–111".into());
    }
    Ok(())
}

fn node_base(r: &mut impl Read) -> Result<(), String> {
    let _id = u32le(r)?;
    let _name = read_string(r)?;
    let _variance = u32le(r)?;
    absent(r, "用户数据")?;
    absent(r, "初始包围球")?;
    for name in ["包围球回调", "更新回调", "事件回调", "裁剪回调"] {
        absent(r, name)?;
    }
    let _culling = boolean(r)?;
    let _mask = u32le(r)?;
    absent(r, "节点状态")?;
    Ok(())
}

/// Parse a Group/Geode envelope, leaving the first child object unread.
pub(super) fn parse_container(
    r: &mut impl Read,
    version: u32,
    attributes: u32,
) -> Result<u32, String> {
    validate_version(version, attributes)?;
    node_base(r)?;
    if boolean(r)? {
        count(r)
    } else {
        Ok(0)
    }
}

pub(super) fn parse(r: &mut impl Read, version: u32, attributes: u32) -> Result<PagedLod, String> {
    validate_version(version, attributes)?;
    node_base(r)?;
    let _center_mode = u32le(r)?;
    let (center, radius) = if boolean(r)? {
        let c = [f64le(r)?, f64le(r)?, f64le(r)?];
        let radius = f64le(r)?;
        if !c.iter().all(|v| v.is_finite()) || !radius.is_finite() || radius < 0.0 {
            return Err("OSGB 包围球无效".into());
        }
        (Some(c), Some(radius))
    } else {
        (None, None)
    };
    let range_mode = u32le(r)?;
    if range_mode > 1 {
        return Err("OSGB LOD 距离模式无效".into());
    }
    let mut ranges = Vec::new();
    if boolean(r)? {
        for _ in 0..count(r)? {
            ranges.push([f32le(r)?, f32le(r)?]);
        }
    }
    if boolean(r)? && boolean(r)? {
        let _database_path = read_string(r)?;
    }
    let _cannot_expire = u32le(r)?;
    let _disable_paging = boolean(r)?;
    let mut files = Vec::new();
    if boolean(r)? {
        for _ in 0..count(r)? {
            files.push(read_string(r)?);
        }
        for _ in 0..count(r)? {
            let _offset = f32le(r)?;
            let _scale = f32le(r)?;
        }
    }
    let embedded_children = if boolean(r)? { count(r)? } else { 0 };
    Ok(PagedLod {
        center,
        radius,
        range_mode,
        ranges,
        files,
        embedded_children,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn number(out: &mut Vec<u8>, value: u32) {
        out.extend(value.to_le_bytes());
    }
    fn string(out: &mut Vec<u8>, value: &str) {
        number(out, value.len() as u32);
        out.extend(value.as_bytes());
    }
    #[test]
    fn reads_paged_lod_sphere_ranges_and_file() {
        let mut bytes = Vec::new();
        number(&mut bytes, 1);
        string(&mut bytes, "");
        number(&mut bytes, 2);
        bytes.extend([0, 0, 0, 0, 0, 0, 1]);
        number(&mut bytes, u32::MAX);
        bytes.push(0);
        number(&mut bytes, 1);
        bytes.push(1);
        for value in [10.0f64, 20.0, 30.0, 5.0] {
            bytes.extend(value.to_le_bytes());
        }
        number(&mut bytes, 1);
        bytes.push(1);
        number(&mut bytes, 2);
        for value in [0.0f32, 24.0, 24.0, 1000.0] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend([1, 0]);
        number(&mut bytes, 0);
        bytes.extend([0, 1]);
        number(&mut bytes, 2);
        string(&mut bytes, "");
        string(&mut bytes, "child.osgb");
        number(&mut bytes, 2);
        for value in [0.0f32, 1.0, 0.0, 1.0] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.push(1);
        number(&mut bytes, 1);
        let lod = parse(&mut bytes.as_slice(), 80, 0).unwrap();
        assert_eq!(lod.center, Some([10.0, 20.0, 30.0]));
        assert_eq!(lod.radius, Some(5.0));
        assert_eq!(lod.ranges, [[0.0, 24.0], [24.0, 1000.0]]);
        assert_eq!(lod.files, ["", "child.osgb"]);
        assert_eq!(lod.embedded_children, 1);
        assert!(parse(&mut bytes.as_slice(), 80, 4).is_err());
        assert!(parse(&mut &bytes[..bytes.len() - 1], 80, 0).is_err());
    }

    #[test]
    fn reads_node_container_and_stops_at_first_child() {
        let mut bytes = Vec::new();
        number(&mut bytes, 1);
        string(&mut bytes, "");
        number(&mut bytes, 2);
        bytes.extend([0, 0, 0, 0, 0, 0, 1]);
        number(&mut bytes, u32::MAX);
        bytes.extend([0, 1]);
        number(&mut bytes, 1);
        string(&mut bytes, "osg::Geometry");
        let mut input = bytes.as_slice();
        assert_eq!(parse_container(&mut input, 80, 0).unwrap(), 1);
        assert_eq!(read_string(&mut input).unwrap(), "osg::Geometry");
    }
}
