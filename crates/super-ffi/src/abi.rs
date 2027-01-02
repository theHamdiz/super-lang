//! How values cross between Super and C: arguments and results lie in memory as in a C struct.

use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char};
use std::fmt::Write as _;
use std::sync::Arc;

use super_core::names::plain;
use super_core::{Interner, SymId, TypeId};
use super_frontend::scopes::entry_name;
use super_frontend::sema::{TypeKind, TypedModule};
use super_runtime::value::ExtView;
use super_runtime::{Case, ExtField, ExtKind, Label, Value};

/// The C form of one argument, result or field.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum SigSlot {
    #[default]
    Void,
    Bool,
    Int {
        size: usize,
        signed: bool,
    },
    F32,
    F64,
    /// `const char *`, ended by a zero byte. `none` is the null pointer.
    Str,
    /// Opaque pointer.
    Ptr,
    Struct(Arc<Shape>),
    /// A `uint32_t` that says which case it is, then the fields of that case.
    Sum(Arc<Cases>),
    /// Bytes of a type that the program does not declare, passed as a view of them.
    Blob {
        size: usize,
    },
    /// The type with this name has no C form.
    Opaque(String),
}

/// A struct of the program, as C lays it out.
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub name: String,
    /// The name as the values of a running program carry it.
    label: Label,
    pub size: usize,
    pub align: usize,
    pub fields: Vec<ShapeField>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShapeField {
    pub name: String,
    pub offset: usize,
    pub slot: SigSlot,
}

/// A sum of the program, as C lays it out.
#[derive(Clone, Debug, PartialEq)]
pub struct Cases {
    pub name: String,
    pub size: usize,
    pub align: usize,
    /// Name and fields of each case; the offsets count from the start of the whole.
    pub cases: Vec<(Case, Vec<ShapeField>)>,
}

/// The structs and sums of a program that have a C form, by name.
pub type Shapes = HashMap<String, SigSlot>;

const I32: SigSlot = SigSlot::Int {
    size: 4,
    signed: true,
};
const I64: SigSlot = SigSlot::Int {
    size: 8,
    signed: true,
};

impl SigSlot {
    pub fn size(&self) -> usize {
        match self {
            Self::Void | Self::Opaque(_) => 0,
            Self::Bool => 1,
            Self::F32 => 4,
            Self::F64 | Self::Str | Self::Ptr => 8,
            Self::Int { size, .. } | Self::Blob { size } => *size,
            Self::Struct(shape) => shape.size,
            Self::Sum(cases) => cases.size,
        }
    }

    pub fn align(&self) -> usize {
        match self {
            Self::Void | Self::Opaque(_) | Self::Bool => 1,
            Self::F32 => 4,
            Self::F64 | Self::Str | Self::Ptr | Self::Blob { .. } => 8,
            Self::Int { size, .. } => *size,
            Self::Struct(shape) => shape.align,
            Self::Sum(cases) => cases.align,
        }
    }

    /// The name of a type without a C form in this one.
    pub fn opaque(&self) -> Option<&str> {
        match self {
            Self::Opaque(name) => Some(name),
            _ => None,
        }
    }

    fn describe(&self) -> String {
        match self {
            Self::Void => "void".into(),
            Self::Bool => "bool".into(),
            Self::Int { size, signed } => {
                format!("{}{}", if *signed { 'i' } else { 'u' }, size * 8)
            }
            Self::F32 => "f32".into(),
            Self::F64 => "f64".into(),
            Self::Str => "str".into(),
            Self::Ptr => "ptr".into(),
            Self::Struct(shape) => shape.name.clone(),
            Self::Sum(cases) => cases.name.clone(),
            Self::Blob { size } => format!("{size} bytes"),
            Self::Opaque(name) => name.clone(),
        }
    }
}

/// Parsed `"i64,f32->f64"` / `"Entity:16,f32->void"` signature.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SigDesc {
    pub args: Vec<SigSlot>,
    pub ret: SigSlot,
}

impl SigDesc {
    /// `shapes` are the types that a name in `desc` may mean.
    pub fn parse(desc: &str, shapes: &Shapes) -> Self {
        let desc = desc.trim();
        let (args, ret) = desc
            .split_once("->")
            .or_else(|| desc.split_once('>'))
            .unwrap_or((desc, "void"));
        let args = args.split(',').map(str::trim).filter(|s| !s.is_empty());
        Self {
            args: args.map(|s| parse_slot(s, shapes)).collect(),
            ret: parse_slot(ret.trim(), shapes),
        }
    }

