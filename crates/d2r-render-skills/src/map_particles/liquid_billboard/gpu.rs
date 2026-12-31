use super::{LiquidMaterial, LiquidPacket, LiquidSources, MAX_QUADS, bad};
use crate::{Result, map_particles::particle_gpu, need};
use d2r_shader_iridia::resource_contract::{BindingManifestEntry, RegisterClass as R};
use std::{num::NonZeroU64, path::Path};
use wgpu::util::DeviceExt;

pub struct LiquidPipeline {
    pipeline: wgpu::RenderPipeline,
    layouts: [wgpu::BindGroupLayout; 2],
    rows: [Vec<BindingManifestEntry>; 2],
    indices: wgpu::Buffer,
    transport: Option<wgpu::Buffer>,
    /// t10..t13, then t16 for UV distortion, t14 for colour and t18 for alpha remapping.
    textures: Vec<wgpu::TextureView>,
    /// The PS register of each texture.
    registers: Vec<u32>,
    /// s0, s1, s4 and s9 (`AlphaRemap.Sample`: WRAP table[0] when low byte == 1, else CLAMP table[1]).
    samplers: [wgpu::Sampler; 4],
    /// A liquid ribbon pipeline (80-byte vertices, node quad order).
    ribbon: bool,
    dissolve_plane: bool,
    unused_volume: wgpu::TextureView,
}

pub struct LiquidDraw {
    vertices: wgpu::Buffer,
    group: wgpu::BindGroup,
    quads: u32,
}

/// liquid: installed texture path -> its one shared GPU view (immutable, all stored mips).
#[derive(Default)]
pub struct LiquidTextureCache(std::collections::BTreeMap<String, wgpu::TextureView>);

/// liquid: the map scene's shared lit particle inputs (particle_gpu `LitResources`): the environment buffer (CB0 at 0,
/// CB1 at 256, CB10 at 512, written by `set_environment`), the tiled light grid t4/t5/t8, t34/t37 and the zero
/// light volume.
pub struct MapLit<'a> {
    pub env: &'a wgpu::Buffer,
    pub lights: [&'a wgpu::Buffer; 3],
    pub environment: &'a wgpu::TextureView,
    pub brdf: &'a wgpu::TextureView,
    pub zero_volume: &'a wgpu::TextureView,
    pub camera_rows: [u8; 208],
}

/// Per-frame scene bindings shared by all socket draws.
pub struct LiquidFrameBindings(wgpu::BindGroup);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiquidDrawCounts {
    pub quads: u32,
    pub indices: u32,
}

fn buffer(device: &wgpu::Device, label: &str, usage: wgpu::BufferUsages, data: &[u8]) -> wgpu::Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: data,
        usage,
    })
}

