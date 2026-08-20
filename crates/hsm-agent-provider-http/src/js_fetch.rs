use std::time::Duration;

use futures_channel::{mpsc, oneshot};
use futures_util::{future::Either, SinkExt, StreamExt};
use js_sys::{Array, Function, Object, Promise, Reflect, Uint8Array};
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use wasm_bindgen_futures::{spawn_local, JsFuture};

use crate::{
    HttpChunkFuture, HttpDispatchError, HttpDispatchFuture, HttpRequest, HttpResponse,
    StreamingHttpBody, StreamingHttpTransport,
};

/// Browser/Node adapter that delegates DNS, sockets, pooling, and TLS to the
/// JavaScript host's `globalThis.fetch()` implementation.
#[derive(Clone, Copy, Debug, Default)]
pub struct JsFetchTransport;

impl StreamingHttpTransport for JsFetchTransport {
    fn dispatch(&self, request: HttpRequest) -> HttpDispatchFuture {
        let (response_tx, response_rx) = oneshot::channel();
        let (body_tx, body_rx) = mpsc::channel(1);
        let (body_cancel_tx, body_cancel_rx) = oneshot::channel();

        spawn_local(async move {
            dispatch_fetch(
                request,
                response_tx,
                body_tx,
                body_rx,
                body_cancel_tx,
                body_cancel_rx,
            )
            .await;
        });

        Box::pin(async move {
            response_rx.await.unwrap_or_else(|_| {
                Err(HttpDispatchError::ambiguous(
                    "JavaScript Fetch task ended before returning response metadata",
                ))
            })
        })
    }
}

type ResponseSender = oneshot::Sender<Result<HttpResponse, HttpDispatchError>>;

async fn dispatch_fetch(
    request: HttpRequest,
    response_tx: ResponseSender,
    body_tx: mpsc::Sender<Result<Vec<u8>, String>>,
    body_rx: mpsc::Receiver<Result<Vec<u8>, String>>,
    body_cancel_tx: oneshot::Sender<()>,
    body_cancel_rx: oneshot::Receiver<()>,
) {
    let start = match start_fetch(&request).await {
        Ok(start) => start,
        Err(error) => {
            let _ = response_tx.send(Err(error));
            return;
        }
    };
    let parts = match response_parts(&start.response) {
        Ok(parts) => parts,
        Err(error) => {
            abort(&start.controller);
            let _ = response_tx.send(Err(error));
            return;
        }
    };
    let response = HttpResponse::new(
        parts.status,
        parts.content_length,
        parts.headers,
        Box::new(ChannelBody {
            receiver: body_rx,
            cancel: Some(body_cancel_tx),
        }),
    );
    if response_tx.send(Ok(response)).is_err() {
        abort(&start.controller);
        return;
    }

    if let Some(reader) = parts.reader {
        stream_body(reader, start.controller, body_tx, body_cancel_rx).await;
    }
    drop(start.timeout);
}

struct FetchStart {
    response: JsValue,
    controller: Object,
    timeout: HostTimeout,
}

async fn start_fetch(request: &HttpRequest) -> Result<FetchStart, HttpDispatchError> {
    let global = js_sys::global();
    let fetch = global_function(&global, "fetch")?;
    let controller = construct_global(&global, "AbortController")?;
    let signal = Reflect::get(&controller, &JsValue::from_str("signal"))
        .map_err(|error| predispatch_js_error("AbortController.signal", error))?;
    let init = fetch_init(request, &signal)?;
    let timeout = HostTimeout::new(&global, &controller, request.timeout)?;

    // After this call the host may have dispatched bytes. Every subsequent
    // failure is therefore ambiguous, including browser CORS and DNS errors.
    let promise = fetch
        .call2(&global, &JsValue::from_str(&request.endpoint), &init)
        .map_err(|error| {
            HttpDispatchError::ambiguous(format!(
                "globalThis.fetch() rejected the request: {}",
                js_error(error)
            ))
        })?
        .dyn_into::<Promise>()
        .map_err(|error| {
            HttpDispatchError::ambiguous(format!(
                "globalThis.fetch() did not return a Promise: {}",
                js_error(error)
            ))
        })?;
    let response = JsFuture::from(promise).await.map_err(|error| {
        HttpDispatchError::ambiguous(format!(
            "globalThis.fetch() outcome is unknown: {}",
            js_error(error)
        ))
    })?;
    Ok(FetchStart {
        response,
        controller,
        timeout,
    })
}