    /// Where each argument starts, and the size of them all: those of a C struct that has the
    /// arguments as its fields.
    fn places(&self) -> (Vec<usize>, usize) {
        let mut end = 0_usize;
        let mut widest = 1;
        let mut places = Vec::with_capacity(self.args.len());
        for slot in &self.args {
            let at = end.next_multiple_of(slot.align());
            places.push(at);
            end = at + slot.size();
            widest = widest.max(slot.align());
        }
        (places, end.next_multiple_of(widest))
    }
}

fn parse_slot(text: &str, shapes: &Shapes) -> SigSlot {
    let int = |size, signed| SigSlot::Int { size, signed };
    match text {
        "" | "void" | "()" => return SigSlot::Void,
        "bool" | "b" => return SigSlot::Bool,
        "i8" => return int(1, true),
        "u8" => return int(1, false),
        "i16" => return int(2, true),
        "u16" => return int(2, false),
        "i32" | "int" => return I32,
        "u32" => return int(4, false),
        "i64" | "i" | "isize" => return I64,
        "u64" | "usize" => return int(8, false),
        "f32" | "float" => return SigSlot::F32,
        "f64" | "d" | "double" => return SigSlot::F64,
        "str" => return SigSlot::Str,
        "ptr" | "p" | "void*" => return SigSlot::Ptr,
        _ => {}
    }
    let (name, size) = match text.split_once(':') {
        Some((name, size)) => (name.trim(), size.trim().parse::<usize>().ok()),
        None => (text, None),
    };
    match (shapes.get(name), size) {
        (Some(known), Some(size)) if known.size() != size => SigSlot::Opaque(format!(
            "{name} (it has {} bytes, not {size})",
            known.size()
        )),
        (Some(known), _) => known.clone(),
        (None, Some(size)) => SigSlot::Blob { size },
        (None, None) => SigSlot::Opaque(name.to_owned()),
    }
}

/// The C form of the type `ty`.
pub fn slot_of(typed: &TypedModule, names: &Interner, ty: TypeId) -> SigSlot {
    slot_within(typed, names, ty, &mut Vec::new())
}

fn slot_within(
    typed: &TypedModule,
    names: &Interner,
    ty: TypeId,
    around: &mut Vec<SymId>,
) -> SigSlot {
    let int = |size, signed| SigSlot::Int { size, signed };
    let opaque = || SigSlot::Opaque(plain(&typed.type_name(ty, names)).into_owned());
    match typed.types.get_type(ty) {
        TypeKind::Void | TypeKind::Never => SigSlot::Void,
        TypeKind::Bool => SigSlot::Bool,
        TypeKind::I8 => int(1, true),
        TypeKind::U8 => int(1, false),
        TypeKind::I16 => int(2, true),
        TypeKind::U16 => int(2, false),
        TypeKind::I32 => I32,
        TypeKind::U32 => int(4, false),
        TypeKind::I64 => I64,
        TypeKind::U64 => int(8, false),
        TypeKind::F32 => SigSlot::F32,
        TypeKind::F64 => SigSlot::F64,
        TypeKind::Str => SigSlot::Str,
        TypeKind::Struct {
            name,
            fields,
            size,
            align,
        } => {
            // An anonymous record has no name in C, the one of `Box[i64]` is none there, and a type
            // inside itself has no size.
            let own = names.resolve(*name);
            if own.is_empty() || own.contains('[') || around.contains(name) {
                return opaque();
            }
            around.push(*name);
            let fields: Vec<ShapeField> = fields
                .iter()
                .map(|f| ShapeField {
                    name: names.resolve(f.name).to_owned(),
                    offset: f.offset as usize,
                    slot: slot_within(typed, names, f.ty, around),
                })
                .collect();
            around.pop();
            if !fields.iter().all(|f| has_form(&f.slot)) {
                return opaque();
            }
            SigSlot::Struct(Arc::new(Shape {
                name: plain(names.resolve(*name)).into_owned(),
                label: names.resolve(*name).into(),
                size: *size as usize,
                align: *align as usize,
                fields,
            }))
        }
        TypeKind::Sum {
            name,
            variants,
            size,
        } => {
            if names.resolve(*name).contains('[') || around.contains(name) {
                return opaque();
            }
            around.push(*name);
            let mut cases = Vec::with_capacity(variants.len());
            let mut align = 4;
            for v in variants {
                let slots = v.fields.iter().map(|(name, ty)| {
                    let slot = slot_within(typed, names, *ty, around);
                    (names.resolve(*name).to_owned(), slot)
                });
                let slots: Vec<_> = slots.collect();
                align = slots.iter().map(|(_, s)| s.align()).fold(align, usize::max);
                cases.push((names.resolve(v.name).to_owned(), slots));
            }
            around.pop();
            let formed = |(_, slots): &(String, Vec<(String, SigSlot)>)| {
                slots.iter().all(|(_, slot)| has_form(slot))
            };
            if !cases.iter().all(formed) {
                return opaque();
            }
            let cases = cases.into_iter().map(|(variant, slots)| {
                // The number of the case takes 4 bytes; the union after it is aligned.
                let mut end = 4_usize.next_multiple_of(align);
                let fields = slots.into_iter().map(|(name, slot)| {
                    let offset = end.next_multiple_of(slot.align());
                    end = offset + slot.size();
                    ShapeField { name, offset, slot }
                });
                (Case::new(names.resolve(*name), variant), fields.collect())
            });
            SigSlot::Sum(Arc::new(Cases {
                name: plain(names.resolve(*name)).into_owned(),
                size: *size as usize,
                align,
                cases: cases.collect(),
            }))
        }
        _ => opaque(),
    }
}

