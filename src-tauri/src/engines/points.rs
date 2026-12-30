#[path = "points/hierarchy.rs"]
mod hierarchy;
#[path = "splats.rs"]
mod splats;

use serde_json::{json, Value};
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;

const CHUNK: usize = 100_000;
type Point = [f64; 3];
#[derive(Clone, Copy)]
pub(super) struct Vertex {
    pub(super) position: Point,
    color: [u8; 3],
}

#[derive(Clone, Copy)]
struct Bounds {
    min: Point,
    max: Point,
}
impl Bounds {
    fn empty() -> Self {
        Self {
            min: [f64::INFINITY; 3],
            max: [f64::NEG_INFINITY; 3],
        }
    }
    fn insert(&mut self, p: Point) {
        for i in 0..3 {
            self.min[i] = self.min[i].min(p[i]);
            self.max[i] = self.max[i].max(p[i]);
        }
    }
    fn center(&self) -> Point {
        std::array::from_fn(|i| self.min[i] + (self.max[i] - self.min[i]) / 2.0)
    }
    fn tile_box(&self) -> [f64; 12] {
        let c = self.center();
        let h: Point = std::array::from_fn(|i| (self.max[i] - self.min[i]).max(0.001) / 2.0);
        [c[0], c[1], c[2], h[0], 0., 0., 0., h[1], 0., 0., 0., h[2]]
    }
}

struct Tiles<'a> {
    dir: &'a Path,
    points: Vec<Vertex>,
    children: Vec<hierarchy::Chunk>,
    bounds: Bounds,
    crs: Option<&'a str>,
    count: u64,
}
impl<'a> Tiles<'a> {
    fn point(&mut self, mut p: Point, color: [u8; 3]) -> Result<(), String> {
        if !p.iter().all(|v| v.is_finite()) {
            return Err("点云坐标包含非有限值".into());
        }
        if self.crs == Some("EPSG:4979") || self.crs == Some("EPSG:4326") {
            let longitude = p[0].to_radians();
            let latitude = p[1].to_radians();
            if p[1].abs() > 90. || p[0].abs() > 180. {
                return Err("无效经纬度坐标".into());
            }
            let e2 = 0.00669437999014;
            let n = 6378137.0 / (1. - e2 * latitude.sin().powi(2)).sqrt();
            p = [
                (n + p[2]) * latitude.cos() * longitude.cos(),
                (n + p[2]) * latitude.cos() * longitude.sin(),
                (n * (1. - e2) + p[2]) * latitude.sin(),
            ];
        }
        if matches!(self.crs, Some("EPSG:4978" | "EPSG:4979" | "EPSG:4326")) && p.iter().map(|v|v*v).sum::<f64>().sqrt() < 6_000_000. {
            return Err("ECEF 坐标距离地心过近，请检查源坐标系".into());
        }
        self.count += 1;
        self.points.push(Vertex { position: p, color });
        if self.points.len() == CHUNK {
            self.flush()?;
        }
        Ok(())
    }
    fn flush(&mut self) -> Result<(), String> {
        if self.points.is_empty() {
            return Ok(());
        }
        if let Some(crs) = self.crs.filter(|v| !v.starts_with("ENU:") && !matches!(*v, "EPSG:4326" | "EPSG:4979" | "EPSG:4978")) {
            super::point_crs::project(&mut self.points, crs)?;
        }
        for vertex in &self.points { self.bounds.insert(vertex.position); }
        let name = format!("points-{}", self.children.len());
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for vertex in &self.points {
            vertex.position.map(f64::to_bits).hash(&mut hasher);
            vertex.color.hash(&mut hasher);
        }
        let digest = hasher.finish();
        let samples = hierarchy::sample(&self.points);
        let tile = if let Some(tile) = load_checkpoint(self.dir, &name, digest) {
            tile
        } else {
            let tile = write_tree(self.dir, &name, &mut self.points, 0, [0.; 3])?;
            save_checkpoint(self.dir, &name, digest, &tile)?;
            tile
        };
        self.children.push(hierarchy::Chunk::new(tile, samples));
        println!(
            "点云已完成 {} 个分块，已读取 {} 个点",
            self.children.len(),
            self.count
        );
        self.points.clear();
        Ok(())
    }
}

