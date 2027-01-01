//! Direct-to-swapchain final upsample pass handoff, eliminating the output-to-swap copy when formats and extents match.
use std::cell::{Cell, RefCell};

pub struct FinalPass {
    pub(crate) pipeline: wgpu::RenderPipeline,
    pub(crate) groups: [wgpu::BindGroup; 2],
    pub(crate) quad: wgpu::Buffer,
    pub(crate) extent: (u32, u32),
    pub(crate) format: wgpu::TextureFormat,
    pub(crate) output: wgpu::TextureView,
}

impl FinalPass {
    pub(crate) fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>,
    ) {
        let (w, h) = self.extent;
        let colors = [Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: crate::display_capture::overwrite_load_op(),
                store: wgpu::StoreOp::Store,
            },
        })];
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ORIGINAL final upsample"),
            color_attachments: &colors,
            timestamp_writes,
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.groups[0], &[]);
        pass.set_bind_group(1, &self.groups[1], &[]);
        pass.set_vertex_buffer(0, self.quad.slice(..));
        pass.set_viewport(0., 0., w as f32, h as f32, 0., 1.);
        pass.set_scissor_rect(0, 0, w, h);
        pass.draw(0..6, 0..1);
    }
}

thread_local! {
    static ALLOWED: Cell<bool> = const { Cell::new(false) };
    static OFFERED: RefCell<Option<FinalPass>> = const { RefCell::new(None) };
}

pub struct Allowed(());

pub fn allow() -> Allowed {
    ALLOWED.set(true);
    Allowed(())
}

pub fn refuse() {
    ALLOWED.set(false);
}

impl Drop for Allowed {
    fn drop(&mut self) {
        ALLOWED.set(false);
        OFFERED.take();
    }
}

pub fn offer(pass: impl FnOnce() -> Option<FinalPass>) -> bool {
    let pass = ALLOWED.get().then(pass).flatten();
    let offered = pass.is_some();
    OFFERED.set(pass);
    offered
}

fn fits(
    extent: (u32, u32),
    format: wgpu::TextureFormat,
    swap: (wgpu::Extent3d, wgpu::TextureFormat, wgpu::TextureUsages),
) -> bool {
    let (size, swap_format, usage) = swap;
    (size.width, size.height, size.depth_or_array_layers) == (extent.0, extent.1, 1)
        && swap_format == format
        && usage.contains(wgpu::TextureUsages::RENDER_ATTACHMENT)
}

pub(crate) fn take(encoder: &mut wgpu::CommandEncoder, swap: &wgpu::Texture) -> bool {
    let Some(pass) = OFFERED.take() else {
        return false;
    };
    let direct = fits(
        pass.extent,
        pass.format,
        (swap.size(), swap.format(), swap.usage()),
    );
    if direct {
        pass.encode(encoder, &swap.create_view(&Default::default()), None);
    } else {
        pass.encode(encoder, &pass.output, None);
    }
    direct
}

pub fn settle(encoder: &mut wgpu::CommandEncoder) {
    if let Some(pass) = OFFERED.take() {
        pass.encode(encoder, &pass.output, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::{TextureFormat as F, TextureUsages as U};

    #[test]
    fn only_matching_extent_format_and_usage_takes_final_pass() {
        let size = |w, h| wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        };
        let both = U::RENDER_ATTACHMENT | U::COPY_DST;
        assert!(fits(
            (2560, 1440),
            F::Rgba8Unorm,
            (size(2560, 1440), F::Rgba8Unorm, both)
        ));
        assert!(
            !fits(
                (1920, 1080),
                F::Rgba8Unorm,
                (size(2560, 1440), F::Rgba8Unorm, both)
            ),
            "render scale mismatch"
        );
        assert!(
            !fits(
                (2560, 1440),
                F::Rgba8Unorm,
                (size(2560, 1440), F::Bgra8Unorm, both)
            ),
            "format mismatch"
        );
        assert!(
            !fits(
                (2560, 1440),
                F::Rgba16Float,
                (size(2560, 1440), F::Rgba8Unorm, both)
            ),
            "hdr exposure mismatch"
        );
        assert!(!fits(
            (2560, 1440),
            F::Rgba8Unorm,
            (size(2560, 1440), F::Rgba8Unorm, U::COPY_DST)
        ));
    }

    #[test]
    fn final_pass_only_offered_while_allowed() {
        let asked = Cell::new(0);
        let ask = || {
            offer(|| {
                asked.set(asked.get() + 1);
                None
            })
        };
        assert!(!ask());
        let guard = allow();
        assert!(!ask(), "nothing to offer");
        drop(guard);
        assert!(!ask());
        assert_eq!(asked.get(), 1);
        let _guard = allow();
        refuse();
        assert!(!ask());
        assert_eq!(asked.get(), 1, "refused while frame dump reads output");
    }
}
