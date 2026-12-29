import { defineConfig } from 'vite';
import vue from '@vitejs/plugin-vue';

// Cesium's SPZ decoder outputs RGBA bytes even when the glTF accessor declares
// FLOAT colors. Preserve those bytes when loading older and third-party tiles.
function fixSpzColorAccessor() {
  return {
    name: 'fix-cesium-spz-color-accessor',
    transform(code: string, id: string) {
      if (!id.replaceAll('\\', '/').endsWith('/@cesium/engine/Source/Scene/GltfLoader.js')) return;
      const start = code.indexOf('function finalizeSpzAttribute(');
      const end = code.indexOf('\nfunction ', start + 1);
      if (start < 0 || end < 0) throw new Error('Cesium SPZ loader changed; review the color workaround');
      const original = `    attribute.typedArray = ComponentDatatype.createArrayBufferView(\n      attribute.componentDatatype,\n      vertexBufferLoader.typedArray.buffer,\n    );`;
      const replacement = `    if (attribute.semantic === VertexAttributeSemantic.COLOR) {\n      attribute.componentDatatype = ComponentDatatype.UNSIGNED_BYTE;\n      attribute.normalized = true;\n      attribute.typedArray = vertexBufferLoader.typedArray;\n    } else {\n${original}\n    }`;
      const fn = code.slice(start, end);
      if (!fn.includes(original)) throw new Error('Cesium SPZ loader changed; review the color workaround');
      return code.slice(0, start) + fn.replace(original, replacement) + code.slice(end);
    },
  };
}

// Cesium normally starts every glTF animation in a 3D tile simultaneously.
// The workbench previews only the first one; all animations remain in the GLB.
function playFirstTileAnimation() {
  return {
    name: 'play-first-tile-animation',
    transform(code: string, id: string) {
      if (!id.replaceAll('\\', '/').endsWith('/@cesium/engine/Source/Scene/Model/Model3DTileContent.js')) return;
      const original = `      model.activeAnimations.addAll({\n        loop: ModelAnimationLoop.REPEAT,\n      });`;
      const replacement = `      if (model.sceneGraph.components.animations.length > 0) {\n        model.activeAnimations.add({ index: 0, loop: ModelAnimationLoop.REPEAT });\n      }`;
      if (!code.includes(original)) throw new Error('Cesium tile animation handling changed; review the preview policy');
      return code.replace(original, replacement);
    },
  };
}

export default defineConfig({
  plugins: [vue(), fixSpzColorAccessor(), playFirstTileAnimation()],
  build: { target: 'es2022' },
  worker: { format: 'es' },
  server: { port: 1420, strictPort: true },
  clearScreen: false,
});
