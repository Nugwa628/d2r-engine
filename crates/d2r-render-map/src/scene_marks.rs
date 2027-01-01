//! Stencil bit table, scene depth-stencil format selection, and unit/floor stencil helpers.
use wgpu::{
    CompareFunction, Features, Operations, RenderPass, RenderPipeline, StencilFaceState,
    StencilOperation, StencilState, TextureAspect, TextureFormat, TextureUsages, TextureView,
    TextureViewDescriptor,
};

pub const SCENE_STENCIL: Features = Features::DEPTH32FLOAT_STENCIL8;

// Stencil bit allocation: 0x01..0x20 reserved for original masks, 0x40 marks drawn units, 0x80 free.
pub const UNIT: u8 = 0x40;

pub fn scene_depth_format(device: &wgpu::Device) -> TextureFormat {
    scene_depth_format_for(device.features())
}

pub fn scene_depth_format_for(features: Features) -> TextureFormat {
    if features.contains(SCENE_STENCIL) {
        TextureFormat::Depth32FloatStencil8
    } else {
        TextureFormat::Depth32Float
    }
}

pub fn depth_read_view(view: &TextureView) -> TextureView {
    let texture = view.texture();
    if !texture.format().has_stencil_aspect() {
        return view.clone();
    }
    texture.create_view(&TextureViewDescriptor {
        label: Some("scene depth plane read"),
        aspect: TextureAspect::DepthOnly,
        usage: Some(TextureUsages::TEXTURE_BINDING),
        ..Default::default()
    })
}

pub fn stencil_clear(view: &TextureView) -> Option<Operations<u32>> {
    view.texture()
        .format()
        .has_stencil_aspect()
        .then_some(Operations {
            load: wgpu::LoadOp::Clear(0),
            store: wgpu::StoreOp::Store,
        })
}

pub fn stencil_discard(view: &TextureView) -> Option<Operations<u32>> {
    view.texture()
        .format()
        .has_stencil_aspect()
        .then_some(Operations {
            load: wgpu::LoadOp::Load,
            store: wgpu::StoreOp::Discard,
        })
}

pub fn stencil_keep(view: &TextureView) -> Option<Operations<u32>> {
    view.texture()
        .format()
        .has_stencil_aspect()
        .then_some(Operations {
            load: wgpu::LoadOp::Load,
            store: wgpu::StoreOp::Store,
        })
}

fn both(face: StencilFaceState, read: u8, write: u8) -> StencilState {
    StencilState {
        front: face,
        back: face,
        read_mask: read.into(),
        write_mask: write.into(),
    }
}

pub fn marks_units(format: TextureFormat) -> StencilState {
    if !format.has_stencil_aspect() {
        return StencilState::default();
    }
    let keep = StencilOperation::Keep;
    both(
        StencilFaceState {
            compare: CompareFunction::Always,
            fail_op: keep,
            depth_fail_op: keep,
            pass_op: StencilOperation::Replace,
        },
        0,
        UNIT,
    )
}

pub fn keeps_off_units(format: TextureFormat) -> StencilState {
    if !format.has_stencil_aspect() {
        return StencilState::default();
    }
    both(
        StencilFaceState {
            compare: CompareFunction::Equal,
            ..StencilFaceState::IGNORE
        },
        UNIT,
        0,
    )
}

pub fn mark_units(pass: &mut RenderPass<'_>) {
    pass.set_stencil_reference(UNIT.into());
}

pub fn expect_no_marks(pass: &mut RenderPass<'_>, uses_marks: &RenderPipeline) {
    pass.set_stencil_reference(0);
    pass.set_pipeline(uses_marks);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FloorRule {
    NotNeeded,
    Marks,
    Copy,
}

impl FloorRule {
    pub fn of(floor_models: bool, format: TextureFormat, stage: bool) -> Self {
        match (floor_models, format.has_stencil_aspect() && !stage) {
            (false, _) => Self::NotNeeded,
            (true, true) => Self::Marks,
            (true, false) => Self::Copy,
        }
    }

    pub fn say_once(self) {
        static SAID: [std::sync::Once; 2] = [const { std::sync::Once::new() }; 2];
        match self {
            Self::NotNeeded => {}
            Self::Marks => SAID[0].call_once(|| {
                println!("floor_depth: floor models keep off units by stencil marks (no depth copy)")
            }),
            Self::Copy => SAID[1].call_once(|| {
                println!("floor_depth: floor models keep off units by depth copy")
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WITH: TextureFormat = TextureFormat::Depth32FloatStencil8;
    const WITHOUT: TextureFormat = TextureFormat::Depth32Float;

    #[test]
    fn depth_format_selects_stencil_when_supported() {
        assert_eq!(scene_depth_format_for(SCENE_STENCIL), WITH);
        assert_eq!(scene_depth_format_for(Features::empty()), WITHOUT);
    }

    #[cfg(feature = "map-shadow")]
    #[test]
    fn marks_stay_within_their_bit() {
        use crate::map_grunge_mask::original as o;
        assert_eq!(UNIT.count_ones(), 1);
        assert_eq!(
            UNIT & (o::FLOOR_READ_MASK | o::LIST1_REFERENCE | 0x0b),
            0,
            "original stencil bits stay free"
        );
        let (marks, tests) = (marks_units(WITH), keeps_off_units(WITH));
        assert_eq!((marks.write_mask, marks.read_mask), (UNIT.into(), 0));
        assert_eq!((tests.write_mask, tests.read_mask), (0, UNIT.into()));
        assert!(marks.is_enabled() && marks.needs_ref_value() && !marks.is_read_only(None));
        assert!(tests.is_enabled() && tests.needs_ref_value() && tests.is_read_only(None));
    }

    #[test]
    fn without_stencil_plane_nothing_marks_or_tests() {
        for state in [marks_units(WITHOUT), keeps_off_units(WITHOUT)] {
            assert_eq!(state, StencilState::default());
        }
    }

    #[test]
    fn floor_rule_uses_marks_only_when_supported_outside_stage() {
        for (floor, format, stage, rule) in [
            (false, WITH, false, FloorRule::NotNeeded),
            (false, WITHOUT, false, FloorRule::NotNeeded),
            (true, WITH, false, FloorRule::Marks),
            (true, WITH, true, FloorRule::Copy),
            (true, WITHOUT, false, FloorRule::Copy),
        ] {
            assert_eq!(FloorRule::of(floor, format, stage), rule);
        }
    }
}
