# Embedded EffectCraft

Video Studio (`/workspace/openvid`) loads EffectCraft 0.4.0 in a same-origin iframe
on request. The editor remains mounted while using the recording room and other
visual tools. Import footage through EffectCraft's Project panel, render a video,
then select the downloaded export in Video Studio's existing task upload flow.
Save `.ecproj` files for portable project backups.

`run-next-with-path.sh` installs the official web distribution before dev/build.
`setup-effectcraft.mjs` pins the release and verifies its SHA-256 before extraction.
It requires network access and `unzip` on first installation. For offline setup:

```sh
node scripts/setup-effectcraft.mjs /path/to/effectcraft-web-0.4.0.zip
```

Assets live in ignored `public/vendor/effectcraft/0.4.0/`; standalone packaging
already copies `public`. Deployments built outside the normal wrapper must run
the setup script first. Upstream licenses and notices ship with the distribution.
The embed disables the upstream service worker to avoid caching stale builds;
browser project storage remains enabled. Only the vendor path permits same-origin
framing; other console routes retain their existing frame restrictions.

Upstream: https://github.com/storytold/effectcraft/blob/main/docs/web.md

The installer applies a small bootstrap compatibility patch after checksum
verification, including to cached installations: WebGL draws the editor UI by
default; `?webgpu` opts back into upstream WebGPU. The embed uses
`?nosw&nogpuworkers`, so compositing runs on the CPU in background workers.
This avoids the reproduced WebGPU device-loss blank canvas on this machine;
rendering effects can be slower than GPU acceleration.

Operator sign-in uses server configuration to show the supported mode. The
canonical `./company-os` launcher configures local development; direct console
startup needs its operator configuration. The auth guard is unchanged.

Verification: the authenticated `/workspace/openvid` route displayed the embedded
editor, timeline, and demo composition in the in-app browser. The same WebGL
build rendered in Chrome. Operator session and human session creation returned
200. Company membership and task upload require a healthy Company OS API and
were not verified as part of this editor check.

## AI title compositions

Video Studio can request a title plan through the Company OS runtime model, review it, and create a new editable EffectCraft composition with a background, two text layers, and fade keyframes. Model output is validated; only fixed local editor commands run. Generation requires an operator session and matching company principal. The embedded editor itself can load independently.

Verification: `node --experimental-strip-types --test web/company-console/scripts/effectcraft-plan.test.mjs`. The browser bridge created and rendered a test composition using the installed 0.4.0 editor. Live model generation was not verified because the Rust API was unreachable and no verified company was selected. The unauthenticated API probe returned 401.
