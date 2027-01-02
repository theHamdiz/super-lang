//! Embeddable Super engine with load/reload, host binds, and typed calls.

use crate::abi::{self, SigDesc};
use std::collections::{BTreeSet, HashMap};
use std::ffi::CString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use super_core::Interner;
use super_frontend::ast::Module;
use super_frontend::sema::{TypeKind, TypedModule};
use super_frontend::{CfgContext, ProjectAnalyze, analyze_next_version, analyze_project};
use super_runtime::value::ExtView;
use super_runtime::{
    Change, Compiler, ExtField, ExtKind, ExtSliceBinding, HostCallback, HostEnv, Report, Session,
    Value, Version, Vm, VmError, VmResult, optimize_module, parse_layout_descriptor,
};

/// Host-callable Super function registered from systems peer.
pub type HostFn = HostCallback;

/// Trait for 1-line registration of systems peer closures/functions into Super.
pub trait IntoSuperFn<Args, Ret> {
    fn into_super_fn(self) -> HostFn;
}

impl<F> IntoSuperFn<(), Value> for F
where
    F: Fn() -> Value + Send + Sync + 'static,
{
    fn into_super_fn(self) -> HostFn {
        Arc::new(move |_args: &[Value]| self())
    }
}

impl<F> IntoSuperFn<(Value,), Value> for F
where
    F: Fn(Value) -> Value + Send + Sync + 'static,
{
    fn into_super_fn(self) -> HostFn {
        Arc::new(move |args: &[Value]| {
            let a0 = args.first().cloned().unwrap_or(Value::Null);
            self(a0)
        })
    }
}

impl<F> IntoSuperFn<(Value, Value), Value> for F
where
    F: Fn(Value, Value) -> Value + Send + Sync + 'static,
{
    fn into_super_fn(self) -> HostFn {
        Arc::new(move |args: &[Value]| {
            let a0 = args.first().cloned().unwrap_or(Value::Null);
            let a1 = args.get(1).cloned().unwrap_or(Value::Null);
            self(a0, a1)
        })
    }
}

impl<F> IntoSuperFn<(Value, Value, Value), Value> for F
where
    F: Fn(Value, Value, Value) -> Value + Send + Sync + 'static,
{
    fn into_super_fn(self) -> HostFn {
        Arc::new(move |args: &[Value]| {
            let a0 = args.first().cloned().unwrap_or(Value::Null);
            let a1 = args.get(1).cloned().unwrap_or(Value::Null);
            let a2 = args.get(2).cloned().unwrap_or(Value::Null);
            self(a0, a1, a2)
        })
    }
}

impl<F> IntoSuperFn<(Value, Value, Value, Value), Value> for F
where
    F: Fn(Value, Value, Value, Value) -> Value + Send + Sync + 'static,
{
    fn into_super_fn(self) -> HostFn {
        Arc::new(move |args: &[Value]| {
            let a0 = args.first().cloned().unwrap_or(Value::Null);
            let a1 = args.get(1).cloned().unwrap_or(Value::Null);
            let a2 = args.get(2).cloned().unwrap_or(Value::Null);
            let a3 = args.get(3).cloned().unwrap_or(Value::Null);
            self(a0, a1, a2, a3)
        })
    }
}

/// Zero-copy mutable slice sharing between host and Super.
pub struct BoundSliceMut<'a, T> {
    data: &'a mut [T],
}

impl<'a, T> BoundSliceMut<'a, T> {
    pub fn bind_slice_mut(data: &'a mut [T]) -> Self {
        Self { data }
    }

    pub fn len(&self) -> usize {
        self.data.len()
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }
}

impl<T> AsMut<[T]> for BoundSliceMut<'_, T> {
    fn as_mut(&mut self) -> &mut [T] {
        self.data
    }
}

/// Native C trampoline: `(user_data, args_buf, ret_buf)`.
pub type NativeFn =
    unsafe extern "C" fn(*mut core::ffi::c_void, *mut core::ffi::c_void, *mut core::ffi::c_void);

#[derive(Clone)]
struct NativeBinding {
    fn_ptr: NativeFn,
    user_data: *mut core::ffi::c_void,
    /// As the host wrote it: a program that is loaded later may declare the types it names.
    descriptor: String,
    sig: Arc<SigDesc>,
}

