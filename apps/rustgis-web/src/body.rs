//! Bounded decoded Fetch bodies, shared with the real-browser regression fixture.
use wasm_bindgen::JsCast as _;

#[derive(Debug, PartialEq)]
pub(crate) enum Error {
    Range,
    TooLarge(u64),
    HeaderTooLarge(u64),
    Stalled,
    Read(String),
}

impl Error {
    /// A refused header retains whole-file fallback for an ignored prefix that fits the budget,
    /// or a suffix (its existing behavior). A prefix larger than the budget stays a budget error.
    /// Streamed bodies still stop at the budget; this only classifies an early header refusal.
    pub(crate) fn for_range(self, max: u64, whole_len: Option<u64>, whole_tail: Option<u64>) -> Self {
        match self {
            Self::HeaderTooLarge(_) if whole_tail.is_some() || whole_len.is_some_and(|n| n <= max) => Self::Range,
            other => other,
        }
    }
}

thread_local! {
    // One handler for every refusal, without a Rust task retained by a never-settling promise.
    static IGNORE_CANCEL: wasm_bindgen::closure::Closure<dyn FnMut(wasm_bindgen::JsValue)> =
        wasm_bindgen::closure::Closure::new(|_| {});
}

/// Request cancellation without waiting for a stream's underlying source to settle. Consume a
/// rejection too: cancellation is best effort, and must not mask the original refusal or hang it.
pub(crate) fn cancel(promise: js_sys::Promise) {
    IGNORE_CANCEL.with(|ignore| {
        let _ = promise.catch(ignore);
    });
}

/// How long a tile or document fetch may go without anything coming in: the answer's headers,
/// or the next part of its body. A slow but steady answer is never cut off; one that stalls is
/// given up, so it doesn't stay under way forever, holding its server's place in the queue.
/// So are a picture the pop-up fetches and the parts of a file read in place. Whole downloads
/// the user asked for have none (`cache::gives_up_when_stalled`).
pub(crate) const STALL_MS: i32 = 30_000;

/// What a step of a fetch waits for, or `None` once it has gone `ms` with nothing (the
/// fetch is then aborted through `abort`).
pub(crate) async fn unless_stalled(
    step: js_sys::Promise,
    abort: Option<&web_sys::AbortController>,
    ms: i32,
) -> Option<Result<wasm_bindgen::JsValue, wasm_bindgen::JsValue>> {
    let Some(abort) = abort else { return Some(wasm_bindgen_futures::JsFuture::from(step).await) };
    let stalled = wasm_bindgen::JsValue::from_str("rustgis-stalled");
    let marker = stalled.clone();
    let handle = std::cell::Cell::new(None);
    let timer = js_sys::Promise::new(&mut |resolve, _| {
        if let Some(w) = web_sys::window() {
            handle.set(w.set_timeout_with_callback_and_timeout_and_arguments_1(&resolve, ms, &marker).ok());
        }
    });
    let raced = wasm_bindgen_futures::JsFuture::from(js_sys::Promise::race(&js_sys::Array::of2(&step, &timer))).await;
    // Answered in time: the timer goes, rather than one waiting out every step of every fetch.
    if let (Some(w), Some(h)) = (web_sys::window(), handle.get()) {
        w.clear_timeout_with_handle(h);
    }
    if raced.as_ref().is_ok_and(|v| *v == stalled) {
        abort.abort();
        return None;
    }
    Some(raced)
}

pub(crate) async fn read(
    resp: &web_sys::Response,
    max: u64,
    whole_len: Option<u64>,
    abort: Option<&web_sys::AbortController>,
    err: impl Fn(wasm_bindgen::JsValue) -> String,
) -> Result<Vec<u8>, Error> {
    // Content-Length can describe the encoded wire body while Fetch yields decoded chunks.
    // CORS can hide Content-Encoding, so even its absence cannot prove these lengths match.
    // Keep the overall header budget, but enforce a range only against decoded stream bytes.
    let len = resp.headers().get("content-length").ok().flatten().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    if len > max {
        if let Some(body) = resp.body() {
            cancel(body.cancel());
        }
        return Err(Error::HeaderTooLarge(len));
    }
    let max = whole_len.map_or(max, |n| n.saturating_add(1).min(max));
    // The header is an allocation hint only; never reserve beyond the decoded read budget.
    let mut bytes: Vec<u8> = Vec::with_capacity(usize::try_from(len.min(max)).unwrap_or(0));
    if let Some(body) = resp.body() {
        let reader: web_sys::ReadableStreamDefaultReader =
            body.get_reader().dyn_into().map_err(|_| Error::Read("the response has no readable body".to_string()))?;
        loop {
            // Headers came and then the body stalled: given up as a fetch that doesn't answer.
            // (Aborting the fetch has cancelled its body too.)
            let Some(chunk) = unless_stalled(reader.read(), abort, STALL_MS).await else {
                return Err(Error::Stalled);
            };
            let chunk = chunk.map_err(|e| Error::Read(err(e)))?;
            if js_sys::Reflect::get(&chunk, &"done".into()).ok().and_then(|d| d.as_bool()).unwrap_or(true) {
                break;
            }
            let value = js_sys::Uint8Array::new(&js_sys::Reflect::get(&chunk, &"value".into()).map_err(|e| Error::Read(err(e)))?);
            let n = value.length() as usize;
            let read = (bytes.len() as u64).saturating_add(n as u64);
            let past_range = whole_len.is_some_and(|n| read > n);
            if read > max || past_range {
                cancel(reader.cancel());
                if past_range {
                    return Err(Error::Range);
                }
                return Err(Error::TooLarge(max));
            }
            let at = bytes.len();
            bytes.resize(at + n, 0);
            value.copy_to(bytes.get_mut(at..).unwrap_or_default());
        }
    }
    Ok(bytes)
}
