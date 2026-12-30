use super::{binary_value, clear_checkpoints, load_checkpoint, save_checkpoint, Bounds, Point};
use crate::splat_options::SplatOptions;
use flate2::{read::GzDecoder, write::GzEncoder, Compression};
use serde_json::{json, Value};
use std::hash::{Hash, Hasher};
use std::{
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::Path,
};

const MAGIC: u32 = 0x5053474e;
const GAUSSIAN: &str = "KHR_gaussian_splatting";
const SPZ: &str = "KHR_gaussian_splatting_compression_spz_2";
#[derive(Clone, Copy)]
struct Splat {
    p: Point,
    alpha: u8,
    color: [u8; 3],
    scale: [u8; 3],
    rotation: [u8; 4],
    sh: [u8; 45],
}
impl Default for Splat {
    fn default() -> Self {
        Self {
            p: [0.; 3],
            alpha: 255,
            color: [128; 3],
            scale: [128; 3],
            rotation: [128, 128, 128, 0],
            sh: [128; 45],
        }
    }
}
#[derive(Clone, Copy)]
struct Encoding {
    version: u32,
    degree: u8,
    flags: u8,
}
impl Encoding {
    fn sh_size(self) -> usize {
        ((self.degree as usize + 1).pow(2) - 1) * 3
    }
    fn rot_size(self) -> usize {
        if self.version == 2 {
            3
        } else {
            4
        }
    }
}

