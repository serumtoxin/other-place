# Other people's work in Other Place

Other Place itself is under the MIT License (see `LICENSE`). These parts come
from other projects and stay under their own licenses.

## Code in this repository

### gpui (Apache-2.0)

`vendor/gpui` is gpui 0.2.2 from Zed Industries, under the Apache License 2.0
(`vendor/gpui/LICENSE-APACHE`). It has been changed; each change is marked
with a comment containing "Other Place":

- `src/platform/mac/metal_atlas.rs`, `src/platform/blade/blade_atlas.rs`,
  `src/platform/windows/directx_atlas.rs`: pictures give their graphics
  memory back.
- `src/platform/blade/blade_renderer.rs`: path textures are only made when a
  frame has paths.
- `src/text_system/line.rs`: shaped lines keep 2 decoration runs inline
  instead of 32.
- `src/elements/div.rs`: hover/active/focus styles that only set a text
  color keep the element's font and size.
- `src/platform/mac/window.rs`: a freeze when the window changes focus.
- `src/platform/linux/wayland/window.rs`: the window stays client-decorated
  when the compositor has no xdg-decoration (GNOME).
- `src/platform/windows/directx_renderer.rs`, `shaders.hlsl`, `window.rs`,
  `src/scene.rs`, `src/window.rs`, `build.rs`: video decoded by Media
  Foundation is drawn straight from shared NV12 textures (Windows).
- `src/platform/blade/blade_video.rs`, `blade_renderer.rs`, `shaders.wgsl`,
  `blade.rs`, `src/platform/linux/wayland/window.rs`,
  `src/platform/linux/x11/window.rs`, `src/scene.rs`, `src/window.rs`,
  `src/platform.rs`: video decoded by VA-API is drawn straight from the
  decoder's dmabufs (Linux).

`crates/app/src/widgets/input.rs` is adapted from gpui's `input` example and
is under the same license.

### taffy (MIT)

`vendor/taffy` is taffy 0.9.0 from the DioxusLabs contributors (gpui's layout
engine), under the MIT License (`vendor/taffy/LICENSE.md`; it began as a fork
of Visly's `stretch`). It has been changed; the change is marked with a
comment containing "Other Place":

- `src/tree/cache.rs`: layout results are only reused for exactly the size
  they were computed for.

### blade-graphics (MIT)

`vendor/blade-graphics` is blade-graphics 0.7.1 by Dzmitry Malyshau (gpui's
Vulkan renderer on Linux), under the MIT License
(`vendor/blade-graphics/LICENSE`). It has been changed; each change is marked
with a comment containing "Other Place":

- `src/vulkan/dmabuf.rs`, `src/vulkan/init.rs`, `src/vulkan/mod.rs`: textures
  made from dmabufs with an explicit DRM format modifier, and the device's
  DRM render node.
- `src/vulkan/init.rs`: allocations of a megabyte or more get memory of
  their own, sized exactly (instead of gpu-alloc's prototyping config).
- `src/lib.rs`: warnings newer compilers give about the upstream code are
  silenced.

### DejaVu Sans Mono (Bitstream Vera licence)

`crates/app/assets/fonts/DejaVuSansMono*.ttf` are DejaVu Sans Mono 2.37,
shipped unchanged as the UI font on Linux and Windows (Menlo, the macOS
font, is drawn from it). Bitstream Vera fonts copyright Bitstream, Inc.;
DejaVu changes are in the public domain. The licence permits bundling and
redistribution with software; its full text is in
`crates/app/assets/fonts/DejaVu-LICENSE.txt`.

### vaft, from TwitchAdSolutions (MIT)

`crates/player/src/adblock.rs` is a port of the "vaft" script from
https://github.com/pixeltris/TwitchAdSolutions.

    MIT License

    Copyright (c) 2020-present TwitchAdSolutions Contributors

    Permission is hereby granted, free of charge, to any person obtaining a copy
    of this software and associated documentation files (the "Software"), to deal
    in the Software without restriction, including without limitation the rights
    to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
    copies of the Software, and to permit persons to whom the Software is
    furnished to do so, subject to the following conditions:

    The above copyright notice and this permission notice shall be included in all
    copies or substantial portions of the Software.

    THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
    IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
    FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
    AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
    LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
    OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
    SOFTWARE.

## Libraries it's built with

The Rust crates in `Cargo.lock` are used unchanged. As of 2026-10-13 all of
them allow use in an MIT project; none is GPL-only. Most are MIT or
Apache-2.0 (or both). The others:

- MPL-2.0: symphonia (AAC decoding; Ogg Vorbis and WAV for the alert sounds),
  option-ext, dwrote, cbindgen. Their own source files stay MPL-2.0; the
  source is on crates.io.
- BSD-2-Clause / BSD-3-Clause: OpenH264 (Cisco) and a few small crates.
- ISC, Zlib, Unicode-3.0, CC0-1.0, CDLA-Permissive-2.0 (the root certificate
  list): permissive.

List them with their licenses: `cargo metadata --format-version 1`.

OpenH264 is built from Cisco's source. Each platform decodes video with the
system's own hardware decoder (VideoToolbox on macOS, Media Foundation on
Windows, VA-API on Linux) and keeps OpenH264 as the fallback. H.264 and AAC
are covered by patents in some countries, which the licenses above don't
address.

On Linux, libva (MIT) and the graphics driver it picks (for example Intel's
media driver, MIT, or Mesa's, MIT) are the user's system libraries. Other
Place doesn't link them: it opens `libva.so.2` and `libva-drm.so.2` while
running (through the `libloading` crate, ISC), so nothing of them is in the
program, and without them it starts anyway and decodes with OpenH264. The
few libva structures and constants it needs are written out in
`crates/player/src/vaapi/ffi.rs` from libva's MIT-licensed headers.

## Services

Emotes and badges are fetched at run time from Twitch, 7TV, BetterTTV,
FrankerFaceZ and Chatterino. Nothing of theirs is included here. Other Place
isn't affiliated with or endorsed by Twitch or any of them.
