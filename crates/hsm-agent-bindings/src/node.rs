//! Node addon over [`BindingSession`] (feature `node`).
//!
//! Like the Python shell, this maps names and error types and adds no
//! orchestration. Unlike the Python shell, it cannot be synchronous, and the
//! reason is worth stating because it is the whole design:
//!
//! # Why `prompt` returns a Promise
//!
//! Python lets a Rust worker thread take the GIL and call back into the
//! interpreter, so a blocking `prompt` works. JavaScript has no equivalent: a
//! JS function may only be invoked on the thread that owns its isolate, which
//! is reached asynchronously through a `ThreadsafeFunction`. If `prompt`
//! blocked Node's main thread while the kernel waited on the turn callback, the
//! main thread could never service that callback and the two would deadlock —
//! permanently, on the very first turn.
//!
//! So the shape is forced: `prompt` is `async`, the kernel's blocking wait runs
//! on a worker, and the JS main thread stays free to run the turn body. The
//! callback bridge then blocks *that worker* until JS replies, which is safe
//! precisely because it is not the main thread.

use std::sync::{mpsc, Arc};

use napi::bindgen_prelude::*;
use napi::threadsafe_function::{
    ErrorStrategy, ThreadSafeCallContext, ThreadsafeFunction, ThreadsafeFunctionCallMode,
};
use napi::JsFunction;
use napi_derive::napi;

use crate::{BindingError, BindingPoll, BindingSession};

fn to_napi_error(error: &BindingError) -> Error {
    // The stable code travels as the error message prefix so a JS caller can
    // branch on it without parsing prose: `e.message.startsWith("cancelled:")`.
    Error::new(Status::GenericFailure, format!("{}: {error}", error.code()))
}

/// A Company OS agent session driven by a JavaScript callback.
///
/// Held behind an `Arc` because every method hands the session to a blocking
/// worker (see [`Self::prompt`]).
#[napi(js_name = "AgentSession")]
pub struct JsAgentSession {
    session: Arc<BindingSession>,
}

#[napi]
impl JsAgentSession {
    /// Builds a session whose turns are executed by `callback`.
    ///
    /// `callback` receives the instruction string and returns the final
    /// message. It runs on the Node main thread, never on a Rust thread.
    #[napi(constructor)]
    pub fn new(env: Env, callback: JsFunction) -> Result<Self> {
        // The mapping closure only turns the instruction into JS arguments;
        // napi invokes the user's function itself and hands the return value
        // to the per-call closure below.
        let mut tsfn: ThreadsafeFunction<String, ErrorStrategy::Fatal> = callback
            .create_threadsafe_function(0, |ctx: ThreadSafeCallContext<String>| {
                Ok(vec![ctx.env.create_string(&ctx.value)?])
            })?;

        // A live ThreadsafeFunction is a libuv handle, so by default holding one
        // keeps Node's event loop alive and a consumer that opens a session
        // never exits — the process just hangs after the last await.
        // `node-smoke.mjs` never saw this because it ends in `process.exit`.
        //
        // Unref-ing means the session alone does not pin the process. It stays
        // fully callable: an in-flight `prompt` is backed by napi async work,
        // which refs the loop for as long as that turn is running, so the
        // process cannot exit out from under a turn in progress.
        //
        // Deliberately NOT done by handing out a `close()` that aborts a cloned
        // handle: cloning the function while the original moves into the turn
        // closure below crashes the process during construction.
        tsfn.unref(&env)?;

        let session = BindingSession::with_callback(move |instruction| {
            // Rendezvous for exactly one turn: the kernel runs turns strictly
            // in order, so a single-slot channel is the whole synchronisation.
            // This blocks a worker thread, never the JS main thread — which is
            // the invariant that keeps the callback serviceable.
            let (reply, wait) = mpsc::sync_channel::<String>(1);
            let status = tsfn.call_with_return_value(
                instruction,
                ThreadsafeFunctionCallMode::Blocking,
                move |returned: String| {
                    // A closed channel means the waiting turn gave up; dropping
                    // the reply is correct, not an error.
                    drop(reply.send(returned));
                    Ok(())
                },
            );
            if status != Status::Ok {
                return Err(format!(
                    "could not reach the JavaScript turn callback: {status}"
                ));
            }
            let returned = wait.recv().map_err(|_| {
                // The isolate went away without replying, so the per-call
                // closure never ran. This turn has no result and must fail
                // rather than hang.
                "the JavaScript turn callback did not return a value".to_owned()
            })?;
            decode_turn_envelope(&returned)
        })
        .map_err(|error| to_napi_error(&error))?;

        Ok(Self {
            session: Arc::new(session),
        })
    }