// SAFETY: host guarantees trampoline + user_data are usable from the embedder thread.
unsafe impl Send for NativeBinding {}
unsafe impl Sync for NativeBinding {}

/// A loaded program. Its VM lives as long as it does, and keeps its globals from call to call.
struct Loaded {
    path: PathBuf,
    session: Arc<Session>,
    vm: Vm,
    /// What became of a version that a task of the program took in before the host did.
    outcome: Arc<Mutex<Option<Result<Report, String>>>>,
}

impl Loaded {
    fn version(&self) -> Option<&Version> {
        self.vm.version().map(|v| &**v)
    }

    /// Move on to the version that was just offered.
    fn catch_up(&mut self) -> Result<Report, String> {
        loop {
            if let Some(result) = self.vm.catch_up() {
                return result.map_err(|e| e.error.to_string());
            }
            // A task of the program was faster, or is still at it.
            if let Some(outcome) = lock(&self.outcome).take() {
                return outcome;
            }
            std::thread::sleep(std::time::Duration::from_micros(200));
        }
    }
}

/// Embeddable Super engine.
pub struct Engine {
    /// Shared with the running program; a new binding makes a copy.
    host: Mutex<Arc<HostEnv>>,
    natives: Arc<Mutex<HashMap<String, NativeBinding>>>,
    loaded: Option<Loaded>,
    last_error: String,
    /// Optional layout overrides: slice name → fields.
    slice_layouts: HashMap<String, (Arc<Vec<ExtField>>, usize)>,
    /// The texts that the result of the last raw call points to.
    texts: Vec<CString>,
    /// The types of the loaded program that C can hold.
    shapes: abi::Shapes,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine {
    pub fn new() -> Self {
        Self {
            host: Mutex::default(),
            natives: Arc::new(Mutex::new(HashMap::new())),
            loaded: None,
            last_error: String::new(),
            slice_layouts: HashMap::new(),
            texts: Vec::new(),
            shapes: abi::Shapes::new(),
        }
    }

    pub fn last_error(&self) -> &str {
        &self.last_error
    }

    pub fn set_error(&mut self, msg: impl Into<String>) {
        self.last_error = msg.into();
    }

    pub fn register<A, R, F>(&self, name: impl Into<String>, f: F)
    where
        F: IntoSuperFn<A, R>,
    {
        let key = name.into();
        let cb = f.into_super_fn();
        let mut host = lock(&self.host);
        let host = Arc::make_mut(&mut host);
        host.register_fn(key.clone(), Arc::clone(&cb));
        if let Some((_, bare)) = key.split_once('.') {
            host.register_fn(bare.to_string(), cb);
        }
    }

    /// Register under `module.name` (and bare `name`).
    pub fn bind_fn_rust<A, R, F>(&self, module: &str, name: &str, f: F)
    where
        F: IntoSuperFn<A, R>,
    {
        if module.is_empty() {
            self.register(name, f);
        } else {
            self.register(format!("{module}.{name}"), f);
        }
    }

    /// Bind a C trampoline with a signature descriptor (`"f32,f32->void"`).
    pub fn bind_native(
        &mut self,
        module: &str,
        name: &str,
        fn_ptr: NativeFn,
        user_data: *mut core::ffi::c_void,
        sig_descriptor: &str,
    ) {
        let key = if module.is_empty() {
            name.to_string()
        } else {
            format!("{module}.{name}")
        };
        let sig = Arc::new(SigDesc::parse(sig_descriptor, &self.shapes));
        let natives = Arc::clone(&self.natives);
        let key_for_closure = key.clone();
        let callback: HostCallback = Arc::new(move |args: &[Value]| {
            // The lock is free again before the call: the function may use the engine.
            let Some(binding) = lock(&natives).get(&key_for_closure).cloned() else {
                return Value::Null;
            };
            let called = abi::pack_args(&binding.sig, args).and_then(|mut packed| {
                let mut ret = abi::Packed::zeroed(binding.sig.ret.size());
                // SAFETY: the host vouches for the function and its signature; both buffers are
                // laid out by that signature.
                unsafe {
                    (binding.fn_ptr)(binding.user_data, packed.as_mut_ptr(), ret.as_mut_ptr());
                    abi::unpack_ret(&binding.sig, ret.as_mut_ptr().cast())
                }
            });
            called.unwrap_or_else(|e| Value::Error(format!("`{key_for_closure}`: {e}").into()))
        });
        {
            let mut host = lock(&self.host);
            let host = Arc::make_mut(&mut host);
            host.register_fn(key.clone(), Arc::clone(&callback));
            host.register_fn(name.to_string(), callback);
        }
        lock(&self.natives).insert(
            key,
            NativeBinding {
                fn_ptr,
                user_data,
                descriptor: sig_descriptor.to_owned(),
                sig,
            },
        );
    }

    /// A program with other types is loaded: signatures that name them have to be read again.
    fn settle_signatures(&mut self) {
        self.shapes = match (self.typed(), self.interner()) {
            (Some(typed), Some(names)) => abi::shapes_of(typed, names),
            _ => abi::Shapes::new(),
        };
        for binding in lock(&self.natives).values_mut() {
            binding.sig = Arc::new(SigDesc::parse(&binding.descriptor, &self.shapes));
        }
    }

    /// Zero-copy share of a host array. `layout` is `"x:f32,y:f32,..."`; without one, the loaded
    /// program must have one struct of numbers of that size.
    pub fn bind_slice(
        &mut self,
        name: &str,
        ptr: *mut core::ffi::c_void,
        len: usize,
        elem_size: usize,
        layout: Option<&str>,
    ) -> Result<(), String> {
        let fields = if let Some(desc) = layout.filter(|s| !s.is_empty()) {
            let (fields, size) = parse_layout_descriptor(desc);
            if size > elem_size {
                return Err(format!(
                    "the layout `{desc}` takes {size} bytes, but an element of `{name}` has {elem_size}"
                ));
            }
            Arc::new(fields)
        } else if let Some((f, _)) = self.slice_layouts.get(name) {
            Arc::clone(f)
        } else {
            Arc::new(self.infer_layout(elem_size)?)
        };
        self.share(name, ptr, len, elem_size, fields);
        Ok(())
    }

    fn share(
        &mut self,
        name: &str,
        ptr: *mut core::ffi::c_void,
        len: usize,
        elem_size: usize,
        fields: Arc<Vec<ExtField>>,
    ) {
        self.slice_layouts
            .insert(name.to_string(), (Arc::clone(&fields), elem_size));
        let binding = ExtSliceBinding {
            ptr: ptr as usize,
            len,
            view: Arc::new(ExtView {
                size: elem_size,
                fields: fields.to_vec(),
                own: None,
            }),
        };
        Arc::make_mut(&mut lock(&self.host)).bind_slice(name, binding);
    }

    /// Typed systems peer helper: share a mutable slice of `repr(C)` elements.
    pub fn bind_slice_mut<T>(&mut self, name: &str, data: &mut [T], layout: &str) {
        self.share(
            name,
            data.as_mut_ptr() as *mut core::ffi::c_void,
            data.len(),
            std::mem::size_of::<T>(),
            Arc::new(parse_layout_descriptor(layout).0),
        );
    }

    /// The fields of the program's structs of numbers that take `elem_size` bytes, if they all
    /// have the same.
    fn infer_layout(&self, elem_size: usize) -> Result<Vec<ExtField>, String> {
        let advice = "name its fields, as in \"x:f32,y:f32\"";
        let (Some(typed), Some(names)) = (self.typed(), self.interner()) else {
            return Err(format!(
                "no program is loaded that tells the layout: {advice}"
            ));
        };
        let layouts: BTreeSet<Vec<(u32, String, u32, ExtKind)>> = typed
            .structs
            .values()
            .filter_map(|tid| match typed.types.get_type(*tid) {
                TypeKind::Struct { fields, size, .. } if *size as usize == elem_size => fields
                    .iter()
                    .map(|f| {
                        let (kind, size) = number_kind(typed.types.get_type(f.ty))?;
                        Some((f.offset, names.resolve(f.name).to_owned(), size, kind))
                    })
                    .collect(),
                _ => None,
            })
            .collect();
        let mut layouts = layouts.into_iter();
        match (layouts.next(), layouts.next()) {
            (Some(fields), None) => Ok(fields
                .into_iter()
                .map(|(offset, name, size, kind)| ExtField {
                    name,
                    offset,
                    size,
                    kind,
                })
                .collect()),
            (None, _) => Err(format!(
                "the program has no struct of numbers of {elem_size} bytes: {advice}"
            )),
            _ => Err(format!(
                "the program has several structs of {elem_size} bytes: {advice}"
            )),
        }
    }

    /// Compile and start a program, in place of the one that was loaded before. Its bindings are
    /// computed now, and keep their values from call to call.
    pub fn load_file(&mut self, path: impl AsRef<Path>) -> Result<(), String> {
        let path = path.as_ref();
        let started = checked(analyze_project(path))
            .and_then(|program| Version::build(program, None))
            .and_then(|version| {
                let outcome = Arc::<Mutex<_>>::default();
                let note = Arc::clone(&outcome);
                let session = Session::new(version, move |change| {
                    *lock(&note) = Some(match change {
                        Change::Active(report) => Ok(report.clone()),
                        Change::Failed(e) => Err(e.error.to_string()),
                    });
                });
                let host = Arc::clone(&lock(&self.host));
                let vm = Vm::following(&session, host).map_err(|e| e.error.to_string())?;
                Ok(Loaded {
                    path: path.to_path_buf(),
                    session,
                    vm,
                    outcome,
                })
            });
        self.loaded = Some(started.inspect_err(|e| self.last_error.clone_from(e))?);
        self.settle_signatures();
        self.last_error.clear();
        Ok(())
    }

    /// Replace the code of the loaded program by what its source says now, and keep the values
    /// of its `state`s. The report says which of them had to start again. After an error the
    /// program goes on as it was.
    ///
    /// `path` is the entry file, which may have moved. Without a loaded program this is
    /// [`Self::load_file`].
    pub fn reload_module(&mut self, path: impl AsRef<Path>) -> Result<Report, String> {
        let path = path.as_ref();
        let Some(loaded) = &mut self.loaded else {
            return self.load_file(path).map(|()| Report::default());
        };
        let before = loaded.session.newest();
        let program = analyze_next_version(path, &[], &CfgContext::host(), before.seed());
        let result = checked(program)
            .and_then(|program| Version::build(program, Some(&before)))
            .and_then(|version| {
                loaded.vm.set_host(Arc::clone(&lock(&self.host)));
                lock(&loaded.outcome).take();
                loaded.session.offer(version);
                loaded.catch_up()
            });
        match &result {
            Ok(_) => {
                loaded.path = path.to_path_buf();
                self.settle_signatures();
                self.last_error.clear();
            }
            Err(e) => self.last_error.clone_from(e),
        }
        result
    }

    pub fn eval(&mut self, path: &str, source: &str) -> VmResult<Value> {
        use super_core::SourceFile;
        use super_frontend::analyze;
        let file = SourceFile::new(path, source);
        let mut result = analyze(&file);
        if result.diagnostics.has_errors() {
            let msg = result
                .diagnostics
                .iter()
                .map(|d| d.to_string())
                .collect::<Vec<_>>()
                .join("; ");
            return Err(VmError::Runtime(msg));
        }
        let mut interner = result.interner;
        let meta = optimize_module(&mut result.module, &result.typed, &mut interner);
        let chunk = Compiler::new(&mut interner, &result.typed, false)
            .with_opt_meta(meta)
            .compile_embed(&result.module);
        let host = Arc::clone(&lock(&self.host));
        let mut vm = Vm::new(chunk, &interner).with_host(host);
        vm.run()
    }

    /// Call a function of the loaded program. `module` is only a label: there is one program.
    ///
    /// The program goes on where the last call left it. When the call fails, `state` keeps what
    /// was stored in it until then.
    pub fn call_values(
        &mut self,
        _module: &str,
        fn_name: &str,
        args: Vec<Value>,
    ) -> VmResult<Value> {
        let loaded = self
            .loaded
            .as_mut()
            .ok_or_else(|| VmError::Runtime("no module loaded".into()))?;
        let host = Arc::clone(&lock(&self.host));
        // The program sees the slices as they were bound last.
        for (name, binding) in &host.slices {
            let version = loaded.vm.version();
            let found = version.map(|version| version.bindings_named(name));
            for sym in found.unwrap_or_default() {
                loaded.vm.globals_mut().insert(sym, binding.as_value());
            }
        }
        loaded.vm.set_host(host);
        // A function of the host may be calling back into the program that called it.
        let within = loaded.vm.is_running();
        let result = loaded.vm.call_named(fn_name, args);
        if result.is_err() && !within {
            loaded.vm.abandon();
        }
        result
    }

    /// Direct typed invocation using C-ABI packed buffers.
    ///
    /// # Safety
    /// `args_buf` / `ret_buf` must match the function's C layout for the duration of the call.
    pub unsafe fn call_raw(
        &mut self,
        module: &str,
        fn_name: &str,
        args_buf: *mut core::ffi::c_void,
        ret_buf: *mut core::ffi::c_void,
        sig: &SigDesc,
    ) -> Result<(), String> {
        let result = (|| {
            // SAFETY: the caller vouches for both buffers.
            let args = unsafe { abi::read_args(sig, args_buf.cast()) }?;
            // Only now: the arguments may be texts of the last result.
            self.texts.clear();
            let value = self.call_values(module, fn_name, args);
            let value = value.map_err(|e| e.to_string())?;
            match value {
                Value::Error(message) => Err(message.into_string()),
                // SAFETY: as above.
                value => unsafe { abi::write_ret(sig, ret_buf.cast(), &value, &mut self.texts) },
            }
        })();
        result.inspect_err(|e| self.set_error(e.clone()))
    }

    /// The signature descriptor for calls that name a type of the loaded program.
    pub fn parse_signature(&self, descriptor: &str) -> SigDesc {
        SigDesc::parse(descriptor, &self.shapes)
    }

    /// Infer a call signature from the loaded typed function when possible.
    pub fn signature_for(&self, fn_name: &str) -> Option<SigDesc> {
        let (typed, names) = (self.typed()?, self.interner()?);
        let own = names.lookup(&super_frontend::scopes::entry_name(fn_name));
        let info = own
            .and_then(|own| typed.functions.get(&own))
            .or_else(|| typed.functions.get(&names.lookup(fn_name)?))
            .or_else(|| {
                let plain = |name| super_core::names::plain(names.resolve(name));
                let mut others = typed
                    .functions
                    .iter()
                    .filter(|(name, _)| plain(**name) == fn_name);
                let (_, only) = others.next()?;
                others.next().is_none().then_some(only)
            })?;
        let TypeKind::Func { params, ret } = typed.types.get_type(info.ty) else {
            return None;
        };
        let args = params.iter().map(|p| abi::slot_of(typed, names, *p));
        Some(SigDesc {
            args: args.collect(),
            ret: abi::result_slot(typed, names, *ret),
        })
    }

    pub fn loaded_path(&self) -> Option<&Path> {
        self.loaded.as_ref().map(|l| l.path.as_path())
    }

    pub fn typed(&self) -> Option<&TypedModule> {
        self.loaded.as_ref()?.version().map(Version::typed)
    }

    pub fn interner(&self) -> Option<&Interner> {
        let version = self.loaded.as_ref()?.version()?;
        Some(version.names())
    }

    pub fn module_ast(&self) -> Option<&Module> {
        self.loaded.as_ref()?.version().map(Version::module)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The program, or its errors in one line.
fn checked(program: ProjectAnalyze) -> Result<ProjectAnalyze, String> {
    if !program.diagnostics.has_errors() {
        return Ok(program);
    }
    let errors: Vec<String> = program.diagnostics.iter().map(|d| d.to_string()).collect();
    Err(errors.join("; "))
}

/// How a number type lies in memory, and its size.
fn number_kind(ty: &TypeKind) -> Option<(ExtKind, u32)> {
    Some(match ty {
        TypeKind::Bool => (ExtKind::Bool, 1),
        TypeKind::U8 => (ExtKind::U8, 1),
        TypeKind::I8 => (ExtKind::I8, 1),
        TypeKind::U16 => (ExtKind::U16, 2),
        TypeKind::I16 => (ExtKind::I16, 2),
        TypeKind::U32 => (ExtKind::U32, 4),
        TypeKind::I32 => (ExtKind::I32, 4),
        TypeKind::F32 => (ExtKind::F32, 4),
        TypeKind::U64 => (ExtKind::U64, 8),
        TypeKind::I64 => (ExtKind::I64, 8),
        TypeKind::F64 => (ExtKind::F64, 8),
        TypeKind::I128 => (ExtKind::I128, 16),
        _ => return None,
    })
}
