//! Size, alignment and field offsets of types, by the rules of C.
//!
//! This is how a struct lies in memory that Super shares with a host program or a file. The
//! checker, `T.size` and `#assert_size` all ask here.

use crate::ast::{Item, Module, StructDef, TypeExpr};
use std::collections::HashMap;
use super_core::{Interner, SymId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub size: u32,
    pub align: u32,
}

const fn layout(size: u32, align: u32) -> Layout {
    Layout { size, align }
}

/// A pointer, and everything held through one: text, channels, tasks, values of unknown type.
const POINTER: Layout = layout(8, 8);
/// A pointer and a length: arrays, maps and functions.
const VIEW: Layout = layout(16, 8);
/// The number that says which variant a sum is.
const TAG: Layout = layout(4, 4);

enum Shape {
    Same(TypeExpr),
    Struct(Vec<TypeExpr>),
    Sum(Vec<Vec<TypeExpr>>),
}

#[derive(Default)]
pub struct Layouts {
    shapes: HashMap<SymId, Shape>,
    known: HashMap<SymId, Layout>,
}

pub fn align_up(offset: u32, align: u32) -> u32 {
    offset.next_multiple_of(align.max(1))
}

/// Places members one after the other.
struct Placement {
    end: u32,
    align: u32,
}

impl Placement {
    fn new() -> Self {
        Self { end: 0, align: 1 }
    }

    fn place(&mut self, member: Layout) -> u32 {
        let at = align_up(self.end, member.align);
        self.end = at + member.size;
        self.align = self.align.max(member.align);
        at
    }

    fn finish(self) -> Layout {
        layout(align_up(self.end, self.align), self.align)
    }
}

impl Layouts {
    pub fn new(module: &Module) -> Self {
        let mut shapes = HashMap::new();
        for item in &module.items {
            match item {
                Item::Struct(StructDef {
                    name,
                    refinement: Some(refinement),
                    ..
                }) => {
                    shapes.insert(*name, Shape::Same(refinement.base.clone()));
                }
                Item::Struct(s) => {
                    let fields = s.fields.iter().map(|f| f.ty.clone()).collect();
                    shapes.insert(s.name, Shape::Struct(fields));
                }
                Item::Sum(s) => {
                    let types = |fields: &[(SymId, TypeExpr)]| {
                        fields.iter().map(|(_, ty)| ty.clone()).collect()
                    };
                    let variants = s.variants.iter().map(|v| types(&v.fields)).collect();
                    shapes.insert(s.name, Shape::Sum(variants));
                }
                _ => {}
            }
        }
        Self {
            shapes,
            known: HashMap::new(),
        }
    }

    /// Layout of the struct or sum `name`; `None` when there is no such type.
    pub fn of_name(&mut self, name: SymId, interner: &Interner) -> Option<Layout> {
        if let Some(known) = self.known.get(&name) {
            return Some(*known);
        }
        let shape = self.shapes.remove(&name)?;
        // A type that contains itself does so through a pointer.
        self.known.insert(name, POINTER);
        let found = match &shape {
            Shape::Same(base) => self.of(base, interner),
            Shape::Struct(fields) => self.place_all(fields, interner).1,
            Shape::Sum(variants) => {
                let mut payload = layout(0, 1);
                for fields in variants {
                    let one = self.place_all(fields, interner).1;
                    payload.size = payload.size.max(one.size);
                    payload.align = payload.align.max(one.align);
                }
                let mut whole = Placement::new();
                whole.place(TAG);
                whole.place(payload);
                whole.finish()
            }
        };
        self.shapes.insert(name, shape);
        self.known.insert(name, found);
        Some(found)
    }

    /// Offsets of `members` laid out in order, and the layout of the whole.
    pub fn place_all(&mut self, members: &[TypeExpr], interner: &Interner) -> (Vec<u32>, Layout) {
        let mut placement = Placement::new();
        let offsets = members
            .iter()
            .map(|ty| {
                let member = self.of(ty, interner);
                placement.place(member)
            })
            .collect();
        (offsets, placement.finish())
    }

    pub fn of(&mut self, ty: &TypeExpr, interner: &Interner) -> Layout {
        match ty {
            TypeExpr::Named(name, _) => self.named(*name, interner),
            TypeExpr::Path(path, _) => path
                .last()
                .map_or(POINTER, |name| self.named(*name, interner)),
            // Those are gone before anything has a layout.
            TypeExpr::Member(_, name, _) => self.named(*name, interner),
            // The value, and whether there is one.
            TypeExpr::Optional(inner, _) | TypeExpr::Error(inner, _) => {
                let mut whole = Placement::new();
                let inner = self.of(inner, interner);
                whole.place(inner);
                whole.place(layout(1, 1));
                whole.finish()
            }
            TypeExpr::Apply { .. } | TypeExpr::List(..) | TypeExpr::Map(..) => VIEW,
            TypeExpr::Chan(..) | TypeExpr::Type(_) | TypeExpr::Code(..) => POINTER,
        }
    }

    fn named(&mut self, name: SymId, interner: &Interner) -> Layout {
        if let Some(own) = self.of_name(name, interner) {
            return own;
        }
        match interner.resolve(name) {
            "bool" | "i8" | "u8" => layout(1, 1),
            "i16" | "u16" => layout(2, 2),
            "i32" | "u32" | "f32" => layout(4, 4),
            "i128" | "u128" => layout(16, 16),
            "void" => layout(0, 1),
            _ => POINTER,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::Lexer;
    use crate::parser::Parser;
    use super_core::Diagnostics;

    fn size_and_align(source: &str, name: &str) -> (u32, u32) {
        let mut interner = Interner::new();
        let mut diagnostics = Diagnostics::new();
        let tokens = Lexer::new(source, &mut interner, &mut diagnostics).tokenize();
        let module = Parser::new(&tokens, source, &mut interner, &mut diagnostics).parse_module();
        assert!(!diagnostics.has_errors());
        let name = interner.intern(name);
        let found = Layouts::new(&module).of_name(name, &interner);
        found.map(|l| (l.size, l.align)).expect("a type")
    }

    #[test]
    fn members_are_padded_as_in_c() {
        assert_eq!(size_and_align("P = { x: f64\n y: f64 }", "P"), (16, 8));
        assert_eq!(
            size_and_align("P = { a: u8\n b: i32\n c: u8 }", "P"),
            (12, 4)
        );
        assert_eq!(
            size_and_align("P = { x: f32\n y: f32\n z: f32 }", "P"),
            (12, 4)
        );
        assert_eq!(size_and_align("P = { a: i32\n b: i64? }", "P"), (24, 8));
    }

    #[test]
    fn a_struct_may_come_before_the_one_it_holds() {
        let source = "Outer = { a: u8\n p: Inner }\nInner = { x: i64\n y: u8 }";
        assert_eq!(size_and_align(source, "Outer"), (24, 8));
    }

    #[test]
    fn sums_hold_a_tag_and_the_largest_payload() {
        assert_eq!(size_and_align("S = {\nA\nB\n}", "S"), (4, 4));
        assert_eq!(
            size_and_align("S = {\nA\nB(x: f64)\nC(s: u8)\n}", "S"),
            (16, 8)
        );
    }

    #[test]
    fn a_type_may_hold_itself() {
        assert_eq!(size_and_align("N = { v: i64\n next: N? }", "N"), (24, 8));
    }
}
