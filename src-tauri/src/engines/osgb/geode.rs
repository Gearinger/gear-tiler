//! Geode envelope and first legacy Geometry drawable.
use super::{geometry, paged_lod, read_string, state};
use std::io::Read;

pub(super) struct Geode {
    pub mesh: geometry::Mesh,
    pub material: state::Material,
}
#[derive(Default)]
pub(super) struct Context {
    state: state::Context,
    geometry: geometry::Context,
}
fn flag(input: &mut impl Read) -> Result<bool, String> {
    let mut b = [0];
    input.read_exact(&mut b).map_err(|e| e.to_string())?;
    match b[0] {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err("OSGB Drawable 布尔字段无效".into()),
    }
}
fn integer(input: &mut impl Read) -> Result<u32, String> {
    let mut b = [0; 4];
    input.read_exact(&mut b).map_err(|e| e.to_string())?;
    Ok(u32::from_le_bytes(b))
}
fn absent(input: &mut impl Read, name: &str) -> Result<(), String> {
    if flag(input)? {
        Err(format!("暂不支持 OSGB Drawable {name}"))
    } else {
        Ok(())
    }
}

pub(super) fn parse(
    input: &mut impl Read,
    version: u32,
    attributes: u32,
    context: &mut Context,
) -> Result<Geode, String> {
    let count = paged_lod::parse_container(input, version, attributes)?;
    if count != 1 {
        return Err(format!(
            "暂仅支持包含一个 Drawable 的 Geode，实际 {count} 个"
        ));
    }
    let class = read_string(input)?;
    if class != "osg::Geometry" {
        return Err(format!("暂不支持 OSGB Drawable 类型 {class}"));
    }
    let _id = integer(input)?;
    let _name = read_string(input)?;
    let _variance = integer(input)?;
    absent(input, "用户数据")?;
    let material = state::read_optional(input, version, &mut context.state)?;
    absent(input, "初始包围盒")?;
    absent(input, "包围盒回调")?;
    absent(input, "形状")?;
    for _ in 0..3 {
        let _ = flag(input)?;
    }
    for name in ["更新回调", "事件回调", "裁剪回调", "绘制回调"] {
        absent(input, name)?;
    }
    let mesh = geometry::read_payload(input, version, &mut context.geometry)?;
    Ok(Geode { mesh, material })
}
