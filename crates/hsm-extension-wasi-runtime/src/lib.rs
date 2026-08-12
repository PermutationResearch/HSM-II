//! Opt-in, zero-ambient-authority WebAssembly Component execution.
//!
//! Pure components link no imports. Governed components may opt into one
//! versioned host-operation interface whose callback is supplied by Company OS;
//! every other import fails closed during admission.

use hsm_api_contract::extension::{ExtensionHostOperation, ExtensionHostOperationResponse};
use hsm_extension_sdk::{
    ExtensionLifecycleRequest, ExtensionLifecycleResponse, MAX_LIFECYCLE_FRAME_BYTES,
};
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};
use uuid::Uuid;
use wasmtime::component::{Component, Linker};
use wasmtime::{Config, Engine, Store, StoreLimits, StoreLimitsBuilder};

pub const DEFAULT_MAX_FUEL: u64 = 10_000_000;
pub const DEFAULT_MAX_MEMORY_BYTES: usize = 64 * 1024 * 1024;
pub const DEFAULT_MAX_TABLE_ELEMENTS: usize = 10_000;
pub const HOST_OPERATIONS_IMPORT: &str = "hsm:extension-host/operations@1.0.0";

pub trait HostOperationHandler: Send + Sync + 'static {
    fn invoke(&self, request: &str) -> Result<String, String>;
}

impl<F> HostOperationHandler for F
where
    F: Fn(&str) -> Result<String, String> + Send + Sync + 'static,
{
    fn invoke(&self, request: &str) -> Result<String, String> {
        self(request)
    }
}

pub trait AsyncHostOperationHandler: Send + Sync + 'static {
    fn invoke_async(
        &self,
        operation: ExtensionHostOperation,
    ) -> Pin<
        Box<dyn Future<Output = Result<ExtensionHostOperationResponse, String>> + Send + 'static>,
    >;
}

impl<F, Fut> AsyncHostOperationHandler for F
where
    F: Fn(ExtensionHostOperation) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<ExtensionHostOperationResponse, String>> + Send + 'static,
{
    fn invoke_async(
        &self,
        operation: ExtensionHostOperation,
    ) -> Pin<
        Box<dyn Future<Output = Result<ExtensionHostOperationResponse, String>> + Send + 'static>,
    > {
        Box::pin(self(operation))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SandboxLimits {
    pub max_fuel: u64,
    pub max_memory_bytes: usize,
    pub max_table_elements: usize,
    pub max_instances: usize,
    pub max_tables: usize,
    pub max_memories: usize,
    pub max_wall_time: Duration,
}

impl Default for SandboxLimits {
    fn default() -> Self {
        Self {
            max_fuel: DEFAULT_MAX_FUEL,
            max_memory_bytes: DEFAULT_MAX_MEMORY_BYTES,
            max_table_elements: DEFAULT_MAX_TABLE_ELEMENTS,
            max_instances: 4,
            max_tables: 8,
            max_memories: 2,
            max_wall_time: Duration::from_secs(2),
        }
    }
}

struct StoreState {
    limits: StoreLimits,
    host: Option<Arc<dyn HostOperationHandler>>,
}

struct AsyncStoreState {
    limits: StoreLimits,
    host: Arc<dyn AsyncHostOperationHandler>,
    cancellation: tokio::sync::watch::Receiver<bool>,
}

pub struct ComponentRuntime {
    engine: Engine,
    component: Component,
    limits: SandboxLimits,
    invocation: Mutex<()>,
    invocation_state: Mutex<InvocationState>,
    host: Option<Arc<dyn HostOperationHandler>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct InvocationKey {
    invocation_id: Uuid,
    generation: u64,
}

#[derive(Default)]
struct InvocationState {
    active: Option<InvocationKey>,
    last_generation: u64,
}

#[derive(Default)]
struct AsyncInvocationState {
    active: Option<InvocationKey>,
    last_generation: u64,
    cancellation: Option<tokio::sync::watch::Sender<bool>>,
}

pub struct AsyncComponentRuntime {
    engine: Engine,
    component: Component,
    limits: SandboxLimits,
    invocation: tokio::sync::Mutex<()>,
    invocation_state: Mutex<AsyncInvocationState>,
    host: Arc<dyn AsyncHostOperationHandler>,
}

struct AsyncActiveInvocation<'a> {
    state: &'a Mutex<AsyncInvocationState>,
    key: InvocationKey,
}

impl Drop for AsyncActiveInvocation<'_> {
    fn drop(&mut self) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.active == Some(self.key) {
            state.active = None;
            state.cancellation = None;
        }
    }
}

struct ActiveInvocation<'a> {
    state: &'a Mutex<InvocationState>,
    key: Option<InvocationKey>,
}

impl Drop for ActiveInvocation<'_> {
    fn drop(&mut self) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.active == self.key {
            state.active = None;
        }
    }
}

impl ComponentRuntime {
    pub fn new(bytes: &[u8], limits: SandboxLimits) -> Result<Self, String> {
        Self::admit(bytes, limits, None)
    }

    pub fn with_host_handler(
        bytes: &[u8],
        limits: SandboxLimits,
        host: impl HostOperationHandler,
    ) -> Result<Self, String> {
        Self::admit(bytes, limits, Some(Arc::new(host)))
    }