struct Output<'a> {
    path: &'a Path,
    encoding: Encoding,
    options: &'a SplatOptions,
    pending: Vec<Splat>,
    children: Vec<Value>,
    bounds: Bounds,
    count: u64,
}
impl Output<'_> {
    fn add(&mut self, point: Splat) -> Result<(), String> {
        if point.p.iter().any(|v| !v.is_finite()) {
            return Err("3DGS 坐标无效".into());
        }
        self.bounds.insert(tile_coords(point.p));
        self.count += 1;
        self.pending.push(point);
        if self.pending.len() == self.options.chunk_size {
            self.flush()?;
        }
        Ok(())
    }
    fn flush(&mut self) -> Result<(), String> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let name = format!("splats-{}", self.children.len());
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.options.chunk_size.hash(&mut hasher);
        self.options.leaf_size.hash(&mut hasher);
        self.options.lod_sample_size.hash(&mut hasher);
        self.encoding.version.hash(&mut hasher);
        self.encoding.degree.hash(&mut hasher);
        self.encoding.flags.hash(&mut hasher);
        for p in &self.pending {
            p.p.map(f64::to_bits).hash(&mut hasher);
            p.alpha.hash(&mut hasher);
            p.color.hash(&mut hasher);
            p.scale.hash(&mut hasher);
            p.rotation.hash(&mut hasher);
            p.sh.hash(&mut hasher);
        }
        let digest = hasher.finish();
        let tile = if let Some(tile) = load_checkpoint(self.path, &name, digest) {
            tile
        } else {
            let tile = tree(
                self.path,
                &name,
                &mut self.pending,
                self.encoding,
                [0.; 3],
                self.options,
            )?;
            save_checkpoint(self.path, &name, digest, &tile)?;
            tile
        };
        self.children.push(tile);
        println!(
            "3DGS 已完成 {} 个分块，已读取 {} 个高斯点",
            self.children.len(),
            self.count
        );
        self.pending.clear();
        Ok(())
    }
}
fn tile_coords(p: Point) -> Point {
    [p[0], -p[2], p[1]]
}
fn byte(v: f64) -> u8 {
    v.round().clamp(0., 255.) as u8
}
fn rotation(q: [f64; 4]) -> [u8; 4] {
    let norm = q.iter().map(|v| v * v).sum::<f64>().sqrt();
    if norm == 0. || !norm.is_finite() {
        return [128, 128, 128, 0];
    }
    let sign = if q[3] < 0. { -1. } else { 1. };
    [
        byte(q[0] / norm * 127.5 * sign + 127.5),
        byte(q[1] / norm * 127.5 * sign + 127.5),
        byte(q[2] / norm * 127.5 * sign + 127.5),
        0,
    ]
}
fn pad_bounds(point: &Splat, bounds: &mut Bounds) {
    let p = tile_coords(point.p);
    let size = point
        .scale
        .iter()
        .map(|&s| (s as f64 / 16. - 10.).exp())
        .fold(0., f64::max)
        * 3.;
    bounds.insert(p.map(|v| v - size));
    bounds.insert(p.map(|v| v + size));
}
fn tree(
    dir: &Path,
    name: &str,
    points: &mut [Splat],
    enc: Encoding,
    parent: Point,
    options: &SplatOptions,
) -> Result<Value, String> {
    let mut bounds = Bounds::empty();
    let mut raw = Bounds::empty();
    for p in points.iter() {
        pad_bounds(p, &mut bounds);
        raw.insert(p.p);
    }
    let center = raw.center();
    let center_tile = tile_coords(center);
    let delta: Point = std::array::from_fn(|i| center_tile[i] - parent[i]);
    let mut b = bounds.tile_box();
    for i in 0..3 {
        b[i] -= center_tile[i];
    }
    let mut tile = json!({"boundingVolume":{"box":b},"transform":[1.,0.,0.,0.,0.,1.,0.,0.,0.,0.,1.,0.,delta[0],delta[1],delta[2],1.],"geometricError":0,"content":{"uri":format!("{name}.glb")}});
    if points.len() > options.leaf_size {
        let axis = (0..3)
            .max_by(|&a, &b| (raw.max[a] - raw.min[a]).total_cmp(&(raw.max[b] - raw.min[b])))
            .unwrap();
        let middle = points.len() / 2;
        points.select_nth_unstable_by(middle, |a, b| a.p[axis].total_cmp(&b.p[axis]));
        let sample_count = options.lod_sample_size.min(points.len() / 2);
        let sample: Vec<_> = (0..sample_count)
            .map(|index| points[index * points.len() / sample_count])
            .collect();
        write_spz_glb(&dir.join(format!("{name}.glb")), &sample, center, enc)?;
        let (left, right) = points.split_at_mut(middle);
        tile["children"] = json!([
            tree(dir, &format!("{name}-0"), left, enc, center_tile, options)?,
            tree(dir, &format!("{name}-1"), right, enc, center_tile, options)?
        ]);
        tile["geometricError"] = json!((raw.max[axis] - raw.min[axis]).max(0.001) / 16.);
        tile["refine"] = json!("REPLACE");
    } else {
        write_spz_glb(&dir.join(format!("{name}.glb")), points, center, enc)?;
    }
    Ok(tile)
}
fn write_spz_glb(
    path: &Path,
    points: &[Splat],
    center: Point,
    enc: Encoding,
) -> Result<(), String> {
    let mut bounds = Bounds::empty();
    for p in points {
        bounds.insert(std::array::from_fn(|i| p.p[i] - center[i]));
    }
    let max = bounds
        .min
        .iter()
        .chain(bounds.max.iter())
        .map(|v| v.abs())
        .fold(0., f64::max);
    let bits = (0..=12)
        .rev()
        .find(|b| max * (1u32 << b) as f64 <= 8_388_607.)
        .ok_or("单瓦片坐标超出 SPZ 24 位范围")?;
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    let mut write = |bytes: &[u8]| gz.write_all(bytes).map_err(|e| e.to_string());
    write(&MAGIC.to_le_bytes())?;
    write(&enc.version.to_le_bytes())?;
    write(&(points.len() as u32).to_le_bytes())?;
    write(&[enc.degree, bits as u8, enc.flags & 1, 0])?;
    for p in points {
        for i in 0..3 {
            let v = ((p.p[i] - center[i]) * (1u32 << bits) as f64).round() as i32;
            write(&v.to_le_bytes()[..3])?;
        }
    }
    for p in points {
        write(&[p.alpha])?;
    }
    for p in points {
        write(&p.color)?;
    }
    for p in points {
        write(&p.scale)?;
    }
    for p in points {
        write(&p.rotation[..enc.rot_size()])?;
    }
    for p in points {
        write(&p.sh[..enc.sh_size()])?;
    }
    let mut bin = gz.finish().map_err(|e| e.to_string())?;
    let payload_len = bin.len();
    let count = points.len();
    let mut accessors = vec![
        json!({"componentType":5126,"count":count,"type":"VEC3","min":bounds.min,"max":bounds.max}),
        json!({"componentType":5126,"count":count,"type":"VEC3"}),
        json!({"componentType":5126,"count":count,"type":"VEC4"}),
        json!({"componentType":5121,"normalized":true,"count":count,"type":"VEC4"}),
    ];
    let mut attributes = json!({"POSITION":0,"KHR_gaussian_splatting:SCALE":1,"KHR_gaussian_splatting:ROTATION":2,"COLOR_0":3});
    for degree in 1..=enc.degree {
        for coef in 0..2 * degree + 1 {
            attributes[format!("KHR_gaussian_splatting:SH_DEGREE_{degree}_COEF_{coef}")] =
                json!(accessors.len());
            accessors.push(json!({"componentType":5126,"count":count,"type":"VEC3"}));
        }
    }
    let mut doc=serde_json::to_vec(&json!({
        "asset":{"version":"2.0"},"extensionsUsed":[GAUSSIAN,SPZ],"extensionsRequired":[GAUSSIAN,SPZ],
        "scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],
        "meshes":[{"primitives":[{"attributes":attributes,"mode":0,"extensions":{"KHR_gaussian_splatting":{"extensions":{"KHR_gaussian_splatting_compression_spz_2":{"bufferView":0}}}}}]}],
        "buffers":[{"byteLength":payload_len}],"bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":payload_len}],"accessors":accessors
    })).map_err(|e|e.to_string())?;
    while doc.len() % 4 != 0 {
        doc.push(b' ');
    }
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    let mut file = File::create(path).map_err(|e| e.to_string())?;
    for bytes in [
        b"glTF".as_slice(),
        &2u32.to_le_bytes(),
        &((doc.len() + bin.len() + 28) as u32).to_le_bytes(),
        &(doc.len() as u32).to_le_bytes(),
        b"JSON",
        &doc,
        &(bin.len() as u32).to_le_bytes(),
        b"BIN\0",
        &bin,
    ] {
        file.write_all(bytes).map_err(|e| e.to_string())?;
    }
    Ok(())
}
fn read_bytes<const N: usize>(reader: &mut impl Read) -> Result<[u8; N], String> {
    let mut bytes = [0; N];
    reader.read_exact(&mut bytes).map_err(|e| e.to_string())?;
    Ok(bytes)
}
fn read_spz(input: &Path, out: &mut Output) -> Result<(), String> {
    // Decompress to disk so attribute streams can be read in bounded point batches.
    let scratch = out.path.join("spz-input.raw");
    let result = (|| {
        let raw = File::open(input).map_err(|e| e.to_string())?;
        let mut decoder = GzDecoder::new(raw);
        let header = read_bytes::<16>(&mut decoder)?;
        let version = u32::from_le_bytes(header[4..8].try_into().unwrap());
        if u32::from_le_bytes(header[..4].try_into().unwrap()) != MAGIC
            || !matches!(version, 2 | 3)
            || header[12] > 3
            || header[13] > 23
            || header[14] & !1 != 0
        {
            return Err("当前 SPZ 支持无扩展的 gzip v2/v3，尚不支持 SPZ v4 或旧版附加扩展".into());
        }
        let count = u32::from_le_bytes(header[8..12].try_into().unwrap()) as usize;
        out.encoding = Encoding {
            version,
            degree: header[12],
            flags: header[14],
        };
        let sizes = [9, 1, 3, 3, out.encoding.rot_size(), out.encoding.sh_size()];
        let expected = count
            .checked_mul(sizes.iter().sum())
            .ok_or("SPZ 体积溢出")?;
        let mut file = File::create(&scratch).map_err(|e| e.to_string())?;
        let copied = io::copy(
            &mut Read::by_ref(&mut decoder).take(expected as u64 + 1),
            &mut file,
        )
        .map_err(|e| e.to_string())?;
        if copied != expected as u64 {
            return Err("SPZ 属性数据长度不一致".into());
        }
        drop(file);
        let mut file = File::open(&scratch).map_err(|e| e.to_string())?;
        let mut offsets = [0; 6];
        for i in 1..6 {
            offsets[i] = offsets[i - 1] + count * sizes[i - 1];
        }
        let factor = (1u32 << header[13]) as f64;
        for start in (0..count).step_by(out.options.chunk_size) {
            let n = (count - start).min(out.options.chunk_size);
            let mut chunks = Vec::new();
            for i in 0..6 {
                let mut data = vec![0; n * sizes[i]];
                file.seek(SeekFrom::Start((offsets[i] + start * sizes[i]) as u64))
                    .map_err(|e| e.to_string())?;
                file.read_exact(&mut data).map_err(|e| e.to_string())?;
                chunks.push(data);
            }
            for i in 0..n {
                let mut point = Splat::default();
                for axis in 0..3 {
                    let pos = (i * 3 + axis) * 3;
                    let raw = &chunks[0][pos..pos + 3];
                    point.p[axis] = i32::from_le_bytes([
                        raw[0],
                        raw[1],
                        raw[2],
                        if raw[2] & 128 != 0 { 255 } else { 0 },
                    ]) as f64
                        / factor;
                }
                point.alpha = chunks[1][i];
                point.color.copy_from_slice(&chunks[2][i * 3..i * 3 + 3]);
                point.scale.copy_from_slice(&chunks[3][i * 3..i * 3 + 3]);
                let rot = sizes[4];
                let sh = sizes[5];
                point.rotation[..rot].copy_from_slice(&chunks[4][i * rot..i * rot + rot]);
                point.sh[..sh].copy_from_slice(&chunks[5][i * sh..i * sh + sh]);
                out.add(point)?;
            }
        }
        Ok(())
    })();
    if scratch.exists() {
        let _ = fs::remove_file(&scratch);
    }
    result
}
fn read_splat(input: &Path, out: &mut Output) -> Result<(), String> {
    let file = File::open(input).map_err(|e| e.to_string())?;
    let length = file.metadata().map_err(|e| e.to_string())?.len();
    if length == 0 || length % 32 != 0 {
        return Err("SPLAT 仅支持标准 32 字节记录格式".into());
    }
    let mut reader = BufReader::new(file);
    for _ in 0..length / 32 {
        let record = read_bytes::<32>(&mut reader)?;
        let floats =
            |i: usize| f32::from_le_bytes(record[i * 4..i * 4 + 4].try_into().unwrap()) as f64;
        let mut p = Splat::default();
        p.p = [floats(0), floats(1), floats(2)];
        for i in 0..3 {
            let scale = floats(i + 3);
            if scale <= 0. || !scale.is_finite() {
                return Err("SPLAT 缩放值无效".into());
            }
            p.scale[i] = byte((scale.ln() + 10.) * 16.);
            let coeff = (record[24 + i] as f64 / 255. - 0.5) / 0.2820947918;
            p.color[i] = byte((coeff * 0.15 + 0.5) * 255.);
        }
        p.alpha = record[27];
        let quaternion =
            [record[29], record[30], record[31], record[28]].map(|v| (v as f64 - 128.) / 128.);
        p.rotation = rotation(quaternion);
        out.add(p)?;
    }
    Ok(())
}
fn read_ply(input: &Path, out: &mut Output) -> Result<(), String> {
    let mut reader = BufReader::new(File::open(input).map_err(|e| e.to_string())?);
    let mut line = String::new();
    reader.read_line(&mut line).map_err(|e| e.to_string())?;
    if line.trim() != "ply" {
        return Err("不是 PLY 文件".into());
    }
    let mut encoding = "";
    let mut properties = Vec::<(String, String)>::new();
    let mut count = 0usize;
    let mut vertex = false;
    let mut seen_element = false;
    loop {
        line.clear();
        if reader.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
            return Err("PLY 头部数据截断".into());
        }
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields.as_slice() {
            ["format", "ascii", _] => encoding = "ascii",
            ["format", "binary_little_endian", _] => encoding = "little",
            ["format", "binary_big_endian", _] => encoding = "big",
            ["element", "vertex", value] => {
                if seen_element {
                    return Err("PLY vertex 必须是首元素".into());
                }
                seen_element = true;
                vertex = true;
                count = value.parse().map_err(|_| "PLY 顶点数无效")?;
            }
            ["element", _, _] => {
                vertex = false;
                seen_element = true;
            }
            ["property", kind, name] if vertex => {
                properties.push((kind.to_string(), name.to_string()))
            }
            ["property", "list", ..] if vertex => return Err("不支持 PLY 顶点列表属性".into()),
            ["end_header"] => break,
            _ => {}
        }
    }
    if encoding.is_empty() {
        return Err("无法识别 PLY 编码".into());
    }
    let lookup = |name: &str| {
        properties
            .iter()
            .position(|(_, p)| p == name)
            .ok_or_else(|| format!("3DGS PLY 缺少 {name} 属性"))
    };
    let xyz = [lookup("x")?, lookup("y")?, lookup("z")?];
    let scale = [lookup("scale_0")?, lookup("scale_1")?, lookup("scale_2")?];
    let dc = [lookup("f_dc_0")?, lookup("f_dc_1")?, lookup("f_dc_2")?];
    let rot = [
        lookup("rot_1")?,
        lookup("rot_2")?,
        lookup("rot_3")?,
        lookup("rot_0")?,
    ];
    let opacity = lookup("opacity")?;
    let sh_count = properties
        .iter()
        .filter(|(_, p)| p.starts_with("f_rest_"))
        .count();
    out.encoding.degree = match sh_count {
        0 => 0,
        9 => 1,
        24 => 2,
        45 => 3,
        _ => return Err("不支持 PLY 球谐阶数".into()),
    };
    let coef = sh_count / 3;
    let indices: Vec<_> = (0..sh_count)
        .map(|i| lookup(&format!("f_rest_{i}")))
        .collect::<Result<_, _>>()?;
    let mut values = vec![0.; properties.len()];
    for _ in 0..count {
        if encoding == "ascii" {
            line.clear();
            if reader.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
                return Err("3DGS PLY 顶点数据截断".into());
            }
            let mut fields = line.split_whitespace();
            for value in &mut values {
                *value = fields
                    .next()
                    .ok_or("PLY 缺少属性值")?
                    .parse()
                    .map_err(|_| "PLY 数值无效")?;
            }
        } else {
            for (i, (kind, _)) in properties.iter().enumerate() {
                values[i] = binary_value(&mut reader, kind, encoding == "little")?;
            }
        }
        if values.iter().any(|v| !v.is_finite()) {
            return Err("PLY 属性包含非有限值".into());
        }
        let mut p = Splat::default();
        p.p = xyz.map(|i| values[i]);
        p.scale = scale.map(|i| byte((values[i] + 10.) * 16.));
        p.color = dc.map(|i| byte((values[i] * 0.15 + 0.5) * 255.));
        p.rotation = rotation(rot.map(|i| values[i]));
        p.alpha = byte(255. / (1. + (-values[opacity]).exp()));
        for k in 0..coef {
            for channel in 0..3 {
                p.sh[k * 3 + channel] = byte(values[indices[channel * coef + k]] * 128. + 128.);
            }
        }
        out.add(p)?;
    }
    Ok(())
}
pub fn run(
    input: &Path,
    output: &Path,
    crs: Option<&str>,
    options: &SplatOptions,
) -> Result<String, String> {
    options.validate()?;
    let crs = crs.filter(|v| *v != "LOCAL");
    let placement = super::enu_transform(crs)?;
    if placement.is_none() && crs.is_some_and(|value| !value.trim().is_empty()) {
        return Err("当前 3DGS 仅支持局部坐标或 ENU 地理定位".into());
    }
    let extension = input
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !matches!(extension.as_str(), "ply" | "spz" | "splat") {
        return Err("不支持的 3DGS 文件格式".into());
    }
    fs::create_dir_all(output).map_err(|e| e.to_string())?;
    let mut out = Output {
        path: output,
        encoding: Encoding {
            version: 2,
            degree: 0,
            flags: 0,
        },
        options,
        pending: Vec::with_capacity(options.chunk_size),
        children: Vec::new(),
        bounds: Bounds::empty(),
        count: 0,
    };
    match extension.as_str() {
        "ply" => read_ply(input, &mut out)?,
        "spz" => read_spz(input, &mut out)?,
        _ => read_splat(input, &mut out)?,
    }
    out.flush()?;
    if out.count == 0 {
        return Err("3DGS 数据没有高斯点".into());
    }
    // Include the Gaussian extents of every top-level tile in the root box.
    let mut bounds = Bounds::empty();
    for child in &out.children {
        let b = child["boundingVolume"]["box"]
            .as_array()
            .ok_or("3DGS 包围盒错误")?;
        let t = child["transform"].as_array().ok_or("3DGS 变换错误")?;
        let c: Point =
            std::array::from_fn(|i| b[i].as_f64().unwrap() + t[12 + i].as_f64().unwrap());
        let h = [
            b[3].as_f64().unwrap(),
            b[7].as_f64().unwrap(),
            b[11].as_f64().unwrap(),
        ];
        bounds.insert(std::array::from_fn(|i| c[i] - h[i]));
        bounds.insert(std::array::from_fn(|i| c[i] + h[i]));
    }
    let err = (0..3)
        .map(|i| bounds.max[i] - bounds.min[i])
        .fold(1., f64::max);
    let mut doc = json!({"asset":{"version":"1.1"},"geometricError":err,"extensionsUsed":["3DTILES_content_gltf"],"extensionsRequired":["3DTILES_content_gltf"],"extensions":{"3DTILES_content_gltf":{"extensionsUsed":[GAUSSIAN,SPZ],"extensionsRequired":[GAUSSIAN,SPZ]}},"root":{"boundingVolume":{"box":bounds.tile_box()},"geometricError":err,"refine":"ADD","children":out.children}});
    if let Some(matrix) = placement {
        super::apply_placement(&mut doc, matrix);
    }
    fs::write(
        output.join("tileset.json"),
        serde_json::to_vec_pretty(&doc).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    clear_checkpoints(output, "splats", out.children.len())?;
    Ok(format!("3DGS 切片完成：{} 个高斯点", out.count))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn custom_chunk_leaf_and_lod_sizes() {
        let directory =
            std::env::temp_dir().join(format!("gear-splat-config-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&directory).unwrap();
        let input = directory.join("scene.splat");
        let output = directory.join("tiles");
        let mut file = File::create(&input).unwrap();
        for index in 0..1100 {
            for value in [index as f32, 2., 3., 0.1, 0.2, 0.3] {
                file.write_all(&value.to_le_bytes()).unwrap();
            }
            file.write_all(&[255, 128, 64, 200, 255, 128, 128, 128])
                .unwrap();
        }
        drop(file);
        let options = SplatOptions {
            chunk_size: 1000,
            leaf_size: 300,
            lod_sample_size: 100,
        };
        super::super::run_with_splat_options(
            "splat",
            &input,
            &output,
            "Gaussian splat 3D Tiles",
            None,
            Some(&options),
        )
        .unwrap();
        let doc: Value =
            serde_json::from_slice(&fs::read(output.join("tileset.json")).unwrap()).unwrap();
        let chunks = doc["root"]["children"].as_array().unwrap();
        assert_eq!(chunks.len(), 2);
        let count = |tile: &Value| {
            let filename = tile["content"]["uri"].as_str().unwrap();
            let glb = fs::read(output.join(filename)).unwrap();
            let len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
            let gltf: Value = serde_json::from_slice(&glb[20..20 + len]).unwrap();
            gltf["accessors"][0]["count"].as_u64().unwrap()
        };
        assert_eq!(count(&chunks[0]), 100);
        assert_eq!(count(&chunks[1]), 100);
        let first_children = chunks[0]["children"].as_array().unwrap();
        assert_eq!(first_children.len(), 2);
        let mut leaf_points = 0;
        for child in first_children {
            assert_eq!(count(child), 100);
            for leaf in child["children"].as_array().unwrap() {
                assert!(count(leaf) <= options.leaf_size as u64);
                leaf_points += count(leaf);
            }
        }
        assert_eq!(leaf_points, 1000);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn standard_splat_to_spz_and_spz_roundtrip() {
        let directory = std::env::temp_dir().join(format!("gear-splat-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&directory).unwrap();
        let src = directory.join("scene.splat");
        let dst = directory.join("tiles");
        let mut file = File::create(&src).unwrap();
        for vector in [[1f32, 2., 3., 0.1, 0.1, 0.2], [5., 6., 7., 0.1, 0.2, 0.1]] {
            for v in vector {
                file.write_all(&v.to_le_bytes()).unwrap();
            }
            file.write_all(&[255, 128, 64, 200, 255, 128, 128, 128])
                .unwrap();
        }
        drop(file);
        run(&src, &dst, None, &SplatOptions::default()).unwrap();
        let doc: Value =
            serde_json::from_slice(&fs::read(dst.join("tileset.json")).unwrap()).unwrap();
        assert_eq!(
            doc["extensions"]["3DTILES_content_gltf"]["extensionsRequired"][0],
            GAUSSIAN
        );
        let glb = fs::read(dst.join("splats-0.glb")).unwrap();
        let len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        let gltf: Value = serde_json::from_slice(&glb[20..20 + len]).unwrap();
        assert_eq!(gltf["accessors"][0]["count"], 2);
        assert_eq!(gltf["accessors"][3]["componentType"], 5121);
        assert_eq!(gltf["accessors"][3]["normalized"], true);
        let payload = gltf["bufferViews"][0]["byteLength"].as_u64().unwrap() as usize;
        let src = directory.join("scene.spz");
        fs::write(&src, &glb[20 + len + 8..20 + len + 8 + payload]).unwrap();
        let dst = directory.join("tiles2");
        run(&src, &dst, None, &SplatOptions::default()).unwrap();
        let glb = fs::read(dst.join("splats-0.glb")).unwrap();
        assert_eq!(&glb[..4], b"glTF");
        fs::remove_dir_all(directory).unwrap();
    }
}