fn has_form(slot: &SigSlot) -> bool {
    !matches!(slot, SigSlot::Void | SigSlot::Opaque(_))
}

/// The result of a function: C learns of an error, or that there is nothing, from the status.
pub fn result_slot(typed: &TypedModule, names: &Interner, ty: TypeId) -> SigSlot {
    match typed.types.get_type(ty) {
        TypeKind::Optional(inner) | TypeKind::Error(inner) => result_slot(typed, names, *inner),
        _ => slot_of(typed, names, ty),
    }
}

/// Every struct and sum of a program that has a C form. Where files have types of one name, that
/// of the entry file counts.
pub fn shapes_of(typed: &TypedModule, names: &Interner) -> Shapes {
    let mut shapes = Shapes::new();
    let types = || typed.structs.iter().chain(&typed.sums);
    let mut namesakes: HashMap<_, usize> = HashMap::new();
    for (sym, _) in types() {
        *namesakes.entry(plain(names.resolve(*sym))).or_default() += 1;
    }
    for (sym, ty) in types() {
        let own = names.resolve(*sym);
        let name = plain(own).into_owned();
        let of_entry = own == entry_name(&name);
        if own != name && !of_entry && namesakes[&*name] > 1 {
            continue;
        }
        let slot = slot_of(typed, names, *ty);
        if has_form(&slot) && (of_entry || !shapes.contains_key(&name)) {
            shapes.insert(name, slot);
        }
    }
    shapes
}

fn text_at(ptr: *const c_char) -> Result<Value, String> {
    if ptr.is_null() {
        return Err("a text is the null pointer".into());
    }
    // SAFETY: the C side passes a text that ends with a zero byte and lives during the call.
    let text = unsafe { CStr::from_ptr(ptr) };
    match text.to_str() {
        Ok(text) => Ok(Value::Str(text.into())),
        Err(e) => Err(format!("a text is not UTF-8: {e}")),
    }
}

