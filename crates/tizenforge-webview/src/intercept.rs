use crate::{ViewId, Web, failed, string, text};
use std::ffi::c_void;
use std::sync::OnceLock;
use tizenforge_app::{Error, Result};
use tizenforge_sys::chromium_efl as ewk;

type Handler = Box<dyn Fn(InterceptRequest) + Send + Sync>;

static HANDLER: OnceLock<Handler> = OnceLock::new();

/// A request of a page, before the engine sends it. Without [`InterceptRequest::respond`] the request goes to
/// the network.
pub struct InterceptRequest {
    request: *mut ewk::Ewk_Intercept_Request,
    answered: bool,
}

/// The answer to an [`InterceptRequest`].
#[derive(Clone, Copy, Debug)]
pub struct Response<'a> {
    pub status: i32,
    /// The status text, `OK` if it is empty.
    pub reason: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
    pub body: &'a [u8],
}

impl InterceptRequest {
    pub fn url(&self) -> String {
        // SAFETY: the request stays valid until its answer, and EWK gives null or a NUL-terminated URL.
        unsafe { ewk::ewk_intercept_request_url_get(self.request) }.ok().and_then(|url| unsafe { string(url.value) }).unwrap_or_default()
    }

    /// The HTTP method, `GET` if the engine gives none.
    pub fn method(&self) -> String {
        // SAFETY: the request stays valid until its answer.
        unsafe { ewk::ewk_intercept_request_http_method_get(self.request) }
            .ok()
            // SAFETY: EWK gives null or a NUL-terminated method.
            .and_then(|method| unsafe { string(method.value) })
            .unwrap_or_else(|| "GET".into())
    }

    /// The view of the request. Tizen 7.0 and later have it.
    pub fn view(&self) -> Result<Option<ViewId>> {
        // SAFETY: the request stays valid until its answer.
        let view = unsafe { ewk::ewk_intercept_request_view_get(self.request) }?.value;
        Ok((!view.is_null()).then(|| ViewId::of(view)))
    }

    /// Sends the request to the network.
    pub fn ignore(mut self) {
        self.answered = true;
        // SAFETY: the request stays valid until its answer.
        let _ = unsafe { ewk::ewk_intercept_request_ignore(self.request) };
    }

    /// Answers the request with `response` instead of the network.
    pub fn respond(mut self, response: &Response<'_>) -> Result<()> {
        self.answered = true;
        let reason = text(if response.reason.is_empty() { "OK" } else { response.reason })?;
        let headers = response.headers.iter().map(|(name, value)| Ok((text(name)?, text(value)?))).collect::<Result<Vec<_>>>()?;
        // SAFETY: the request stays valid until its answer, and the strings live during the call.
        let set = unsafe { ewk::ewk_intercept_request_response_status_set(self.request, response.status, reason.as_ptr()) };
        if set?.value == 0 {
            return Err(failed("ewk_intercept_request_response_status_set"));
        }
        for (name, value) in &headers {
            // SAFETY: the request stays valid until its answer, and the strings live during the call.
            let _ = unsafe { ewk::ewk_intercept_request_response_header_add(self.request, name.as_ptr(), value.as_ptr()) }?;
        }
        let body = response.body;
        // SAFETY: the request stays valid until its answer, and the body lives during the call.
        let _ = unsafe { ewk::ewk_intercept_request_response_body_set(self.request, body.as_ptr().cast(), body.len()) }?;
        Ok(())
    }
}

impl Drop for InterceptRequest {
    fn drop(&mut self) {
        if !self.answered {
            // SAFETY: the request has no answer, so it is still valid.
            let _ = unsafe { ewk::ewk_intercept_request_ignore(self.request) };
        }
    }
}

// SAFETY: EWK calls the handler on its own threads, and the request stays valid until the answer.
unsafe impl Send for InterceptRequest {}

unsafe extern "C" fn on_request(_: *mut ewk::Ewk_Context, request: *mut ewk::Ewk_Intercept_Request, _: *mut c_void) {
    let request = InterceptRequest { request, answered: false };
    match HANDLER.get() {
        Some(handler) => handler(request),
        None => request.ignore(),
    }
}

impl Web {
    /// Calls `handler` for each request of each page of the default context. The engine calls it on threads of its
    /// own and waits for the answer, so the handler can block. Only the first handler counts.
    pub fn set_intercept(&self, handler: impl Fn(InterceptRequest) + Send + Sync + 'static) -> Result<()> {
        if HANDLER.set(Box::new(handler)).is_err() {
            return Err(Error::Other {
                kind: tizenforge_app::ErrorKind::InvalidOperation,
                message: "the intercept handler is already set".into(),
            });
        }
        // SAFETY: a Web exists only after the engine started.
        let context = unsafe { ewk::ewk_context_default_get() }?.value;
        // SAFETY: on_request is a plain function, and its handler is in a static.
        let _ = unsafe { ewk::ewk_context_intercept_request_callback_set(context, Some(on_request), std::ptr::null_mut()) }?;
        Ok(())
    }
}
