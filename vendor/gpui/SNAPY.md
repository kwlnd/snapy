# gpui 0.2.2, patched for snapy

Copied from crates.io `gpui` 0.2.2 (Apache-2.0, `LICENSE-APACHE`) without
its examples and tests, used through `[patch.crates-io]` in the root
`Cargo.toml`. Every change is marked `snapy:` in the code:

- `platform/windows/events.rs` `handle_destroy_msg`: `RevokeDragDrop` while
  the HWND is still valid. Upstream revokes only in `WindowsWindow::drop`,
  which after a user close (WM_CLOSE: caption button, Alt+F4) runs once the
  HWND is gone; the revoke fails, OLE keeps the drop target and its `Rc` of
  the window, and every closed window leaked with its swapchain and textures.
  `window.rs` `Drop` ignores the now expected second revoke failing.
- `platform/windows/platform.rs`: 1.5 s after a window closes (while others
  stay open), `ClearState` + `IDXGIDevice3::Trim` on the shared D3D11 device,
  so the driver returns the memory it pooled for the freed resources, then
  the rasterizer state the renderers set once is set again
  (`directx_renderer::set_rasterizer_state`, made `pub(crate)`).
- `platform/windows/directx_renderer.rs`: the path intermediate textures
  (window-sized, one of them 4x MSAA: ~40-65 MB per maximized window) are
  made on the first frame that draws a path and dropped on resize
  (`PathTextures`, `DirectXResources::paths`). snapy draws no gpui paths.
- `platform/windows/directx_atlas.rs` `upload`: uploads of 64 KB and more
  (pictures, not glyphs) go through a staging texture (`Map`, copy,
  `CopySubresourceRegion`) that is released at once. `UpdateSubresource`
  left ~3x the uploaded bytes in private memory that `Trim` did not return;
  measured: 4K picture 208 -> 180 MB private, 1080p unchanged.
- Crisp enlarged pictures: `PolychromeSprite` had an alignment `pad: u32`;
  it is now `nearest` (same layout). `Window::paint_image_sampled(.., nearest)`
  sets it (`paint_image` keeps 0), and `polychrome_sprite_fragment` in
  `platform/windows/shaders.hlsl` then samples the middle of the nearest texel
  instead of the bilinear sampler's blend. snapy passes it for editor tiles
  shown above 100% (`views/editor.rs`, `enlarged`). No extra textures or memory.

To move to a newer gpui: drop the patch, check whether upstream fixed the
leak (close a window with Alt+F4 ten times and watch private bytes), and
port what is still needed.
