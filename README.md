# Gear 3D Tiler

Windows x64 本地 GIS 切片工作台。桌面应用和 CLI 使用相同的 Rust 切片核心，原生引擎在独立 Worker 中运行。

## 使用

在左侧选择数据类型，选择输入文件或目录、输出格式和输出位置。可同时选择多个输入；此时输出位置为批量成果目录。单个任务需指定一个尚不存在的目标文件或目录。点击「开始切片」后可在任务队列取消、重试或预览已完成成果。

矢量、栅格使用 Web Mercator 瓦片网格，输入坐标系可自动识别或指定 EPSG 编码。三维数据在「空间定位」中选择定位方式。模型和 3DGS 可设置局部原点，OSGB 默认读取 metadata.xml，也可手动覆盖。选择本地坐标时，预览的临时位置仅用于查看。

点云可读取 LAS/LAZ 中的 WKT 或 GeoKey 坐标定义，也可手动指定 EPSG 或 WKT。投影坐标按东、北、高输入，地理坐标按经度、纬度、椭球高输入。高程采用独立基准时请指定复合坐标系，并提供对应的离线转换网格。

栅格预检显示尺寸、波段类型和建议切片层级。自动模式使用已标记的 RGB 波段，并保留明确标记为 Alpha 的透明波段；未标记的额外波段不作为透明度。也可自行指定灰度、RGB 或 RGBA 显示波段。CLI 的 JSON 配置可添加 `"raster_bands": [1, 2, 3]` 选择和重新排列显示波段，省略它时自动识别。

栅格切片可设置黑色、白色或自定义 RGB 透明色。容差 `0` 表示精确匹配；更大的容差会同时匹配相近的颜色。匹配像素的输出透明度设为零，其他像素保留原有透明度。CLI JSON 可设置 `"raster_transparency": {"rgb": [0, 0, 0], "tolerance": 0}`，省略则关闭透明色处理。

预览通过本地回环地址读取成果。MapLibre 和 CesiumJS 随客户端分发，Cesium 在线底图、在线地形和地理编码搜索处于关闭状态。模型或瓦片若带外部资源 URI，需要先将资源本地化才能完整离线预览。

## CLI

安装目录中的 `gear-tiler-worker.exe` 是命令行入口：

