//! Python shell over [`BindingSession`] (feature `python`).
//!
//! Mechanical by design: this module maps names and error types and does
//! nothing else. Turn ordering, the event sequence, and lifecycle ownership all
//! stay in the kernel, so a Python embedder gets exactly what a Rust embedder
//! gets.
//!
//! # GIL discipline
//!
//! Two rules make the callback path safe, and both are load-bearing:
//!
//! - `prompt` and `poll_event` block a Rust thread, so they release the GIL for
//!   the duration ([`Python::detach`]). Without that, the worker thread could
//!   never attach to run the callback and the first prompt would deadlock.
//! - The callback re-attaches ([`Python::attach`]) because the driver invokes
//!   it on a blocking-pool thread that holds no interpreter state.
//!
//! A Python exception raised inside the callback is converted to a turn failure
//! rather than unwinding through Rust: it becomes `turn_failed`, carrying the
//! exception text, and the session stays usable.

use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyString;

use crate::{BindingError, BindingPoll, BindingSession};

/// Maps a binding error onto a Python exception, preserving the stable code.
///
/// The code is attached as an argument so callers can branch on it without
/// parsing the message: `except RuntimeError as e: e.args[1] == "cancelled"`.
fn to_py_error(error: &BindingError) -> PyErr {
    let payload = (error.to_string(), error.code());
    match error {
        BindingError::Agent(hsm_agent_core::AgentError::EmptyPrompt) => {
            PyValueError::new_err(payload)
        }
        _ => PyRuntimeError::new_err(payload),
    }
}

/// A synchronous agent session driven by a Python callable.
#[pyclass(name = "AgentSession", module = "hsm_agent", frozen)]
pub struct PyAgentSession {
    session: BindingSession,
}

#[pymethods]
impl PyAgentSession {
    /// Builds a session whose turns are executed by `callback`.
    ///
    /// `callback` takes the instruction string and returns the final message.
    #[new]
    fn new(callback: Py<PyAny>) -> PyResult<Self> {
        let session = BindingSession::with_callback(move |instruction| {
            Python::attach(|py| {
                callback
                    .call1(py, (instruction,))
                    .and_then(|value| value.extract::<String>(py))
                    .map_err(|error| error.to_string())
            })
        })
        .map_err(|error| to_py_error(&error))?;
        Ok(Self { session })
    }

    /// Runs one prompt to completion and returns the final message.
    fn prompt(&self, py: Python<'_>, instruction: &str) -> PyResult<String> {
        py.detach(|| self.session.prompt(instruction))
            .map_err(|error| to_py_error(&error))
    }

    /// Polls the ordered event stream, waiting at most `timeout_ms`.
    ///
    /// Returns the JSON-encoded event, or `None` on timeout. Use
    /// [`Self::poll_event_status`] when a closed stream must be distinguished
    /// from an idle one.
    #[pyo3(signature = (timeout_ms = 100))]
    fn poll_event(&self, py: Python<'_>, timeout_ms: u64) -> PyResult<Option<String>> {
        match py
            .detach(|| self.session.poll_event(timeout_ms))
            .map_err(|error| to_py_error(&error))?
        {
            BindingPoll::Event(encoded) => Ok(Some(encoded)),
            BindingPoll::Ended | BindingPoll::TimedOut => Ok(None),
        }
    }

    /// Polls and returns `(status, event_or_none)`.
    ///
    /// `status` is one of `"event"`, `"ended"`, `"timed_out"`. A caller that
    /// loops until the stream closes must use this rather than
    /// [`Self::poll_event`], which reports idle and closed identically.
    #[pyo3(signature = (timeout_ms = 100))]
    fn poll_event_status(
        &self,
        py: Python<'_>,
        timeout_ms: u64,
    ) -> PyResult<(String, Option<String>)> {
        let poll = py
            .detach(|| self.session.poll_event(timeout_ms))
            .map_err(|error| to_py_error(&error))?;
        let status = poll.status().to_owned();
        Ok(match poll {
            BindingPoll::Event(encoded) => (status, Some(encoded)),
            BindingPoll::Ended | BindingPoll::TimedOut => (status, None),
        })
    }
}

