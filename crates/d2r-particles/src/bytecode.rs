//! Bounds-checked original IR/CBEM reader. Normalized opcode numbers match the frozen decoder.
pub(crate) mod symbols;

use crate::{Error, Result};
use symbols::{CBEM::EOpcode as cbem, IR::EOpcode as ir};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instruction {
    pub offset: usize,
    pub opcode: u8,
    pub operands: Vec<u32>,
    pub extra: Vec<u32>,
}
struct Cursor<'a> {
    bytes: &'a [u8],
    offset: usize,
}
impl Cursor<'_> {
    fn read(&mut self, count: usize) -> Result<u32> {
        let end = self
            .offset
            .checked_add(count)
            .ok_or_else(|| Error("bytecode overflow".into()))?;
        let bytes = self
            .bytes
            .get(self.offset..end)
            .ok_or_else(|| Error(format!("truncated bytecode at {}", self.offset)))?;
        let mut word = [0; 4];
        word[..count].copy_from_slice(bytes);
        self.offset = end;
        Ok(u32::from_le_bytes(word))
    }
}
pub fn decode(bytes: &[u8]) -> Result<Vec<Instruction>> {
    let mut c = Cursor { bytes, offset: 0 };
    let mut out = Vec::new();
    while c.offset < bytes.len() {
        let offset = c.offset;
        let raw = c.read(1)? as u8;
        let opcode = match raw {
            cbem::Opcode_ExternalLoad => ir::Opcode_LoadExternal,
            cbem::Opcode_ExternalStore => ir::Opcode_StoreToExternal,
            cbem::Opcode_TypeConverter => ir::Opcode_TypeConverter,
            cbem::Opcode_GenericNativeVectorConstructor => {
                ir::Opcode_GenericNativeVectorConstructor
            }
            cbem::Opcode_VectorSwizzler => ir::Opcode_VectorSwizzler,
            cbem::Opcode_MathFunc1 => ir::Opcode_MathFunc1,
            cbem::Opcode_MathFunc2 => ir::Opcode_MathFunc2,
            cbem::Opcode_MathFunc3 => ir::Opcode_MathFunc3,
            cbem::Opcode_Select => ir::Opcode_Select,
            cbem::Opcode_FunctionCall => ir::Opcode_FunctionCall,
            x => x,
        };
        let mut i = Instruction {
            offset,
            opcode,
            operands: Vec::new(),
            extra: Vec::new(),
        };
        let n = match opcode {
            ir::Opcode_NOP | cbem::Opcode_FunctionEpilog => 0,
            cbem::Opcode_FunctionProlog => {
                c.read(1)?;
                0
            }
            ir::Opcode_LoadExternal | ir::Opcode_StoreToExternal => {
                i.operands.push(c.read(4)?);
                i.operands.push(c.read(2)?);
                0
            }
            cbem::Opcode_ExternalClear => {
                i.operands.push(c.read(2)?);
                0
            }
            ir::Opcode_Reinterpret | ir::Opcode_TypeConverter | cbem::Opcode_Broadcast => 2,
            cbem::Opcode_MathOpAdd
            | cbem::Opcode_MathOpSub
            | cbem::Opcode_MathOpMul
            | cbem::Opcode_MathOpDiv => 3,
            ir::Opcode_Select | cbem::Opcode_Madd => 4,
            cbem::Opcode_IDivMulInv => 5,
            ir::Opcode_MathOp | ir::Opcode_MathFunc2 | cbem::Opcode_MathOp => {
                i.operands.push(c.read(1)?);
                3
            }
            ir::Opcode_MathFunc1 => {
                i.operands.push(c.read(1)?);
                2
            }
            ir::Opcode_MathFunc3 => {
                i.operands.push(c.read(1)?);
                4
            }
            ir::Opcode_VectorSwizzler => {
                i.operands.push(c.read(3)?);
                2
            }
            ir::Opcode_GenericNativeVectorConstructor => {
                let argc = c.read(1)?;
                i.operands.extend([argc, c.read(4)?]);
                for _ in 0..=argc {
                    i.extra.push(c.read(4)?);
                }
                0
            }
            ir::Opcode_FunctionCall => {
                let flags = c.read(1)?;
                let object = (c.read(2)? as i16 as i32) as u32;
                let function = c.read(2)?;
                let argc = c.read(1)?;
                let ret = c.read(4)?;
                i.operands.extend([flags, object, function, argc, ret]);
                for _ in 0..argc {
                    i.extra.extend([c.read(1)?, c.read(4)?]);
                }
                0
            }
            _ => return Err(Error(format!("unsupported opcode {raw:#x} at {offset}"))),
        };
        for _ in 0..n {
            i.operands.push(c.read(4)?);
        }
        out.push(i);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cbem_aliases_decode_as_ir_with_identical_operands() {
        // Raw byte values pin both instruction sets independently of the symbolic constants.
        for (cbem, ir, width) in [
            (0x69, 0x43, 6),
            (0x6a, 0x44, 6),
            (0x6c, 0x4b, 8),
            (0x6d, 0x4c, 9),
            (0x6e, 0x4d, 11),
            (0x77, 0x4f, 9),
            (0x78, 0x50, 13),
            (0x79, 0x51, 17),
            (0x7a, 0x52, 16),
            (0x7b, 0x53, 10),
        ] {
            let mut raw = vec![0; width + 1];
            raw[0] = cbem;
            assert!(decode(&raw[..width]).is_err());
            raw.push(0x42);
            let decoded = decode(&raw).unwrap();
            assert_eq!(decoded.len(), 2);
            assert_eq!(decoded[0].opcode, ir);
            assert_eq!(decoded[1].offset, width + 1);
            raw[0] = ir;
            assert_eq!(decoded, decode(&raw).unwrap());
        }
    }

    #[test]
    fn specialized_arithmetic_and_unhandled_ir_keep_their_original_meaning() {
        for (opcode, op) in [
            (0x71, symbols::IR::SOp_MathOp::EOp::Op_Add),
            (0x72, symbols::IR::SOp_MathOp::EOp::Op_Sub),
            (0x73, symbols::IR::SOp_MathOp::EOp::Op_Mul),
            (0x74, symbols::IR::SOp_MathOp::EOp::Op_Div),
        ] {
            let mut bytes = [0; 13];
            bytes[0] = opcode;
            let decoded = decode(&bytes).unwrap();
            assert_eq!(decoded[0].opcode - cbem::Opcode_MathOpAdd, op);
            assert_eq!(decoded[0].operands.len(), 3);
        }
        for raw in 0x45..=0x49 {
            assert!(decode(&[raw]).unwrap_err().0.contains("unsupported opcode"));
        }
    }
}
