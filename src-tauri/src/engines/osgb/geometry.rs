//! Legacy (<112) Geometry payload reader for unbracketed OSGB.
//! Call after the osg::Object and osg::Drawable fields have been read.
use std::{collections::HashMap, io::Read};

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Mesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Option<Vec<[f32; 3]>>,
    pub texcoords: Option<Vec<[f32; 2]>>,
    pub indices: Vec<u32>,
}
#[derive(Clone)]
struct Array {
    components: usize,
    values: Vec<f32>,
}
#[derive(Default)]
pub(super) struct Context {
    arrays: HashMap<u32, Array>,
}
struct Reader<'a, R> {
    input: &'a mut R,
    arrays: &'a mut HashMap<u32, Array>,
    version: u32,
}
impl<R: Read> Reader<'_, R> {
    fn read<const N: usize>(&mut self) -> Result<[u8; N], String> {
        let mut b = [0; N];
        self.input
            .read_exact(&mut b)
            .map_err(|e| format!("OSGB 几何数据不完整: {e}"))?;
        Ok(b)
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.read()?))
    }
    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_le_bytes(self.read()?))
    }
    fn f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_le_bytes(self.read()?))
    }
    fn boolean(&mut self) -> Result<bool, String> {
        match self.read::<1>()?[0] {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err("OSGB 几何布尔值无效".into()),
        }
    }
    fn count(&mut self) -> Result<usize, String> {
        let n = self.u32()? as usize;
        if n > 10_000_000 {
            return Err("OSGB 几何数组过大".into());
        }
        Ok(n)
    }
    fn array(&mut self) -> Result<Array, String> {
        let id = self.u32()?;
        if let Some(a) = self.arrays.get(&id) {
            return Ok(a.clone());
        }
        let ty = self.u32()?;
        let components = match ty {
            6 => 1,
            15 => 2,
            16 => 3,
            17 => 4,
            _ => return Err(format!("暂不支持 OSGB 数组类型 {ty}")),
        };
        let n = self.count()?;
        let len = n.checked_mul(components).ok_or("OSGB 数组长度溢出")?;
        let mut values = Vec::with_capacity(len);
        for _ in 0..len {
            let v = self.f32()?;
            if !v.is_finite() {
                return Err("OSGB 几何包含非有限数值".into());
            }
            values.push(v);
        }
        let array = Array { components, values };
        self.arrays.insert(id, array.clone());
        Ok(array)
    }
    fn attribute(&mut self) -> Result<Option<Array>, String> {
        if !self.boolean()? {
            return Ok(None);
        }
        let array = if self.boolean()? {
            Some(self.array()?)
        } else {
            None
        };
        if self.boolean()? {
            return Err("暂不支持单独索引的 OSGB 顶点属性".into());
        }
        let _binding = self.u32()?;
        let _normalize = self.u32()?;
        Ok(array)
    }
    fn attribute_list(&mut self) -> Result<Vec<Option<Array>>, String> {
        if !self.boolean()? {
            return Ok(Vec::new());
        }
        let n = self.count()?;
        let mut list = Vec::with_capacity(n);
        for _ in 0..n {
            let a = if self.boolean()? {
                Some(self.array()?)
            } else {
                None
            };
            if self.boolean()? {
                return Err("暂不支持单独索引的 OSGB 顶点属性".into());
            }
            let _binding = self.u32()?;
            let _normalize = self.u32()?;
            list.push(a);
        }
        Ok(list)
    }
    fn primitive(&mut self) -> Result<(u32, Vec<u32>), String> {
        let ty = self.u32()?;
        let mode = self.u32()?;
        if self.version > 96 {
            let instances = self.u32()?;
            if instances > 1 {
                return Err("暂不支持 OSGB 实例化图元".into());
            }
        }
        let mut indices = Vec::new();
        match ty {
            50 => {
                let first = self.u32()?;
                let count = self.count()?;
                let end = first.checked_add(count as u32).ok_or("OSGB 图元索引溢出")?;
                indices.extend(first..end);
            }
            52..=54 => {
                let n = self.count()?;
                indices.reserve(n);
                for _ in 0..n {
                    indices.push(match ty {
                        52 => self.read::<1>()?[0] as u32,
                        53 => self.u16()? as u32,
                        _ => self.u32()?,
                    });
                }
            }
            _ => return Err(format!("暂不支持 OSGB 图元类型 {ty}")),
        }
        Ok((mode, indices))
    }
}

fn triangles(mode: u32, input: &[u32], output: &mut Vec<u32>) -> Result<(), String> {
    match mode {
        4 => {
            if input.len() % 3 != 0 {
                return Err("OSGB 三角形索引数量无效".into());
            }
            output.extend_from_slice(input);
        }
        5 => {
            for (i, tri) in input.windows(3).enumerate() {
                if i % 2 == 0 {
                    output.extend([tri[0], tri[1], tri[2]])
                } else {
                    output.extend([tri[1], tri[0], tri[2]])
                }
            }
        }
        6 => {
            if input.len() >= 3 {
                for i in 1..input.len() - 1 {
                    output.extend([input[0], input[i], input[i + 1]]);
                }
            }
        }
        _ => return Err(format!("暂不支持 OSGB 图元绘制模式 {mode}")),
    }
    Ok(())
}

