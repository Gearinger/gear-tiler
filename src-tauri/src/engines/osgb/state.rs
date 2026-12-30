//! StateSet/Material/Texture2D decoding for uncompressed legacy OSGB.
use super::read_string;
use std::{collections::HashMap, io::Read};

#[derive(Debug, Clone, Default)]
pub(super) struct Material {
    pub diffuse: Option<[f32; 4]>,
    pub image: Option<Vec<u8>>,
}
#[derive(Clone)]
enum Object {
    State(Material),
    Material([f32; 4]),
    Texture(Vec<u8>),
    Image(Vec<u8>),
}
#[derive(Default)]
pub(super) struct Context {
    objects: HashMap<u32, Object>,
}
struct Reader<'a, R> {
    r: &'a mut R,
    version: u32,
    objects: &'a mut HashMap<u32, Object>,
}
impl<R: Read> Reader<'_, R> {
    fn read<const N: usize>(&mut self) -> Result<[u8; N], String> {
        let mut b = [0; N];
        self.r
            .read_exact(&mut b)
            .map_err(|e| format!("OSGB 材质数据不完整: {e}"))?;
        Ok(b)
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.read()?))
    }
    fn f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_le_bytes(self.read()?))
    }
    fn boolean(&mut self) -> Result<bool, String> {
        match self.read::<1>()?[0] {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err("OSGB 材质布尔值无效".into()),
        }
    }
    fn count(&mut self) -> Result<usize, String> {
        let n = self.u32()? as usize;
        if n > 100_000 {
            Err("OSGB 材质列表过大".into())
        } else {
            Ok(n)
        }
    }
    fn string(&mut self) -> Result<String, String> {
        read_string(self.r)
    }
    fn absent(&mut self, name: &str) -> Result<(), String> {
        if self.boolean()? {
            Err(format!("暂不支持 OSGB {name}"))
        } else {
            Ok(())
        }
    }
    fn base(&mut self) -> Result<(), String> {
        let _name = self.string()?;
        let _variance = self.u32()?;
        self.absent("用户数据")
    }
    fn object(&mut self) -> Result<Object, String> {
        let name = self.string()?;
        let id = self.u32()?;
        if let Some(object) = self.objects.get(&id) {
            return Ok(object.clone());
        }
        self.base()?;
        let obj = match name.as_str() {
            "osg::StateSet" => Object::State(self.state_set()?),
            "osg::Material" => {
                self.absent("材质更新回调")?;
                self.absent("材质事件回调")?;
                Object::Material(self.material()?)
            }
            "osg::Texture2D" => {
                self.absent("纹理更新回调")?;
                self.absent("纹理事件回调")?;
                Object::Texture(self.texture()?)
            }
            _ => return Err(format!("暂不支持 OSGB 材质对象 {name}")),
        };
        self.objects.insert(id, obj.clone());
        Ok(obj)
    }
    fn material(&mut self) -> Result<[f32; 4], String> {
        let _color_mode = self.u32()?;
        let mut diffuse = [1.0; 4];
        for field in 0..5 {
            if self.boolean()? {
                let _front_and_back = self.boolean()?;
                let n = if field == 4 { 1 } else { 4 };
                for face in 0..2 {
                    for k in 0..n {
                        let v = self.f32()?;
                        if field == 1 && face == 0 {
                            diffuse[k] = v;
                        }
                    }
                }
            }
        }
        if diffuse.iter().any(|v| !v.is_finite()) {
            return Err("OSGB 材质颜色无效".into());
        }
        Ok(diffuse)
    }
    fn image(&mut self) -> Result<Vec<u8>, String> {
        if self.version > 94 {
            let _class = self.string()?;
        }
        let id = self.u32()?;
        if let Some(object) = self.objects.get(&id) {
            return match object {
                Object::Image(bytes) => Ok(bytes.clone()),
                _ => Err("OSGB 图片对象引用类型错误".into()),
            };
        }
        let _name = self.string()?;
        let _hint = self.u32()?;
        let decision = self.u32()?;
        if decision != 1 {
            return Err(format!("暂不支持 OSGB 图片存储方式 {decision}"));
        }
        let len = self.u32()? as usize;
        if len > 128 * 1024 * 1024 {
            return Err("OSGB 图片过大".into());
        }
        let mut bytes = vec![0; len];
        self.r
            .read_exact(&mut bytes)
            .map_err(|e| format!("OSGB 图片数据不完整: {e}"))?;
        self.base()?;
        if !(bytes.starts_with(&[0xff, 0xd8, 0xff]) || bytes.starts_with(b"\x89PNG\r\n\x1a\n")) {
            return Err("暂不支持此 OSGB 图片格式".into());
        }
        self.objects.insert(id, Object::Image(bytes.clone()));
        Ok(bytes)
    }
    fn texture(&mut self) -> Result<Vec<u8>, String> {
        for _ in 0..5 {
            if self.boolean()? {
                let _ = self.u32()?;
            }
        }
        let _anisotropy = self.f32()?;
        for _ in 0..4 {
            let _ = self.boolean()?;
        }
        let _border = self.read::<32>()?;
        let _width = self.u32()?;
        let _format = self.u32()?;
        for _ in 0..3 {
            if self.boolean()? {
                let _ = self.u32()?;
            }
        }
        let _shadow = self.boolean()?;
        let _compare = self.u32()?;
        let _shadow_mode = self.u32()?;
        let _ambient = self.f32()?;
        if self.version >= 95 && self.boolean()? {
            return Err("暂不支持 OSGB 图片附件".into());
        }
        if self.version >= 98 && self.boolean()? {
            let _swizzle = self.string()?;
        }
        let image = if self.boolean()? {
            self.image()?
        } else {
            return Err("OSGB 纹理缺少图片".into());
        };
        let _width = self.u32()?;
        let _height = self.u32()?;
        Ok(image)
    }
    fn modes(&mut self) -> Result<(), String> {
        for _ in 0..self.count()? {
            let _mode = self.u32()?;
            let _value = self.u32()?;
        }
        Ok(())
    }
    fn attributes(&mut self, result: &mut Material) -> Result<(), String> {
        for _ in 0..self.count()? {
            let obj = self.object()?;
            let _value = self.u32()?;
            match obj {
                Object::Material(value) => result.diffuse = Some(value),
                Object::Texture(value) => result.image = Some(value),
                Object::State(_) | Object::Image(_) => return Err("OSGB 状态属性类型错误".into()),
            }
        }
        Ok(())
    }
    fn state_set(&mut self) -> Result<Material, String> {
        let mut result = Material::default();
        if self.boolean()? {
            self.modes()?;
        }
        if self.boolean()? {
            self.attributes(&mut result)?;
        }
        if self.boolean()? {
            for _ in 0..self.count()? {
                self.modes()?;
            }
        }
        if self.boolean()? {
            for _ in 0..self.count()? {
                self.attributes(&mut result)?;
            }
        }
        self.absent("Uniform 状态")?;
        let _hint = self.u32()?;
        let _mode = self.u32()?;
        let _bin = self.u32()?;
        let _name = self.string()?;
        let _nest = self.boolean()?;
        self.absent("状态更新回调")?;
        self.absent("状态事件回调")?;
        Ok(result)
    }
}

pub(super) fn read_optional(
    input: &mut impl Read,
    version: u32,
    context: &mut Context,
) -> Result<Material, String> {
    let mut reader = Reader {
        r: input,
        version,
        objects: &mut context.objects,
    };
    if !reader.boolean()? {
        return Ok(Material::default());
    }
    match reader.object()? {
        Object::State(s) => Ok(s),
        _ => Err("OSGB 几何状态不是 StateSet".into()),
    }
}
