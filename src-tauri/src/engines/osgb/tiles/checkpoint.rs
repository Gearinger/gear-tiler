use super::{Converter, Tile};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize)]
struct Source {
    relative: PathBuf,
    size: u64,
    modified: std::time::SystemTime,
}

#[derive(Serialize, Deserialize)]
struct Checkpoint {
    root: PathBuf,
    first: usize,
    files: usize,
    textures: bool,
    sources: Vec<Source>,
    hashes: Vec<[u8; 32]>,
    tile: Tile,
}

pub(super) fn filename(index: usize) -> String {
    format!("tile-{index:08}.glb")
}

fn path(output: &Path, index: usize) -> PathBuf {
    output.join(format!(".osgb-{index}.checkpoint"))
}

fn digest(file: &Path) -> std::io::Result<[u8; 32]> {
    let mut hash = Sha256::new();
    std::io::copy(&mut fs::File::open(file)?, &mut hash)?;
    Ok(hash.finalize().into())
}

pub(super) fn restore(converter: &mut Converter, index: usize, root: &Path) -> Option<Tile> {
    let data = fs::read(path(converter.output, index)).ok()?;
    let saved: Checkpoint = serde_json::from_slice(&data).ok()?;
    if saved.root != root.strip_prefix(converter.root).ok()?
        || saved.first != converter.written
        || saved.textures != converter.keep_textures
        || saved.sources.is_empty()
        || saved.hashes.is_empty()
    {
        return None;
    }
    let mut visited = Vec::new();
    for source in saved.sources {
        let file = converter.root.join(source.relative).canonicalize().ok()?;
        if !file.starts_with(converter.root) {
            return None;
        }
        let info = file.metadata().ok()?;
        if info.len() != source.size || info.modified().ok()? != source.modified {
            return None;
        }
        visited.push(file);
    }
    for (offset, expected) in saved.hashes.iter().enumerate() {
        let file = converter.output.join(filename(saved.first + offset));
        if digest(&file).ok()? != *expected {
            return None;
        }
    }
    converter.visited.extend(visited);
    converter.written += saved.hashes.len();
    converter.files += saved.files;
    Some(saved.tile)
}

pub(super) fn save(
    converter: &Converter,
    index: usize,
    root: &Path,
    first: usize,
    before: usize,
    tile: &Tile,
) -> Result<(), String> {
    let sources = converter
        .visited
        .iter()
        .map(|file| {
            let info = file.metadata().map_err(|e| e.to_string())?;
            Ok(Source {
                relative: file
                    .strip_prefix(converter.root)
                    .map_err(|e| e.to_string())?
                    .to_owned(),
                size: info.len(),
                modified: info.modified().map_err(|e| e.to_string())?,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let hashes = (first..converter.written)
        .map(|n| digest(&converter.output.join(filename(n))))
        .collect::<std::io::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;
    let saved = Checkpoint {
        root: root
            .strip_prefix(converter.root)
            .map_err(|e| e.to_string())?
            .to_owned(),
        first,
        files: converter.files - before,
        textures: converter.keep_textures,
        sources,
        hashes,
        tile: Tile {
            json: tile.json.clone(),
            bounds: tile.bounds,
            error: tile.error,
        },
    };
    let dest = path(converter.output, index);
    let temp = dest.with_extension("tmp");
    let mut file = fs::File::create(&temp).map_err(|e| e.to_string())?;
    serde_json::to_writer(&mut file, &saved).map_err(|e| e.to_string())?;
    file.flush()
        .and_then(|_| file.sync_all())
        .map_err(|e| e.to_string())?;
    drop(file);
    fs::rename(temp, dest).map_err(|e| e.to_string())
}

pub(super) fn finish(output: &Path, written: usize) -> Result<(), String> {
    for entry in fs::read_dir(output).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let stale = name
            .strip_prefix("tile-")
            .and_then(|s| s.strip_suffix(".glb"))
            .and_then(|s| s.parse::<usize>().ok())
            .is_some_and(|n| n >= written && filename(n) == name);
        if stale
            || name.starts_with(".osgb-")
                && (name.ends_with(".checkpoint") || name.ends_with(".tmp"))
        {
            fs::remove_file(entry.path()).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}