impl LiquidPipeline {
    /// Shared immutable source textures (all stored block mips), shader pair, indices and samplers.
    /// The caller owns the weighted pass, its depth convention, and its original resolve.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        root: &Path,
        source: &LiquidSources,
        depth_format: wgpu::TextureFormat,
        depth_compare: wgpu::CompareFunction,
    ) -> Result<Self> {
        Self::new_shared(device, queue, root, source, depth_format, depth_compare, &mut LiquidTextureCache::default())
    }

    /// liquid: [`Self::new`] with the source textures taken from (and added to) `cache`, one GPU copy per
    /// installed texture path across every liquid renderer of a scene.
    pub fn new_shared(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        root: &Path,
        source: &LiquidSources,
        depth_format: wgpu::TextureFormat,
        depth_compare: wgpu::CompareFunction,
        cache: &mut LiquidTextureCache,
    ) -> Result<Self> {
        use crate::iridia_pipeline::create_shader_module;
        need(
            device
                .features()
                .contains(wgpu::Features::TEXTURE_COMPRESSION_BC | wgpu::Features::ADDRESS_MODE_CLAMP_TO_BORDER),
            "liquid source block textures and original s4 border sampler require BC and clamp-to-border",
        )?;
        let pair = &source.prepared;
        let rows = [
            pair.vertex.binding_layout().map_err(bad)?.resources,
            pair.fragment.binding_layout().map_err(bad)?.resources,
        ]
        .map(|v| {
            v.into_iter()
                .filter(|r| r.physical_binding_required)
                .collect::<Vec<_>>()
        });
        let transport = pair.vertex.draw_transport().map_err(bad)?.is_some().then(|| {
            buffer(
                device,
                "liquid base vertex/instance zero",
                wgpu::BufferUsages::UNIFORM,
                &[0; 16],
            )
        });
        if source.dissolve_plane() {
            let has = |class: R, register: u32| rows[1].iter().any(|r| r.class == class && r.register == register);
            need(
                source.registers.iter().all(|&t| has(R::ShaderResource, t))
                    && [0, 1, 4, 9].into_iter().all(|s| has(R::Sampler, s)),
                "liquid dissolve plane missing translated texture or sampler bindings",
            )?;
        }
        let layout = |i: usize, visibility| -> Result<wgpu::BindGroupLayout> {
            let mut entries = rows[i]
                .iter()
                .map(|r| particle_gpu::layout_entry_with_lighting(r, visibility))
                .collect::<Result<Vec<_>>>()?;
            if i == 0 && transport.is_some() {
                entries.push(wgpu::BindGroupLayoutEntry {
                    binding: 127,
                    visibility,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: NonZeroU64::new(16),
                    },
                    count: None,
                });
            }
            Ok(device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("liquid original resource layout"),
                entries: &entries,
            }))
        };
        let layouts = [
            layout(0, wgpu::ShaderStages::VERTEX)?,
            layout(1, wgpu::ShaderStages::FRAGMENT)?,
        ];
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("liquid #0/#0"),
            bind_group_layouts: &[Some(&layouts[0]), Some(&layouts[1])],
            immediate_size: 0,
        });
        let ve = pair.vertex.entry_point().map_err(bad)?;
        let pe = pair.fragment.entry_point().map_err(bad)?;
        let vs = create_shader_module(device, pair.vertex.payload(), naga::ShaderStage::Vertex, ve)?;
        let ps = create_shader_module(device, pair.fragment.payload(), naga::ShaderStage::Fragment, pe)?;
        use wgpu::VertexFormat::{Float32x2, Float32x3, Float32x4};
        let ribbon = source.ribbon.is_some();
        // ATTR4..6 are unread declarations in the original input signature. vfx-ribbons: the ribbon vertex carries
        // ATTR5 (UVRemap) at 48 and ATTR6 (UVFactors) at 64, read by the UV_MODE 1 VS.
        let (attr5, attr6, stride) = if ribbon { (48, 64, 80) } else { (24, 24, 48) };
        let attrs: Vec<_> = [
            (0, Float32x3),
            (12, Float32x3),
            (24, Float32x4),
            (40, Float32x2),
            (40, Float32x2),
            (attr5, Float32x4),
            (attr6, Float32x4),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (offset, format))| wgpu::VertexAttribute {
            shader_location: i as u32,
            offset,
            format,
        })
        .collect();
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Duriel popcorn_liquid_v / popcorn_liquid_billboard_p"),
            layout: Some(&pl),
            vertex: wgpu::VertexState {
                module: &vs,
                entry_point: Some(ve),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: stride,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &attrs,
                })],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: depth_format,
                depth_write_enabled: Some(false),
                depth_compare: Some(depth_compare),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &ps,
                entry_point: Some(pe),
                compilation_options: Default::default(),
                targets: &particle_gpu::particle_color_targets(particle_gpu::ParticlePass::Weighted),
            }),
            multiview_mask: None,
            cache: None,
        });
        // A ribbon quad is (newer side 0, newer side 1, older side 0, older side 1) with the
        // original node triangles (0, 1, 2) (2, 1, 3) (`enchant::node_geometry`).
        let quad: [u32; 6] = if ribbon { [0, 1, 2, 2, 1, 3] } else { [0, 1, 2, 2, 3, 0] };
        let index_data: Vec<u32> = (0..MAX_QUADS as u32)
            .flat_map(|i| quad.map(|v| 4 * i + v))
            .collect();
        let indices = buffer(
            device,
            "liquid quad indices",
            wgpu::BufferUsages::INDEX,
            bytemuck::cast_slice(&index_data),
        );
        let mut textures = Vec::new();
        for (path, t) in &source.textures {
            if let Some(view) = cache.0.get(path) {
                textures.push(view.clone());
                continue;
            }
            let dxgi = t.source_view_format()?.dxgi_format();
            // liquid: BC5_UNORM (DXGI 83, original tag 65) for the distortion maps of the UV_DISTORTION request.
            // R8G8B8A8_UNORM (DXGI 28, original tag 31) for the uncompressed gradient masks of the ribbons
            // (`T_FX_Mirror_Gradient_Correct`, the Nihlathak death "Blood stringy" LiquidMask).
            let format = match dxgi {
                83 => Some(wgpu::TextureFormat::Bc5RgUnorm),
                28 => Some(wgpu::TextureFormat::Rgba8Unorm),
                _ => crate::map_assets::dxgi_format(dxgi).map(|f| f.0),
            };
            let format = format.ok_or_else(|| bad(format!("liquid {path} DXGI {dxgi}")))?;
            let data: Vec<u8> = t.mips.iter().flat_map(|m| m.bytes.iter().copied()).collect();
            let image = device.create_texture_with_data(
                queue,
                &wgpu::TextureDescriptor {
                    label: Some(path),
                    size: wgpu::Extent3d {
                        width: t.width,
                        height: t.height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: t.mips.len() as u32,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    texture_binding_view_dimension: None,
                    view_formats: &[],
                },
                wgpu::util::TextureDataOrder::LayerMajor,
                &data,
            );
            let view = image.create_view(&Default::default());
            cache.0.insert(path.clone(), view.clone());
            textures.push(view);
        }
        let table = crate::map_environment::original_sampler_table(root)?;
        let sampler =
            |i: usize| -> Result<_> { Ok(device.create_sampler(&crate::map_environment::wgpu_sampler(&table[i])?)) };
        let samplers = [sampler(0)?, sampler(1)?, sampler(4)?, sampler(source.alpha_remap_sampler_index())?];
        let unused_volume = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("liquid unreferenced volume descriptor"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D3,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                texture_binding_view_dimension: None,
                view_formats: &[],
            })
            .create_view(&Default::default());
        Ok(Self {
            pipeline,
            layouts,
            rows,
            indices,
            transport,
            samplers,
            unused_volume,
            textures,
            registers: source.registers.clone(),
            dissolve_plane: source.dissolve_plane(),
            ribbon,
        })
    }

    pub fn prepare_draw(&self, device: &wgpu::Device, packet: &LiquidPacket) -> Result<LiquidDraw> {
        let (quads, vertices) = if self.ribbon {
            // Nodes - 1 quads of one chain.
            let nodes = packet.material[31];
            need(
                packet.material[30] == 1 && (2..=MAX_QUADS as u32).contains(&nodes) && packet.ribbon.len() == (nodes as usize - 1) * 4,
                "liquid ribbon vertex count",
            )?;
            (nodes - 1, bytemuck::cast_slice::<_, u8>(&packet.ribbon))
        } else {
            let quads = packet.material[32];
            need(
                quads > 0 && quads as usize <= MAX_QUADS && packet.vertices.len() == quads as usize * 4,
                "liquid vertex count",
            )?;
            (quads, bytemuck::cast_slice::<_, u8>(&packet.vertices))
        };
        let vertices = buffer(
            device,
            "liquid quad positions/normals/tangents/UVs",
            wgpu::BufferUsages::VERTEX,
            vertices,
        );
        let camera = buffer(
            device,
            "liquid VS b3",
            wgpu::BufferUsages::UNIFORM,
            &packet.vertex_camera,
        );
        let mut padded = [0; 512];
        padded[..super::MATERIAL_BYTES].copy_from_slice(bytemuck::cast_slice(&packet.material));
        let cb4 = buffer(device, "liquid VS b4", wgpu::BufferUsages::UNIFORM, &padded);
        let stream_bytes = if self.dissolve_plane {
            need(
                packet.material[24] == 1 && packet.material[58] != 0 && packet.material[59] != 0,
                "liquid dissolve draw without alpha stream",
            )?;
            &packet.stream[..super::STREAM_BYTES_DISSOLVE]
        } else {
            packet.stream.as_slice()
        };
        let stream = buffer(
            device,
            "liquid VS raw t4",
            wgpu::BufferUsages::STORAGE,
            stream_bytes,
        );
        let mut entries = Vec::new();
        for r in &self.rows[0] {
            let b = match (r.class, r.register) {
                (R::ConstantBuffer, 3) => &camera,
                (R::ConstantBuffer, 4) => &cb4,
                (R::ShaderResource, 4) => &stream,
                _ => return Err(bad(format!("unexpected liquid VS binding {r:?}"))),
            };
            entries.push(wgpu::BindGroupEntry {
                binding: r.binding,
                resource: b.as_entire_binding(),
            });
        }
        if let Some(b) = &self.transport {
            entries.push(wgpu::BindGroupEntry {
                binding: 127,
                resource: b.as_entire_binding(),
            });
        }
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("liquid draw"),
            layout: &self.layouts[0],
            entries: &entries,
        });
        Ok(LiquidDraw { vertices, group, quads })
    }

    /// Bind the frame's scene bank, packed Bestiary light cell, environment and BRDF.
    /// Active volume branches require the actual t45..t48 views.
    pub fn prepare_frame(
        &self,
        device: &wgpu::Device,
        bank: &[u8],
        lights: &crate::map_lights::LightGrid,
        environment: &wgpu::TextureView,
        brdf: &wgpu::TextureView,
        volumes: Option<[&wgpu::TextureView; 4]>,
        material: &LiquidMaterial,
    ) -> Result<LiquidFrameBindings> {
        let (cb0, cb1, cb3, mut cb10) = particle_gpu::lit_pages(bank)?;
        let volume_enabled = [85, 86].into_iter().any(|r| cb10[r * 16 + 12..r * 16 + 16] != [0; 4]);
        need(
            !volume_enabled || volumes.is_some(),
            "active liquid light volume requires scene t45..t48",
        )?;
        let volumes = volumes.unwrap_or([&self.unused_volume; 4]);
        need(
            lights.grid.len() == 1024
                && lights.data.len().is_multiple_of(16)
                && lights.data.len() <= particle_gpu::T8_ELEMENTS as usize * 16,
            "liquid one-cell light grid strides",
        )?;
        for i in [8, 12] {
            cb10[13 * 16 + i..13 * 16 + i + 4].copy_from_slice(&1u32.to_le_bytes());
        }
        let mut pages = [0u8; 2560];
        // The original PS reads the material prefix through word 35.
        for (offset, data) in [
            (0, cb0.as_slice()),
            (256, cb1.as_slice()),
            (512, cb3.as_slice()),
            (768, cb10.as_slice()),
            (2304, bytemuck::cast_slice(&material.0[..64])),
        ] {
            pages[offset..offset + data.len()].copy_from_slice(data);
        }
        let env = buffer(
            device,
            "liquid scene lights and camera",
            wgpu::BufferUsages::UNIFORM,
            &pages,
        );
        let t4 = buffer(device, "liquid grid count", wgpu::BufferUsages::STORAGE, &lights.count);
        let t5 = buffer(device, "liquid grid indices", wgpu::BufferUsages::STORAGE, &lights.grid);
        let mut records = vec![0; particle_gpu::T8_ELEMENTS as usize * 16];
        records[..lights.data.len()].copy_from_slice(&lights.data);
        let t8 = buffer(
            device,
            "liquid original light records",
            wgpu::BufferUsages::STORAGE,
            &records,
        );
        let page = |offset, size| {
            wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &env,
                offset,
                size: NonZeroU64::new(size),
            })
        };
        let mut entries = Vec::new();
        for r in &self.rows[1] {
            use wgpu::BindingResource::{Sampler, TextureView};
            let resource = match (r.class, r.register) {
                (R::ConstantBuffer, 0) => page(0, 256),
                (R::ConstantBuffer, 1) => page(256, 256),
                (R::ConstantBuffer, 3) => page(512, 256),
                (R::ConstantBuffer, 10) => page(768, 1536),
                (R::ConstantBuffer, 4) => page(2304, 256),
                (R::ShaderResource, 4) => t4.as_entire_binding(),
                (R::ShaderResource, 5) => t5.as_entire_binding(),
                (R::ShaderResource, 8) => t8.as_entire_binding(),
                (R::ShaderResource, t @ (10..=14 | 16 | 18)) => TextureView(self.texture(t)?),
                (R::ShaderResource, 34) => TextureView(environment),
                (R::ShaderResource, 37) => TextureView(brdf),
                (R::ShaderResource, t @ 45..=48) => TextureView(volumes[(t - 45) as usize]),
                (R::Sampler, 0) => Sampler(&self.samplers[0]),
                (R::Sampler, 1) => Sampler(&self.samplers[1]),
                (R::Sampler, 4) => Sampler(&self.samplers[2]),
                (R::Sampler, 9) => Sampler(&self.samplers[3]),
                _ => return Err(bad(format!("unexpected liquid PS binding {r:?}"))),
            };
            entries.push(wgpu::BindGroupEntry {
                binding: r.binding,
                resource,
            });
        }
        Ok(LiquidFrameBindings(device.create_bind_group(
            &wgpu::BindGroupDescriptor {
                label: Some("liquid frame and source material"),
                layout: &self.layouts[1],
                entries: &entries,
            },
        )))
    }

    /// liquid: the map-scene variant of [`Self::prepare_frame`]: CB0/CB1/CB10 and the light grid are the scene's
    /// shared lit particle pages (the same rows the lit Uber pairs read: tiled CB10[13].zw and per-tile lists when the
    /// tiled writer runs, else one cell), CB3 the bank's camera rows and CB4 this renderer's material prefix. Requires
    /// a source prepared with [`super::LightAbi::Scene`].
    pub fn prepare_frame_map(
        &self,
        device: &wgpu::Device,
        lit: &MapLit<'_>,
        material: &LiquidMaterial,
    ) -> Result<LiquidFrameBindings> {
        let mut pages = [0u8; 512];
        pages[..208].copy_from_slice(&lit.camera_rows);
        pages[256..512].copy_from_slice(bytemuck::cast_slice(&material.0[..64]));
        let own = buffer(device, "liquid CB3 camera + CB4 material", wgpu::BufferUsages::UNIFORM, &pages);
        fn page(buffer: &wgpu::Buffer, offset: u64, size: u64) -> wgpu::BindingResource<'_> {
            wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer, offset, size: NonZeroU64::new(size) })
        }
        let mut entries = Vec::new();
        for r in &self.rows[1] {
            use wgpu::BindingResource::{Sampler, TextureView};
            let resource = match (r.class, r.register) {
                (R::ConstantBuffer, 0) => page(lit.env, 0, 256),
                (R::ConstantBuffer, 1) => page(lit.env, 256, 256),
                (R::ConstantBuffer, 10) => page(lit.env, 512, 1536),
                (R::ConstantBuffer, 3) => page(&own, 0, 256),
                (R::ConstantBuffer, 4) => page(&own, 256, 256),
                (R::ShaderResource, 4) => lit.lights[0].as_entire_binding(),
                (R::ShaderResource, 5) => lit.lights[1].as_entire_binding(),
                (R::ShaderResource, 8) => lit.lights[2].as_entire_binding(),
                (R::ShaderResource, t @ (10..=14 | 16 | 18)) => TextureView(self.texture(t)?),
                (R::ShaderResource, 34) => TextureView(lit.environment),
                (R::ShaderResource, 37) => TextureView(lit.brdf),
                // The scene binds the zero volume for every lit particle (particle_gpu `LitResources`): the volume branch reads 0.
                (R::ShaderResource, 45..=48) => TextureView(lit.zero_volume),
                (R::Sampler, 0) => Sampler(&self.samplers[0]),
                (R::Sampler, 1) => Sampler(&self.samplers[1]),
                (R::Sampler, 4) => Sampler(&self.samplers[2]),
                (R::Sampler, 9) => Sampler(&self.samplers[3]),
                _ => return Err(bad(format!("unexpected liquid PS binding {r:?}"))),
            };
            entries.push(wgpu::BindGroupEntry { binding: r.binding, resource });
        }
        Ok(LiquidFrameBindings(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("liquid map frame and source material"),
            layout: &self.layouts[1],
            entries: &entries,
        })))
    }

    /// The source texture bound at PS register `t`.
    fn texture(&self, t: u32) -> Result<&wgpu::TextureView> {
        self.registers
            .iter()
            .position(|&r| r == t)
            .map(|i| &self.textures[i])
            .ok_or_else(|| bad(format!("liquid PS t{t} without its source texture")))
    }

    /// Encode in the existing accumulation/reveal pass, before the original resolve.
    pub fn encode(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        frame: &LiquidFrameBindings,
        draw: &LiquidDraw,
    ) -> LiquidDrawCounts {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &draw.group, &[]);
        pass.set_bind_group(1, &frame.0, &[]);
        pass.set_vertex_buffer(0, draw.vertices.slice(..));
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
        let counts = LiquidDrawCounts {
            quads: draw.quads,
            indices: draw.quads * 6,
        };
        pass.draw_indexed(0..counts.indices, 0, 0..1);
        counts
    }
}