struct ResponseParts {
    status: u16,
    content_length: Option<u64>,
    headers: Vec<(String, String)>,
    reader: Option<JsValue>,
}

fn response_parts(response: &JsValue) -> Result<ResponseParts, HttpDispatchError> {
    let status = response_status(response)?;
    let content_length =
        response_header(response, "content-length").and_then(|value| value.parse::<u64>().ok());
    let headers = ["content-type", "retry-after"]
        .into_iter()
        .filter_map(|name| response_header(response, name).map(|value| (name.into(), value)))
        .collect();
    let body = Reflect::get(response, &JsValue::from_str("body")).map_err(|error| {
        HttpDispatchError::ambiguous(format!(
            "Fetch response body was inaccessible: {}",
            js_error(error)
        ))
    })?;
    let reader = if body.is_null() || body.is_undefined() {
        None
    } else {
        Some(call_method0(&body, "getReader").map_err(|error| {
            HttpDispatchError::ambiguous(format!(
                "Fetch response body is not a readable stream: {}",
                js_error(error)
            ))
        })?)
    };
    Ok(ResponseParts {
        status,
        content_length,
        headers,
        reader,
    })
}

fn fetch_init(request: &HttpRequest, signal: &JsValue) -> Result<JsValue, HttpDispatchError> {
    let init = Object::new();
    set(&init, "method", &JsValue::from_str("POST"))?;
    set(&init, "redirect", &JsValue::from_str("error"))?;
    set(&init, "credentials", &JsValue::from_str("omit"))?;
    set(&init, "signal", signal)?;

    let headers = Array::new();
    for (name, value) in &request.headers {
        let pair = Array::new();
        pair.push(&JsValue::from_str(name));
        pair.push(&JsValue::from_str(value));
        headers.push(&pair);
    }
    set(&init, "headers", &headers)?;
    let body = Uint8Array::from(request.body.as_slice());
    set(&init, "body", &body)?;
    Ok(init.into())
}

fn set(target: &Object, name: &str, value: &JsValue) -> Result<(), HttpDispatchError> {
    Reflect::set(target, &JsValue::from_str(name), value)
        .map(|_| ())
        .map_err(|error| predispatch_js_error(name, error))
}

fn global_function(global: &JsValue, name: &str) -> Result<Function, HttpDispatchError> {
    Reflect::get(global, &JsValue::from_str(name))
        .map_err(|error| predispatch_js_error(name, error))?
        .dyn_into::<Function>()
        .map_err(|_| {
            HttpDispatchError::not_dispatched(format!(
                "JavaScript host does not provide globalThis.{name}()"
            ))
        })
}

fn construct_global(global: &JsValue, name: &str) -> Result<Object, HttpDispatchError> {
    let constructor = global_function(global, name)?;
    Reflect::construct(&constructor, &Array::new())
        .map_err(|error| predispatch_js_error(name, error))
        .and_then(|value| {
            value
                .dyn_into::<Object>()
                .map_err(|error| predispatch_js_error(&format!("{name} construction"), error))
        })
}

fn response_status(response: &JsValue) -> Result<u16, HttpDispatchError> {
    let status = Reflect::get(response, &JsValue::from_str("status"))
        .map_err(|error| HttpDispatchError::ambiguous(js_error(error)))?
        .as_f64()
        .filter(|status| status.fract() == 0.0 && (100.0..=599.0).contains(status))
        .map(|status| status as u16)
        .ok_or_else(|| HttpDispatchError::ambiguous("Fetch response has an invalid status"))?;
    Ok(status)
}

fn response_header(response: &JsValue, name: &str) -> Option<String> {
    let headers = Reflect::get(response, &JsValue::from_str("headers")).ok()?;
    let value = call_method1(&headers, "get", &JsValue::from_str(name)).ok()?;
    value.as_string()
}

