use super::tool;
use crate::jobs::RasterTransparency;
use std::{
    io::{BufRead, BufReader, Cursor, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Stdio},
};

/// Return a replacement PNG only when the selected color changes an existing alpha value.
pub(super) fn transparent_png(
    bytes: &[u8],
    transparency: &RasterTransparency,
) -> Result<Option<Vec<u8>>, String> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .map_err(|error| format!("瓦片 PNG 无法读取: {error}"))?;
    if reader.info().width > 4096 || reader.info().height > 4096 {
        return Err("瓦片尺寸超出支持范围".into());
    }
    let mut decoded = vec![0; reader.output_buffer_size()];
    let info = reader
        .next_frame(&mut decoded)
        .map_err(|error| format!("瓦片 PNG 解码失败: {error}"))?;
    let channels = match info.color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => return Err("瓦片 PNG 色表未展开".into()),
    };
    if info.bit_depth != png::BitDepth::Eight {
        return Err("瓦片 PNG 位深无效".into());
    }
    let mut rgba = Vec::with_capacity(info.width as usize * info.height as usize * 4);
    let mut changed = false;
    for pixel in decoded[..info.buffer_size()].chunks_exact(channels) {
        let rgb = if channels < 3 {
            [pixel[0]; 3]
        } else {
            [pixel[0], pixel[1], pixel[2]]
        };
        let original_alpha = if channels == 2 || channels == 4 {
            pixel[channels - 1]
        } else {
            255
        };
        let matches = rgb
            .iter()
            .zip(transparency.rgb)
            .all(|(value, target)| value.abs_diff(target) <= transparency.tolerance);
        let alpha = if matches { 0 } else { original_alpha };
        changed |= alpha != original_alpha;
        rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], alpha]);
    }
    if !changed {
        return Ok(None);
    }
    let mut output = Vec::new();
    let mut encoder = png::Encoder::new(&mut output, info.width, info.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder
        .write_header()
        .map_err(|error| format!("透明瓦片 PNG 头写入失败: {error}"))?;
    writer
        .write_image_data(&rgba)
        .map_err(|error| format!("透明瓦片 PNG 写入失败: {error}"))?;
    writer.finish().map_err(|error| error.to_string())?;
    Ok(Some(output))
}

fn decode_tile_hex(hex: &str) -> Result<Vec<u8>, String> {
    if hex.len() % 2 != 0 || !hex.is_ascii() {
        return Err("MBTiles 瓦片十六进制编码无效".into());
    }
    (0..hex.len())
        .step_by(2)
        .map(|index| {
            u8::from_str_radix(&hex[index..index + 2], 16)
                .map_err(|_| "MBTiles 瓦片编码无效".to_owned())
        })
        .collect()
}

fn encode_tile_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        hex.push(HEX[(byte >> 4) as usize] as char);
        hex.push(HEX[(byte & 15) as usize] as char);
    }
    hex
}

// Reuse one SQLite connection for batched reads and updates. All changes are committed
// together, with the staged MBTiles database unpublished until processing succeeds.
struct TileTransaction {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
}

impl TileTransaction {
    fn open(path: &Path) -> Result<Self, String> {
        let init = if cfg!(windows) { "NUL" } else { "/dev/null" };
        let mut child = tool("sqlite3")
            .args([
                "-batch",
                "-bail",
                "-noheader",
                "-separator",
                "|",
                "-init",
                init,
            ])
            .arg(path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|error| error.to_string())?;
        let input = child.stdin.take().ok_or("无法启动 MBTiles 写入事务")?;
        let output = BufReader::new(child.stdout.take().ok_or("无法读取 MBTiles 瓦片数据")?);
        Ok(Self {
            child,
            input: Some(input),
            output,
        })
    }

    fn command(&mut self, sql: &str) -> Result<Vec<String>, String> {
        const END: &str = "__GEAR_TRANSPARENCY_END__";
        let input = self.input.as_mut().ok_or("MBTiles 写入事务已关闭")?;
        writeln!(input, "{sql}\n.print {END}")
            .and_then(|()| input.flush())
            .map_err(|error| format!("MBTiles 写入命令失败: {error}"))?;
        let mut rows = Vec::new();
        loop {
            let mut line = String::new();
            if self
                .output
                .read_line(&mut line)
                .map_err(|error| error.to_string())?
                == 0
            {
                return Err("MBTiles 写入事务中断，请查看任务日志".into());
            }
            let line = line.trim_end_matches(['\r', '\n']);
            if line == END {
                return Ok(rows);
            }
            rows.push(line.to_owned());
        }
    }

