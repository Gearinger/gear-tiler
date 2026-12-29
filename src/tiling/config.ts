export type Engine = { id: string; name: string; icon: string; formats: string; outputs: string[] };
export const engines: Engine[] = [
  { id: 'vector', name: '矢量切片', icon: '⌑', formats: 'SHP、FlatGeobuf', outputs: ['MVT', 'MBTiles', 'PMTiles'] },
  { id: 'raster', name: '栅格切片', icon: '▤', formats: 'GeoTIFF', outputs: ['XYZ', 'MBTiles'] },
  { id: 'model', name: '模型切片', icon: '◇', formats: 'OBJ、FBX、GLTF、GLB', outputs: ['3D Tiles 1.1'] },
  { id: 'pointcloud', name: '点云切片', icon: '⠿', formats: 'LAS、LAZ、PLY', outputs: ['3D Tiles 1.1'] },
  { id: 'osgb', name: 'OSGB 切片', icon: '▧', formats: 'OSGB 数据目录', outputs: ['3D Tiles 1.1'] },
  { id: 'splat', name: '3DGS 切片', icon: '✺', formats: 'PLY、SPZ、SPLAT', outputs: ['Gaussian splat 3D Tiles'] },
];
export type LodLevel = { kind: 'box' | 'sphere' | 'percent' | 'faces'; value?: number };
export type MeshOptions = { levels: LodLevel[]; keep_textures: boolean };
export const defaultMeshOptions = (): MeshOptions => ({ levels: [], keep_textures: true });

export type SplatOptions = { chunk_size: number; leaf_size: number; lod_sample_size: number };
export const defaultSplatOptions = (): SplatOptions => ({chunk_size:100000,leaf_size:25000,lod_sample_size:8192});

export type RasterTransparency = { rgb: [number, number, number]; tolerance: number };