    fn admit(
        bytes: &[u8],
        limits: SandboxLimits,
        host: Option<Arc<dyn HostOperationHandler>>,
    ) -> Result<Self, String> {
        if bytes.len() > MAX_LIFECYCLE_FRAME_BYTES * 16 {
            return Err("component package exceeds 4 MiB admission limit".into());
        }
        let mut config = Config::new();
        config.wasm_component_model(true);
        config.consume_fuel(true);
        config.epoch_interruption(true);
        #[cfg(target_os = "macos")]
        config.macos_use_mach_ports(false);
        let engine = Engine::new(&config).map_err(|error| format!("{error:#}"))?;
        let component = Component::new(&engine, bytes).map_err(|error| format!("{error:#}"))?;
        let imports = component
            .component_type()
            .imports(&engine)
            .map(|(name, _)| name.to_owned())
            .collect::<Vec<_>>();
        let permitted = match host {
            Some(_) => imports.as_slice() == [HOST_OPERATIONS_IMPORT],
            None => imports.is_empty(),
        };
        if !permitted {
            return Err(format!(
                "component imports are not permitted for this runtime: {}",
                if imports.is_empty() {
                    "<none>".into()
                } else {
                    imports.join(", ")
                }
            ));
        }
        Ok(Self {
            engine,
            component,
            limits,
            invocation: Mutex::new(()),
            invocation_state: Mutex::new(InvocationState::default()),
            host,
        })
    }

    /// Cancels only the exact active invocation attempt.
    ///
    /// `generation` is a runtime-local, strictly increasing attempt number.
    /// Reusing a generation is rejected by [`Self::invoke`], so a delayed
    /// cancellation from an earlier attempt cannot interrupt later work.
    pub fn cancel(&self, generation: u64, invocation_id: Uuid) -> bool {
        let Ok(state) = self.invocation_state.lock() else {
            return false;
        };
        if state.active
            == Some(InvocationKey {
                invocation_id,
                generation,
            })
        {
            self.engine.increment_epoch();
            true
        } else {
            false
        }
    }

    pub fn invoke(
        &self,
        generation: u64,
        request: &ExtensionLifecycleRequest,
    ) -> Result<ExtensionLifecycleResponse, String> {
        request
            .validate()
            .map_err(|_| "invalid lifecycle request")?;
        let _invocation = self
            .invocation
            .lock()
            .map_err(|_| "component invocation lock is poisoned")?;
        let key = request.invocation_id.map(|invocation_id| InvocationKey {
            invocation_id,
            generation,
        });
        {
            let mut state = self
                .invocation_state
                .lock()
                .map_err(|_| "component invocation state lock is poisoned")?;
            if generation == 0 || generation <= state.last_generation {
                return Err("invocation generation must be nonzero and strictly increasing".into());
            }
            state.last_generation = generation;
            state.active = None;
        }
        let encoded = serde_json::to_string(request).map_err(|error| error.to_string())?;
        if encoded.len() > MAX_LIFECYCLE_FRAME_BYTES {
            return Err("lifecycle request exceeds 256 KiB".into());
        }
        let limits = StoreLimitsBuilder::new()
            .memory_size(self.limits.max_memory_bytes)
            .table_elements(self.limits.max_table_elements)
            .instances(self.limits.max_instances)
            .tables(self.limits.max_tables)
            .memories(self.limits.max_memories)
            .build();
        let mut store = Store::new(
            &self.engine,
            StoreState {
                limits,
                host: self.host.clone(),
            },
        );
        store.limiter(|state| &mut state.limits);
        store
            .set_fuel(self.limits.max_fuel)
            .map_err(|error| error.to_string())?;
        store.set_epoch_deadline(1);
        store.epoch_deadline_trap();

        let (completed_tx, completed_rx) = std::sync::mpsc::sync_channel(1);
        let interrupt_engine = self.engine.clone();
        let timeout = self.limits.max_wall_time;
        let interrupt = std::thread::spawn(move || {
            if completed_rx.recv_timeout(timeout).is_err() {
                interrupt_engine.increment_epoch();
            }
        });
        {
            let mut state = self
                .invocation_state
                .lock()
                .map_err(|_| "component invocation state lock is poisoned")?;
            state.active = key;
        }
        let _active = ActiveInvocation {
            state: &self.invocation_state,
            key,
        };
        let result = (|| {
            let mut linker = Linker::<StoreState>::new(&self.engine);
            if self.host.is_some() {
                linker
                    .instance(HOST_OPERATIONS_IMPORT)
                    .map_err(|error| format!("host import cannot be defined: {error}"))?
                    .func_wrap(
                        "invoke",
                        |store, (request,): (String,)| -> wasmtime::Result<(String,)> {
                            if request.len() > MAX_LIFECYCLE_FRAME_BYTES {
                                return Err(wasmtime::Error::msg(
                                    "host operation request exceeds 256 KiB",
                                ));
                            }
                            let request: ExtensionHostOperation = serde_json::from_str(&request)
                                .map_err(|_| {
                                    wasmtime::Error::msg("invalid governed host operation request")
                                })?;
                            request.validate().map_err(|_| {
                                wasmtime::Error::msg("invalid governed host operation request")
                            })?;
                            let request_id = request.request_id();
                            let encoded_request =
                                serde_json::to_string(&request).map_err(|_| {
                                    wasmtime::Error::msg(
                                        "governed host operation request cannot be encoded",
                                    )
                                })?;
                            let host = store.data().host.as_ref().ok_or_else(|| {
                                wasmtime::Error::msg("host operation handler is unavailable")
                            })?;
                            let response = host
                                .invoke(&encoded_request)
                                .map_err(wasmtime::Error::msg)?;
                            if response.len() > MAX_LIFECYCLE_FRAME_BYTES {
                                return Err(wasmtime::Error::msg(
                                    "host operation response exceeds 256 KiB",
                                ));
                            }
                            let response: ExtensionHostOperationResponse =
                                serde_json::from_str(&response).map_err(|_| {
                                    wasmtime::Error::msg("invalid governed host operation response")
                                })?;
                            response.validate().map_err(|_| {
                                wasmtime::Error::msg("invalid governed host operation response")
                            })?;
                            if response.request_id != request_id {
                                return Err(wasmtime::Error::msg(
                                    "host operation response does not correlate to request",
                                ));
                            }
                            let encoded_response =
                                serde_json::to_string(&response).map_err(|_| {
                                    wasmtime::Error::msg(
                                        "governed host operation response cannot be encoded",
                                    )
                                })?;
                            Ok((encoded_response,))
                        },
                    )
                    .map_err(|error| format!("host import cannot be defined: {error}"))?;
            }
            let instance = linker
                .instantiate(&mut store, &self.component)
                .map_err(|error| {
                    format!("component imports do not match the governed ABI: {error}")
                })?;
            let handle = instance
                .get_typed_func::<(String,), (String,)>(&mut store, "handle")
                .map_err(|error| {
                    format!("component must export handle(string) -> string: {error}")
                })?;
            let (response,) = handle
                .call(&mut store, (encoded,))
                .map_err(|error| format!("component trapped: {error}"))?;
            handle
                .post_return(&mut store)
                .map_err(|error| format!("component post-return failed: {error}"))?;
            Ok::<String, String>(response)
        })();
        let _ = completed_tx.send(());
        let _ = interrupt.join();
        let response = result?;
        if response.len() > MAX_LIFECYCLE_FRAME_BYTES {
            return Err("lifecycle response exceeds 256 KiB".into());
        }
        let response: ExtensionLifecycleResponse =
            serde_json::from_str(&response).map_err(|error| error.to_string())?;
        response
            .validate()
            .map_err(|_| "invalid lifecycle response")?;
        if response.request_id != request.request_id
            || response.method != request.method
            || response.invocation_id != request.invocation_id
        {
            return Err("component response does not correlate to lifecycle request".into());
        }
        Ok(response)
    }
}

