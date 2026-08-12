//! Opt-in, zero-ambient-authority WebAssembly Component execution.
//!
//! This first governed slice deliberately links no WASI or host interfaces.
//! Components may perform pure computation over the canonical lifecycle JSON
//! envelope. Every import therefore fails closed during admission.

use hsm_extension_sdk::{
    ExtensionLifecycleRequest, ExtensionLifecycleResponse, MAX_LIFECYCLE_FRAME_BYTES,
};
use std::{sync::Mutex, time::Duration};
use uuid::Uuid;
use wasmtime::component::{Component, Linker};
use wasmtime::{Config, Engine, Store, StoreLimits, StoreLimitsBuilder};

pub const DEFAULT_MAX_FUEL: u64 = 10_000_000;
pub const DEFAULT_MAX_MEMORY_BYTES: usize = 64 * 1024 * 1024;
pub const DEFAULT_MAX_TABLE_ELEMENTS: usize = 10_000;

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
}

pub struct ComponentRuntime {
    engine: Engine,
    component: Component,
    limits: SandboxLimits,
    invocation: Mutex<()>,
    invocation_state: Mutex<InvocationState>,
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
        if !imports.is_empty() {
            return Err(format!(
                "component imports are not permitted: {}",
                imports.join(", ")
            ));
        }
        Ok(Self {
            engine,
            component,
            limits,
            invocation: Mutex::new(()),
            invocation_state: Mutex::new(InvocationState::default()),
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
        let mut store = Store::new(&self.engine, StoreState { limits });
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
            // No WASI or host functions are linked. Any ambient import is refused.
            let linker = Linker::<StoreState>::new(&self.engine);
            let instance = linker
                .instantiate(&mut store, &self.component)
                .map_err(|error| format!("component imports are not permitted: {error}"))?;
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
        assert!(runtime
            .invoke(1, &health_request())
            .unwrap_err()
            .contains("does not correlate"));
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
        assert!(runtime
            .invoke(1, &health_request())
            .unwrap_err()
            .contains("trapped"));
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
}