    /// Runs one prompt to completion and resolves with the final message.
    ///
    /// Two separate reasons this cannot be a plain synchronous call, both
    /// found the hard way:
    ///
    /// 1. Blocking the JS main thread would deadlock against the turn callback
    ///    (module docs).
    /// 2. `async fn` here runs on napi's own tokio runtime, and the kernel's
    ///    blocking wait calls `block_on`. Nesting those panics with "Cannot
    ///    start a runtime from within a runtime". So the blocking wait is
    ///    handed to a blocking worker rather than run inline.
    #[napi]
    pub async fn prompt(&self, instruction: String) -> Result<String> {
        let session = Arc::clone(&self.session);
        blocking(move || {
            session
                .prompt(&instruction)
                .map_err(|error| to_napi_error(&error))
        })
        .await
    }

    /// Polls the ordered event stream, waiting at most `timeout_ms`.
    ///
    /// Resolves to the JSON-encoded event, or `null` on timeout or end of
    /// stream. Use [`Self::poll_event_status`] when those must be told apart.
    #[napi]
    pub async fn poll_event(&self, timeout_ms: Option<u32>) -> Result<Option<String>> {
        let session = Arc::clone(&self.session);
        let timeout = u64::from(timeout_ms.unwrap_or(100));
        blocking(move || {
            match session
                .poll_event(timeout)
                .map_err(|error| to_napi_error(&error))?
            {
                BindingPoll::Event(encoded) => Ok(Some(encoded)),
                BindingPoll::Ended | BindingPoll::TimedOut => Ok(None),
            }
        })
        .await
    }

    /// Polls and reports the outcome explicitly.
    ///
    /// `status` is one of `"event"`, `"ended"`, `"timed_out"`. A caller looping
    /// until the stream closes must use this: [`Self::poll_event`] reports idle
    /// and closed identically, so looping on it never terminates.
    #[napi]
    pub async fn poll_event_status(&self, timeout_ms: Option<u32>) -> Result<JsPollOutcome> {
        let session = Arc::clone(&self.session);
        let timeout = u64::from(timeout_ms.unwrap_or(100));
        blocking(move || {
            let poll = session
                .poll_event(timeout)
                .map_err(|error| to_napi_error(&error))?;
            let status = poll.status().to_owned();
            Ok(match poll {
                BindingPoll::Event(encoded) => JsPollOutcome {
                    status,
                    event: Some(encoded),
                },
                BindingPoll::Ended | BindingPoll::TimedOut => JsPollOutcome {
                    status,
                    event: None,
                },
            })
        })
        .await
    }
}

/// Decodes what the JS turn callback returned.
///
/// # Why there is an envelope at all
///
/// napi 2's threadsafe-function return path converts the JS value on the JS
/// thread. If the callback *threw*, an exception is pending, the conversion
/// fails, and napi calls `FATAL ERROR` — which aborts the whole Node process.
/// A user callback that throws must fail one turn, not kill the host, so the
/// exception has to be caught on the JS side before it ever reaches napi.
///
/// The `index.mjs` wrapper does that catching and hands back
/// `{"ok":true,"value":…}` or `{"ok":false,"error":…}`. A bare string is still
/// accepted so a caller driving the native class directly (and accepting the
/// throw-aborts-the-process caveat) keeps working.
fn decode_turn_envelope(returned: &str) -> std::result::Result<String, String> {
    let Ok(envelope) = serde_json::from_str::<serde_json::Value>(returned) else {
        return Ok(returned.to_owned());
    };
    match envelope.get("ok").and_then(serde_json::Value::as_bool) {
        Some(true) => Ok(envelope
            .get("value")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned()),
        Some(false) => Err(envelope
            .get("error")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("the JavaScript turn callback threw")
            .to_owned()),
        // Valid JSON that is not an envelope is just a value the callback
        // happened to return, e.g. a bare quoted string or a number.
        None => Ok(returned.to_owned()),
    }
}

/// Runs a blocking kernel call off the async runtime's worker threads.
///
/// Every method routes through here; doing it inline is the runtime-nesting
/// panic described on [`JsAgentSession::prompt`].
async fn blocking<T, F>(work: F) -> Result<T>
where
    F: FnOnce() -> Result<T> + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| Error::new(Status::GenericFailure, format!("turn task failed: {error}")))?
}

/// One poll result, with idle and closed distinguishable.
#[napi(object)]
pub struct JsPollOutcome {
    pub status: String,
    pub event: Option<String>,
}