pub(super) fn read_payload(
    input: &mut impl Read,
    version: u32,
    context: &mut Context,
) -> Result<Mesh, String> {
    if !(77..112).contains(&version) {
        return Err("暂不支持此版本的 OSGB 几何".into());
    }
    let mut r = Reader {
        input,
        arrays: &mut context.arrays,
        version,
    };
    let count = r.count()?;
    let mut indices = Vec::new();
    for _ in 0..count {
        let (mode, primitive) = r.primitive()?;
        triangles(mode, &primitive, &mut indices)?;
    }
    let positions = r.attribute()?.ok_or("OSGB 几何缺少顶点")?;
    let normals = r.attribute()?;
    let colors = r.attribute()?;
    let secondary = r.attribute()?;
    let fog = r.attribute()?;
    let texcoords = r.attribute_list()?.into_iter().next().flatten();
    let extra = r.attribute_list()?;
    let _fast_path = r.boolean()?;
    if colors.is_some() || secondary.is_some() || fog.is_some() || extra.iter().any(Option::is_some)
    {
        return Err("OSGB 顶点颜色或其他顶点属性尚不支持".into());
    }
    if positions.components != 3 {
        return Err("OSGB 顶点不是三维数组".into());
    }
    let vertices: Vec<[f32; 3]> = positions
        .values
        .chunks_exact(3)
        .map(|p| [p[0], p[1], p[2]])
        .collect();
    if indices.iter().any(|&i| i as usize >= vertices.len()) {
        return Err("OSGB 顶点索引越界".into());
    }
    if normals.as_ref().is_some_and(|a| a.components != 3)
        || texcoords.as_ref().is_some_and(|a| a.components != 2)
    {
        return Err("OSGB 顶点法线或纹理坐标维度不受支持".into());
    }
    let normals = normals
        .map(|a| {
            if a.components == 3 {
                Some(
                    a.values
                        .chunks_exact(3)
                        .map(|p| [p[0], p[1], p[2]])
                        .collect(),
                )
            } else {
                None
            }
        })
        .flatten();
    let texcoords = texcoords
        .map(|a| {
            if a.components == 2 {
                Some(a.values.chunks_exact(2).map(|p| [p[0], p[1]]).collect())
            } else {
                None
            }
        })
        .flatten();
    if normals
        .as_ref()
        .is_some_and(|v: &Vec<[f32; 3]>| v.len() != vertices.len())
        || texcoords
            .as_ref()
            .is_some_and(|v: &Vec<[f32; 2]>| v.len() != vertices.len())
    {
        return Err("OSGB 顶点属性长度不一致".into());
    }
    Ok(Mesh {
        positions: vertices,
        normals,
        texcoords,
        indices,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "optional real OSGB payload: set GEAR_OSGB_SAMPLE and GEAR_OSGB_GEOMETRY_OFFSET"]
    fn reads_real_legacy_payload() {
        use std::io::{Seek, SeekFrom};
        let path = std::env::var_os("GEAR_OSGB_SAMPLE").expect("GEAR_OSGB_SAMPLE");
        let offset: u64 = std::env::var("GEAR_OSGB_GEOMETRY_OFFSET")
            .unwrap()
            .parse()
            .unwrap();
        let mut file = std::fs::File::open(path).unwrap();
        file.seek(SeekFrom::Start(offset)).unwrap();
        let mesh = read_payload(&mut file, 80, &mut Context::default()).unwrap();
        assert!(!mesh.positions.is_empty() && !mesh.indices.is_empty());
        eprintln!(
            "{} vertices, {} triangles, UVs: {}",
            mesh.positions.len(),
            mesh.indices.len() / 3,
            mesh.texcoords.is_some()
        );
    }
    #[test]
    fn converts_triangle_strip_and_rejects_bad_mode() {
        let mut out = Vec::new();
        triangles(5, &[0, 1, 2, 3], &mut out).unwrap();
        assert_eq!(out, [0, 1, 2, 2, 1, 3]);
        assert!(triangles(1, &[0, 1], &mut out).is_err());
    }
    #[test]
    fn reads_legacy_triangle_payload() {
        let mut b = Vec::new();
        for v in [1u32, 53, 4, 3] {
            b.extend(v.to_le_bytes());
        }
        for v in [0u16, 1, 2] {
            b.extend(v.to_le_bytes());
        }
        b.extend([1, 1]);
        for v in [7u32, 16, 3] {
            b.extend(v.to_le_bytes());
        }
        for v in [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
            b.extend(v.to_le_bytes());
        }
        b.push(0);
        b.extend(4u32.to_le_bytes());
        b.extend(0u32.to_le_bytes());
        b.extend([0, 0, 0, 0, 0, 0, 0]);
        let mesh = read_payload(&mut b.as_slice(), 80, &mut Context::default()).unwrap();
        assert_eq!(mesh.positions.len(), 3);
        assert_eq!(mesh.indices, [0, 1, 2]);
        assert!(read_payload(&mut &b[..b.len() - 2], 80, &mut Context::default()).is_err());
    }
}
