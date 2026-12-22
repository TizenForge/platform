#![doc = include_str!("../README.md")]

use std::ffi::{CStr, c_char, c_long, c_void};
use std::io::Write;
use std::sync::OnceLock;
use tizenforge_app::support::{cstring, message};
use tizenforge_app::{Error, ErrorKind, Result};
use tizenforge_sys::curl as sys;
use tizenforge_sys::curl::{CURL, CURLINFO, CURLcode, CURLoption};

type WriteFn = unsafe extern "C" fn(*mut c_char, usize, usize, *mut c_void) -> usize;

fn curl_error(call: &'static str, code: CURLcode) -> Error {
    // SAFETY: the call takes a code and gives a static text.
    let reason = match unsafe { sys::curl_easy_strerror(code) } {
        // SAFETY: the text is not null, and libcurl gives a static C string.
        Ok(text) if !text.value.is_null() => unsafe { CStr::from_ptr(text.value) }.to_string_lossy().into_owned(),
        _ => String::new(),
    };
    Error::Http { call, code: code.0, reason, certificate: certificate_failed(code) }
}

/// Tells if the code means that the TLS peer verification failed.
fn certificate_failed(code: CURLcode) -> bool {
    // libcurl 7.62 (Tizen 5.5) gives 60 for all failures. Before, 51 was CURLE_PEER_FAILED_VERIFICATION and 60 was CURLE_SSL_CACERT.
    match code.0 {
        60 => true,
        51 => version().is_some_and(|version| version < 0x07_3e_00),
        _ => false,
    }
}

/// Gives the `version_num` of the TV libcurl.
fn version() -> Option<u32> {
    static VERSION: OnceLock<Option<u32>> = OnceLock::new();
    *VERSION.get_or_init(|| {
        // SAFETY: the call takes an age and gives a static struct or null.
        let info = unsafe { sys::curl_version_info(sys::CURLversion::CURLVERSION_FIRST) }.ok()?.value;
        if info.is_null() {
            return None;
        }
        // The struct grows with each age, so a copy of all of it reads past the end on old versions. version_num is in each age.
        // SAFETY: the info is not null, and each age of the struct has `version_num` at the same offset.
        Some(unsafe { std::ptr::addr_of!((*info).version_num).read() })
    })
}

fn global_init() -> Result<()> {
    static GLOBAL: OnceLock<std::result::Result<(), (&'static str, CURLcode)>> = OnceLock::new();
    let result = GLOBAL.get_or_init(|| {
        // SAFETY: the OnceLock runs the init once for the process, as libcurl requires.
        let returned = unsafe { sys::curl_global_init(sys::CURL_GLOBAL_ALL as c_long) }
            .map_err(|_| ("curl_global_init", CURLcode::CURLE_FAILED_INIT))?;
        match returned.value {
            CURLcode::CURLE_OK => Ok(()),
            code => Err((returned.function, code)),
        }
    });
    match result {
        Ok(()) => Ok(()),
        Err((call, code)) => Err(curl_error(call, *code)),
    }
}

pub enum Body<'a> {
    None,
    Json(&'a str),
    File { field: &'a str, path: &'a str, name: &'a str },
}

/// `headers` has complete header lines, for example `"Authorization: Bearer ..."`.
/// The TV CA store is old. Set `verify_tls` to false only when the caller checks the content with a signature or a hash.
/// A failed verification gives [`Error::Http`] with `certificate` set.
pub struct Request<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub headers: &'a [&'a str],
    pub body: Body<'a>,
    pub verify_tls: bool,
}

impl<'a> Request<'a> {
    pub fn get(url: &'a str) -> Request<'a> {
        Request { method: "GET", url, headers: &[], body: Body::None, verify_tls: true }
    }
}

struct Sink<'a> {
    out: &'a mut dyn Write,
    done: u64,
    progress: &'a mut dyn FnMut(u64),
    failed: bool,
}

unsafe extern "C" fn write(data: *mut c_char, size: usize, count: usize, sink: *mut c_void) -> usize {
    // libcurl can give an empty body, and then the pointer can be null.
    if size * count == 0 {
        return 0;
    }
    // SAFETY: `sink` is the WRITEDATA of `send`, which outlives the transfer, and only this callback uses it.
    let sink = unsafe { &mut *(sink as *mut Sink) };
    // SAFETY: libcurl gives `size * count` readable bytes at `data`, and the size is not zero.
    let bytes = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), size * count) };
    if sink.out.write_all(bytes).is_err() {
        sink.failed = true;
        return 0;
    }
    sink.done += bytes.len() as u64;
    (sink.progress)(sink.done);
    bytes.len()
}