    fn finish(mut self) -> Result<(), String> {
        if let Some(mut input) = self.input.take() {
            writeln!(input, ".quit")
                .and_then(|()| input.flush())
                .map_err(|error| error.to_string())?;
        }
        let status = self.child.wait().map_err(|error| error.to_string())?;
        if !status.success() {
            return Err("MBTiles 写入事务退出失败".into());
        }
        Ok(())
    }
}

impl Drop for TileTransaction {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

pub(super) fn apply_raster_transparency(
    path: &Path,
    transparency: &RasterTransparency,
) -> Result<(), String> {
    let mut connection = TileTransaction::open(path)?;
    connection.command("BEGIN IMMEDIATE;")?;
    let mut previous: Option<(u32, u32, u32)> = None;
    let mut processed = 0usize;
    let mut changed = 0usize;
    loop {
        let condition = previous
            .map(|(z, x, y)| format!("WHERE (zoom_level,tile_column,tile_row)>({z},{x},{y})"))
            .unwrap_or_default();
        let rows = connection.command(&format!("SELECT zoom_level,tile_column,tile_row,hex(tile_data) FROM tiles {condition} ORDER BY zoom_level,tile_column,tile_row LIMIT 16;"))?;
        if rows.is_empty() {
            break;
        }
        let mut updates = String::new();
        for row in rows {
            let mut columns = row.splitn(4, '|');
            let mut coordinate = || {
                columns
                    .next()
                    .and_then(|value| value.parse::<u32>().ok())
                    .ok_or("MBTiles 瓦片坐标无效")
            };
            let (z, x, y) = (coordinate()?, coordinate()?, coordinate()?);
            let bytes = decode_tile_hex(columns.next().ok_or("MBTiles 瓦片数据缺失")?)?;
            if let Some(replacement) = transparent_png(&bytes, transparency)? {
                let hex = encode_tile_hex(&replacement);
                updates.push_str(&format!("UPDATE tiles SET tile_data=X'{hex}' WHERE zoom_level={z} AND tile_column={x} AND tile_row={y};\n"));
                changed += 1;
            }
            previous = Some((z, x, y));
            processed += 1;
        }
        if !updates.is_empty() {
            connection.command(&updates)?;
        }
        if processed % 1024 == 0 {
            eprintln!("透明色处理: 已检查 {processed} 个瓦片");
        }
    }
    connection.command("COMMIT;")?;
    connection.finish()?;
    eprintln!("透明色处理完成：{changed}/{processed} 个瓦片调整 Alpha。");
    Ok(())
}

#[cfg(test)]
mod transparency_tests {
    use super::*;

    fn png_fixture(color: png::ColorType, bytes: &[u8], width: u32) -> Vec<u8> {
        let mut output = Vec::new();
        let mut encoder = png::Encoder::new(&mut output, width, 1);
        encoder.set_color(color);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(bytes).unwrap();
        writer.finish().unwrap();
        output
    }

    fn pixels(bytes: &[u8]) -> Vec<u8> {
        let mut reader = png::Decoder::new(Cursor::new(bytes)).read_info().unwrap();
        let mut pixels = vec![0; reader.output_buffer_size()];
        let info = reader.next_frame(&mut pixels).unwrap();
        pixels.truncate(info.buffer_size());
        pixels
    }

    #[test]
    fn tolerance_is_per_channel_inclusive_and_preserves_nonmatching_alpha() {
        let config = RasterTransparency {
            rgb: [12, 34, 56],
            tolerance: 4,
        };
        let original = png_fixture(
            png::ColorType::Rgba,
            &[8, 38, 60, 127, 7, 38, 60, 88, 12, 34, 56, 0],
            3,
        );
        let replacement = transparent_png(&original, &config).unwrap().unwrap();
        assert_eq!(
            pixels(&replacement),
            [8, 38, 60, 0, 7, 38, 60, 88, 12, 34, 56, 0]
        );
        assert!(transparent_png(&replacement, &config).unwrap().is_none());
    }

    #[test]
    fn expands_rgb_and_gray_alpha_only_when_transparency_changes() {
        let white = RasterTransparency {
            rgb: [255, 255, 255],
            tolerance: 0,
        };
        let rgb = png_fixture(png::ColorType::Rgb, &[255, 255, 255, 254, 255, 255], 2);
        assert_eq!(
            pixels(&transparent_png(&rgb, &white).unwrap().unwrap()),
            [255, 255, 255, 0, 254, 255, 255, 255]
        );
        let black = RasterTransparency {
            rgb: [0, 0, 0],
            tolerance: 0,
        };
        let gray = png_fixture(png::ColorType::GrayscaleAlpha, &[0, 255, 50, 75], 2);
        assert_eq!(
            pixels(&transparent_png(&gray, &black).unwrap().unwrap()),
            [0, 0, 0, 0, 50, 50, 50, 75]
        );
        assert!(transparent_png(&rgb, &black).unwrap().is_none());
    }
}
