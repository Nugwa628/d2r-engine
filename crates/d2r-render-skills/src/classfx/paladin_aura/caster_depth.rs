//! Depth for the two player-owned floor lights. The ordinary scene depth
//! identifies visible equipped character pixels before particles are drawn.
use wgpu::{CommandEncoder, Device, Texture, TextureUsages, TextureView};

const DEPTH_SHADER: &str = r#"
@group(0) @binding(0) var before: texture_depth_2d;
@group(0) @binding(1) var after: texture_depth_2d;
@group(0) @binding(2) var scene: texture_depth_2d;

@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let xy = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(xy * 2.0 - 1.0, 0.0, 1.0);
}

@fragment fn fs(@builtin(position) p: vec4<f32>) -> @builtin(frag_depth) f32 {
    let at = vec2<i32>(p.xy);
    let scene_z = textureLoad(scene, at, 0);
    let player_z = textureLoad(after, at, 0);
    let prior_z = textureLoad(before, at, 0);
    // Preserve all ordinary depth, including later grass and creature writes.
    // A visible player sample uses the near plane of the scene's depth convention.
    return select(scene_z, select(0.0, 1.0, player_z > prior_z),
                  player_z != prior_z && player_z == scene_z);
}
@group(0) @binding(3) var covered: texture_depth_2d;
@fragment fn commit_opaque(@builtin(position) p: vec4<f32>) -> @builtin(frag_depth) f32 {
    let at = vec2<i32>(p.xy);
    let z = textureLoad(covered, at, 0);
    let prior_z = textureLoad(before, at, 0);
    let player_z = textureLoad(after, at, 0);
    if (player_z != prior_z && z == select(0.0, 1.0, player_z > prior_z)) { discard; }
    return z;
}
"#;

#[derive(Clone)]
pub struct CasterDepth {
    scene: TextureView,
    before: Texture,
    after: Texture,
    result: TextureView,
    pipeline: wgpu::RenderPipeline,
    group: wgpu::BindGroup,
    commit_pipeline: wgpu::RenderPipeline,
    commit_group: wgpu::BindGroup,
}

impl CasterDepth {
    pub fn for_scene(slot: &mut Option<Self>, device: &Device, scene: &TextureView) {
        if slot.as_ref().is_some_and(|s| s.scene == *scene) {
            return;
        }
        let source = scene.texture();
        let texture = |label, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: source.size(),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: source.format(),
                usage,
                texture_binding_view_dimension: None,
                view_formats: &[],
            })
        };
        let snapshot = TextureUsages::COPY_DST | TextureUsages::TEXTURE_BINDING;
        let before = texture("Paladin depth before equipped player", snapshot);
        let after = texture("Paladin depth after equipped player", snapshot);
        let result = texture(
            "Paladin ground aura depth",
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        )
        .create_view(&Default::default());
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Paladin visible caster depth"),
            source: wgpu::ShaderSource::Wgsl(DEPTH_SHADER.into()),
        });
        let pipe = |entry| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Paladin floor light behind the worn character"),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[],
                }),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: source.format(),
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Always),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                primitive: Default::default(),
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let before_v = before.create_view(&Default::default());
        let after_v = after.create_view(&Default::default());
        let bind = |pipeline: &wgpu::RenderPipeline, last_binding, last_view: &TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Paladin equipped caster depth comparisons"),
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[(0, &before_v), (1, &after_v), (last_binding, last_view)].map(
                    |(binding, v)| wgpu::BindGroupEntry {
                        binding,
                        resource: wgpu::BindingResource::TextureView(v),
                    },
                ),
            })
        };
        let pipeline = pipe("fs");
        let group = bind(&pipeline, 2, scene);
        let commit_pipeline = pipe("commit_opaque");
        let commit_group = bind(&commit_pipeline, 3, &result);
        *slot = Some(Self {
            scene: scene.clone(),
            before,
            after,
            result,
            pipeline,
            group,
            commit_pipeline,
            commit_group,
        });
    }

    fn snapshot(&self, encoder: &mut CommandEncoder, dest: &Texture) {
        encoder.copy_texture_to_texture(
            self.scene.texture().as_image_copy(),
            dest.as_image_copy(),
            dest.size(),
        );
    }
    pub fn before_player(&self, encoder: &mut CommandEncoder) {
        self.snapshot(encoder, &self.before);
    }
    pub fn after_player(&self, encoder: &mut CommandEncoder) {
        self.snapshot(encoder, &self.after);
    }

    pub fn build(&self, encoder: &mut CommandEncoder) -> &TextureView {
        Self::draw_depth(
            encoder,
            &self.result,
            &self.pipeline,
            &self.group,
            wgpu::LoadOp::Clear(0.),
        );
        &self.result
    }

    /// The Salvation disks write depth. Keep those writes for subsequent particles
    /// outside the caster, while preserving his actual depth inside the silhouette.
    pub fn commit_opaque(&self, encoder: &mut CommandEncoder) {
        Self::draw_depth(
            encoder,
            &self.scene,
            &self.commit_pipeline,
            &self.commit_group,
            wgpu::LoadOp::Load,
        );
    }

    fn draw_depth(
        encoder: &mut CommandEncoder,
        view: &TextureView,
        pipeline: &wgpu::RenderPipeline,
        group: &wgpu::BindGroup,
        load: wgpu::LoadOp<f32>,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Paladin floor aura depth"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view,
                depth_ops: Some(wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::super::{SALVATION, SANCTUARY, behind_caster};
    use super::*;

    #[test]
    fn paladin_ground_coverage_preserves_orbits_and_other_owners() {
        for layer in 0..14 {
            assert_eq!(
                behind_caster(Some(119), SANCTUARY, layer),
                matches!(layer, 6 | 7 | 11)
            );
            assert_eq!(
                behind_caster(Some(125), SALVATION, layer),
                matches!(layer, 5 | 8)
            );
            for owner in [None, Some(98), Some(118)] {
                assert!(!behind_caster(owner, SALVATION, layer));
                assert!(!behind_caster(owner, SANCTUARY, layer));
            }
            assert!(!behind_caster(Some(119), SALVATION, layer));
            assert!(!behind_caster(Some(125), SANCTUARY, layer));
        }
        let shader = naga::front::wgsl::parse_str(DEPTH_SHADER).unwrap();
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&shader)
        .unwrap();
    }
}
