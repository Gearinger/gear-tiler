//! Legacy OSGB scene tree reader. External PagedLOD files are resolved by the tiler.
use super::{
    geode::{self, Geode},
    paged_lod::{self, PagedLod},
    read_string,
};
use std::io::Read;

pub(super) enum Node {
    Group(Vec<Node>),
    Paged { lod: PagedLod, children: Vec<Node> },
    Geode(Geode),
}

pub(super) fn read(input: &mut impl Read, version: u32, attributes: u32) -> Result<Node, String> {
    let mut remaining = 100_000usize;
    let mut context = geode::Context::default();
    read_node(input, version, attributes, 0, &mut remaining, &mut context)
}
fn read_node(
    input: &mut impl Read,
    version: u32,
    attributes: u32,
    depth: usize,
    remaining: &mut usize,
    context: &mut geode::Context,
) -> Result<Node, String> {
    if depth > 128 || *remaining == 0 {
        return Err("OSGB 场景层级超过限制".into());
    }
    *remaining -= 1;
    let class = read_string(input)?;
    match class.as_str() {
        "osg::Group" => {
            let count = paged_lod::parse_container(input, version, attributes)?;
            let mut children = Vec::with_capacity(count as usize);
            for _ in 0..count {
                children.push(read_node(
                    input,
                    version,
                    attributes,
                    depth + 1,
                    remaining,
                    context,
                )?);
            }
            Ok(Node::Group(children))
        }
        "osg::PagedLOD" => {
            let lod = paged_lod::parse(input, version, attributes)?;
            let mut children = Vec::with_capacity(lod.embedded_children as usize);
            for _ in 0..lod.embedded_children {
                children.push(read_node(
                    input,
                    version,
                    attributes,
                    depth + 1,
                    remaining,
                    context,
                )?);
            }
            Ok(Node::Paged { lod, children })
        }
        "osg::Geode" => Ok(Node::Geode(geode::parse(
            input, version, attributes, context,
        )?)),
        _ => Err(format!("暂不支持 OSGB 场景对象 {class}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "set GEAR_OSGB_DATASET to a real dataset directory"]
    fn samples_real_dataset() {
        use std::{
            fs,
            io::{BufReader, Seek},
            path::PathBuf,
        };
        let mut pending = vec![PathBuf::from(
            std::env::var_os("GEAR_OSGB_DATASET").unwrap(),
        )];
        let mut files = Vec::new();
        while let Some(dir) = pending.pop() {
            for entry in fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let ty = entry.file_type().unwrap();
                if ty.is_dir() {
                    pending.push(entry.path());
                } else if ty.is_file()
                    && entry
                        .path()
                        .extension()
                        .is_some_and(|v| v.eq_ignore_ascii_case("osgb"))
                {
                    files.push(entry.path());
                }
            }
        }
        files.sort();
        let step = (files.len() / 100).max(1);
        let mut checked = 0;
        let mut errors = Vec::new();
        for path in files.iter().step_by(step) {
            let result = (|| -> Result<(), String> {
                let mut reader = BufReader::new(fs::File::open(path).map_err(|e| e.to_string())?);
                let size = reader
                    .get_ref()
                    .metadata()
                    .map_err(|e| e.to_string())?
                    .len();
                let h = super::super::header(&mut reader)?;
                let _node = read(&mut reader, h.version, h.attributes)?;
                let used = reader.stream_position().map_err(|e| e.to_string())?;
                if used != size {
                    return Err(format!("未读取文件尾部 {} 字节", size - used));
                }
                Ok(())
            })();
            checked += 1;
            if let Err(e) = result {
                errors.push(format!("{}: {e}", path.display()));
            }
        }
        eprintln!(
            "抽查 {checked} / {} 文件，失败 {}",
            files.len(),
            errors.len()
        );
        for error in errors.iter().take(12) {
            eprintln!("{error}");
        }
        assert!(errors.is_empty());
    }
    #[test]
    #[ignore = "set GEAR_OSGB_SAMPLE to a real legacy OSGB file"]
    fn reads_real_scene_tree() {
        let path = std::env::var_os("GEAR_OSGB_SAMPLE").unwrap();
        let mut file = std::fs::File::open(path).unwrap();
        let h = super::super::header(&mut file).unwrap();
        let root = read(&mut file, h.version, h.attributes).unwrap();
        fn visit(n: &Node, counts: &mut [usize; 3]) {
            match n {
                Node::Group(c) => {
                    counts[0] += 1;
                    for n in c {
                        visit(n, counts)
                    }
                }
                Node::Paged { lod, children } => {
                    counts[1] += 1;
                    assert!(lod.radius.unwrap_or(0.0) >= 0.0);
                    for n in children {
                        visit(n, counts)
                    }
                }
                Node::Geode(g) => {
                    counts[2] += 1;
                    assert!(!g.mesh.indices.is_empty());
                }
            }
        }
        let mut counts = [0; 3];
        visit(&root, &mut counts);
        eprintln!(
            "group={}, paged={}, geode={}",
            counts[0], counts[1], counts[2]
        );
        assert!(counts[2] > 0);
    }
}
