//! PopcornFX instruction identifiers used by the D2R decoder and scalar interpreter.
//! Keep the original spelling so diagnostics and instruction listings are searchable.
//! Constants permit matching raw bytes directly, including unsupported values.
#![allow(non_upper_case_globals, non_snake_case)]

pub mod IR {
    pub mod EOpcode {
        pub const Opcode_NOP: u8 = 0x42;
        pub const Opcode_LoadExternal: u8 = 0x43;
        pub const Opcode_StoreToExternal: u8 = 0x44;
        pub const Opcode_Reinterpret: u8 = 0x4a;
        pub const Opcode_TypeConverter: u8 = 0x4b;
        pub const Opcode_GenericNativeVectorConstructor: u8 = 0x4c;
        pub const Opcode_VectorSwizzler: u8 = 0x4d;
        pub const Opcode_MathOp: u8 = 0x4e;
        pub const Opcode_MathFunc1: u8 = 0x4f;
        pub const Opcode_MathFunc2: u8 = 0x50;
        pub const Opcode_MathFunc3: u8 = 0x51;
        pub const Opcode_Select: u8 = 0x52;
        pub const Opcode_FunctionCall: u8 = 0x53;
    }

    pub mod SOp_MathFunc {
        pub mod EFunc {
            pub const Func_Sqrt: u8 = 0;
            pub const Func_Rsqrt: u8 = 1;
            pub const Func_Cbrt: u8 = 2;
            pub const Func_Length: u8 = 3;
            pub const Func_Normalize: u8 = 4;
            pub const Func_Sin: u8 = 5;
            pub const Func_Cos: u8 = 6;
            pub const Func_SinCos: u8 = 7;
            pub const Func_Tan: u8 = 8;
            pub const Func_ArcSin: u8 = 9;
            pub const Func_ArcCos: u8 = 10;
            pub const Func_ArcTan: u8 = 11;
            pub const Func_ArcTan2: u8 = 12;
            pub const Func_Exp: u8 = 13;
            pub const Func_Exp2: u8 = 14;
            pub const Func_Log: u8 = 15;
            pub const Func_Log2: u8 = 16;
            pub const Func_Rcp: u8 = 17;
            pub const Func_Abs: u8 = 18;
            pub const Func_Sign: u8 = 19;
            pub const Func_Ceil: u8 = 20;
            pub const Func_Floor: u8 = 21;
            pub const Func_Frac: u8 = 22;
            pub const Func_FracSign: u8 = 23;
            pub const Func_Saturate: u8 = 24;
            pub const Func_Step: u8 = 25;
            pub const Func_Discretize: u8 = 26;
            pub const Func_Min: u8 = 27;
            pub const Func_Max: u8 = 28;
            pub const Func_Dot: u8 = 29;
            pub const Func_Cross: u8 = 30;
            pub const Func_FastSqrt: u8 = 31;
            pub const Func_FastRsqrt: u8 = 32;
            pub const Func_FastCbrt: u8 = 33;
            pub const Func_FastLength: u8 = 34;
            pub const Func_FastNormalize: u8 = 35;
            pub const Func_FastSin: u8 = 36;
            pub const Func_FastCos: u8 = 37;
            pub const Func_FastSinCos: u8 = 38;
            pub const Func_FastTan: u8 = 39;
            pub const Func_FastArcSin: u8 = 40;
            pub const Func_FastArcCos: u8 = 41;
            pub const Func_FastArcTan: u8 = 42;
            pub const Func_FastArcTan2: u8 = 43;
            pub const Func_FastExp: u8 = 44;
            pub const Func_FastExp2: u8 = 45;
            pub const Func_FastLog: u8 = 46;
            pub const Func_FastLog2: u8 = 47;
            pub const Func_FastRcp: u8 = 48;
            pub const Func_All: u8 = 49;
            pub const Func_Any: u8 = 50;
            pub const Func_IsFinite: u8 = 51;
            pub const Func_IsInfinite: u8 = 52;
        }
    }

    pub mod SOp_MathOp {
        pub mod EOp {
            pub const Op_Add: u8 = 0;
            pub const Op_Sub: u8 = 1;
            pub const Op_Mul: u8 = 2;
            pub const Op_Div: u8 = 3;
            pub const Op_Mod: u8 = 4;
            pub const Op_Neg: u8 = 5;
            pub const Op_Bitwise_ShiftLeft: u8 = 6;
            pub const Op_Bitwise_ShiftRight: u8 = 7;
            pub const Op_Bitwise_And: u8 = 8;
            pub const Op_Bitwise_Or: u8 = 9;
            pub const Op_Bitwise_Xor: u8 = 10;
            pub const Op_Bitwise_Not: u8 = 11;
            pub const Op_Cmp_Lower: u8 = 12;
            pub const Op_Cmp_LowerOrEqual: u8 = 13;
            pub const Op_Cmp_Greater: u8 = 14;
            pub const Op_Cmp_GreaterOrEqual: u8 = 15;
            pub const Op_Cmp_Equal: u8 = 16;
            pub const Op_Cmp_NotEqual: u8 = 17;
        }
    }

    pub mod SOp_MathFunc3 {
        pub mod EFunc {
            pub const Func_Lerp: u8 = 0;
            pub const Func_Clamp: u8 = 1;
            pub const Func_Within: u8 = 2;
        }
    }
}

pub mod CBEM {
    pub mod EOpcode {
        pub const Opcode_ExternalLoad: u8 = 0x69;
        pub const Opcode_ExternalStore: u8 = 0x6a;
        pub const Opcode_ExternalClear: u8 = 0x6b;
        pub const Opcode_TypeConverter: u8 = 0x6c;
        pub const Opcode_GenericNativeVectorConstructor: u8 = 0x6d;
        pub const Opcode_VectorSwizzler: u8 = 0x6e;
        pub const Opcode_Broadcast: u8 = 0x6f;
        pub const Opcode_MathOp: u8 = 0x70;
        pub const Opcode_MathOpAdd: u8 = 0x71;
        pub const Opcode_MathOpSub: u8 = 0x72;
        pub const Opcode_MathOpMul: u8 = 0x73;
        pub const Opcode_MathOpDiv: u8 = 0x74;
        pub const Opcode_Madd: u8 = 0x75;
        pub const Opcode_IDivMulInv: u8 = 0x76;
        pub const Opcode_MathFunc1: u8 = 0x77;
        pub const Opcode_MathFunc2: u8 = 0x78;
        pub const Opcode_MathFunc3: u8 = 0x79;
        pub const Opcode_Select: u8 = 0x7a;
        pub const Opcode_FunctionCall: u8 = 0x7b;
        pub const Opcode_FunctionProlog: u8 = 0x7c;
        pub const Opcode_FunctionEpilog: u8 = 0x7d;
    }
}
