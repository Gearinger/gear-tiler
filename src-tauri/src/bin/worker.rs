use gear_3dtiler::jobs::JobSpec;
use std::path::Path;

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [command, path] if command == "run" => {
            let result = std::fs::read(path)
                .map_err(|e| e.to_string())
                .and_then(|bytes| {
                    serde_json::from_slice::<JobSpec>(&bytes).map_err(|e| e.to_string())
                })
                .and_then(|spec| gear_3dtiler::run_job(&spec));
            match result {
                Ok(message) => println!("{message}"),
                Err(error) => {
                    eprintln!("{error}");
                    std::process::exit(1);
                }
            }
        }
        [command, kind, input, output, format] if command == "tile" => {
            let spec = JobSpec {
                kind: kind.clone(),
                input: input.clone(),
                output: output.clone(),
                format: format.clone(),
                min_zoom: 0,
                max_zoom: 5,
                crs: None,
                raster_bands: None,
                raster_transparency: None,
                mesh_options: None,
                splat_options: None,
            };
            match gear_3dtiler::run_job(&spec) {
                Ok(message) => println!("{message}"),
                Err(error) => {
                    eprintln!("{error}");
                    std::process::exit(1);
                }
            }
        }
        [command, kind, path] if command == "probe" => {
            match gear_3dtiler::probe(kind, Path::new(path)) {
                Ok(message) => println!("{message}"),
                Err(error) => {
                    eprintln!("{error}");
                    std::process::exit(1);
                }
            }
        }
        _ => {
            eprintln!("Usage: gear-tiler-worker probe <kind> <path> | run <job.json> | tile <kind> <input> <output> <format>");
            std::process::exit(2);
        }
    }
}
