//! Code mode: model-written JavaScript over the same sandbox.
//!
//! `boa_engine` compiles for desktop, Android and wasm, so this is the one code
//! path that works on every native host. It is **feature-gated** (`js`) and off
//! for browser builds: it measures 1,817,416 bytes gzip, against a 279,015-byte
//! budget headroom, while the shell alone is 19,928. A host that omits the
//! feature must not advertise `execute_code`.
//!
//! The context is bounded, and the bounds are what make this safe to run inside
//! a turn: a runaway `while (true)` must terminate, not stall a worker.

use std::sync::{Arc, Mutex};

use boa_engine::{
    Context, JsError, JsValue, NativeFunction, Source, js_string, object::ObjectInitializer,
    object::builtins::JsArray, property::Attribute,
};
use sandbox_core::error::SandboxError;

use crate::dispatch::Shell;
use crate::fs::{SandboxFs, resolve};

/// Limits that make a runaway script terminate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuntimeLimits {
    /// Maximum loop iterations across the whole script.
    pub max_loop_iterations: u64,
    /// Maximum recursion depth for a call.
    pub max_recursion_depth: usize,
}

impl Default for RuntimeLimits {
    fn default() -> Self {
        Self {
            max_loop_iterations: 1_000_000,
            max_recursion_depth: 400,
        }
    }
}

/// What a script produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptOutput {
    /// The value the script evaluated to, rendered as text.
    pub value: String,
    /// Everything the script printed via `shell.exec`, in order.
    pub transcript: String,
}

/// A captured handle the JS host functions close over.
///
/// `boa` requires captures to be `Trace + 'static`, so this owns `Arc`s rather
/// than borrowing. `Trace` is a GC-root marker; these fields hold no JS values,
/// so there is nothing for the collector to mark.
#[derive(Clone)]
struct HostHandle {
    fs: Arc<dyn SandboxFs>,
    cwd: Arc<Mutex<String>>,
    transcript: Arc<Mutex<String>>,
}

impl std::fmt::Debug for HostHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HostHandle")
    }
}

// SAFETY: every field is an `Arc` over Rust data — no `Gc<T>` lives inside, so
// there is nothing for the collector to mark or finalise. `empty_trace!` is the
// macro boa provides for exactly this case.
unsafe impl boa_engine::gc::Trace for HostHandle {
    boa_engine::gc::empty_trace!();
}

impl boa_engine::gc::Finalize for HostHandle {}

/// Run `source` with `fs.read`, `fs.write`, `fs.ls` and `shell.exec` available.
///
/// The host globals are the whole contract: a script can touch only what those
/// expose, and each one resolves through [`resolve`], so an untrusted script
/// cannot address anything outside the sandbox.
pub fn execute(
    fs: Arc<dyn SandboxFs>,
    cwd: &str,
    source: &str,
    limits: RuntimeLimits,
) -> Result<ScriptOutput, SandboxError> {
    let handle = HostHandle {
        fs,
        cwd: Arc::new(Mutex::new(cwd.to_owned())),
        transcript: Arc::new(Mutex::new(String::new())),
    };
    let mut context = Context::default();

    context
        .runtime_limits_mut()
        .set_loop_iteration_limit(limits.max_loop_iterations);
    context
        .runtime_limits_mut()
        .set_recursion_limit(limits.max_recursion_depth);

    install(&mut context, handle.clone())?;

    let value = context
        .eval(Source::from_bytes(source))
        .map_err(|error| SandboxError::Other(format!("script failed: {error}")))?;

    let rendered = match value.is_undefined() {
        true => String::new(),
        false => value
            .to_string(&mut context)
            .map(|text| text.to_std_string_escaped())
            .unwrap_or_default(),
    };
    let transcript = handle
        .transcript
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_default();

    Ok(ScriptOutput {
        value: rendered,
        transcript,
    })
}

fn install(context: &mut Context, handle: HostHandle) -> Result<(), SandboxError> {
    let realm = context.realm().clone();

    let mut fs_object = ObjectInitializer::new(context);
    fs_object.function(
        NativeFunction::from_copy_closure_with_captures(
            |_this, args, handle, context| read(handle, args, context),
            handle.clone(),
        ),
        js_string!("read"),
        1,
    );
    fs_object.function(
        NativeFunction::from_copy_closure_with_captures(
            |_this, args, handle, context| write(handle, args, context),
            handle.clone(),
        ),
        js_string!("write"),
        2,
    );
    fs_object.function(
        NativeFunction::from_copy_closure_with_captures(
            |_this, args, handle, context| list(handle, args, context),
            handle.clone(),
        ),
        js_string!("ls"),
        1,
    );
    let fs_object = fs_object.build();

    context
        .global_object()
        .define_property_or_throw(
            js_string!("fs"),
            boa_engine::property::PropertyDescriptor::builder()
                .value(fs_object)
                .writable(false)
                .enumerable(false)
                .configurable(false),
            context,
        )
        .map_err(|error| SandboxError::Other(format!("cannot define fs: {error}")))?;

    let mut shell_object = ObjectInitializer::new(context);
    shell_object.function(
        NativeFunction::from_copy_closure_with_captures(
            |_this, args, handle, context| exec(handle, args, context),
            handle,
        ),
        js_string!("exec"),
        1,
    );
    let shell_object = shell_object.build();

    context
        .global_object()
        .define_property_or_throw(
            js_string!("shell"),
            boa_engine::property::PropertyDescriptor::builder()
                .value(shell_object)
                .writable(false)
                .enumerable(false)
                .configurable(false),
            context,
        )
        .map_err(|error| SandboxError::Other(format!("cannot define shell: {error}")))?;

    let _ = realm;
    let _ = Attribute::READONLY;
    Ok(())
}