// A chunk becomes reusable only after its tree and GLB headers
// have been validated and its checkpoint has been committed.
fn valid_tile_content(dir: &Path, tile: &Value) -> bool {
    let Some(name) = tile["content"]["uri"].as_str() else {
        return false;
    };
    if (!name.starts_with("points-") && !name.starts_with("splats-"))
        || Path::new(name).file_name().and_then(|v| v.to_str()) != Some(name)
        || !name.ends_with(".glb")
    {
        return false;
    }
    let Ok(mut file) = File::open(dir.join(name)) else {
        return false;
    };
    let mut header = [0; 12];
    if file.read_exact(&mut header).is_err()
        || &header[..4] != b"glTF"
        || u32::from_le_bytes(header[4..8].try_into().unwrap()) != 2
    {
        return false;
    }
    if file.metadata().ok().map(|v| v.len())
        != Some(u32::from_le_bytes(header[8..12].try_into().unwrap()) as u64)
    {
        return false;
    }
    tile["children"]
        .as_array()
        .is_none_or(|children| children.iter().all(|child| valid_tile_content(dir, child)))
}
fn load_checkpoint(dir: &Path, name: &str, digest: u64) -> Option<Value> {
    let file = dir.join(format!(".{name}.checkpoint.json"));
    let data = fs::read(file).ok()?;
    let value: Value = serde_json::from_slice(&data).ok()?;
    let tile = &value["tile"];
    if value["version"] != 1
        || value["digest"].as_u64() != Some(digest)
        || !valid_tile_content(dir, tile)
    {
        return None;
    }
    Some(tile.clone())
}
fn save_checkpoint(dir: &Path, name: &str, digest: u64, tile: &Value) -> Result<(), String> {
    let final_path = dir.join(format!(".{name}.checkpoint.json"));
    let temp_path = dir.join(format!(".{name}.checkpoint.tmp"));
    let bytes = serde_json::to_vec(&json!({"version":1,"digest":digest,"tile":tile}))
        .map_err(|e| e.to_string())?;
    let mut file = File::create(&temp_path).map_err(|e| e.to_string())?;
    file.write_all(&bytes)
        .and_then(|_| file.sync_all())
        .map_err(|e| e.to_string())?;
    drop(file);
    if final_path.exists() {
        fs::remove_file(&final_path).map_err(|e| e.to_string())?;
    }
    fs::rename(&temp_path, &final_path).map_err(|e| e.to_string())
}
fn clear_checkpoints(dir: &Path, prefix: &str, count: usize) -> Result<(), String> {
    for index in 0..count {
        let checkpoint = dir.join(format!(".{prefix}-{index}.checkpoint.json"));
        if checkpoint.exists() {
            fs::remove_file(checkpoint).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}
fn write_tree(
    dir: &Path,
    name: &str,
    points: &mut [Vertex],
    depth: usize,
    parent_center: Point,
) -> Result<Value, String> {
    let mut bounds = Bounds::empty();
    for p in points.iter() {
        bounds.insert(p.position);
    }
    let center = bounds.center();
    let mut box_coordinates = bounds.tile_box();
    box_coordinates[..3].fill(0.);
    let delta: Point = std::array::from_fn(|i| center[i] - parent_center[i]);
    let mut tile = json!({"boundingVolume":{"box":box_coordinates},"transform":[1.,0.,0.,0.,0.,1.,0.,0.,0.,0.,1.,0.,delta[0],delta[1],delta[2],1.],"geometricError":0});
    let filename = format!("{name}.glb");
    if points.len() > 25_000 && depth < 12 {
        let axis = (0..3)
            .max_by(|&a, &b| {
                (bounds.max[a] - bounds.min[a]).total_cmp(&(bounds.max[b] - bounds.min[b]))
            })
            .unwrap();
        let middle = points.len() / 2;
        points.select_nth_unstable_by(middle, |a, b| a.position[axis].total_cmp(&b.position[axis]));
        let step = (points.len() / 8192).max(2);
        let sample: Vec<_> = points.iter().step_by(step).copied().collect();
        write_glb(&dir.join(&filename), &sample, center).map_err(|e| e.to_string())?;
        let (left, right) = points.split_at_mut(middle);
        tile["children"] = json!([
            write_tree(dir, &format!("{name}-0"), left, depth + 1, center)?,
            write_tree(dir, &format!("{name}-1"), right, depth + 1, center)?
        ]);
        tile["geometricError"] = json!((bounds.max[axis] - bounds.min[axis]).max(0.001) / 32.0);
        tile["refine"] = json!("REPLACE");
    } else {
        write_glb(&dir.join(&filename), points, center).map_err(|e| e.to_string())?;
    }
    tile["content"] = json!({"uri":filename});
    Ok(tile)
}
fn write_glb(path: &Path, points: &[Vertex], c: Point) -> io::Result<()> {
    let mut bin = Vec::with_capacity(points.len() * 16);
    let mut bounds = Bounds::empty();
    for p in points {
        let p = p.position;
        let q = [
            (p[0] - c[0]) as f32,
            (p[2] - c[2]) as f32,
            -(p[1] - c[1]) as f32,
        ];
        bounds.insert(q.map(f64::from));
        for v in q {
            bin.extend(v.to_le_bytes());
        }
    }
    let positions_size = bin.len();
    for vertex in points {
        bin.extend([vertex.color[0], vertex.color[1], vertex.color[2], 255]);
    }
    let mut j = serde_json::to_vec(&json!({
        "asset":{"version":"2.0"}, "scene":0, "scenes":[{"nodes":[0]}],
        "nodes":[{"mesh":0}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0,"COLOR_0":1},"mode":0}]}],
        "buffers":[{"byteLength":bin.len()}],
        "bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":positions_size,"target":34962},{"buffer":0,"byteOffset":positions_size,"byteLength":points.len()*4,"target":34962}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":points.len(),"type":"VEC3","min":bounds.min,"max":bounds.max},{"bufferView":1,"componentType":5121,"normalized":true,"count":points.len(),"type":"VEC4"}]
    }))?;
    while j.len() % 4 != 0 {
        j.push(b' ');
    }
    let mut f = File::create(path)?;
    f.write_all(b"glTF")?;
    f.write_all(&2u32.to_le_bytes())?;
    f.write_all(&((28 + j.len() + bin.len()) as u32).to_le_bytes())?;
    f.write_all(&(j.len() as u32).to_le_bytes())?;
    f.write_all(b"JSON")?;
    f.write_all(&j)?;
    f.write_all(&(bin.len() as u32).to_le_bytes())?;
    f.write_all(b"BIN\0")?;
    f.write_all(&bin)?;
    Ok(())
}
fn binary_value(reader: &mut impl Read, kind: &str, little: bool) -> Result<f64, String> {
    fn read<const N: usize>(reader: &mut impl Read, little: bool) -> Result<[u8; N], String> {
        let mut bytes = [0; N];
        reader.read_exact(&mut bytes).map_err(|e| e.to_string())?;
        if !little {
            bytes.reverse();
        }
        Ok(bytes)
    }
    Ok(match kind {
        "char" | "int8" => i8::from_le_bytes(read(reader, little)?) as f64,
        "uchar" | "uint8" => u8::from_le_bytes(read(reader, little)?) as f64,
        "short" | "int16" => i16::from_le_bytes(read(reader, little)?) as f64,
        "ushort" | "uint16" => u16::from_le_bytes(read(reader, little)?) as f64,
        "int" | "int32" => i32::from_le_bytes(read(reader, little)?) as f64,
        "uint" | "uint32" => u32::from_le_bytes(read(reader, little)?) as f64,
        "float" | "float32" => f32::from_le_bytes(read(reader, little)?) as f64,
        "double" | "float64" => f64::from_le_bytes(read(reader, little)?),
        _ => return Err(format!("不支持 PLY 属性类型 {kind}")),
    })
}
fn read_ply(input: &Path, tiles: &mut Tiles) -> Result<(), String> {
    let mut reader = BufReader::new(File::open(input).map_err(|e| e.to_string())?);
    let mut line = String::new();
    reader.read_line(&mut line).map_err(|e| e.to_string())?;
    if line.trim() != "ply" {
        return Err("不是 PLY 文件".into());
    }
    let mut properties = Vec::new();
    let mut vertex = false;
    let mut count = 0usize;
    let mut encoding = "";
    let mut seen_element = false;
    loop {
        line.clear();
        if reader.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
            return Err("PLY 头部不完整".into());
        }
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields.as_slice() {
            ["format", "ascii", _] => encoding = "ascii",
            ["format", "binary_little_endian", _] => encoding = "little",
            ["format", "binary_big_endian", _] => encoding = "big",
            ["element", "vertex", n] => {
                if seen_element {
                    return Err("PLY vertex 必须是首个元素".into());
                }
                vertex = true;
                seen_element = true;
                count = n.parse().map_err(|_| "无效 PLY 点数")?;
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
        return Err("不支持的 PLY 编码".into());
    }
    if properties
        .iter()
        .any(|(_, s)| s == "f_dc_0" || s == "opacity" || s == "scale_0")
    {
        return Err("此文件含高斯泼溅属性，请使用 3DGS 引擎".into());
    }
    let mut indices = [0; 3];
    let colors =
        ["red", "green", "blue"].map(|name| properties.iter().position(|(_, p)| p == name));
    for (i, name) in ["x", "y", "z"].iter().enumerate() {
        indices[i] = properties
            .iter()
            .position(|(_, p)| p == name)
            .ok_or("PLY 缺少坐标属性")?;
    }
    let mut values = vec![0.; properties.len()];
    for _ in 0..count {
        if encoding == "ascii" {
            line.clear();
            if reader.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
                return Err("PLY 顶点数据截断".into());
            }
            let mut fields = line.split_whitespace();
            for value in &mut values {
                *value = fields
                    .next()
                    .ok_or("PLY 顶点数据不完整")?
                    .parse()
                    .map_err(|_| "无效 PLY 数值")?;
            }
        } else {
            for (i, (kind, _)) in properties.iter().enumerate() {
                values[i] = binary_value(&mut reader, kind, encoding == "little")?;
            }
        }
        let point = indices.map(|i| values[i]);
        let mut color = [255u8; 3];
        for i in 0..3 {
            if let Some(index) = colors[i] {
                let value = values[index];
                color[i] = match properties[index].0.as_str() {
                    "float" | "float32" | "double" | "float64" => {
                        (value.clamp(0., 1.) * 255.).round() as u8
                    }
                    "ushort" | "uint16" => (value.clamp(0., 65535.) / 257.).round() as u8,
                    _ => value.clamp(0., 255.) as u8,
                };
            }
        }
        tiles.point(point, color)?;
    }
    Ok(())
}
fn read_las(input: &Path, tiles: &mut Tiles) -> Result<(), String> {
    let mut reader = las::Reader::from_path(input).map_err(|error| error.to_string())?;
    for entry in reader.points() {
        let point = entry.map_err(|error| error.to_string())?;
        let color = point
            .color
            .map(|value| [value.red, value.green, value.blue].map(|channel| (channel / 257) as u8))
            .unwrap_or([255; 3]);
        tiles.point([point.x, point.y, point.z], color)?;
    }
    Ok(())
}
fn enu_transform(crs: Option<&str>) -> Result<Option<[f64; 16]>, String> {
    crs.filter(|v| v.starts_with("ENU:"))
        .map(|v| super::mesh::enu_transform(v).map(|(matrix, _)| matrix))
        .transpose()
}