impl AsyncComponentRuntime {
    pub fn with_host_handler(
        bytes: &[u8],
        limits: SandboxLimits,
        host: impl AsyncHostOperationHandler,
    ) -> Result<Self, String> {
        if bytes.len() > MAX_LIFECYCLE_FRAME_BYTES * 16 {
            return Err("component package exceeds 4 MiB admission limit".into());
        }
        let mut config = Config::new();
        config.wasm_component_model(true);
        config.async_support(true);
        config.consume_fuel(true);
        config.epoch_interruption(true);
        #[cfg(target_os = "macos")]
        config.macos_use_mach_ports(false);
        let engine = Engine::new(&config).map_err(|error| format!("{error:#}"))?;
        let component = Component::new(&engine, bytes).map_err(|error| format!("{error:#}"))?;
        let imports = component
            .component_type()
            .imports(&engine)
            .map(|(name, _)| name.to_owned())
            .collect::<Vec<_>>();
        if imports.as_slice() != [HOST_OPERATIONS_IMPORT] {
            return Err(format!(
                "component imports are not permitted for async governed runtime: {}",
                if imports.is_empty() {
                    "<none>".into()
                } else {
                    imports.join(", ")
                }
            ));
        }
        Ok(Self {
            engine,
            component,
            limits,
            invocation: tokio::sync::Mutex::new(()),
            invocation_state: Mutex::new(AsyncInvocationState::default()),
            host: Arc::new(host),
        })
    }

    #[must_use]
    pub fn is_active(&self, generation: u64, invocation_id: Uuid) -> bool {
        self.invocation_state.lock().is_ok_and(|state| {
            state.active
                == Some(InvocationKey {
                    invocation_id,
                    generation,
                })
        })
    }

    pub fn cancel(&self, generation: u64, invocation_id: Uuid) -> bool {
        let Ok(state) = self.invocation_state.lock() else {
            return false;
        };
        if state.active
            != Some(InvocationKey {
                invocation_id,
                generation,
            })
        {
            return false;
        }
        let Some(cancellation) = state.cancellation.as_ref() else {
            return false;
        };
        let _ = cancellation.send(true);
        self.engine.increment_epoch();
        true
    }

