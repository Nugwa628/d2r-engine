//! PopcornFX identifiers used by the particle binder and renderer.
//! Values refer to D2R assets. Keep unknown IDs intact when decoding.
//! Each namespace preserves the spelling of the corresponding SDK enum.
#![allow(non_snake_case, non_upper_case_globals)]

/// Storage types for fields, attributes and event payloads. Shader registers
/// and node graph export types have their own number spaces.
pub mod EBaseTypeID {
    pub const BaseType_Bool: u32 = 1;
    pub const BaseType_Bool2: u32 = 2;
    pub const BaseType_Bool3: u32 = 3;
    pub const BaseType_Bool4: u32 = 4;
    pub const BaseType_I32: u32 = 25;
    pub const BaseType_Int2: u32 = 26;
    pub const BaseType_Int3: u32 = 27;
    pub const BaseType_Int4: u32 = 28;
    pub const BaseType_Float: u32 = 31;
    pub const BaseType_Float2: u32 = 32;
    pub const BaseType_Float3: u32 = 33;
    pub const BaseType_Float4: u32 = 34;
    pub const BaseType_Quaternion: u32 = 36;
}

/// Flags used in SParticleDeclaration::SField::EFlags.
pub mod field_flags {
    pub const Used: u32 = 1;
    pub const Constant: u32 = 4;
}

pub mod ERendererClass {
    pub const Renderer_Billboard: i32 = 0;
    pub const Renderer_Ribbon: i32 = 1;
    pub const Renderer_Mesh: i32 = 2;
}

/// Fixed inputs are identified by semantic. Additional fields must be
/// resolved by name within their renderer.
pub mod ERendererInput {
    pub const Input_Position: u32 = 0;
    pub const Input_SizeScale: u32 = 1;
    pub const Input_Enabled: u32 = 2;
    pub const Input_Billboard_Axis0: u32 = 4;
    pub const Input_Billboard_Axis1: u32 = 5;
    pub const Input_Billboard_Rotation: u32 = 6;
    pub const Input_Billboard_SizeScale2: u32 = 7;
    pub const Input_Ribbon_Axis: u32 = 8;
    pub const Input_Ribbon_SelfID: u32 = 9;
    pub const Input_Ribbon_ParentID: u32 = 10;
    /// D2R mesh transforms read the quaternion from semantic 14.
    pub const Input_Mesh_Orientation: u32 = 14;
    pub const Input_RendererField: u32 = 100;
}

pub mod EBillboardMode {
    pub const BillboardMode_ScreenAligned: u32 = 0;
    pub const BillboardMode_ViewposAligned: u32 = 1;
    pub const BillboardMode_AxisAligned: u32 = 2;
    pub const BillboardMode_AxisAlignedSpheroid: u32 = 3;
    pub const BillboardMode_AxisAlignedCapsule: u32 = 4;
    pub const BillboardMode_PlaneAligned: u32 = 5;

    pub fn is_axis_aligned(mode: u32) -> bool {
        matches!(mode, BillboardMode_AxisAligned | BillboardMode_AxisAlignedSpheroid | BillboardMode_AxisAlignedCapsule)
    }
}

pub mod ERibbonMode {
    pub const RibbonMode_ViewposAligned: u32 = 0;
    pub const RibbonMode_NormalAxisAligned: u32 = 1;
    pub const RibbonMode_SideAxisAligned: u32 = 2;
}

pub mod BasicRendererProperties {
    pub mod ETransparentType {
        pub const Additive: u32 = 0;
        pub const AdditiveNoAlpha: u32 = 1;
        pub const AlphaBlend: u32 = 2;
        pub const PremultipliedAlpha: u32 = 3;
    }
}
