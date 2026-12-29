use std::process::Command;

pub(crate) fn tool(name: &str) -> Command {
    let executable = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let bundled = std::env::current_exe().ok().and_then(|path| {
        let root = path.with_file_name("gdal");
        [root.join("bin"), root]
            .into_iter()
            .find(|dir| dir.join(&executable).is_file())
    });
    let mut command = match bundled {
        Some(dir) => {
            let mut command = crate::quiet_command(dir.join(executable));
            let share = dir.join("share");
            if share.is_dir() {
                command.env("GDAL_DATA", share.join("gdal"));
                command.env("PROJ_DATA", share.join("proj"));
            } else {
                command.env("GDAL_DATA", dir.join("gdal-data"));
                command.env("PROJ_DATA", dir.join("proj9/share"));
            }
            command.env("GDAL_DRIVER_PATH", "disable");
            for key in ["PATH", "LD_LIBRARY_PATH", "DYLD_LIBRARY_PATH"] {
                let mut paths = vec![dir.clone()];
                if let Some(value) = std::env::var_os(key) {
                    paths.extend(std::env::split_paths(&value));
                }
                if let Ok(value) = std::env::join_paths(paths) {
                    command.env(key, value);
                }
            }
            command
        }
        None => crate::quiet_command(name),
    };
    command.env("GDAL_CACHEMAX", "256");
    command.env("GDAL_NUM_THREADS", "2");
    command.env("PROJ_NETWORK", "OFF");
    command
}