    pub async fn invoke_async(
        &self,
        generation: u64,
        request: &ExtensionLifecycleRequest,
    ) -> Result<ExtensionLifecycleResponse, String> {
        request
            .validate()
            .map_err(|_| "invalid lifecycle request")?;
        let invocation_id = request
            .invocation_id
            .ok_or_else(|| "async governed invocation requires invocation id".to_string())?;
        let _invocation = self.invocation.lock().await;
        let key = InvocationKey {
            invocation_id,
            generation,
        };
        {
            let mut state = self
                .invocation_state
                .lock()
                .map_err(|_| "component invocation state lock is poisoned")?;
            if generation == 0 || generation <= state.last_generation {
                return Err("invocation generation must be nonzero and strictly increasing".into());
            }
            state.last_generation = generation;
            state.active = None;
            state.cancellation = None;
        }
        let encoded = serde_json::to_string(request).map_err(|error| error.to_string())?;
        if encoded.len() > MAX_LIFECYCLE_FRAME_BYTES {
            return Err("lifecycle request exceeds 256 KiB".into());
        }
        let limits = StoreLimitsBuilder::new()
            .memory_size(self.limits.max_memory_bytes)
            .table_elements(self.limits.max_table_elements)
            .instances(self.limits.max_instances)
            .tables(self.limits.max_tables)
            .memories(self.limits.max_memories)
            .build();
        let (cancellation_tx, cancellation_rx) = tokio::sync::watch::channel(false);
        let mut store = Store::new(
            &self.engine,
            AsyncStoreState {
                limits,
                host: Arc::clone(&self.host),
                cancellation: cancellation_rx,
            },
        );
        store.limiter(|state| &mut state.limits);
        store
            .set_fuel(self.limits.max_fuel)
            .map_err(|error| error.to_string())?;
        store.set_epoch_deadline(1);
        store.epoch_deadline_trap();
        {
            let mut state = self
                .invocation_state
                .lock()
                .map_err(|_| "component invocation state lock is poisoned")?;
            state.active = Some(key);
            state.cancellation = Some(cancellation_tx);
        }
        let _active = AsyncActiveInvocation {
            state: &self.invocation_state,
            key,
        };

        let mut linker = Linker::<AsyncStoreState>::new(&self.engine);
        linker
            .instance(HOST_OPERATIONS_IMPORT)
            .map_err(|error| format!("host import cannot be defined: {error}"))?
            .func_wrap_async(
                "invoke",
                |store, (request,): (String,)| {
                    Box::new(async move {
                        if request.len() > MAX_LIFECYCLE_FRAME_BYTES {
                            return Err(wasmtime::Error::msg(
                                "host operation request exceeds 256 KiB",
                            ));
                        }
                        let request: ExtensionHostOperation = serde_json::from_str(&request)
                            .map_err(|_| {
                                wasmtime::Error::msg("invalid governed host operation request")
                            })?;
                        request.validate().map_err(|_| {
                            wasmtime::Error::msg("invalid governed host operation request")
                        })?;
                        let request_id = request.request_id();
                        let host = Arc::clone(&store.data().host);
                        let mut cancellation = store.data().cancellation.clone();
                        if *cancellation.borrow() {
                            return Err(wasmtime::Error::msg("host operation cancelled"));
                        }
                        let response = tokio::select! {
                            response = host.invoke_async(request) => response,
                            changed = cancellation.changed() => {
                                match changed {
                                    Ok(()) if *cancellation.borrow() => Err("host operation cancelled".into()),
                                    _ => Err("host operation cancellation channel closed".into()),
                                }
                            }
                        }
                        .map_err(wasmtime::Error::msg)?;
                        response.validate().map_err(|_| {
                            wasmtime::Error::msg("invalid governed host operation response")
                        })?;
                        if response.request_id != request_id {
                            return Err(wasmtime::Error::msg(
                                "host operation response does not correlate to request",
                            ));
                        }
                        let response = serde_json::to_string(&response).map_err(|_| {
                            wasmtime::Error::msg(
                                "governed host operation response cannot be encoded",
                            )
                        })?;
                        if response.len() > MAX_LIFECYCLE_FRAME_BYTES {
                            return Err(wasmtime::Error::msg(
                                "host operation response exceeds 256 KiB",
                            ));
                        }
                        Ok((response,))
                    })
                },
            )
            .map_err(|error| format!("host import cannot be defined: {error}"))?;
        let invocation = async {
            let instance = linker
                .instantiate_async(&mut store, &self.component)
                .await
                .map_err(|error| {
                    format!("component imports do not match the governed ABI: {error}")
                })?;
            let handle = instance
                .get_typed_func::<(String,), (String,)>(&mut store, "handle")
                .map_err(|error| {
                    format!("component must export handle(string) -> string: {error}")
                })?;
            let (response,) = handle
                .call_async(&mut store, (encoded,))
                .await
                .map_err(|error| format!("component trapped: {error}"))?;
            handle
                .post_return_async(&mut store)
                .await
                .map_err(|error| format!("component post-return failed: {error}"))?;
            Ok::<String, String>(response)
        };
        let response = tokio::time::timeout(self.limits.max_wall_time, invocation)
            .await
            .map_err(|_| "component exceeded wall-time limit".to_string())??;
        if response.len() > MAX_LIFECYCLE_FRAME_BYTES {
            return Err("lifecycle response exceeds 256 KiB".into());
        }
        let response: ExtensionLifecycleResponse =
            serde_json::from_str(&response).map_err(|error| error.to_string())?;
        response
            .validate()
            .map_err(|_| "invalid lifecycle response")?;
        if response.request_id != request.request_id
            || response.method != request.method
            || response.invocation_id != request.invocation_id
        {
            return Err("component response does not correlate to lifecycle request".into());
        }
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn constant_response_component(response: &str) -> Vec<u8> {
        let pages = (response.len() + 8).div_ceil(64 * 1024).max(1);
        let escaped = response
            .bytes()
            .map(|byte| format!("\\{:02x}", byte))
            .collect::<String>();
        wat::parse_str(format!(
            r#"(component
                (type $handle-type (func (param "request" string) (result string)))
                (core module $module
                    (memory (export "memory") {pages})
                    (data (i32.const 8) "{escaped}")
                    (func (export "realloc") (param i32 i32 i32 i32) (result i32)
                        i32.const 4096)
                    (func (export "handle") (param i32 i32) (result i32)
                        i32.const 4096
                        i32.const 8
                        i32.store
                        i32.const 4096
                        i32.const {length}
                        i32.store offset=4
                        i32.const 4096))
                (core instance $instance (instantiate $module))
                (func (export "handle") (type $handle-type)
                    (canon lift (core func $instance "handle")
                        (memory $instance "memory")
                        (realloc (func $instance "realloc")))))"#,
            length = response.len(),
            pages = pages,
        ))
        .unwrap()
    }

