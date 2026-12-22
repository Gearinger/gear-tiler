# Gear 3D Tiler

Windows x64 本地 GIS 切片工作台。桌面应用和 CLI 使用相同的 Rust 切片核心，原生引擎在独立 Worker 中运行。

## 使用

在左侧选择数据类型，选择输入文件或目录、输出格式和输出位置。可同时选择多个输入；此时输出位置为批量成果目录。单个任务需指定一个尚不存在的目标文件或目录。点击「开始切片」后可在任务队列取消、重试或预览已完成成果。

对于自定义地理定位，可在高级参数中填写经纬度、高程、朝向和缩放。矢量、栅格使用 Web Mercator 瓦片网格，输入坐标系可自动识别或指定 EPSG 编码。

栅格预检显示尺寸、波段类型和建议切片层级。自动模式使用已标记的 RGB 波段，并保留明确标记为 Alpha 的透明波段；未标记的额外波段不作为透明度。也可自行指定灰度、RGB 或 RGBA 显示波段。CLI 的 JSON 配置可添加 `"raster_bands": [1, 2, 3]` 选择和重新排列显示波段，省略它时自动识别。

栅格切片可设置黑色、白色或自定义 RGB 透明色。容差 `0` 表示精确匹配；更大的容差会同时匹配相近的颜色。匹配像素的输出透明度设为零，其他像素保留原有透明度。CLI JSON 可设置 `"raster_transparency": {"rgb": [0, 0, 0], "tolerance": 0}`，省略则关闭透明色处理。

预览通过本地回环地址读取成果。MapLibre 和 CesiumJS 随客户端分发，Cesium 在线底图、在线地形和地理编码搜索处于关闭状态。模型或瓦片若带外部资源 URI，需要先将资源本地化才能完整离线预览。

## CLI

安装目录中的 `gear-tiler-worker.exe` 是命令行入口：

```powershell
gear-tiler-worker.exe tile vector 'D:\data\roads.shp' 'D:\tiles\roads.pmtiles' PMTiles
gear-tiler-worker.exe tile raster 'D:\data\image.tif' 'D:\tiles\image.mbtiles' MBTiles
gear-tiler-worker.exe tile pointcloud 'D:\data\cloud.laz' 'D:\tiles\cloud' '3D Tiles 1.1'
```

需要自定义层级或坐标系时，可使用 `run job.json`：

```json
{
  "kind": "model",
  "input": "D:/data/model.obj",
  "output": "D:/tiles/model",
  "format": "3D Tiles 1.1",
  "min_zoom": 0,
  "max_zoom": 5,
  "crs": "ENU:116.4,39.9,25,0,1"
}
```

ENU 参数依次为经度、纬度、椭球高（米）、朝向（度）和缩放比例。矢量或栅格任务可使用 `EPSG:4326` 等 CRS。

## 当前实现范围

| 数据 | 输入 | 输出 |
|---|---|---|
| 矢量 | SHP、FlatGeobuf | MVT、MBTiles、PMTiles |
| 栅格 | GeoTIFF | XYZ、MBTiles |
| 模型 | OBJ、FBX、基本静态 glTF、GLB | 3D Tiles 1.1 |
| 点云 | LAS、LAZ、ASCII/Binary PLY | 3D Tiles 1.1 |
| OSGB | `Data/` 和 `metadata.xml` | 3D Tiles 1.1 |
| 3DGS | PLY、SPZ v2/v3、32 字节 SPLAT | 含高斯泼溅扩展的 3D Tiles |

当前限制包括复杂 glTF 节点、蒙皮和多缓冲区、SPZ v4、任意投影坐标系的三维转换，以及部分 B3DM 二进制属性表迁移。栅格、点云和 3DGS 支持阶段或分块检查点，其他引擎失败后重新执行。大型真实数据集完整验收需要后续样本。

## 开发与离线打包

```powershell
npm install
cargo test --manifest-path src-tauri/Cargo.toml
npm run tauri -- dev
```

指定 GDAL、3DTiles 和 Obj2Tiles Windows 运行时目录后执行离线安装包构建：

```powershell
powershell -ExecutionPolicy Bypass -File scripts/package-windows.ps1
```

正常情况下，安装包在 `src-tauri/target/release/bundle/nsis/` 生成。首次打包需要下载 WebView2 离线安装器，最终用户安装时无需下载该运行时。

如果 Tauri 下载 NSIS 工具失败，可以使用已安装的 NSIS 和经 Microsoft 签名验证的 WebView2 x64 离线安装器：

```powershell
powershell -ExecutionPolicy Bypass -File scripts/package-windows.ps1 -SkipBuild -UseCachedNsis -WebViewInstaller 'D:/downloads/MicrosoftEdgeWebView2RuntimeInstallerX64.exe'
```

备用构建输出位于 `release/Gear3DTiler-<版本>-win-x64-setup.exe`。便携版可在已安装 WebView2 的 Windows 上解压使用。

GitHub 托管的 Windows 运行器会通过 `.github/workflows/windows-ci.yml` 构建和测试程序，并上传主程序与 Worker 二进制文件。完整离线安装包工作流 `.github/workflows/windows-build.yml` 可手动触发，也可在推送 `v*` 标签时触发。它使用带 `gear-tiler` 标签的 Windows x64 自托管运行器，因为 GDAL、3dtiles 和 Obj2Tiles 运行时目前来自本地工具目录。运行器需安装 Rust、Visual Studio C++ 构建工具、NSIS，并配置以下环境变量。

- `GEAR_GDAL_DIR` 指向完整的 GDAL Windows 运行时目录。
- `GEAR_3DTILES_DIR` 指向包含 `_3dtile.exe` 和依赖的目录。
- `GEAR_OBJ2TILES_DIR` 指向包含 `Obj2Tiles.exe` 的目录。
- `GEAR_WEBVIEW_INSTALLER` 指向 Microsoft 签名的 WebView2 x64 离线安装器。

工作流完成后可在 Actions 运行记录中下载安装包制品。