/// The value that lies at `p`.
///
/// # Safety
/// `p` must be valid for reading `slot.size()` bytes that hold what `slot` says.
unsafe fn read(slot: &SigSlot, p: *const u8) -> Result<Value, String> {
    // SAFETY: the caller vouches for the memory; no alignment is assumed.
    unsafe {
        Ok(match slot {
            SigSlot::Void => Value::Null,
            SigSlot::Opaque(name) => return Err(format!("`{name}` has no C form")),
            SigSlot::Bool => Value::Bool(p.read() != 0),
            SigSlot::Int { size, signed } => {
                let mut bytes = [0u8; 8];
                std::ptr::copy_nonoverlapping(p, bytes.as_mut_ptr(), *size);
                let unused = 64 - 8 * *size as u32;
                // Every target that Super supports has the low byte first.
                let raw = u64::from_le_bytes(bytes) << unused;
                Value::Int(if *signed {
                    raw as i64 >> unused
                } else {
                    (raw >> unused) as i64
                })
            }
            SigSlot::F32 => Value::Float(f64::from(p.cast::<f32>().read_unaligned())),
            SigSlot::F64 => Value::Float(p.cast::<f64>().read_unaligned()),
            SigSlot::Str => text_at(p.cast::<*const c_char>().read_unaligned())?,
            SigSlot::Ptr => Value::ExtRef {
                ptr: p.cast::<usize>().read_unaligned(),
                view: Arc::new(ExtView {
                    size: 0,
                    fields: Vec::new(),
                    own: None,
                }),
            },
            // The memory at `p` is the caller's and gone after the call.
            SigSlot::Blob { size } => {
                let mut copy = vec![0u64; size.div_ceil(8)];
                std::ptr::copy_nonoverlapping(p, copy.as_mut_ptr().cast::<u8>(), *size);
                Value::ExtRef {
                    ptr: copy.as_ptr() as usize,
                    view: Arc::new(ExtView {
                        size: *size,
                        fields: Vec::new(),
                        own: Some(Arc::new(copy)),
                    }),
                }
            }
            SigSlot::Struct(shape) => Value::Struct {
                label: Some(shape.label.clone()),
                fields: read_fields(&shape.name, &shape.fields, p)?,
            },
            SigSlot::Sum(cases) => {
                let tag = p.cast::<u32>().read_unaligned();
                let Some((variant, fields)) = cases.cases.get(tag as usize) else {
                    return Err(format!("`{}` has no case {tag}", cases.name));
                };
                Value::Sum {
                    tag,
                    case: variant.clone(),
                    fields: read_fields(&cases.name, fields, p)?,
                }
            }
        })
    }
}

/// # Safety
/// As for [`read`], for each of `fields` counted from `p`.
unsafe fn read_fields<T: FromIterator<(String, Value)>>(
    of: &str,
    fields: &[ShapeField],
    p: *const u8,
) -> Result<T, String> {
    let values = fields.iter().map(|f| {
        // SAFETY: the offsets lie within the struct that the caller vouches for.
        let value = unsafe { read(&f.slot, p.add(f.offset)) };
        let value = value.map_err(|e| format!("`{of}.{}`: {e}", f.name))?;
        Ok((f.name.clone(), value))
    });
    values.collect()
}

/// `value`, shortened for a message.
fn shown(value: &Value) -> String {
    let text = value.to_string();
    match text.char_indices().nth(40) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text,
    }
}

/// Store `value` at `p`. A text goes to `texts`, which has to live as long as `p` is used.
///
/// # Safety
/// `p` must be valid for writing `slot.size()` bytes.
unsafe fn write(
    slot: &SigSlot,
    p: *mut u8,
    value: &Value,
    texts: &mut Vec<CString>,
) -> Result<(), String> {
    let wrong = || {
        Err(format!(
            "expected `{}`, got {}",
            slot.describe(),
            shown(value)
        ))
    };
    // SAFETY: the caller vouches for the memory; no alignment is assumed.
    unsafe {
        match (slot, value) {
            (SigSlot::Void, _) => {}
            (SigSlot::Opaque(name), _) => return Err(format!("`{name}` has no C form")),
            (_, Value::Optional(Some(inner))) => return write(slot, p, inner, texts),
            (_, Value::Error(message)) => return Err(message.to_string()),
            (SigSlot::Bool, Value::Bool(b)) => p.write(u8::from(*b)),
            (SigSlot::Int { size, signed }, Value::Int(_) | Value::Bool(_)) => {
                let n = value.as_int();
                let unused = 64 - 8 * *size as u32;
                // A `u64` above the largest `i64` is a negative number to the program.
                let fits = unused == 0
                    || if *signed {
                        n << unused >> unused == n
                    } else {
                        n >> (64 - unused) == 0
                    };
                if !fits {
                    return Err(format!("{n} does not fit in `{}`", slot.describe()));
                }
                let bytes = n.to_le_bytes();
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, *size);
            }
            (SigSlot::F32, Value::Float(_) | Value::Int(_)) => {
                p.cast::<f32>().write_unaligned(value.as_float() as f32);
            }
            (SigSlot::F64, Value::Float(_) | Value::Int(_)) => {
                p.cast::<f64>().write_unaligned(value.as_float());
            }
            (SigSlot::Str, Value::Str(text)) => {
                let Ok(text) = CString::new(text.as_str()) else {
                    return Err("a text with a zero byte has no C form".into());
                };
                p.cast::<*const c_char>().write_unaligned(text.as_ptr());
                texts.push(text);
            }
            (SigSlot::Str, Value::Null | Value::Optional(None)) => {
                p.cast::<*const c_char>().write_unaligned(std::ptr::null());
            }
            (SigSlot::Ptr, Value::ExtRef { ptr, .. }) => p.cast::<usize>().write_unaligned(*ptr),
            (SigSlot::Ptr, Value::Int(address)) => {
                p.cast::<usize>().write_unaligned(*address as usize);
            }
            (SigSlot::Ptr, Value::Null | Value::Optional(None)) => {
                p.cast::<usize>().write_unaligned(0);
            }
            (_, Value::ExtRef { ptr, view }) if *ptr != 0 && view.size == slot.size() => {
                std::ptr::copy_nonoverlapping(*ptr as *const u8, p, view.size);
            }
            (SigSlot::Struct(shape), Value::Struct { fields, .. }) => {
                for f in &shape.fields {
                    let Some(value) = fields.get(&f.name) else {
                        return Err(format!("`{}` needs a field `{}`", shape.name, f.name));
                    };
                    write(&f.slot, p.add(f.offset), value, texts)
                        .map_err(|e| format!("`{}.{}`: {e}", shape.name, f.name))?;
                }
            }
            (SigSlot::Sum(cases), Value::Sum { tag, fields, .. }) => {
                let Some((variant, slots)) = cases.cases.get(*tag as usize) else {
                    return wrong();
                };
                p.cast::<u32>().write_unaligned(*tag);
                for f in slots {
                    let Some(value) = fields.get(&f.name) else {
                        return wrong();
                    };
                    write(&f.slot, p.add(f.offset), value, texts)
                        .map_err(|e| format!("`{}.{}`: {e}", variant.variant(), f.name))?;
                }
            }
            _ => return wrong(),
        }
    }
    Ok(())
}