/// The `hsm_agent` extension module.
///
/// # Errors
///
/// Propagates pyo3 registration failures.
#[pymodule]
pub fn hsm_agent(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_class::<PyAgentSession>()?;
    module.add("__doc__", PyString::new(module.py(), MODULE_DOC))?;
    Ok(())
}

const MODULE_DOC: &str =
    "Thin Python adapter over the Company OS agent kernel. AgentSession(callback) \
     runs turns through the same driver an embedded Rust caller uses; events are \
     JSON strings with the kernel's own wire contract.";

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a session from a Python lambda, exercising the real callback path.
    fn session_from(py: Python<'_>, source: &str) -> PyAgentSession {
        let callback = py
            .eval(&std::ffi::CString::new(source).unwrap(), None, None)
            .expect("callable")
            .unbind();
        PyAgentSession::new(callback).expect("session")
    }

    #[test]
    fn a_python_callable_drives_the_turn() {
        Python::initialize();
        Python::attach(|py| {
            let session = session_from(py, "lambda i: 'py:' + i");
            // The GIL is held here; if `prompt` did not release it the worker
            // thread could never attach and this would hang rather than fail.
            assert_eq!(session.prompt(py, "hello").unwrap(), "py:hello");
            assert_eq!(session.prompt(py, "again").unwrap(), "py:again");
        });
    }

    #[test]
    fn a_python_exception_becomes_a_turn_failure_not_an_unwind() {
        Python::initialize();
        Python::attach(|py| {
            let session = session_from(py, "lambda i: (_ for _ in ()).throw(ValueError('nope'))");
            let error = session.prompt(py, "go").expect_err("must fail");
            assert!(error.to_string().contains("nope"), "got {error}");
            // Still usable: one bad turn does not poison the session.
            let ok = session_from(py, "lambda i: 'recovered'");
            assert_eq!(ok.prompt(py, "next").unwrap(), "recovered");
        });
    }

    #[test]
    fn a_non_string_return_is_a_turn_failure() {
        Python::initialize();
        Python::attach(|py| {
            let session = session_from(py, "lambda i: 42");
            assert!(session.prompt(py, "go").is_err());
        });
    }

    #[test]
    fn events_reach_python_as_the_kernels_own_json() {
        Python::initialize();
        Python::attach(|py| {
            let session = session_from(py, "lambda i: 'py:' + i");
            session.prompt(py, "go").unwrap();
            let encoded = session
                .poll_event(py, 200)
                .unwrap()
                .expect("an event is pending");
            let event: serde_json::Value = serde_json::from_str(&encoded).unwrap();
            assert_eq!(event["type"], "run.started");
            assert_eq!(event["protocol_version"], 1);
        });
    }

    #[test]
    fn poll_status_lets_python_tell_idle_from_closed() {
        Python::initialize();
        Python::attach(|py| {
            let session = session_from(py, "lambda i: 'py:' + i");
            let (status, event) = session.poll_event_status(py, 20).unwrap();
            assert_eq!(status, "timed_out");
            assert!(event.is_none());
            session.prompt(py, "go").unwrap();
            let (status, event) = session.poll_event_status(py, 200).unwrap();
            assert_eq!(status, "event");
            assert!(event.is_some());
        });
    }

    #[test]
    fn an_empty_prompt_raises_value_error_with_its_code() {
        Python::initialize();
        Python::attach(|py| {
            let session = session_from(py, "lambda i: i");
            let error = session.prompt(py, "").expect_err("must fail");
            assert!(error.is_instance_of::<PyValueError>(py));
            // The stable code travels as the second exception argument, so a
            // Python caller can branch on `e.args[1]` without parsing prose.
            let args: (String, String) = error
                .value(py)
                .getattr("args")
                .expect("args")
                .extract()
                .expect("(message, code)");
            assert_eq!(args.1, "empty_prompt");
        });
    }
}
