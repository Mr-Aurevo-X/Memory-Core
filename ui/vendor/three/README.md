# three.js (local copy)

- **Source:** the `three` build shipped with the Neural Core engine (copied, never imported from there).
- **Version:** three.js r160 (`REVISION = '160'` in `build/three.module.js`).
- **License:** MIT, see `LICENSE`.
- **Files kept:** only what `ui/engine/engine.js` uses:
  - `build/three.module.js`;
  - `addons/controls/OrbitControls.js`;
  - `addons/postprocessing/`: `EffectComposer`, `RenderPass`, `UnrealBloomPass`, `OutputPass` and their
    dependencies `Pass`, `ShaderPass`, `MaskPass`;
  - `addons/shaders/`: `CopyShader`, `LuminosityHighPassShader`, `OutputShader`.

## Only modification

The app's CSP (`script-src 'self'`) forbids an inline import map. In the copied addons, the bare specifier
`'three'` was replaced mechanically by a relative path:

```
} from 'three';   ->   } from '../../build/three.module.js';
```

No other line was touched. To update: copy the same files again from the source, then redo this replacement
(`sed -i "s#} from 'three';#} from '../../build/three.module.js';#"`).