struct Easy {
    easy: *mut CURL,
    headers: *mut sys::curl_slist,
    mime: *mut sys::curl_mime,
}

impl Drop for Easy {
    fn drop(&mut self) {
        // SAFETY: self owns the handle, the mime and the list, and Drop runs once.
        // The cleanup of the easy handle comes first, because the handle uses the mime and the list.
        unsafe {
            let _ = sys::curl_easy_cleanup(self.easy);
            if !self.mime.is_null() {
                let _ = sys::curl_mime_free(self.mime);
            }
            if !self.headers.is_null() {
                let _ = sys::curl_slist_free_all(self.headers);
            }
        }
    }
}

/// Runs the request with the TV libcurl and writes the response body to `out`. Gives the HTTP status.
/// Each call uses its own easy handle, so threads need no lock.
pub fn send(request: &Request, out: &mut dyn Write, progress: &mut dyn FnMut(u64)) -> Result<u32> {
    sys::LIBRARY.open()?;
    global_init()?;
    let setopt = sys::curl_easy_setopt()?;
    let getinfo = sys::curl_easy_getinfo()?;
    let url = cstring(request.url)?;
    let method = cstring(request.method)?;
    let mut lines = request.headers.iter().map(|h| cstring(h)).collect::<Result<Vec<_>>>()?;
    let has_type = request.headers.iter().any(|h| h.split(':').next().is_some_and(|name| name.trim().eq_ignore_ascii_case("content-type")));
    if matches!(request.body, Body::Json(_)) && !has_type {
        lines.push(cstring("Content-Type: application/json")?);
    }
    let file = match request.body {
        Body::File { field, path, name } => Some((cstring(field)?, cstring(path)?, cstring(name)?)),
        _ => None,
    };
    let mut sink = Sink { out, done: 0, progress, failed: false };
    // SAFETY: `handle` owns the easy handle, the list and the mime, and frees them once after the transfer.
    // libcurl copies the URL, but not the method, the body or the list, which all outlive `curl_easy_perform`.
    // `sink` also outlives the transfer, and each setopt value has the type that its option needs.
    unsafe {
        let easy = sys::curl_easy_init()?.value;
        if easy.is_null() {
            return Err(curl_error("curl_easy_init", CURLcode::CURLE_FAILED_INIT));
        }
        let mut handle = Easy { easy, headers: std::ptr::null_mut(), mime: std::ptr::null_mut() };
        for line in &lines {
            let list = sys::curl_slist_append(handle.headers, line.as_ptr())?.value;
            if list.is_null() {
                return Err(curl_error("curl_slist_append", CURLcode::CURLE_OUT_OF_MEMORY));
            }
            handle.headers = list;
        }
        setopt(easy, CURLoption::CURLOPT_URL, url.as_ptr());
        setopt(easy, CURLoption::CURLOPT_NOSIGNAL, 1 as c_long);
        setopt(easy, CURLoption::CURLOPT_FOLLOWLOCATION, 1 as c_long);
        setopt(easy, CURLoption::CURLOPT_CONNECTTIMEOUT, 15 as c_long);
        setopt(easy, CURLoption::CURLOPT_LOW_SPEED_LIMIT, 1 as c_long);
        setopt(easy, CURLoption::CURLOPT_LOW_SPEED_TIME, 60 as c_long);
        setopt(easy, CURLoption::CURLOPT_ACCEPT_ENCODING, c"".as_ptr());
        if !request.verify_tls {
            setopt(easy, CURLoption::CURLOPT_SSL_VERIFYPEER, 0 as c_long);
            setopt(easy, CURLoption::CURLOPT_SSL_VERIFYHOST, 0 as c_long);
        }
        setopt(easy, CURLoption::CURLOPT_WRITEFUNCTION, write as WriteFn);
        setopt(easy, CURLoption::CURLOPT_WRITEDATA, &mut sink as *mut Sink as *mut c_void);
        if !handle.headers.is_null() {
            setopt(easy, CURLoption::CURLOPT_HTTPHEADER, handle.headers);
        }
        if let Body::Json(text) = request.body {
            setopt(easy, CURLoption::CURLOPT_POSTFIELDSIZE, text.len() as c_long);
            setopt(easy, CURLoption::CURLOPT_POSTFIELDS, text.as_ptr());
        }
        if let Some((field, path, name)) = &file {
            handle.mime = sys::curl_mime_init(easy)?.value;
            let part = sys::curl_mime_addpart(handle.mime)?.value;
            if part.is_null() {
                return Err(curl_error("curl_mime_addpart", CURLcode::CURLE_OUT_OF_MEMORY));
            }
            for returned in [
                sys::curl_mime_name(part, field.as_ptr())?,
                sys::curl_mime_filedata(part, path.as_ptr())?,
                sys::curl_mime_filename(part, name.as_ptr())?,
                sys::curl_mime_type(part, c"application/octet-stream".as_ptr())?,
            ] {
                if returned.value != CURLcode::CURLE_OK {
                    return Err(curl_error(returned.function, returned.value));
                }
            }
            setopt(easy, CURLoption::CURLOPT_MIMEPOST, handle.mime);
        }
        // A custom method also stays after a redirect such as 303, so it is only for a method that libcurl does not choose itself.
        match (request.method, &request.body) {
            ("GET", Body::None) => {}
            ("HEAD", _) => {
                setopt(easy, CURLoption::CURLOPT_NOBODY, 1 as c_long);
            }
            ("POST", Body::None) => {
                setopt(easy, CURLoption::CURLOPT_POSTFIELDSIZE, 0 as c_long);
                setopt(easy, CURLoption::CURLOPT_POSTFIELDS, c"".as_ptr());
            }
            ("POST", _) => {}
            _ => {
                setopt(easy, CURLoption::CURLOPT_CUSTOMREQUEST, method.as_ptr());
            }
        }
        let performed = sys::curl_easy_perform(easy)?;
        let mut status: c_long = 0;
        getinfo(easy, CURLINFO::CURLINFO_RESPONSE_CODE, &mut status as *mut c_long);
        drop(handle);
        if sink.failed {
            return Err(message(ErrorKind::Io, "http: write of the response failed"));
        }
        if performed.value != CURLcode::CURLE_OK {
            return Err(curl_error(performed.function, performed.value));
        }
        Ok(status as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read};
    use std::net::TcpListener;

    // Answers each request with the next response and gives the request lines and headers.
    fn serve(responses: &'static [&'static str]) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let serve_one = |response: &&str| {
                let mut stream = listener.accept().unwrap().0;
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut head = String::new();
                while !head.ends_with("\r\n\r\n") {
                    assert!(reader.read_line(&mut head).unwrap() > 0);
                }
                let length = head.lines().find_map(|l| l.strip_prefix("Content-Length: ")).map_or(0, |l| l.parse().unwrap());
                reader.take(length).read_to_end(&mut Vec::new()).unwrap();
                stream.write_all(response.as_bytes()).unwrap();
                head
            };
            responses.iter().map(serve_one).collect()
        });
        (url, server)
    }

    const DONE: &str = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";

    #[test]
    fn a_post_becomes_a_get_after_303() {
        if sys::LIBRARY.open().is_err() {
            return;
        }
        let (url, server) = serve(&["HTTP/1.1 303 See Other\r\nLocation: /next\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", DONE]);
        let request =
            Request { method: "POST", headers: &["content-type: application/problem+json"], body: Body::Json("{}"), ..Request::get(&url) };
        let mut body = Vec::new();
        assert_eq!(send(&request, &mut body, &mut |_| {}).unwrap(), 200);
        assert_eq!(body, b"ok");
        let heads = server.join().unwrap();
        assert!(heads[0].starts_with("POST / ") && heads[0].to_lowercase().matches("content-type:").count() == 1);
        assert!(heads[1].starts_with("GET /next "));
    }

    #[test]
    fn a_method_without_a_body_stays() {
        if sys::LIBRARY.open().is_err() {
            return;
        }
        let (url, server) = serve(&[DONE, DONE]);
        for method in ["POST", "DELETE"] {
            send(&Request { method, ..Request::get(&url) }, &mut Vec::new(), &mut |_| {}).unwrap();
        }
        let heads = server.join().unwrap();
        assert!(heads[0].starts_with("POST / ") && heads[0].contains("Content-Length: 0"));
        assert!(heads[1].starts_with("DELETE / "));
    }

    #[test]
    fn a_certificate_code_depends_on_the_version() {
        assert!(certificate_failed(CURLcode(60)));
        assert!(!certificate_failed(CURLcode(35)));
        if let Some(version) = version() {
            assert!(version >= 0x07_00_00);
            assert_eq!(certificate_failed(CURLcode(51)), version < 0x07_3e_00);
        }
    }
}
