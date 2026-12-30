import type { Viewer } from 'cesium';

export async function renderScene3d(props: {url:string;kind:string}, container: HTMLElement, basemapUrl: string, isCurrent: () => boolean, setViewer: (viewer: Viewer) => void, setLocalPreview: () => void) {
      (window as any).CESIUM_BASE_URL='/cesium/';
      const C=await import('cesium');
      if (!isCurrent()) return;
      const viewer=new C.Viewer(container,{baseLayer:false,geocoder:false,baseLayerPicker:false,animation:false,timeline:false,sceneModePicker:false,homeButton:false,infoBox:false,navigationHelpButton:false,shouldAnimate:true});
      setViewer(viewer);
      viewer.imageryLayers.addImageryProvider(new C.UrlTemplateImageryProvider({
        url:basemapUrl,
        tilingScheme:new C.WebMercatorTilingScheme(),
        minimumLevel:0,
        maximumLevel:5,
        credit:new C.Credit('NASA Blue Marble (2004)')
      }));
      const options = props.kind === 'osgb'
        ? { maximumScreenSpaceError: 48, cacheBytes: 256 * 1024 * 1024, maximumCacheOverflowBytes: 128 * 1024 * 1024 }
        : {};
      const tiles=await C.Cesium3DTileset.fromUrl(`${props.url}/tileset.json`, options);
      if (!isCurrent()) return;
      tiles.tileFailed.addEventListener(failure => console.error('三维瓦片加载失败', failure));
      // A local dataset can have large projected coordinates, so checking only
      // for a centre near zero misses valid local data. If the whole bounding
      // sphere is deep inside the ellipsoid, place it at a temporary anchor.
      const center = C.Cartesian3.clone(tiles.boundingSphere.center);
      if (C.Cartesian3.magnitude(center) + tiles.boundingSphere.radius < C.Ellipsoid.WGS84.minimumRadius - 100_000) {
        const anchor = C.Transforms.eastNorthUpToFixedFrame(C.Cartesian3.fromDegrees(116.397, 39.908, Math.max(tiles.boundingSphere.radius, 0.5)));
        const recenter = C.Matrix4.fromTranslation(C.Cartesian3.negate(center, new C.Cartesian3()));
        tiles.modelMatrix = C.Matrix4.multiply(anchor, recenter, new C.Matrix4());
        setLocalPreview();
      }
      viewer.scene.primitives.add(tiles);
      const radius = tiles.boundingSphere.radius;
      await viewer.zoomTo(tiles, new C.HeadingPitchRange(0, -0.5, Math.max(radius * 3, 5)));
}
