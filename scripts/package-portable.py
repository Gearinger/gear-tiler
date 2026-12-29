"""Stage portable app and verify the bundled GDAL and SQLite tools."""
import json
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import sys
import tempfile

TOOLS = (
    "gdalinfo", "gdal_translate", "gdalwarp", "gdaladdo", "gdaltransform",
    "gdalsrsinfo", "ogr2ogr", "ogrinfo", "sqlite3",
)
WINDOWS = sys.platform == "win32"
MAC = sys.platform == "darwin"
SUFFIX = ".exe" if WINDOWS else ""


def stage_runtime(prefix, target):
    prefix = prefix / "Library" if WINDOWS and (prefix / "Library").is_dir() else prefix
    binaries = prefix / "bin"
    flat = not binaries.is_dir()
    if flat:
        binaries = prefix
    dest = target / "gdal" / "bin"
    dest.mkdir(parents=True)
    for name in TOOLS:
        shutil.copy2(binaries / (name + SUFFIX), dest)
    libraries = binaries if WINDOWS else prefix / "lib"
    pattern = "*.dll" if WINDOWS else "*.dylib" if MAC else "*.so*"
    for library in libraries.glob(pattern):
        if library.is_file():
            shutil.copy2(library, dest)
    for name in ("gdal", "proj"):
        source = prefix / "share" / name
        if flat:
            source = prefix / ("gdal-data" if name == "gdal" else "proj9/share")
        shutil.copytree(source, dest / "share" / name)
    if WINDOWS:
        for dll in dest.glob("*.dll"):
            if dll.name.lower().startswith(("vcruntime140", "msvcp140", "concrt140")):
                shutil.copy2(dll, target)


def verify(target):
    worker = target / ("gear-tiler-worker" + SUFFIX)
    env = os.environ.copy()
    for key in ("GDAL_DATA", "PROJ_DATA", "PROJ_LIB", "LD_LIBRARY_PATH", "DYLD_LIBRARY_PATH"):
        env.pop(key, None)
    env["PATH"] = os.path.join(os.environ["SystemRoot"], "System32") if WINDOWS else "/usr/bin:/bin"
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        cloud = root / "cloud.ply"
        cloud.write_text(
            "ply\nformat ascii 1.0\nelement vertex 3\n"
            "property float x\nproperty float y\nproperty float z\nend_header\n"
            "0 0 0\n1 0 0\n0 1 0\n", encoding="ascii"
        )
        subprocess.run([worker, "tile", "pointcloud", cloud, root / "tiles",
                        "3D Tiles 1.1", "--crs", "EPSG:3857"], env=env, check=True)
        tiles = json.loads((root / "tiles/tileset.json").read_text(encoding="utf-8"))
        if abs(tiles["root"]["children"][0]["transform"][12] - 6378137) > 5:
            raise ValueError("Unexpected projected position")
        binary = target / "gdal/bin"
        env["PATH"] = str(binary) + os.pathsep + env["PATH"]
        env["LD_LIBRARY_PATH"] = env["DYLD_LIBRARY_PATH"] = str(binary)
        env["GDAL_DATA"] = str(binary / "share/gdal")
        env["PROJ_DATA"] = str(binary / "share/proj")
        for name in TOOLS:
            subprocess.run([binary / (name + SUFFIX), "--version"], env=env, check=True)


def main():
    prefix, output = (Path(arg).resolve() for arg in sys.argv[1:])
    target = output
    if MAC:
        contents = output / "Gear 3D Tiler.app/Contents"
        target = contents / "MacOS"
        target.mkdir(parents=True)
        config = json.loads(Path("src-tauri/tauri.conf.json").read_text(encoding="utf-8"))
        with (contents / "Info.plist").open("wb") as stream:
            plistlib.dump({
                "CFBundleIdentifier": config["identifier"],
                "CFBundleExecutable": "gear-3dtiler",
                "CFBundleName": config["productName"],
                "CFBundlePackageType": "APPL",
                "CFBundleShortVersionString": config["version"],
                "CFBundleVersion": config["version"],
            }, stream)
    else:
        target.mkdir(parents=True)
    for name in ("gear-3dtiler", "gear-tiler-worker"):
        shutil.copy2(Path("src-tauri/target/release") / (name + SUFFIX), target)
    stage_runtime(prefix, target)
    shutil.copy2("README.md", output)
    if MAC:
        subprocess.run(["codesign", "--force", "--deep", "--sign", "-", contents.parent], check=True)
    verify(target)


if __name__ == "__main__":
    main()