async fn stream_body(
    reader: JsValue,
    controller: Object,
    mut sender: mpsc::Sender<Result<Vec<u8>, String>>,
    cancel: oneshot::Receiver<()>,
) {
    let mut cancel = Box::pin(cancel);
    loop {
        let read = Box::pin(read_chunk(&reader));
        match futures_util::future::select(read, cancel).await {
            Either::Left((result, pending_cancel)) => {
                cancel = pending_cancel;
                match result {
                    Ok(Some(chunk)) => {
                        if sender.send(Ok(chunk)).await.is_err() {
                            abort(&controller);
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(error) => {
                        let _ = sender.send(Err(error)).await;
                        break;
                    }
                }
            }
            Either::Right((_cancelled, _pending_read)) => {
                abort(&controller);
                break;
            }
        }
    }
}

async fn read_chunk(reader: &JsValue) -> Result<Option<Vec<u8>>, String> {
    let promise = call_method0(reader, "read")
        .and_then(|value| value.dyn_into::<Promise>())
        .map_err(js_error)?;
    let result = JsFuture::from(promise).await.map_err(js_error)?;
    if Reflect::get(&result, &JsValue::from_str("done"))
        .ok()
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
    {
        return Ok(None);
    }
    let value = Reflect::get(&result, &JsValue::from_str("value")).map_err(js_error)?;
    let bytes = Uint8Array::new(&value);
    let mut chunk = vec![0; bytes.length() as usize];
    bytes.copy_to(&mut chunk);
    Ok(Some(chunk))
}

fn call_method0(target: &JsValue, name: &str) -> Result<JsValue, JsValue> {
    Reflect::get(target, &JsValue::from_str(name))?
        .dyn_into::<Function>()?
        .call0(target)
}

fn call_method1(target: &JsValue, name: &str, argument: &JsValue) -> Result<JsValue, JsValue> {
    Reflect::get(target, &JsValue::from_str(name))?
        .dyn_into::<Function>()?
        .call1(target, argument)
}

fn abort(controller: &Object) {
    let _ = call_method0(controller, "abort");
}

struct HostTimeout {
    global: JsValue,
    token: JsValue,
    _callback: Closure<dyn FnMut()>,
}

impl HostTimeout {
    fn new(
        global: &JsValue,
        controller: &Object,
        duration: Duration,
    ) -> Result<Self, HttpDispatchError> {
        let set_timeout = global_function(global, "setTimeout")?;
        let timeout_ms = duration.as_millis().min(i32::MAX as u128) as i32;
        let controller = controller.clone();
        let callback = Closure::wrap(Box::new(move || abort(&controller)) as Box<dyn FnMut()>);
        let token = set_timeout
            .call2(
                global,
                callback.as_ref().unchecked_ref(),
                &JsValue::from_f64(f64::from(timeout_ms)),
            )
            .map_err(|error| predispatch_js_error("setTimeout", error))?;
        Ok(Self {
            global: global.clone(),
            token,
            _callback: callback,
        })
    }
}

impl Drop for HostTimeout {
    fn drop(&mut self) {
        if let Ok(clear_timeout) = global_function(&self.global, "clearTimeout") {
            let _ = clear_timeout.call1(&self.global, &self.token);
        }
    }
}

struct ChannelBody {
    receiver: mpsc::Receiver<Result<Vec<u8>, String>>,
    cancel: Option<oneshot::Sender<()>>,
}

impl StreamingHttpBody for ChannelBody {
    fn next_chunk(&mut self) -> HttpChunkFuture<'_> {
        Box::pin(async move { self.receiver.next().await.transpose() })
    }
}

impl Drop for ChannelBody {
    fn drop(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            let _ = cancel.send(());
        }
    }
}

fn predispatch_js_error(context: &str, error: JsValue) -> HttpDispatchError {
    HttpDispatchError::not_dispatched(format!(
        "JavaScript Fetch setup failed at {context}: {}",
        js_error(error)
    ))
}

fn js_error(error: JsValue) -> String {
    error.as_string().unwrap_or_else(|| format!("{error:?}"))
}