fn apply_placement(document: &mut Value, matrix: [f64; 16]) {
    document["root"]["transform"] = json!(matrix);
    let scale = matrix[0].hypot(matrix[1]).hypot(matrix[2]);
    document["geometricError"] = json!(document["geometricError"].as_f64().unwrap() * scale);
}

pub fn run(
    kind: &str,
    input: &Path,
    output: &Path,
    format: &str,
    crs: Option<&str>,
) -> Result<String, String> {
    run_with_splat_options(kind, input, output, format, crs, None)
}

pub fn run_with_splat_options(
    kind: &str,
    input: &Path,
    output: &Path,
    format: &str,
    crs: Option<&str>,
    options: Option<&crate::splat_options::SplatOptions>,
) -> Result<String, String> {
    if kind == "splat" {
        let defaults = crate::splat_options::SplatOptions::default();
        return splats::run(input, output, crs, options.unwrap_or(&defaults));
    }
    if options.is_some() {
        return Err("3DGS 切片参数仅适用于 3DGS 数据".into());
    }
    if kind != "pointcloud" || format != "3D Tiles 1.1" {
        return Err("不支持的点云输出格式".into());
    }
    let source = super::point_crs::resolve(input, crs)?;
    let crs = source.as_deref();
    let placement = enu_transform(crs)?;
    println!("点云定位：{}", crs.unwrap_or("本地坐标"));
    let extension = input
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !matches!(extension.as_str(), "las" | "laz" | "ply") {
        return Err("当前点云支持LAS、LAZ 与 PLY".into());
    }
    fs::create_dir_all(output).map_err(|e| format!("无法创建输出目录: {e}"))?;
    let mut tiles = Tiles {
        dir: output,
        points: Vec::with_capacity(CHUNK),
        children: Vec::new(),
        bounds: Bounds::empty(),
        crs,
        count: 0,
    };
    match extension.as_str() {
        "las" | "laz" => read_las(input, &mut tiles)?,
        _ => read_ply(input, &mut tiles)?,
    }
    tiles.flush()?;
    if tiles.count == 0 {
        return Err("点云没有顶点".into());
    }
    let chunk_count = tiles.children.len();
    let root = hierarchy::root(output, tiles.bounds, tiles.children).map_err(|e| e.to_string())?;
    let mut document = json!({
        "asset":{"version":"1.1"}, "geometricError":root["geometricError"], "root":root
    });
    if let Some(matrix) = placement {
        apply_placement(&mut document, matrix);
    }
    let file = File::create(output.join("tileset.json")).map_err(|e| e.to_string())?;
    let mut file = io::BufWriter::new(file);
    serde_json::to_writer(&mut file, &document).map_err(|e| e.to_string())?;
    file.flush().map_err(|e| e.to_string())?;
    clear_checkpoints(output, "points", chunk_count)?;
    Ok(format!("输出 {} 个点，{} 个分块", tiles.count, chunk_count))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checkpoint_reuse_and_truncated_tile_validation() {
        let directory =
            std::env::temp_dir().join(format!("gear-checkpoint-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&directory).unwrap();
        let points = vec![Vertex {
            position: [1., 2., 3.],
            color: [12, 34, 56],
        }];
        let mut writer = Tiles {
            dir: &directory,
            points: points.clone(),
            children: vec![],
            bounds: Bounds::empty(),
            crs: None,
            count: 1,
        };
        writer.flush().unwrap();
        let first = writer.children[0].tile.clone();
        let file = directory.join("points-0.glb");
        let time = fs::metadata(&file).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let mut resumed = Tiles {
            dir: &directory,
            points: points.clone(),
            children: vec![],
            bounds: Bounds::empty(),
            crs: None,
            count: 1,
        };
        resumed.flush().unwrap();
        assert_eq!(resumed.children[0].tile, first);
        assert_eq!(fs::metadata(&file).unwrap().modified().unwrap(), time);
        fs::write(&file, b"glTF").unwrap();
        resumed.children.clear();
        resumed.points = points;
        resumed.flush().unwrap();
        assert!(valid_tile_content(&directory, &first));
        fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn enu_equator() {
        let transform = enu_transform(Some("ENU:0,0,100,0,2")).unwrap().unwrap();
        assert_eq!(
            transform,
            [0., 2., 0., 0., 0., 0., 2., 0., 2., 0., 0., 0., 6378237., 0., 0., 1.]
        );
        assert!(enu_transform(Some("ENU:0,91,0,0,1")).is_err());
    }
    #[test]
    fn las_geokeys_apply_to_output_and_local_override() {
        let directory = std::env::temp_dir().join(format!("gear-crs-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("sample.las");
        let mut builder = las::Builder::default();
        builder.vlrs.push(las::Vlr {
            user_id: "LASF_Projection".into(),
            record_id: 34735,
            description: String::new(),
            data: [1u16, 1, 0, 1, 2048, 0, 1, 4326].into_iter().flat_map(u16::to_le_bytes).collect(),
        });
        let mut writer = las::Writer::from_path(&path, builder.into_header().unwrap()).unwrap();
        writer.write_point(las::Point { x: 90., y: 0., z: 100., ..Default::default() }).unwrap();
        writer.close().unwrap();
        drop(writer);
        for (mode, expected) in [("AUTO", 6378237.), ("LOCAL", 0.)] {
            let output = directory.join(mode);
            run("pointcloud", &path, &output, "3D Tiles 1.1", Some(mode)).unwrap();
            let doc: Value = serde_json::from_slice(&fs::read(output.join("tileset.json")).unwrap()).unwrap();
            let y = doc["root"]["children"][0]["transform"][13].as_f64().unwrap();
            assert!((y - expected).abs() < 1e-6);
        }
        fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn las_and_laz_reader_roundtrip() {
        let directory = std::env::temp_dir().join(format!("gear-las-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&directory).unwrap();
        for extension in ["las", "laz"] {
            let input = directory.join(format!("sample.{extension}"));
            let output = directory.join(format!("tiles-{extension}"));
            {
                let mut writer = las::Writer::from_path(&input, Default::default()).unwrap();
                writer
                    .write_point(las::Point {
                        x: 1.,
                        y: 2.,
                        z: 3.,
                        ..Default::default()
                    })
                    .unwrap();
                writer.close().unwrap();
            }
            run("pointcloud", &input, &output, "3D Tiles 1.1", None).unwrap();
            assert!(output.join("tileset.json").is_file());
        }
        fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn binary_ply_color_and_tileset() {
        let directory = std::env::temp_dir().join(format!("gear-ply-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&directory).unwrap();
        let input = directory.join("sample.ply");
        let output = directory.join("tiles");
        let mut file = File::create(&input).unwrap();
        file.write_all(b"ply\nformat binary_little_endian 1.0\nelement vertex 2\nproperty float x\nproperty float y\nproperty float z\nproperty uchar red\nproperty uchar green\nproperty uchar blue\nend_header\n").unwrap();
        for position in [[1f32, 2., 3.], [5., 6., 7.]] {
            for value in position {
                file.write_all(&value.to_le_bytes()).unwrap();
            }
            file.write_all(&[255, 128, 64]).unwrap();
        }
        drop(file);
        run("pointcloud", &input, &output, "3D Tiles 1.1", None).unwrap();
        let tileset: Value =
            serde_json::from_slice(&fs::read(output.join("tileset.json")).unwrap()).unwrap();
        assert_eq!(tileset["asset"]["version"], "1.1");
        let tile = &tileset["root"]["children"][0];
        assert_eq!(tile["transform"][12], 3.);
        let glb = fs::read(output.join("points-0.glb")).unwrap();
        assert_eq!(&glb[..4], b"glTF");
        let json_size = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        let document: Value = serde_json::from_slice(&glb[20..20 + json_size]).unwrap();
        assert_eq!(document["accessors"][1]["count"], 2);
        assert_eq!(&glb[20 + json_size + 8 + 24..][..4], &[255, 128, 64, 255]);
        fs::remove_dir_all(directory).unwrap();
    }
}