```powershell
gear-tiler-worker.exe tile vector 'D:\data\roads.shp' 'D:\tiles\roads.pmtiles' PMTiles
gear-tiler-worker.exe tile raster 'D:\data\image.tif' 'D:\tiles\image.mbtiles' MBTiles
gear-tiler-worker.exe tile pointcloud 'D:\data\cloud.laz' 'D:\tiles\cloud' '3D Tiles 1.1' --crs AUTO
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

ENU 参数依次为经度、纬度、椭球高（米）、朝向（从正北顺时针）和每源单位对应米数。CLI 可用 `--crs` 传入同样的参数。三维任务可用 `LOCAL` 明确选择本地坐标。点云使用 `AUTO` 时，缺少坐标信息会报错。省略点云 CRS 时优先读取文件坐标信息，缺失时按本地坐标处理。

模型 LOD 从远到近配置，最后一层固定使用原始模型。CLI 的任务 JSON 可填写 `"mesh_options": {"levels": [{"kind":"box"},{"kind":"percent","value":50}]}`。首层可选 `box` 或 `sphere`。网格层可用 `percent` 指定剩余比例，或用 `faces` 指定目标面数。简化算法会保护网格边界，实际面数可能偏离目标，任务日志会列出两者。简化层使用静态网格，原始 glTF / GLB 保留动画。

## 当前实现范围

| 数据 | 输入 | 输出 |
|---|---|---|
| 矢量 | SHP、FlatGeobuf | MVT、MBTiles、PMTiles |
| 栅格 | GeoTIFF | XYZ、MBTiles |
| 模型 | 无材质 OBJ、FBX、glTF、GLB | 3D Tiles 1.1 |
| 点云 | LAS、LAZ、ASCII/Binary PLY | 3D Tiles 1.1 |
| OSGB | 常见未压缩旧版 OSGB 目录（版本 77–111） | 保留层级及 JPEG/PNG 纹理的 3D Tiles 1.1 |
| 3DGS | PLY、SPZ v2/v3、32 字节 SPLAT | 含高斯泼溅扩展的 3D Tiles |

FBX 转换输出静态绑定姿态，材质采用 PBR 近似，动画及蒙皮不输出。glTF 和 GLB 保留原始动画和蒙皮，预览默认播放第一个动画。OSGB 目前支持常见 ContextCapture 旧版结构，未支持的节点、材质和压缩格式会报错。含投影坐标的 metadata.xml 使用 GDAL 在原点计算局部坐标变换。当前限制还包括 glTF 必需扩展、SPZ v4，以及部分 B3DM 二进制属性表迁移。栅格、点云、3DGS 和 OSGB 支持阶段或分块检查点。OSGB 重试时校验源文件大小、修改时间和已生成 GLB 的 SHA-256，按根分幅复用切片。矢量和模型任务失败后重新执行。

## 开发与离线打包

代码按职责分布：

- `src/tiling/config.ts`：切片类型、前端参数类型和默认值；任务表单及队列交互位于 `src/App.vue`。
- `src/Preview.vue`：预览生命周期；`src/preview/map2d.ts` 和 `src/preview/scene3d.ts` 分别负责二维和三维渲染。
- `src-tauri/src/engines/two_d.rs`：二维切片调度；`two_d/formats.rs` 负责矢量及 XYZ 输出，`two_d/transparency.rs` 负责透明色和对应测试。
- `src-tauri/src/engines/mesh.rs`、`points.rs`：模型与点云入口；FBX、glTF 和 3DGS 的实现分别位于相应加载器和 `splats.rs`。
- `src-tauri/src/jobs.rs` 管理任务，`preview.rs` 提供本地预览服务。前端参数与 Rust 任务结构需要保持一致。

新增功能时优先放进对应模块，并在其边界验证数据；修改预览或单种切片格式时不应依赖其他渲染或格式模块的内部状态。

```powershell
npm install
# Rust 1.95 或更新版本
cargo test --manifest-path src-tauri/Cargo.toml
npm run tauri -- dev
```

指定 GDAL Windows 运行时目录后执行免安装包构建：

```powershell
powershell -ExecutionPolicy Bypass -File scripts/package-windows.ps1 -Portable
```

正常情况下，安装包在 `src-tauri/target/release/bundle/nsis/` 生成。首次打包需要下载 WebView2 离线安装器，最终用户安装时无需下载该运行时。

如果 Tauri 下载 NSIS 工具失败，可以使用已安装的 NSIS 和经 Microsoft 签名验证的 WebView2 x64 离线安装器：

```powershell
powershell -ExecutionPolicy Bypass -File scripts/package-windows.ps1 -SkipBuild -UseCachedNsis -WebViewInstaller 'D:/downloads/MicrosoftEdgeWebView2RuntimeInstallerX64.exe'
```

备用构建输出位于 `release/Gear3DTiler-<版本>-win-x64-setup.exe`。便携版可在已安装 WebView2 的 Windows 上解压使用。

多平台免安装包工作流 `.github/workflows/portable.yml` 支持手动触发、推送 main 和 v* 标签。它在 Windows、Ubuntu 24.04 和 macOS 上分别构建，在产物中附带 GDAL、PROJ 数据和 SQLite，并用投影点云验证运行时。Windows 需要 WebView2，Linux 需要系统提供 WebKitGTK 4.1。macOS 采用本地签名，供内部测试。

GitHub 托管的 Windows 运行器会通过 `.github/workflows/windows-ci.yml` 构建和测试程序，并上传主程序与 Worker 二进制文件。完整离线安装包工作流 `.github/workflows/windows-build.yml` 可手动触发，也可在推送 `v*` 标签时触发。它使用带 `gear-tiler` 标签的 Windows x64 自托管运行器，因为 GDAL 运行时目前来自本地工具目录。运行器需安装 Rust、Visual Studio C++ 构建工具、NSIS，并配置以下环境变量。

- `GEAR_GDAL_DIR` 指向完整的 GDAL Windows 运行时目录。
- `GEAR_WEBVIEW_INSTALLER` 指向 Microsoft 签名的 WebView2 x64 离线安装器。

工作流完成后可在 Actions 运行记录中下载安装包制品。

## 待办

- 选择源数据后，在地图中预览原始内容，并支持根据可用数据类型调整显示和定位参数。需要考虑大文件的分块读取、预览响应速度和取消操作。
