//! Program images: a compiled chunk with everything needed to run it elsewhere.
//!
//! `super build --mode bytecode` writes one to a `.superb` file, and native binaries that run
//! on the embedded VM carry one in their data section.

use crate::bytecode::{CTag, Chunk, Op};
use crate::host::HostEnv;
use crate::value::Value;
use crate::vm::{RunError, Vm};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fmt::Write;
use std::sync::Arc;
use super_core::{Interner, SourceFile, Span};

const MAGIC: &[u8] = b"SUPERB3\n";

/// Path and line starts of one source file, enough to print positions.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SourceMap {
    pub path: String,
    line_starts: Vec<u32>,
}

impl SourceMap {
    pub fn new(file: &SourceFile) -> Self {
        Self {
            path: file.path.clone(),
            line_starts: file.line_starts().to_vec(),
        }
    }

    fn position(&self, span: Span) -> (u32, u32) {
        let line = self.line_starts.partition_point(|at| *at <= span.lo.0);
        let start = self.line_starts.get(line.saturating_sub(1)).copied();
        (line as u32, span.lo.0 - start.unwrap_or(0) + 1)
    }
}

/// A compiled program that no longer needs its sources.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Program {
    pub chunk: Chunk,
    strings: Vec<String>,
    files: Vec<SourceMap>,
}

impl Program {
    /// `files` is indexed by [`Span::file_index`].
    pub fn new(chunk: Chunk, interner: &Interner, files: Vec<SourceMap>) -> Self {
        // Doc comments are interned too; drop their text, keep the ids stable.
        let used = named_symbols(&chunk);
        let chunk = Chunk {
            opt_notes: Vec::new(),
            unresolved: Vec::new(),
            host_calls: Vec::new(),
            ..chunk
        };
        let strings = interner
            .strings()
            .iter()
            .enumerate()
            .map(|(i, s)| match used.contains(&(i as u32)) {
                true => s.clone(),
                false => String::new(),
            })
            .collect();
        Self {
            chunk,
            strings,
            files,
        }
    }

    pub fn is_image(bytes: &[u8]) -> bool {
        bytes.starts_with(MAGIC)
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>, String> {
        let mut out = MAGIC.to_vec();
        out.extend(version().as_bytes());
        out.push(0);
        postcard::to_extend(self, out).map_err(|e| format!("cannot encode the program: {e}"))
    }

    /// Images only run on the release that wrote them: the bytecode is not a stable format.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        let body = bytes
            .strip_prefix(MAGIC)
            .ok_or("not a Super program image")?;
        let end = body.iter().position(|b| *b == 0).unwrap_or(body.len());
        let written_by = String::from_utf8_lossy(&body[..end]);
        if written_by != version() {
            return Err(format!(
                "this program image was built by Super {written_by}, not {}; build it again",
                version()
            ));
        }
        postcard::from_bytes(body.get(end + 1..).unwrap_or_default())
            .map_err(|e| format!("damaged program image: {e}"))
    }

    /// Run the program; the result is its exit status.
    pub fn run(&self, host: Arc<HostEnv>) -> Result<u8, RunError> {
        let interner = Interner::from_strings(self.strings.clone());
        let mut vm = Vm::new(self.chunk.clone(), &interner);
        vm.set_host(host);
        let outcome = vm.run();
        let value = outcome.map_err(|e| vm.failure(e))?;
        Ok(exit_status(&self.chunk, &interner, &value))
    }

    /// `error` with the source positions that led to it.
    pub fn describe(&self, error: &RunError) -> String {
        let mut out = format!("error: {}", error.error);
        for frame in error.trace.iter().take(16) {
            let Some(file) = self.files.get(frame.span.file_index() as usize) else {
                continue;
            };
            let (line, col) = file.position(frame.span);
            let _ = write!(out, "\n  --> {}:{line}:{col}", file.path);
            if let Some(name) = &frame.function {
                let _ = write!(out, " in {name}");
            }
        }
        out
    }
}

/// Exit status for a program that ended with `value`: only a `main` declared to return an
/// integer chooses it.
pub fn exit_status(chunk: &Chunk, interner: &Interner, value: &Value) -> u8 {
    let declared = chunk
        .functions
        .iter()
        .any(|f| f.owner.is_none() && f.ret_tag == CTag::I64 && interner.resolve(f.name) == "main");
    match value {
        Value::Int(code) if declared => *code as u8,
        _ => 0,
    }
}

fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Ids of every symbol the chunk can name at run time.
fn named_symbols(chunk: &Chunk) -> HashSet<u32> {
    let mut used = HashSet::new();
    let mut add = |s: super_core::SymId| {
        used.insert(s.index());
    };
    for op in &chunk.ops {
        match op {
            Op::LoadGlobal(s)
            | Op::StoreGlobal(s)
            | Op::CallHost(s, _)
            | Op::GetField(s)
            | Op::SetField(s)
            | Op::MakeStruct(Some(s), _) => add(*s),
            Op::MakeSum { name, variant, .. } => {
                add(*name);
                add(*variant);
            }
            _ => {}
        }
    }
    for f in &chunk.functions {
        add(f.name);
        f.owner.into_iter().for_each(&mut add);
        f.param_names.iter().copied().for_each(&mut add);
    }
    for t in &chunk.tests {
        add(t.name);
    }
    for kind in &chunk.drops.kinds {
        add(kind.name);
    }
    used
}