/// Read the arguments of a call from `args_buf`.
///
/// # Safety
/// `args_buf` must point at a C struct with the arguments of `sig` as its fields (or be null
/// when there are none).
pub unsafe fn read_args(sig: &SigDesc, args_buf: *const u8) -> Result<Vec<Value>, String> {
    if args_buf.is_null() && !sig.args.is_empty() {
        return Err("the arguments are the null pointer".into());
    }
    let (places, _) = sig.places();
    let args = sig.args.iter().zip(places).enumerate();
    args.map(|(i, (slot, at))| {
        // SAFETY: the caller vouches for the struct; `at` is the offset C gives the field.
        unsafe { read(slot, args_buf.add(at)) }.map_err(|e| format!("argument {}: {e}", i + 1))
    })
    .collect()
}

/// Store the result of a Super function in `ret_buf`; nothing happens when that is null. `texts`
/// gets the texts that the result points to.
///
/// # Safety
/// `ret_buf` must be valid for writing `sig.ret.size()` bytes.
pub unsafe fn write_ret(
    sig: &SigDesc,
    ret_buf: *mut u8,
    value: &Value,
    texts: &mut Vec<CString>,
) -> Result<(), String> {
    if ret_buf.is_null() {
        return Ok(());
    }
    // SAFETY: as promised by the caller.
    unsafe { write(&sig.ret, ret_buf, value, texts) }
}

/// Arguments for a C function, in memory that is aligned for every type.
#[derive(Debug, Default)]
pub struct Packed {
    words: Vec<u64>,
    /// The arguments point to these.
    texts: Vec<CString>,
}

impl Packed {
    pub fn as_mut_ptr(&mut self) -> *mut core::ffi::c_void {
        self.words.as_mut_ptr().cast()
    }

    /// Zeroed memory for `size` bytes.
    pub fn zeroed(size: usize) -> Self {
        Self {
            words: vec![0; size.div_ceil(8).max(1)],
            texts: Vec::new(),
        }
    }
}

/// Lay out `args` for a call of a C function.
pub fn pack_args(sig: &SigDesc, args: &[Value]) -> Result<Packed, String> {
    if args.len() != sig.args.len() {
        let (want, got) = (sig.args.len(), args.len());
        return Err(format!("it takes {want} arguments, not {got}"));
    }
    let (places, size) = sig.places();
    let mut packed = Packed::zeroed(size);
    let start = packed.words.as_mut_ptr().cast::<u8>();
    for (i, ((slot, at), value)) in sig.args.iter().zip(places).zip(args).enumerate() {
        // SAFETY: `at + slot.size()` lies within the `size` bytes that `packed` owns.
        unsafe { write(slot, start.add(at), value, &mut packed.texts) }
            .map_err(|e| format!("argument {}: {e}", i + 1))?;
    }
    Ok(packed)
}