fn argument(args: &[JsValue], index: usize, context: &mut Context) -> Option<String> {
    args.get(index)
        .and_then(|value| value.to_string(context).ok())
        .map(|text| text.to_std_string_escaped())
}

fn fail(message: impl Into<String>) -> JsError {
    JsError::from_native(boa_engine::JsNativeError::error().with_message(message.into()))
}

fn cwd_of(handle: &HostHandle) -> String {
    handle
        .cwd
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_else(|_| crate::fs::SANDBOX_ROOT.to_owned())
}

fn read(handle: &HostHandle, args: &[JsValue], context: &mut Context) -> Result<JsValue, JsError> {
    let Some(name) = argument(args, 0, context) else {
        return Err(fail("fs.read: missing path"));
    };
    let path = resolve(&cwd_of(handle), &name).map_err(|e| fail(e.to_string()))?;
    let bytes = handle.fs.read(&path).map_err(|e| fail(e.to_string()))?;
    Ok(JsValue::from(boa_engine::JsString::from(
        String::from_utf8_lossy(&bytes).into_owned(),
    )))
}

fn write(handle: &HostHandle, args: &[JsValue], context: &mut Context) -> Result<JsValue, JsError> {
    let (Some(name), Some(contents)) = (argument(args, 0, context), argument(args, 1, context))
    else {
        return Err(fail("fs.write: expected a path and contents"));
    };
    let path = resolve(&cwd_of(handle), &name).map_err(|e| fail(e.to_string()))?;
    handle
        .fs
        .write(&path, contents.as_bytes())
        .map_err(|e| fail(e.to_string()))?;
    Ok(JsValue::undefined())
}

fn list(handle: &HostHandle, args: &[JsValue], context: &mut Context) -> Result<JsValue, JsError> {
    let name = argument(args, 0, context).unwrap_or_else(|| ".".to_owned());
    let path = resolve(&cwd_of(handle), &name).map_err(|e| fail(e.to_string()))?;
    let entries = handle.fs.list(&path).map_err(|e| fail(e.to_string()))?;
    let names: Vec<JsValue> = entries
        .into_iter()
        .map(|entry| JsValue::from(boa_engine::JsString::from(entry.name)))
        .collect();
    Ok(JsArray::from_iter(names, context).into())
}

fn exec(handle: &HostHandle, args: &[JsValue], context: &mut Context) -> Result<JsValue, JsError> {
    let Some(line) = argument(args, 0, context) else {
        return Err(fail("shell.exec: missing command"));
    };
    let cwd = cwd_of(handle);
    let mut shell = Shell::with_cwd(handle.fs.as_ref(), cwd);
    let output = shell.run(&line);
    if let Ok(mut transcript) = handle.transcript.lock() {
        transcript.push_str(&output.stdout);
        transcript.push_str(&output.stderr);
    }
    if !output.success() {
        return Err(fail(output.stderr));
    }
    Ok(JsValue::from(boa_engine::JsString::from(output.stdout)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::tests_support::{at, memory};

    fn shared(fs: Box<dyn SandboxFs>) -> Arc<dyn SandboxFs> {
        Arc::from(fs)
    }

    #[test]
    fn a_runaway_loop_terminates() {
        let (fs, _dir) = memory();
        let outcome = execute(
            shared(fs),
            crate::fs::SANDBOX_ROOT,
            "while (true) {}",
            RuntimeLimits {
                max_loop_iterations: 10_000,
                max_recursion_depth: 100,
            },
        );
        assert!(outcome.is_err(), "an infinite loop must not return Ok");
    }

    #[test]
    fn a_script_can_write_and_read_a_file() {
        let (fs, _dir) = memory();
        let shared_fs = shared(fs);
        let outcome = execute(
            Arc::clone(&shared_fs),
            crate::fs::SANDBOX_ROOT,
            "fs.write('notes/a.txt', 'from js'); fs.read('notes/a.txt')",
            RuntimeLimits::default(),
        )
        .expect("script ran");
        assert_eq!(outcome.value, "from js");
        assert!(shared_fs.exists(&at("notes/a.txt")));
    }

    #[test]
    fn a_script_cannot_escape_the_sandbox() {
        let (fs, _dir) = memory();
        let outcome = execute(
            shared(fs),
            crate::fs::SANDBOX_ROOT,
            "fs.read('../../../etc/passwd')",
            RuntimeLimits::default(),
        );
        assert!(outcome.is_err(), "an escape must be an error");
    }

    #[test]
    fn a_shell_failure_surfaces_to_the_script() {
        let (fs, _dir) = memory();
        let outcome = execute(
            shared(fs),
            crate::fs::SANDBOX_ROOT,
            "shell.exec('curl example.com')",
            RuntimeLimits::default(),
        );
        assert!(
            outcome.is_err(),
            "an unavailable program must fail the call"
        );
    }
}
