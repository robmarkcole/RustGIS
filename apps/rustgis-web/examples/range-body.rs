//! Runs the production Fetch-body reader against actual browser streams. No app-only test API.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#[cfg(target_arch = "wasm32")]
#[path = "../src/body.rs"]
mod body;

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(inline_js = "
export async function response(kind) {
    if (kind === 'gzip') return fetch('/gzip');
    globalThis.rangeReads = 0;
    globalThis.rangeCancelled = false;
    if (kind === 'empty') return new Response(null);
    if (kind === 'partial') return new Response(new Uint8Array(4), {status: 206});
    if (kind === 'partial-header') return new Response(new Uint8Array(5), {status: 206, headers: {'Content-Length': '5'}});
    const stream = new ReadableStream({
        pull(c) {
            globalThis.rangeReads++;
            c.enqueue(new Uint8Array(kind === 'fits' ? 4 : 5));
            if (kind === 'fits') c.close();
        },
        cancel() {
            globalThis.rangeCancelled = true;
            if (kind === 'pending') return new Promise(() => {});
            if (kind === 'rejected') return Promise.reject(new Error('cancel refused'));
        }
    }, {highWaterMark: 0});
    return new Response(stream, kind === 'header' ? {headers: {'Content-Length': '5'}} : {});
}
export function cancelledEarly() { return globalThis.rangeCancelled && globalThis.rangeReads === 1; }
export function report(text) { document.body.textContent = text; }
")]
extern "C" {
    #[wasm_bindgen(catch)]
    async fn response(kind: &str) -> Result<wasm_bindgen::JsValue, wasm_bindgen::JsValue>;
    #[wasm_bindgen(js_name = cancelledEarly)]
    fn cancelled_early() -> bool;
    fn report(text: &str);
}

#[cfg(target_arch = "wasm32")]
async fn run() -> Result<(), String> {
    use wasm_bindgen::JsCast as _;
    let cases = [
        ("gzip", 1024, Some(4), Ok(4)),
        ("empty", 1024, Some(4), Ok(0)),
        ("fits", 1024, Some(4), Ok(4)),
        ("partial", 1024, None, Ok(4)),
        ("header", 1024, Some(4), Err(body::Error::Range)),
        ("unknown", 1024, Some(4), Err(body::Error::Range)),
        ("pending", 1024, Some(4), Err(body::Error::Range)),
        ("rejected", 1024, Some(4), Err(body::Error::Range)),
        ("unknown", 4, Some(1024), Err(body::Error::TooLarge(4))),
        ("header", 4, None, Err(body::Error::HeaderTooLarge(5))),
    ];
    for (kind, max, range, expected) in cases {
        let resp = response(kind).await.map_err(|e| format!("{e:?}"))?.dyn_into::<web_sys::Response>().map_err(|e| format!("{e:?}"))?;
        let actual = body::read(&resp, max, range, None, |e| format!("{e:?}")).await.map(|v| v.len());
        if actual != expected {
            return Err(format!("{kind}: expected {expected:?}, got {actual:?}"));
        }
        if expected == Err(body::Error::Range) && !cancelled_early() {
            return Err(format!("{kind}: did not cancel after the first overflowing chunk"));
        }
    }
    // Whole answers to ranges retain the signal used by callers to offer whole-file fallback.
    // A prefix must fit the budget; suffix header refusals keep their existing fallback.
    for (kind, max, range, tail, expected) in [
        ("header", 4, Some(4), Some(4), true),
        ("header", 4, Some(4), None, true),
        ("header", 4, None, None, false),
        ("unknown", 1024, Some(4), Some(4), true),
        ("header", 1024, Some(4), Some(4), true),
        ("unknown", 4, Some(1024), Some(1024), false),
        ("header", 4, Some(3), None, true),
        ("header", 4, Some(5), None, false),
        ("unknown", 4, Some(4), None, true),
        ("unknown", 4, Some(5), None, false),
        ("header", 4, Some(1024), Some(1024), true),
        ("partial-header", 4, None, None, false),
    ] {
        let resp = response(kind).await.map_err(|e| format!("{e:?}"))?.dyn_into::<web_sys::Response>().map_err(|e| format!("{e:?}"))?;
        let error = body::read(&resp, max, range, None, |e| format!("{e:?}")).await.err().ok_or("expected refusal")?;
        let error = error.for_range(max, range, tail);
        if matches!(error, body::Error::Range) != expected {
            return Err(format!("{kind}: range {range:?}, suffix {tail:?}, budget {max}: expected fallback {expected}, got {error:?}"));
        }
    }
    Ok(())
}

#[cfg(target_arch = "wasm32")]
fn main() {
    wasm_bindgen_futures::spawn_local(async {
        match run().await {
            Ok(()) => report("PASSED: 22 browser range-body cases"),
            Err(e) => report(&format!("FAILED: {e}")),
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn main() {}
