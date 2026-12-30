//! Spatial overview tiles keep a large point cloud's initial request bounded.
use super::{write_glb, Bounds, Point, Vertex};
use serde_json::{json, Value};
use std::{fs, io, path::Path};

const GROUP_SIZE: usize = 32;
const MAX_SAMPLES: usize = 65_536;

pub(super) struct Chunk {
    pub tile: Value,
    samples: Vec<Vertex>,
    bounds: Bounds,
}

pub(super) fn sample(points: &[Vertex]) -> Vec<Vertex> {
    // Sample before the per-chunk partition reorders the points.
    let n = points.len().min(32);
    (0..n).map(|i| points[i * points.len() / n]).collect()
}

impl Chunk {
    pub fn new(tile: Value, samples: Vec<Vertex>) -> Self {
        let center: Point = std::array::from_fn(|i| tile["transform"][12 + i].as_f64().unwrap());
        let half: Point =
            std::array::from_fn(|i| tile["boundingVolume"]["box"][3 + i * 4].as_f64().unwrap());
        let bounds = Bounds {
            min: std::array::from_fn(|i| center[i] - half[i]),
            max: std::array::from_fn(|i| center[i] + half[i]),
        };
        Self {
            tile,
            samples,
            bounds,
        }
    }
}

pub(super) fn root(dir: &Path, bounds: Bounds, chunks: Vec<Chunk>) -> io::Result<Value> {
    let extent = (0..3)
        .map(|i| bounds.max[i] - bounds.min[i])
        .fold(1., f64::max);
    let children = if chunks.len() <= GROUP_SIZE {
        chunks.into_iter().map(|chunk| chunk.tile).collect()
    } else {
        vec![group(dir, chunks, [0.; 3], "overview")?]
    };
    Ok(json!({
        "boundingVolume": {"box":bounds.tile_box()}, "geometricError":extent,
        "refine":"ADD", "children":children
    }))
}

fn group(dir: &Path, mut chunks: Vec<Chunk>, parent: Point, name: &str) -> io::Result<Value> {
    let mut bounds = Bounds::empty();
    for chunk in &chunks {
        bounds.insert(chunk.bounds.min);
        bounds.insert(chunk.bounds.max);
    }
    let center = bounds.center();
    let mut box_local = bounds.tile_box();
    box_local[..3].fill(0.);
    let mut delta = [0.; 3];
    for i in 0..3 {
        delta[i] = center[i] - parent[i];
    }
    let axis = (0..3)
        .max_by(|&a, &b| {
            (bounds.max[a] - bounds.min[a]).total_cmp(&(bounds.max[b] - bounds.min[b]))
        })
        .unwrap();
    let extent = bounds.max[axis] - bounds.min[axis];
    let samples_per_chunk = (MAX_SAMPLES / chunks.len()).clamp(1, 32);
    let mut sample = Vec::new();
    for chunk in &chunks {
        let count = samples_per_chunk.min(chunk.samples.len());
        for i in 0..count {
            sample.push(chunk.samples[i * chunk.samples.len() / count]);
        }
    }
    let file = format!("{name}.glb");
    write_glb(&dir.join(&file), &sample, center)?;
    let mut tile = json!({
        "boundingVolume":{"box":box_local},
        "transform":[1.,0.,0.,0.,0.,1.,0.,0.,0.,0.,1.,0.,delta[0],delta[1],delta[2],1.],
        "refine":"REPLACE", "content":{"uri":file}
    });
    if chunks.len() <= GROUP_SIZE {
        let mut children = Vec::new();
        let mut error = 0.;
        for mut chunk in chunks {
            let transform = &mut chunk.tile["transform"];
            for i in 0..3 {
                transform[12 + i] = json!(transform[12 + i].as_f64().unwrap() - center[i]);
            }
            error = f64::max(error, chunk.tile["geometricError"].as_f64().unwrap());
            children.push(chunk.tile);
        }
        let group_error = (extent / 32.).max(error * 3.).max(0.001);
        // Cesium must be able to render the external root before replacing
        // its parent. A contentless root can block refinement indefinitely.
        let subtree = json!({
            "asset":{"version":"1.1"}, "geometricError":group_error,
            "root":{
                "boundingVolume":{"box":box_local},"refine":"REPLACE",
                "geometricError":group_error,"content":{"uri":file},"children":children
            }
        });
        let manifest = format!("{name}.json");
        let mut output = io::BufWriter::new(fs::File::create(dir.join(&manifest))?);
        serde_json::to_writer(&mut output, &subtree)?;
        std::io::Write::flush(&mut output)?;
        tile["content"] = json!({"uri":manifest});
        tile["geometricError"] = json!(group_error);
    } else {
        let middle = chunks.len() / 2;
        chunks.select_nth_unstable_by(middle, |a, b| {
            a.bounds.center()[axis].total_cmp(&b.bounds.center()[axis])
        });
        let right = chunks.split_off(middle);
        let a = group(dir, chunks, center, &format!("{name}-0"))?;
        let b = group(dir, right, center, &format!("{name}-1"))?;
        let child_error = a["geometricError"]
            .as_f64()
            .unwrap()
            .max(b["geometricError"].as_f64().unwrap());
        tile["geometricError"] = json!((extent / 32.).max(child_error * 1.2));
        tile["children"] = Value::Array(vec![a, b]);
    }
    Ok(tile)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overview_preserves_every_chunk_and_its_position() {
        let dir = std::env::temp_dir().join(format!("gear-overview-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let mut chunks = Vec::new();
        let mut bounds = Bounds::empty();
        let mut expected = std::collections::HashMap::new();
        for i in 0..67 {
            let vertex = Vertex {
                position: [6_378_137., (i * 31 % 67) as f64, i as f64 * 0.1],
                color: [i as u8, 0, 0],
            };
            bounds.insert(vertex.position);
            let name = format!("points-{i}");
            let tile = super::super::write_tree(&dir, &name, &mut [vertex], 0, [0.; 3]).unwrap();
            expected.insert(format!("{name}.glb"), vertex.position);
            chunks.push(Chunk::new(tile, vec![vertex]));
        }
        let root = root(&dir, bounds, chunks).unwrap();
        assert_eq!(root["children"][0]["content"]["uri"], "overview.glb");
        let mut stack = vec![(root, [0.; 3])];
        while let Some((tile, mut origin)) = stack.pop() {
            if let Some(matrix) = tile["transform"].as_array() {
                for i in 0..3 {
                    origin[i] += matrix[12 + i].as_f64().unwrap();
                }
            }
            if let Some(uri) = tile["content"]["uri"].as_str() {
                if uri.ends_with(".json") {
                    let subtree: Value =
                        serde_json::from_slice(&fs::read(dir.join(uri)).unwrap()).unwrap();
                    assert!(subtree["root"]["content"]["uri"]
                        .as_str()
                        .unwrap()
                        .ends_with(".glb"));
                    stack.push((subtree["root"].clone(), origin));
                } else if uri.starts_with("points-") {
                    let position = expected.remove(uri).unwrap();
                    for i in 0..3 {
                        assert!((position[i] - origin[i]).abs() < 1e-8);
                    }
                }
            }
            if let Some(children) = tile["children"].as_array() {
                stack.extend(children.iter().map(|child| (child.clone(), origin)));
            }
        }
        assert!(expected.is_empty());
        fs::remove_dir_all(dir).unwrap();
    }
}
