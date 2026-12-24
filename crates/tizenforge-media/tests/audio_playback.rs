//! `AudioPlayback` with `fake/audio_io.c`, which has the locks of the audio library of Tizen 5.0.
#![cfg(all(target_os = "linux", not(target_arch = "arm")))]

use std::ffi::CString;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Once, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use tizenforge_app::ErrorKind;
use tizenforge_media::{AudioChannel, AudioPlayback, AudioPlaybackState, AudioSampleType};

const RATE: u32 = 48_000;
/// The fake sound server takes no samples at this rate.
const STALLED_RATE: u32 = 8_000;
/// 20 ms of stereo 16-bit samples.
const CHUNK: [u8; 3840] = [0; 3840];

fn output(rate: u32) -> Arc<AudioPlayback> {
    static FAKE: Once = Once::new();
    FAKE.call_once(|| {
        let library = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("audio-io-{}.so", std::process::id()));
        let source = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fake/audio_io.c");
        let mut cc = Command::new("cc");
        cc.args(["-shared", "-fPIC", "-pthread", "-Wl,-soname,libcapi-media-audio-io.so.0", source, "-o"]).arg(&library);
        assert!(cc.status().unwrap().success());
        let path = CString::new(library.to_str().unwrap()).unwrap();
        // A later dlopen of the soname gives this library.
        // SAFETY: the library runs no code when it opens.
        assert!(!unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW) }.is_null());
        std::fs::remove_file(library).unwrap();
    });
    let output = AudioPlayback::new(rate, AudioChannel::Stereo, AudioSampleType::S16Le).unwrap();
    output.prepare().unwrap();
    Arc::new(output)
}

/// Fails the test when `work` hangs.
fn within<T: Send + 'static>(limit: Duration, work: impl FnOnce() -> T + Send + 'static) -> T {
    let (done, result) = mpsc::channel();
    thread::spawn(move || done.send(work()));
    result.recv_timeout(limit).expect("a call hangs or panics")
}

/// Starts a write of `chunks` chunks, which gives its result to the receiver.
fn write(output: &Arc<AudioPlayback>, chunks: usize) -> mpsc::Receiver<Result<usize, String>> {
    let (done, result) = mpsc::channel();
    let output = output.clone();
    thread::spawn(move || done.send(output.write(&CHUNK.repeat(chunks)).map_err(|e| e.to_string())));
    thread::sleep(Duration::from_millis(100));
    result
}

#[test]
fn a_pause_during_writes_neither_blocks_nor_fails_a_write() {
    let failed = within(Duration::from_secs(20), || {
        let output = output(RATE);
        let end = Arc::new(AtomicBool::new(false));
        let writer = thread::spawn({
            let (output, end) = (output.clone(), end.clone());
            move || {
                while !end.load(Ordering::Relaxed) {
                    output.write(&CHUNK).map_err(|e| e.to_string())?;
                }
                Ok::<_, String>(())
            }
        });
        for i in 0..60 {
            thread::sleep(Duration::from_millis(5 + i % 7));
            output.set_playing(false).unwrap();
            if i % 3 == 0 {
                output.flush().unwrap();
            }
            output.set_playing(true).unwrap();
        }
        end.store(true, Ordering::Relaxed);
        writer.join().unwrap()
    });
    assert_eq!(failed, Ok(()));
}

#[test]
fn a_write_to_a_paused_stream_waits_for_the_resume() {
    let output = output(RATE);
    output.pause().unwrap();
    let written = write(&output, 1);
    assert!(written.try_recv().is_err());
    output.resume().unwrap();
    assert_eq!(written.recv_timeout(Duration::from_secs(2)).unwrap(), Ok(CHUNK.len()));
}

#[test]
fn a_flush_and_an_unprepare_end_a_write_to_a_paused_stream() {
    let output = output(RATE);
    for end in [AudioPlayback::flush, AudioPlayback::unprepare] {
        output.set_playing(false).unwrap();
        let written = write(&output, 1);
        assert!(written.try_recv().is_err());
        end(&output).unwrap();
        assert_eq!(written.recv_timeout(Duration::from_secs(2)).unwrap(), Ok(CHUNK.len()));
    }
    assert_eq!(output.state(), AudioPlaybackState::Idle);
    assert!(output.write(&CHUNK).is_err());
}

#[test]
fn a_pause_does_not_wait_for_a_long_write() {
    let output = output(RATE);
    let written = write(&output, 100);
    let start = Instant::now();
    output.pause().unwrap();
    let time = start.elapsed();
    assert!(time < Duration::from_millis(300), "{time:?}");
    output.unprepare().unwrap();
    assert!(written.recv_timeout(Duration::from_secs(2)).unwrap().is_ok());
}

#[test]
fn a_stalled_sound_server_does_not_block_the_other_calls() {
    within(Duration::from_secs(20), || {
        let output = output(STALLED_RATE);
        let written = write(&output, 100);
        assert_eq!(output.pause().unwrap_err().kind(), ErrorKind::TimedOut);
        let start = Instant::now();
        assert_eq!(output.flush().unwrap_err().kind(), ErrorKind::TimedOut);
        assert_eq!(output.unprepare().unwrap_err().kind(), ErrorKind::TimedOut);
        assert!(start.elapsed() < Duration::from_secs(1));
        assert!(written.try_recv().is_err());
    });
}