/// The value that a C function left in `ret_buf`. A null text is `none`.
///
/// # Safety
/// `ret_buf` must be valid for reading `sig.ret.size()` bytes that hold a result of `sig`.
pub unsafe fn unpack_ret(sig: &SigDesc, ret_buf: *const u8) -> Result<Value, String> {
    // SAFETY: as promised by the caller.
    unsafe {
        if sig.ret == SigSlot::Str && ret_buf.cast::<usize>().read_unaligned() == 0 {
            return Ok(Value::Null);
        }
        read(&sig.ret, ret_buf)
    }
}

/// `sig` as the text that [`SigDesc::parse`] reads.
pub fn descriptor(sig: &SigDesc) -> String {
    let one = |slot: &SigSlot| match slot {
        SigSlot::Struct(_) | SigSlot::Sum(_) => format!("{}:{}", slot.describe(), slot.size()),
        _ => slot.describe(),
    };
    let args: Vec<String> = sig.args.iter().map(one).collect();
    let mut text = args.join(",");
    let _ = write!(text, "->{}", one(&sig.ret));
    text
}

/// Infer ExtField layout from a Super type name using a precomputed field list.
pub fn fields_from_pairs(pairs: &[(&str, ExtKind, u32, u32)]) -> Vec<ExtField> {
    pairs
        .iter()
        .map(|(name, kind, offset, size)| ExtField {
            name: (*name).to_string(),
            offset: *offset,
            size: *size,
            kind: *kind,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> SigDesc {
        SigDesc::parse(text, &Shapes::new())
    }

    #[test]
    fn parses_signatures() {
        let sig = parse("i64,f32->f64");
        assert_eq!(sig.args, [I64, SigSlot::F32]);
        assert_eq!(sig.ret, SigSlot::F64);
        assert_eq!(descriptor(&sig), "i64,f32->f64");
        assert_eq!(parse("->void"), parse(""));
        assert_eq!(parse("Entity:16->str").args, [SigSlot::Blob { size: 16 }]);
        assert_eq!(parse("Entity").args[0].opaque(), Some("Entity"));
    }

    #[test]
    fn arguments_lie_as_in_a_c_struct() {
        #[repr(C)]
        struct Args {
            a: u8,
            b: i16,
            c: f32,
            d: bool,
            e: i64,
            f: i8,
            g: u32,
        }
        let sig = parse("u8,i16,f32,bool,i64,i8,u32->void");
        assert_eq!(sig.places().1, size_of::<Args>());
        let args = [
            Value::Int(200),
            Value::Int(-3),
            Value::Float(1.5),
            Value::Bool(true),
            Value::Int(i64::MIN),
            Value::Int(-1),
            Value::Int(4_000_000_000),
        ];
        let mut packed = pack_args(&sig, &args).unwrap();
        // SAFETY: the memory is aligned, large enough and holds plain numbers.
        let c = unsafe { &*packed.as_mut_ptr().cast::<Args>() };
        assert_eq!((c.a, c.b, c.c, c.d), (200, -3, 1.5, true));
        assert_eq!((c.e, c.f, c.g), (i64::MIN, -1, 4_000_000_000));
        // SAFETY: the same memory.
        let back = unsafe { read_args(&sig, (&raw const *c).cast()) }.unwrap();
        assert_eq!(back, args);
    }

    #[test]
    fn what_does_not_fit_is_an_error() {
        let why = |sig: &str, args: &[Value]| pack_args(&parse(sig), args).unwrap_err();
        let text = |s: &str| Value::Str(s.into());
        assert_eq!(why("i64", &[]), "it takes 1 arguments, not 0");
        assert_eq!(
            why("i64", &[text("x")]),
            "argument 1: expected `i64`, got x"
        );
        assert!(why("str", &[text("a\0b")]).contains("zero byte"));
        assert!(why("Entity", &[Value::Int(1)]).contains("`Entity` has no C form"));
        // SAFETY: nothing is read through the null pointers.
        unsafe {
            assert!(read_args(&parse("i64"), std::ptr::null()).is_err());
            let no_text = std::ptr::null::<c_char>();
            assert!(read_args(&parse("str"), (&raw const no_text).cast()).is_err());
        }
    }
}