    fn looping_component() -> Vec<u8> {
        wat::parse_str(
            r#"(component
                (type $handle-type (func (param "request" string) (result string)))
                (core module $module
                    (memory (export "memory") 1)
                    (func (export "realloc") (param i32 i32 i32 i32) (result i32) i32.const 4096)
                    (func (export "handle") (param i32 i32) (result i32)
                        (loop $forever br $forever)
                        unreachable))
                (core instance $instance (instantiate $module))
                (func (export "handle") (type $handle-type)
                    (canon lift (core func $instance "handle")
                        (memory $instance "memory")
                        (realloc (func $instance "realloc")))))"#,
        )
        .unwrap()
    }

    fn oversized_memory_component() -> Vec<u8> {
        wat::parse_str(
            r#"(component
                (core module $module (memory (export "memory") 2048))
                (core instance (instantiate $module)))"#,
        )
        .unwrap()
    }

    fn host_passthrough_component(import_name: &str) -> Vec<u8> {
        wat::parse_str(format!(
            r#"(component
                (type $handle-type (func (param "request" string) (result string)))
                (import "{import_name}" (instance $host
                    (export "invoke" (func (type $handle-type)))))
                (alias export $host "invoke" (func $invoke))
                (core module $allocator
                    (memory (export "memory") 8)
                    (global $next (mut i32) (i32.const 4096))
                    (func (export "realloc") (param i32 i32 i32 i32) (result i32)
                        (local $result i32)
                        global.get $next
                        local.tee $result
                        local.get 3
                        i32.add
                        i32.const 15
                        i32.add
                        i32.const -16
                        i32.and
                        global.set $next
                        local.get $result))
                (core instance $allocator-instance (instantiate $allocator))
                (core func $invoke-lowered
                    (canon lower (func $invoke)
                        (memory $allocator-instance "memory")
                        (realloc (func $allocator-instance "realloc"))))
                (core module $wrapper
                    (import "" "invoke" (func $invoke (param i32 i32 i32)))
                    (func (export "handle") (param i32 i32) (result i32)
                        local.get 0
                        local.get 1
                        i32.const 2048
                        call $invoke
                        i32.const 2048))
                (core instance $wrapper-instance
                    (instantiate $wrapper
                        (with "" (instance
                            (export "invoke" (func $invoke-lowered))))))
                (func (export "handle") (type $handle-type)
                    (canon lift (core func $wrapper-instance "handle")
                        (memory $allocator-instance "memory")
                        (realloc (func $allocator-instance "realloc")))))"#,
        ))
        .unwrap()
    }

    fn host_operation_component(
        import_name: &str,
        host_request: &str,
        lifecycle_response: &str,
    ) -> Vec<u8> {
        let escaped_host_request = host_request
            .bytes()
            .map(|byte| format!("\\{:02x}", byte))
            .collect::<String>();
        let escaped_lifecycle_response = lifecycle_response
            .bytes()
            .map(|byte| format!("\\{:02x}", byte))
            .collect::<String>();
        wat::parse_str(format!(
            r#"(component
                (type $handle-type (func (param "request" string) (result string)))
                (import "{import_name}" (instance $host
                    (export "invoke" (func (type $handle-type)))))
                (alias export $host "invoke" (func $invoke))
                (core module $allocator
                    (memory (export "memory") 8)
                    (data (i32.const 8) "{escaped_host_request}")
                    (data (i32.const 131072) "{escaped_lifecycle_response}")
                    (global $next (mut i32) (i32.const 196608))
                    (func (export "realloc") (param i32 i32 i32 i32) (result i32)
                        (local $result i32)
                        global.get $next
                        local.tee $result
                        local.get 3
                        i32.add
                        i32.const 15
                        i32.add
                        i32.const -16
                        i32.and
                        global.set $next
                        local.get $result))
                (core instance $allocator-instance (instantiate $allocator))
                (core func $invoke-lowered
                    (canon lower (func $invoke)
                        (memory $allocator-instance "memory")
                        (realloc (func $allocator-instance "realloc"))))
                (core module $wrapper
                    (import "" "invoke" (func $invoke (param i32 i32 i32)))
                    (import "" "memory" (memory 8))
                    (func (export "handle") (param i32 i32) (result i32)
                        i32.const 8
                        i32.const {host_request_length}
                        i32.const 2048
                        call $invoke
                        i32.const 4096
                        i32.const 131072
                        i32.store
                        i32.const 4096
                        i32.const {lifecycle_response_length}
                        i32.store offset=4
                        i32.const 4096))
                (core instance $wrapper-instance
                    (instantiate $wrapper
                        (with "" (instance
                            (export "invoke" (func $invoke-lowered))
                            (export "memory" (memory $allocator-instance "memory"))))))
                (func (export "handle") (type $handle-type)
                    (canon lift (core func $wrapper-instance "handle")
                        (memory $allocator-instance "memory")
                        (realloc (func $allocator-instance "realloc")))))"#,
            host_request_length = host_request.len(),
            lifecycle_response_length = lifecycle_response.len(),
        ))
        .unwrap()
    }

    fn health_request() -> ExtensionLifecycleRequest {
        ExtensionLifecycleRequest {
            schema: hsm_extension_sdk::EXTENSION_LIFECYCLE_SCHEMA.into(),
            request_id: uuid::Uuid::parse_str("11111111-1111-4111-8111-111111111111").unwrap(),
            method: hsm_extension_sdk::ExtensionLifecycleMethod::Health,
            extension_id: "acme.compute".into(),
            extension_version: "1.0.0".into(),
            invocation_id: None,
            payload: serde_json::Value::Null,
        }
    }

    fn invocation_request(invocation_id: Uuid) -> ExtensionLifecycleRequest {
        ExtensionLifecycleRequest {
            schema: hsm_extension_sdk::EXTENSION_LIFECYCLE_SCHEMA.into(),
            request_id: Uuid::new_v4(),
            method: hsm_extension_sdk::ExtensionLifecycleMethod::Invoke,
            extension_id: "acme.compute".into(),
            extension_version: "1.0.0".into(),
            invocation_id: Some(invocation_id),
            payload: serde_json::Value::Null,
        }
    }

    #[test]
    fn rejects_core_modules_because_components_are_required() {
        let core = wat::parse_str("(module (func (export \"handle\")))").unwrap();
        assert!(ComponentRuntime::new(&core, SandboxLimits::default()).is_err());
    }

    #[test]
    fn rejects_components_with_ambient_imports() {
        let component = wat::parse_str(
            r#"(component
            (import "ambient" (instance
                (export "credential" (func (result string)))
            ))
        )"#,
        )
        .unwrap();
        let error = match ComponentRuntime::new(&component, SandboxLimits::default()) {
            Ok(_) => panic!("ambient imports must fail during admission"),
            Err(error) => error,
        };
        assert!(error.contains("imports are not permitted"));
    }

    #[test]
    fn governed_host_import_requires_an_explicit_handler() {
        let component = host_passthrough_component(HOST_OPERATIONS_IMPORT);
        assert!(ComponentRuntime::new(&component, SandboxLimits::default()).is_err());
    }

    #[test]
    fn governed_host_import_rejects_arbitrary_lifecycle_json() {
        let component = host_passthrough_component(HOST_OPERATIONS_IMPORT);
        let runtime = ComponentRuntime::with_host_handler(
            &component,
            SandboxLimits::default(),
            |_request: &str| unreachable!("invalid DTO must not reach the host handler"),
        )
        .unwrap();
        let error = runtime.invoke(1, &health_request()).unwrap_err();
        assert!(
            error.contains("component trapped"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn governed_host_import_refuses_uncorrelated_host_response() {
        let host_request = serde_json::json!({
            "operation": "state_get",
            "schema": "hsm.extension.host_operation.v1",
            "requestId": "33333333-3333-4333-8333-333333333333",
            "namespace": "cache",
            "stateKey": "customer_42"
        })
        .to_string();
        let lifecycle_response = r#"{"schema":"hsm.extension.lifecycle.v1","requestId":"11111111-1111-4111-8111-111111111111","method":"health","accepted":true,"terminal":false,"payload":{"hostMediated":true}}"#;
        let component =
            host_operation_component(HOST_OPERATIONS_IMPORT, &host_request, lifecycle_response);
        let runtime = ComponentRuntime::with_host_handler(
            &component,
            SandboxLimits::default(),
            |_request: &str| {
                Ok(serde_json::json!({
                    "schema": "hsm.extension.host_operation_response.v1",
                    "requestId": "44444444-4444-4444-8444-444444444444",
                    "accepted": true,
                    "result": null
                })
                .to_string())
            },
        )
        .unwrap();
        let error = runtime.invoke(1, &health_request()).unwrap_err();
        assert!(
            error.contains("component trapped"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn governed_state_get_roundtrips_only_the_correlated_host_dto() {
        let request_id = "33333333-3333-4333-8333-333333333333";
        let host_request = serde_json::json!({
            "operation": "state_get",
            "schema": "hsm.extension.host_operation.v1",
            "requestId": request_id,
            "namespace": "cache",
            "stateKey": "customer_42"
        })
        .to_string();
        let lifecycle_response = r#"{"schema":"hsm.extension.lifecycle.v1","requestId":"11111111-1111-4111-8111-111111111111","method":"health","accepted":true,"terminal":false,"payload":{"hostMediated":true}}"#;
        let component =
            host_operation_component(HOST_OPERATIONS_IMPORT, &host_request, lifecycle_response);
        let runtime = ComponentRuntime::with_host_handler(
            &component,
            SandboxLimits::default(),
            move |request: &str| {
                let request: ExtensionHostOperation =
                    serde_json::from_str(request).map_err(|error| error.to_string())?;
                assert!(matches!(request, ExtensionHostOperation::StateGet { .. }));
                Ok(serde_json::json!({
                    "schema": "hsm.extension.host_operation_response.v1",
                    "requestId": request_id,
                    "accepted": true,
                    "result": {"value": {"status": "cached"}}
                })
                .to_string())
            },
        )
        .unwrap();
        let response = runtime.invoke(1, &health_request()).unwrap();
        assert_eq!(response.payload["hostMediated"], true);
    }

    #[test]
    fn governed_host_import_refuses_malformed_host_response() {
        let host_request = serde_json::json!({
            "operation": "state_get",
            "schema": "hsm.extension.host_operation.v1",
            "requestId": "33333333-3333-4333-8333-333333333333",
            "namespace": "cache",
            "stateKey": "customer_42"
        })
        .to_string();
        let lifecycle_response = r#"{"schema":"hsm.extension.lifecycle.v1","requestId":"11111111-1111-4111-8111-111111111111","method":"health","accepted":true,"terminal":false,"payload":{"hostMediated":true}}"#;
        let component =
            host_operation_component(HOST_OPERATIONS_IMPORT, &host_request, lifecycle_response);
        let runtime = ComponentRuntime::with_host_handler(
            &component,
            SandboxLimits::default(),
            |_request: &str| Ok("not-json".into()),
        )
        .unwrap();
        let error = runtime.invoke(1, &health_request()).unwrap_err();
        assert!(
            error.contains("component trapped"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn published_wit_names_the_exact_governed_import_package() {
        let wit = include_str!("../wit/extension-lifecycle.wit");
        assert!(wit.contains("package hsm:extension-host@1.0.0;"));
        assert!(!wit.contains("package hsm:extension-lifecycle@1.0.0;"));
    }

    #[test]
    fn governed_constructor_rejects_any_noncanonical_import() {
        let component = host_passthrough_component("hsm:extension-host/other@1.0.0");
        let result = ComponentRuntime::with_host_handler(
            &component,
            SandboxLimits::default(),
            |_request: &str| Ok("{}".into()),
        );
        assert!(result.is_err());
    }

    #[test]
    fn governed_host_response_is_bounded_before_guest_reentry() {
        let component = host_passthrough_component(HOST_OPERATIONS_IMPORT);
        let runtime = ComponentRuntime::with_host_handler(
            &component,
            SandboxLimits::default(),
            |_request: &str| Ok("x".repeat(MAX_LIFECYCLE_FRAME_BYTES + 1)),
        )
        .unwrap();
        let error = runtime.invoke(1, &health_request()).unwrap_err();
        assert!(
            error.contains("component trapped"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn refuses_oversized_component_packages_before_compilation() {
        let oversized = vec![0; MAX_LIFECYCLE_FRAME_BYTES * 16 + 1];
        assert!(ComponentRuntime::new(&oversized, SandboxLimits::default()).is_err());
    }

    #[test]
    fn pure_component_roundtrips_a_correlated_lifecycle_response() {
        let response = r#"{"schema":"hsm.extension.lifecycle.v1","requestId":"11111111-1111-4111-8111-111111111111","method":"health","accepted":true,"terminal":false,"payload":{"status":"healthy"}}"#;
        let runtime = ComponentRuntime::new(
            &constant_response_component(response),
            SandboxLimits::default(),
        )
        .unwrap();
        let response = runtime.invoke(1, &health_request()).unwrap();
        assert_eq!(response.payload["status"], "healthy");
    }

    #[test]
    fn cross_request_response_is_refused() {
        let response = r#"{"schema":"hsm.extension.lifecycle.v1","requestId":"22222222-2222-4222-8222-222222222222","method":"health","accepted":true,"terminal":false,"payload":{}}"#;
        let runtime = ComponentRuntime::new(
            &constant_response_component(response),
            SandboxLimits::default(),
        )
        .unwrap();
        assert!(
            runtime
                .invoke(1, &health_request())
                .unwrap_err()
                .contains("does not correlate")
        );
    }

    #[test]
    fn fuel_exhaustion_traps_and_cleans_active_state() {
        let runtime = ComponentRuntime::new(
            &looping_component(),
            SandboxLimits {
                max_fuel: 1_000,
                ..SandboxLimits::default()
            },
        )
        .unwrap();
        assert!(
            runtime
                .invoke(1, &health_request())
                .unwrap_err()
                .contains("trapped")
        );
        assert!(
            !runtime.cancel(1, Uuid::new_v4()),
            "trap cleanup must clear active state"
        );
    }

    #[test]
    fn memory_limit_refuses_oversized_component_instance() {
        let runtime =
            ComponentRuntime::new(&oversized_memory_component(), SandboxLimits::default()).unwrap();
        assert!(runtime.invoke(1, &health_request()).is_err());
        assert!(!runtime.cancel(1, Uuid::new_v4()));
    }

    #[test]
    fn malformed_response_is_refused() {
        let runtime = ComponentRuntime::new(
            &constant_response_component("not-json"),
            SandboxLimits::default(),
        )
        .unwrap();
        assert!(runtime.invoke(1, &health_request()).is_err());
    }

    #[test]
    fn oversized_response_is_refused() {
        let runtime = ComponentRuntime::new(
            &constant_response_component(&"x".repeat(MAX_LIFECYCLE_FRAME_BYTES + 1)),
            SandboxLimits::default(),
        )
        .unwrap();
        let error = runtime.invoke(1, &health_request()).unwrap_err();
        assert!(
            error.contains("response exceeds"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn delayed_cancel_cannot_interrupt_a_later_invocation() {
        use std::{sync::Arc, thread, time::Instant};

        fn wait_until_active(runtime: &ComponentRuntime, key: InvocationKey) {
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                if runtime.invocation_state.lock().unwrap().active == Some(key) {
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "invocation did not become active"
                );
                thread::yield_now();
            }
        }

        let runtime = Arc::new(
            ComponentRuntime::new(
                &looping_component(),
                SandboxLimits {
                    max_fuel: u64::MAX,
                    max_wall_time: Duration::from_secs(5),
                    ..SandboxLimits::default()
                },
            )
            .unwrap(),
        );
        let invocation_a = Uuid::new_v4();
        let request_a = invocation_request(invocation_a);
        let runtime_a = Arc::clone(&runtime);
        let attempt_a = thread::spawn(move || runtime_a.invoke(1, &request_a));
        wait_until_active(
            &runtime,
            InvocationKey {
                invocation_id: invocation_a,
                generation: 1,
            },
        );
        let cancel_started = Instant::now();
        assert!(runtime.cancel(1, invocation_a));
        assert!(attempt_a.join().unwrap().is_err());
        assert!(
            cancel_started.elapsed() < Duration::from_secs(1),
            "exact cancellation must not fall through to the watchdog"
        );

        let invocation_b = Uuid::new_v4();
        let request_b = invocation_request(invocation_b);
        let runtime_b = Arc::clone(&runtime);
        let attempt_b = thread::spawn(move || runtime_b.invoke(2, &request_b));
        wait_until_active(
            &runtime,
            InvocationKey {
                invocation_id: invocation_b,
                generation: 2,
            },
        );
        assert!(!runtime.cancel(1, invocation_a));
        thread::sleep(Duration::from_millis(20));
        assert_eq!(
            runtime.invocation_state.lock().unwrap().active,
            Some(InvocationKey {
                invocation_id: invocation_b,
                generation: 2,
            })
        );
        let cancel_started = Instant::now();
        assert!(runtime.cancel(2, invocation_b));
        assert!(attempt_b.join().unwrap().is_err());
        assert!(
            cancel_started.elapsed() < Duration::from_secs(1),
            "later exact cancellation must remain prompt"
        );
    }

    #[test]
    fn invocation_generations_cannot_be_reused() {
        let response = r#"{"schema":"hsm.extension.lifecycle.v1","requestId":"11111111-1111-4111-8111-111111111111","method":"health","accepted":true,"terminal":false,"payload":{}}"#;
        let runtime = ComponentRuntime::new(
            &constant_response_component(response),
            SandboxLimits::default(),
        )
        .unwrap();
        runtime.invoke(1, &health_request()).unwrap();
        assert!(runtime.invoke(1, &health_request()).is_err());
    }

    #[tokio::test]
    async fn async_governed_state_get_roundtrips_a_correlated_response() {
        let invocation_id = Uuid::new_v4();
        let lifecycle_request_id = Uuid::new_v4();
        let request_id = "33333333-3333-4333-8333-333333333333";
        let host_request = serde_json::json!({
            "operation": "state_get",
            "schema": "hsm.extension.host_operation.v1",
            "requestId": request_id,
            "namespace": "cache",
            "stateKey": "customer_42"
        })
        .to_string();
        let lifecycle_response = serde_json::json!({
            "schema": hsm_extension_sdk::EXTENSION_LIFECYCLE_SCHEMA,
            "requestId": lifecycle_request_id,
            "method": "invoke",
            "accepted": true,
            "terminal": false,
            "invocationId": invocation_id,
            "payload": {"asyncHostMediated": true}
        })
        .to_string();
        let component =
            host_operation_component(HOST_OPERATIONS_IMPORT, &host_request, &lifecycle_response);
        let runtime = AsyncComponentRuntime::with_host_handler(
            &component,
            SandboxLimits::default(),
            move |operation: ExtensionHostOperation| async move {
                Ok(ExtensionHostOperationResponse {
                    schema: hsm_api_contract::extension::EXTENSION_HOST_OPERATION_RESPONSE_SCHEMA
                        .into(),
                    request_id: operation.request_id(),
                    accepted: true,
                    result: serde_json::json!({"value": {"status": "cached"}}),
                    error: None,
                })
            },
        )
        .unwrap();
        let mut request = invocation_request(invocation_id);
        request.request_id = lifecycle_request_id;
        let response = runtime.invoke_async(1, &request).await.unwrap();
        assert_eq!(response.payload["asyncHostMediated"], true);
    }

    #[tokio::test]
    async fn exact_cancel_interrupts_an_in_flight_async_host_operation() {
        use std::{sync::Arc, time::Instant};

        let invocation_id = Uuid::new_v4();
        let request_id = Uuid::new_v4();
        let host_request = serde_json::json!({
            "operation": "state_get",
            "schema": "hsm.extension.host_operation.v1",
            "requestId": Uuid::new_v4(),
            "namespace": "cache",
            "stateKey": "customer_42"
        })
        .to_string();
        let lifecycle_response = serde_json::json!({
            "schema": hsm_extension_sdk::EXTENSION_LIFECYCLE_SCHEMA,
            "requestId": request_id,
            "method": "invoke",
            "accepted": true,
            "terminal": false,
            "invocationId": invocation_id,
            "payload": null
        })
        .to_string();
        let component =
            host_operation_component(HOST_OPERATIONS_IMPORT, &host_request, &lifecycle_response);
        let runtime = Arc::new(
            AsyncComponentRuntime::with_host_handler(
                &component,
                SandboxLimits {
                    max_wall_time: Duration::from_secs(5),
                    ..SandboxLimits::default()
                },
                |_operation: ExtensionHostOperation| async move {
                    std::future::pending::<Result<ExtensionHostOperationResponse, String>>().await
                },
            )
            .unwrap(),
        );
        let mut request = invocation_request(invocation_id);
        request.request_id = request_id;
        let attempt_runtime = Arc::clone(&runtime);
        let attempt = tokio::spawn(async move { attempt_runtime.invoke_async(1, &request).await });
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if runtime.is_active(1, invocation_id) {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("async invocation did not become active");
        let cancel_started = Instant::now();
        assert!(runtime.cancel(1, invocation_id));
        let result = tokio::time::timeout(Duration::from_secs(1), attempt)
            .await
            .expect("cancelled host future did not stop promptly")
            .unwrap();
        assert!(result.is_err());
        assert!(cancel_started.elapsed() < Duration::from_secs(1));
        assert!(!runtime.cancel(1, invocation_id));
    }

    #[tokio::test]
    async fn stale_async_cancel_cannot_interrupt_a_later_host_operation() {
        use std::sync::Arc;

        fn request_and_response(invocation_id: Uuid) -> (String, ExtensionLifecycleRequest) {
            let request_id = Uuid::new_v4();
            let response = serde_json::json!({
                "schema": hsm_extension_sdk::EXTENSION_LIFECYCLE_SCHEMA,
                "requestId": request_id,
                "method": "invoke",
                "accepted": true,
                "terminal": false,
                "invocationId": invocation_id,
                "payload": null
            })
            .to_string();
            let mut request = invocation_request(invocation_id);
            request.request_id = request_id;
            (response, request)
        }

        let invocation_a = Uuid::new_v4();
        let invocation_b = Uuid::new_v4();
        let (response_a, request_a) = request_and_response(invocation_a);
        let (_response_b, request_b) = request_and_response(invocation_b);
        let host_request = serde_json::json!({
            "operation": "state_get",
            "schema": "hsm.extension.host_operation.v1",
            "requestId": Uuid::new_v4(),
            "namespace": "cache",
            "stateKey": "customer_42"
        })
        .to_string();
        let component =
            host_operation_component(HOST_OPERATIONS_IMPORT, &host_request, &response_a);
        let runtime = Arc::new(
            AsyncComponentRuntime::with_host_handler(
                &component,
                SandboxLimits {
                    max_wall_time: Duration::from_secs(5),
                    ..SandboxLimits::default()
                },
                |_operation: ExtensionHostOperation| async move {
                    std::future::pending::<Result<ExtensionHostOperationResponse, String>>().await
                },
            )
            .unwrap(),
        );

        let attempt_a_runtime = Arc::clone(&runtime);
        let attempt_a =
            tokio::spawn(async move { attempt_a_runtime.invoke_async(1, &request_a).await });
        tokio::time::timeout(Duration::from_secs(2), async {
            while !runtime.is_active(1, invocation_a) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(runtime.cancel(1, invocation_a));
        assert!(attempt_a.await.unwrap().is_err());

        let attempt_b_runtime = Arc::clone(&runtime);
        let attempt_b =
            tokio::spawn(async move { attempt_b_runtime.invoke_async(2, &request_b).await });
        tokio::time::timeout(Duration::from_secs(2), async {
            while !runtime.is_active(2, invocation_b) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(!runtime.cancel(1, invocation_a));
        tokio::task::yield_now().await;
        assert!(runtime.is_active(2, invocation_b));
        assert!(runtime.cancel(2, invocation_b));
        assert!(attempt_b.await.unwrap().is_err());
    }
}
