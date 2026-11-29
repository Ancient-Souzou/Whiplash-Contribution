//! Xbox Series shaders to host shaders.
//!
//! An Xbox Series shader is a standard DXBC container ([`dxbc`]). Its `DXIL`
//! part ([`dxil`]) may carry Xbox additions around the LLVM bitcode: an
//! `XDAT` table before it indexing blobs after it, among them `xbop`
//! (compiler options) and the zlib-compressed GFX10 code. The bitcode may use
//! console-only intrinsics, so the GFX10 code is translated in general.

pub mod bvh;
pub mod dxbc;
pub mod dxil;
pub mod emit;
pub mod gfx10;
pub mod io;
pub mod ir;
pub mod native;
pub mod resource;
pub mod spill;
pub mod structure;

/// The version of what the translator makes, part of the key of every
/// cached translation (`victory-gpu`'s `shader_cache`): **bump it with any
/// change that changes the translation of a shader** (its DXIL or what the
/// host binds for it). Changes that do not (speed, diagnostics, tests,
/// shaders that did not translate before) leave it, and every shader
/// translated before is kept across the rebuild. `victory shaders`
/// translates again what an earlier build of the translator cached and says
/// how many came out different: if any did, the bump was due.
///
/// 5: `v_div_fixup_f32` lets a zero numerator or an infinite denominator
/// win over a NaN quotient, a `v_cndmask_b32` on a mask held as a number
/// asks for the console's lanes, and a one-dword scalar load keeps its
/// clamp (VIctory-NVIDIA feb90ad, e399f15, 0745a5d, by way of
/// MTrv0/VIctory-AMD-UM e2da607).
///
/// 6: VIctory-NVIDIA's translator fixes up to e1f2eb6: `s_min`/`s_max` and
/// signed scalar add/subtract set SCC (532127a, 9790ba0), SDWA 16-bit
/// results sign-extend (c8c8913), inactive lanes of DPP16/DPP8/
/// `ds_swizzle_b32` (16d9c75), a merged geometry shader's raw user-data
/// address is title memory (a1ba435), the constant table starts after the
/// instructions (1794979), byte and halfword CBV loads read their own bytes
/// (b8a10fc), the POPS collision id's wave id, f16 inline floats in wave
/// sums and root constants as offsets (4368743), addresses with two
/// computed terms (3b86450).
pub const TRANSLATOR_VERSION: u32 = 6;

pub use dxbc::{Container, FourCC, Part};
pub use dxil::{DxilProgram, ShaderKind, XboxExtras};
pub use native::{
    HwStage, NativeProgram, ResourceType, RootParam, RootType, UsedResource, native_programs,
};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ShaderError {
    #[error("not a DXBC container")]
    NotDxbc,
    #[error("malformed shader: {0}")]
    Malformed(&'static str),
    #[error("GFX10 code at {offset:#x}: {reason}")]
    Isa { offset: usize, reason: &'static str },
    /// Valid code the translator cannot handle yet: an opcode name or a construct.
    #[error("GFX10 code at {offset:#x}: {what} is not supported")]
    Unsupported { offset: usize, what: &'static str },
}
