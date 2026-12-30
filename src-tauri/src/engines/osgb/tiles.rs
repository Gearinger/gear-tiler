//! Convert legacy OSGB trees into explicit 3D Tiles 1.1 trees.
use super::{
    export,
    geode::Geode,
    georef, header,
    scene::{self, Node},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
mod checkpoint;
use std::{
    collections::HashSet,
    fs,
    io::{BufReader, Read},
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Bounds {
    min: [f64; 3],
    max: [f64; 3],
}
impl Bounds {
    fn new(min: [f64; 3], max: [f64; 3]) -> Self {
        Self { min, max }
    }
    fn union(self, other: Self) -> Self {
        Self {
            min: std::array::from_fn(|i| self.min[i].min(other.min[i])),
            max: std::array::from_fn(|i| self.max[i].max(other.max[i])),
        }
    }
    fn sphere(center: [f64; 3], radius: f64) -> Self {
        Self {
            min: center.map(|x| x - radius),
            max: center.map(|x| x + radius),
        }
    }
    fn tile_box(self) -> [f64; 12] {
        let c = std::array::from_fn::<_, 3, _>(|i| (self.min[i] + self.max[i]) / 2.);
        let h = std::array::from_fn::<_, 3, _>(|i| ((self.max[i] - self.min[i]) / 2.).max(0.001));
        [c[0], c[1], c[2], h[0], 0., 0., 0., h[1], 0., 0., 0., h[2]]
    }
    fn extent(self) -> f64 {
        (0..3)
            .map(|i| self.max[i] - self.min[i])
            .fold(0.0, f64::max)
            .max(0.001)
    }
}
#[derive(Serialize, Deserialize)]
struct Tile {
    json: Value,
    bounds: Bounds,
    error: f64,
}
struct Converter<'a> {
    root: &'a Path,
    output: &'a Path,
    stack: HashSet<PathBuf>,
    visited: HashSet<PathBuf>,
    written: usize,
    files: usize,
    keep_textures: bool,
}
impl Converter<'_> {
    fn geode(&mut self, mut geode: Geode) -> Result<Tile, String> {
        if !self.keep_textures {
            geode.material.image = None;
        }
        let (glb, min, max) = export::encode(&geode)?;
        let name = checkpoint::filename(self.written);
        self.written += 1;
        fs::write(self.output.join(&name), glb).map_err(|e| format!("写入 OSGB 瓦片失败: {e}"))?;
        let bounds = Bounds::new(min, max);
        Ok(Tile {
            json: json!({"boundingVolume":{"box":bounds.tile_box()},"geometricError":0,"content":{"uri":name}}),
            bounds,
            error: 0.,
        })
    }
    fn node(&mut self, node: Node, source: &Path, depth: usize) -> Result<Tile, String> {
        if depth > 128 {
            return Err("OSGB 文件层级超过限制".into());
        }
        match node {
            Node::Geode(g) => self.geode(g),
            Node::Group(children) => {
                let mut tiles = Vec::new();
                for c in children {
                    tiles.push(self.node(c, source, depth + 1)?);
                }
                self.group(tiles)
            }
            Node::Paged { lod, children } => {
                let mut internal = Vec::new();
                for c in children {
                    internal.push(self.node(c, source, depth + 1)?);
                }
                if internal.len() != 1 || internal[0].json.get("content").is_none() {
                    return Err("暂仅支持每个 PagedLOD 一个内嵌几何对象".into());
                }
                let own = internal.pop().unwrap();
                let mut child_tiles = Vec::new();
                for file in lod.files.iter().filter(|s| !s.is_empty()) {
                    let path = self.external_path(source, file)?;
                    child_tiles.push(self.file(&path, depth + 1)?);
                }
                if child_tiles.is_empty() {
                    return Ok(own);
                }
                let mut bounds = own.bounds;
                if let (Some(center), Some(radius)) = (lod.center, lod.radius) {
                    bounds = bounds.union(Bounds::sphere(center, radius));
                }
                let mut child_error = 0f64;
                for t in &child_tiles {
                    bounds = bounds.union(t.bounds);
                    child_error = child_error.max(t.error);
                }
                let threshold = lod
                    .files
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| !s.is_empty())
                    .filter_map(|(i, _)| lod.ranges.get(i))
                    .map(|r| r[0] as f64)
                    .find(|v| v.is_finite() && *v > 0.);
                let estimate = match (lod.range_mode, lod.radius, threshold) {
                    (1, Some(r), Some(t)) => 32. * r / t,
                    _ => bounds.extent(),
                };
                let error = estimate.max(child_error * 1.01).max(0.001);
                let mut doc = own.json;
                doc["boundingVolume"] = json!({"box":bounds.tile_box()});
                doc["geometricError"] = json!(error);
                doc["refine"] = json!("REPLACE");
                doc["children"] = Value::Array(child_tiles.into_iter().map(|t| t.json).collect());
                Ok(Tile {
                    json: doc,
                    bounds,
                    error,
                })
            }
        }
    }
    fn group(&self, tiles: Vec<Tile>) -> Result<Tile, String> {
        let mut iter = tiles.iter();
        let first = iter.next().ok_or("OSGB 场景组为空")?;
        let mut bounds = first.bounds;
        let mut child_error = first.error;
        for t in iter {
            bounds = bounds.union(t.bounds);
            child_error = child_error.max(t.error);
        }
        let error = (bounds.extent() * 2.).max(child_error * 1.01).max(0.001);
        Ok(Tile {
            json: json!({"boundingVolume":{"box":bounds.tile_box()},"geometricError":error,"refine":"REPLACE","children":tiles.into_iter().map(|t|t.json).collect::<Vec<_>>()}),
            bounds,
            error,
        })
    }
    fn external_path(&self, source: &Path, name: &str) -> Result<PathBuf, String> {
        let normalized = name.replace('\\', "/");
        let rel = Path::new(&normalized);
        if rel.is_absolute() || rel.components().any(|c| !matches!(c, Component::Normal(_))) {
            return Err(format!("OSGB 外部节点路径不安全: {name}"));
        }
        let full = source
            .parent()
            .ok_or("OSGB 路径无父目录")?
            .join(rel)
            .canonicalize()
            .map_err(|e| format!("OSGB 子节点 {name} 无法读取: {e}"))?;
        if !full.starts_with(self.root) {
            return Err("OSGB 子节点位于输入目录之外".into());
        }
        Ok(full)
    }
    fn file(&mut self, path: &Path, depth: usize) -> Result<Tile, String> {
        let path = path.canonicalize().map_err(|e| e.to_string())?;
        if !path.starts_with(self.root) {
            return Err("OSGB 文件位于输入目录之外".into());
        }
        if !self.stack.insert(path.clone()) {
            return Err(format!("OSGB 文件引用形成循环: {}", path.display()));
        }
        self.files += 1;
        self.visited.insert(path.clone());
        if self.files % 100 == 0 {
            eprintln!(
                "OSGB 已读取 {} 个源文件，生成 {} 个瓦片",
                self.files, self.written
            );
        }
        let result = (|| {
            let file = fs::File::open(&path).map_err(|e| e.to_string())?;
            let mut reader = BufReader::new(file);
            let h = header(&mut reader)?;
            if h.kind != 1 || h.compression != "0" {
                return Err("仅支持未压缩 OSGB 场景".into());
            }
            let scene = scene::read(&mut reader, h.version, h.attributes)?;
            let mut trailing = [0; 1];
            if reader.read(&mut trailing).map_err(|e| e.to_string())? != 0 {
                return Err("OSGB 场景含未解析的尾部数据".into());
            }
            self.node(scene, &path, depth)
        })();
        self.stack.remove(&path);
        result.map_err(|e| format!("{}: {e}", path.display()))
    }
}
fn named_root(dir: &Path) -> Result<Option<PathBuf>, String> {
    let Some(name) = dir.file_name().and_then(|v| v.to_str()) else {
        return Ok(None);
    };
    let mut matches = Vec::new();
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if !entry.file_type().map_err(|e| e.to_string())?.is_file() {
            continue;
        }
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|v| v.eq_ignore_ascii_case("osgb"))
            && path
                .file_stem()
                .and_then(|v| v.to_str())
                .is_some_and(|stem| stem.eq_ignore_ascii_case(name))
        {
            matches.push(path);
        }
    }
    match matches.len() {
        0 => Ok(None),
        1 => Ok(matches.pop()),
        _ => Err(format!("OSGB 目录存在多个同名根瓦片: {}", dir.display())),
    }
}
pub(super) fn roots(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut data = root.to_path_buf();
    for entry in fs::read_dir(root).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if entry.file_type().map_err(|e| e.to_string())?.is_dir()
            && entry.file_name().eq_ignore_ascii_case("Data")
        {
            data = entry.path();
            break;
        }
    }
    let mut found = Vec::new();
    if let Some(candidate) = named_root(&data)? {
        found.push(candidate);
    }
    if found.is_empty() {
        for entry in fs::read_dir(&data).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
                if let Some(candidate) = named_root(&entry.path())? {
                    found.push(candidate);
                }
            }
        }
    }
    found.sort();
    if found.is_empty() {
        return Err("未找到 OSGB 数据根瓦片（目录名同名的 .osgb 文件）".into());
    }
    Ok(found)
}
fn unreferenced(root: &Path, visited: &HashSet<PathBuf>) -> Result<Vec<PathBuf>, String> {
    let mut todo = vec![root.to_path_buf()];
    let mut missing = Vec::new();
    while let Some(dir) = todo.pop() {
        for entry in
            fs::read_dir(&dir).map_err(|e| format!("无法检查 OSGB 目录 {}: {e}", dir.display()))?
        {
            let entry = entry.map_err(|e| e.to_string())?;
            let kind = entry.file_type().map_err(|e| e.to_string())?;
            if kind.is_dir() {
                todo.push(entry.path());
            } else if kind.is_file()
                && entry
                    .path()
                    .extension()
                    .is_some_and(|v| v.eq_ignore_ascii_case("osgb"))
            {
                let path = entry.path().canonicalize().map_err(|e| e.to_string())?;
                if !visited.contains(&path) {
                    missing.push(path);
                }
            }
        }
    }
    missing.sort();
    Ok(missing)
}
pub(in crate::engines) fn run(
    input: &Path,
    output: &Path,
    keep_textures: bool,
    override_transform: Option<[f64; 16]>,
    local: bool,
) -> Result<String, String> {
    let root = input
        .canonicalize()
        .map_err(|e| format!("无法读取 OSGB 目录: {e}"))?;
    if !root.is_dir() {
        return Err("请选择 OSGB 数据目录".into());
    }
    let root_files = roots(&root)?;
    let transform = match override_transform {
        Some(matrix) => Some(matrix),
        None if local => None,
        None => georef::transform(&root)?,
    };
    fs::create_dir_all(output).map_err(|e| e.to_string())?;
    let mut converter = Converter {
        root: &root,
        output,
        stack: HashSet::new(),
        visited: HashSet::new(),
        written: 0,
        files: 0,
        keep_textures,
    };
    let mut tiles = Vec::new();
    let mut resumed = 0;
    for (index, path) in root_files.into_iter().enumerate() {
        let path = path.canonicalize().map_err(|e| e.to_string())?;
        if let Some(tile) = checkpoint::restore(&mut converter, index, &path) {
            resumed += 1;
            tiles.push(tile);
            continue;
        }
        let first = converter.written;
        let before = converter.files;
        let prior = std::mem::take(&mut converter.visited);
        let tile = converter.file(&path, 0)?;
        checkpoint::save(&converter, index, &path, first, before, &tile)?;
        converter.visited.extend(prior);
        tiles.push(tile);
    }
    if resumed > 0 {
        eprintln!("OSGB 已复用 {resumed} 个已完成分幅");
    }
    let orphaned = unreferenced(&root, &converter.visited)?;
    if !orphaned.is_empty() {
        eprintln!(
            "注意：{} 个 OSGB 文件未被场景层级引用，未纳入切片：",
            orphaned.len()
        );
        for path in orphaned.iter().take(20) {
            eprintln!("  {}", path.strip_prefix(&root).unwrap_or(path).display());
        }
        if orphaned.len() > 20 {
            eprintln!("  其余 {} 个未显示。", orphaned.len() - 20);
        }
    }
    let mut tile = if tiles.len() == 1 {
        tiles.pop().unwrap()
    } else {
        converter.group(tiles)?
    };
    if let Some(m) = transform {
        tile.json["transform"] = json!(m);
    }
    let scale = transform.map_or(1., |m| m[0].hypot(m[1]).hypot(m[2]));
    let error = tile.error.max(tile.bounds.extent()).max(0.001) * scale;
    let doc = json!({"asset":{"version":"1.1"},"geometricError":error,"root":tile.json});
    fs::write(
        output.join("tileset.json"),
        serde_json::to_vec_pretty(&doc).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    checkpoint::finish(output, converter.written)?;
    Ok(format!(
        "OSGB 转换完成：{} 个源文件，{} 个 GLB 瓦片{}{}",
        converter.files,
        converter.written,
        if override_transform.is_some() {
            "，已按手动参数定位"
        } else if transform.is_some() {
            "，已按 metadata.xml 定位"
        } else {
            "，本地坐标"
        },
        if orphaned.is_empty() {
            String::new()
        } else {
            format!("，{} 个未引用文件未转换（见任务日志）", orphaned.len())
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn number(b: &mut Vec<u8>, n: u32) {
        b.extend(n.to_le_bytes())
    }
    fn string(b: &mut Vec<u8>, s: &str) {
        number(b, s.len() as u32);
        b.extend(s.as_bytes());
    }
    fn triangle() -> Vec<u8> {
        let mut b = super::super::MAGIC.to_vec();
        for n in [1, 80, 0] {
            number(&mut b, n);
        }
        string(&mut b, "0");
        string(&mut b, "osg::Geode");
        number(&mut b, 1);
        string(&mut b, "");
        number(&mut b, 2);
        b.extend([0, 0, 0, 0, 0, 0, 1]);
        number(&mut b, u32::MAX);
        b.push(0);
        b.push(1);
        number(&mut b, 1);
        string(&mut b, "osg::Geometry");
        number(&mut b, 2);
        string(&mut b, "");
        number(&mut b, 2);
        b.extend([0, 0, 0, 0, 0, 1, 1, 0, 0, 0, 0, 0]);
        for n in [1, 53, 4, 3] {
            number(&mut b, n);
        }
        for n in [0u16, 1, 2] {
            b.extend(n.to_le_bytes());
        }
        b.extend([1, 1]);
        for n in [1, 16, 3] {
            number(&mut b, n);
        }
        for n in [0f32, 0., 0., 1., 0., 0., 0., 1., 0.] {
            b.extend(n.to_le_bytes());
        }
        b.push(0);
        number(&mut b, 4);
        number(&mut b, 0);
        b.extend([0, 0, 0, 0, 0, 0, 0]);
        b
    }

    #[test]
    fn resumes_only_intact_osgb_roots() {
        let base = std::env::temp_dir().join(format!("gear-osgb-resume-{}", uuid::Uuid::new_v4()));
        let input = base.join("Data");
        let output = base.join("out");
        for name in ["a", "b", "c"] {
            fs::create_dir_all(input.join(name)).unwrap();
            fs::write(input.join(name).join(format!("{name}.osgb")), triangle()).unwrap();
        }
        fs::write(input.join("c/c.osgb"), b"invalid").unwrap();
        assert!(run(&input, &output, true, None, true).is_err());
        let first = output.join(checkpoint::filename(0));
        let second = output.join(checkpoint::filename(1));
        let expected = fs::read(&second).unwrap();
        let mut damaged = expected.clone();
        *damaged.last_mut().unwrap() ^= 1;
        fs::write(&second, damaged).unwrap();
        let marker = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
        fs::OpenOptions::new()
            .write(true)
            .open(&first)
            .unwrap()
            .set_modified(marker)
            .unwrap();
        fs::write(input.join("c/c.osgb"), triangle()).unwrap();
        run(&input, &output, true, None, true).unwrap();
        assert_eq!(first.metadata().unwrap().modified().unwrap(), marker);
        assert_eq!(fs::read(second).unwrap(), expected);
        assert!(output.join("tileset.json").is_file());
        assert!(!output.join(".osgb-0.checkpoint").exists());
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn tiles_a_synthetic_untextured_geode() {
        let base = std::env::temp_dir().join(format!("gear-osgb-tiles-{}", uuid::Uuid::new_v4()));
        let input = base.join("tile");
        let output = base.join("out");
        fs::create_dir_all(&input).unwrap();
        fs::write(input.join("TILE.OSGB"), triangle()).unwrap();
        fs::write(input.join("orphan.osgb"), b"not linked").unwrap();
        let result = run(&input, &output, true, None, false).unwrap();
        assert!(result.contains("1 个 GLB"));
        assert!(result.contains("1 个未引用文件"));
        let manifest: Value =
            serde_json::from_slice(&fs::read(output.join("tileset.json")).unwrap()).unwrap();
        assert_eq!(manifest["asset"]["version"], "1.1");
        let content = manifest["root"]["content"]["uri"].as_str().unwrap();
        let doc = gltf::Gltf::from_slice(&fs::read(output.join(content)).unwrap()).unwrap();
        assert_eq!(
            doc.meshes()
                .next()
                .unwrap()
                .primitives()
                .next()
                .unwrap()
                .get(&gltf::Semantic::Positions)
                .unwrap()
                .count(),
            3
        );
        fs::write(input.join("metadata.xml"), "invalid metadata").unwrap();
        let manual = [
            1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 10., 20., 30., 1.,
        ];
        let output2 = base.join("manual");
        assert!(run(&input, &output2, true, Some(manual), false)
            .unwrap()
            .contains("手动参数"));
        let doc: Value =
            serde_json::from_slice(&fs::read(output2.join("tileset.json")).unwrap()).unwrap();
        assert_eq!(doc["root"]["transform"], json!(manual));
        fs::remove_dir_all(base).unwrap();
    }
}
