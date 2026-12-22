use crate::{Cache, Decoder, Error, Image, Options, Result, Software};
use std::collections::{BinaryHeap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::thread::JoinHandle;

/// The source of an image.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Source {
    /// A file that a worker reads.
    File(PathBuf),
    /// Encoded data in memory, for example from an HTTP response.
    Data(Arc<[u8]>),
}

/// The key of an image in the loader: the name of its source and the decode options.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    /// The path of a file, or the name that the app gives to data, for example its URL.
    pub name: Arc<str>,
    pub options: Options,
}

/// A request for an image.
#[derive(Clone, Debug)]
pub struct Request {
    key: Key,
    source: Source,
    priority: i32,
}

impl Request {
    /// Requests a file. Its path is the name of the image.
    pub fn file(path: impl Into<PathBuf>) -> Request {
        let path = path.into();
        let name = path.to_string_lossy().into();
        Request { key: Key { name, options: Options::default() }, source: Source::File(path), priority: 0 }
    }

    /// Requests encoded data with a name. Requests with the same name and options give the same image.
    pub fn data(name: impl Into<Arc<str>>, data: impl Into<Arc<[u8]>>) -> Request {
        Request { key: Key { name: name.into(), options: Options::default() }, source: Source::Data(data.into()), priority: 0 }
    }

    /// Sets the decode options.
    pub fn options(mut self, options: Options) -> Request {
        self.key.options = options;
        self
    }

    /// Sets the priority. The workers take requests with a higher priority first, and requests
    /// with the same priority in their order.
    pub fn priority(mut self, priority: i32) -> Request {
        self.priority = priority;
        self
    }

    /// Gives the key of the image.
    pub fn key(&self) -> &Key {
        &self.key
    }
}

type Callback = Box<dyn FnOnce(Result<Image>) + Send>;

struct Waiter {
    id: u64,
    priority: i32,
    callback: Callback,
}

struct Job {
    source: Source,
    waiters: Vec<Waiter>,
    priority: i32,
    // Changes when the priority changes, so that the queue skips the older entries of the job.
    generation: u64,
    running: bool,
}

struct Queued {
    priority: i32,
    order: u64,
    generation: u64,
    key: Key,
}

// The heap gives the highest priority first, and the oldest entry of a priority first.
impl Ord for Queued {
    fn cmp(&self, other: &Queued) -> std::cmp::Ordering {
        self.priority.cmp(&other.priority).then(other.order.cmp(&self.order))
    }
}

impl PartialOrd for Queued {
    fn partial_cmp(&self, other: &Queued) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Queued {
    fn eq(&self, other: &Queued) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Queued {}

struct State {
    queue: BinaryHeap<Queued>,
    jobs: HashMap<Key, Job>,
    cache: Cache<Key, Image>,
    next: u64,
    stopped: bool,
}

struct Shared {
    state: Mutex<State>,
    ready: Condvar,
    decoders: Vec<Arc<dyn Decoder>>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl State {
    fn enqueue(&mut self, key: &Key) {
        let job = self.jobs.get_mut(key).unwrap();
        job.priority = job.waiters.iter().map(|w| w.priority).max().unwrap_or(job.priority);
        job.generation += 1;
        self.next += 1;
        self.queue.push(Queued { priority: job.priority, order: self.next, generation: job.generation, key: key.clone() });
    }

    fn take(&mut self) -> Option<(Key, Source)> {
        while let Some(queued) = self.queue.pop() {
            match self.jobs.get_mut(&queued.key) {
                Some(job) if job.generation == queued.generation && !job.running => {
                    job.running = true;
                    return Some((queued.key, job.source.clone()));
                }
                _ => {}
            }
        }
        None
    }
}

/// Loads images on worker threads, with priorities, one decode for equal requests, and a
/// cache of decoded images.
///
/// The callback of a request runs on a worker thread, or at once on the calling thread when
/// the cache has the image. Drop the [`Ticket`] to cancel a request.
pub struct Loader {
    shared: Arc<Shared>,
    workers: Vec<JoinHandle<()>>,
}

/// The settings of a [`Loader`].
pub struct Builder {
    workers: usize,
    cache_bytes: usize,
    decoders: Vec<Arc<dyn Decoder>>,
}

impl Builder {
    /// Sets the number of worker threads. The default is 2, which leaves two of the four cores
    /// of the TV to the UI and the compositor.
    pub fn workers(mut self, workers: usize) -> Builder {
        self.workers = workers.max(1);
        self
    }

    /// Sets the budget of the cache of decoded images in bytes. The default is 64 MiB. A budget
    /// of 0 keeps no images.
    pub fn cache_bytes(mut self, bytes: usize) -> Builder {
        self.cache_bytes = bytes;
        self
    }

    /// Adds a decoder before the software decoders, for example a hardware decoder.
    pub fn decoder(mut self, decoder: impl Decoder) -> Builder {
        self.decoders.insert(self.decoders.len() - 1, Arc::new(decoder));
        self
    }

    /// Starts the worker threads.
    pub fn build(self) -> Result<Loader> {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                queue: BinaryHeap::new(),
                jobs: HashMap::new(),
                cache: Cache::new(self.cache_bytes),
                next: 0,
                stopped: false,
            }),
            ready: Condvar::new(),
            decoders: self.decoders,
        });
        let mut workers = Vec::new();
        for i in 0..self.workers {
            let shared = shared.clone();
            let _guard = crate::firmware::starting();
            let worker = std::thread::Builder::new().name(format!("image-{i}")).spawn(move || work(&shared))?;
            workers.push(worker);
        }
        Ok(Loader { shared, workers })
    }
}

fn load(decoders: &[Arc<dyn Decoder>], source: &Source, options: &Options) -> Result<Image> {
    let file;
    let data = match source {
        Source::File(path) => {
            file = std::fs::read(path)?;
            &file[..]
        }
        Source::Data(data) => &data[..],
    };
    for decoder in decoders {
        if let Some(image) = decoder.decode(data, options)? {
            return Ok(image);
        }
    }
    Err(Error::Unsupported("no decoder takes the data".into()))
}

fn work(shared: &Shared) {
    let mut active = false;
    loop {
        let (key, source) = {
            let mut state = shared.lock();
            loop {
                if state.stopped {
                    return;
                }
                if let Some(job) = state.take() {
                    active = shared.decoders.len() > 1;
                    break job;
                }
                if active {
                    let (guard, timeout) =
                        shared.ready.wait_timeout(state, std::time::Duration::from_millis(500)).unwrap_or_else(|e| e.into_inner());
                    if timeout.timed_out() {
                        drop(guard);
                        for decoder in &shared.decoders {
                            decoder.idle();
                        }
                        active = false;
                        state = shared.lock();
                    } else {
                        state = guard;
                    }
                } else {
                    state = shared.ready.wait(state).unwrap_or_else(|e| e.into_inner());
                }
            }
        };
        let result = load(&shared.decoders, &source, &key.options);
        if let Err(error) = &result {
            log::warn!("image {}: {error}", key.name);
        }
        let waiters = {
            let mut state = shared.lock();
            if let Ok(image) = &result {
                state.cache.insert(key.clone(), image.clone(), image.byte_size(), |_, _| false);
            }
            state.jobs.remove(&key).map(|j| j.waiters).unwrap_or_default()
        };
        for waiter in waiters {
            (waiter.callback)(result.clone());
        }
    }
}

impl Loader {
    /// Gives the settings of a loader.
    pub fn builder() -> Builder {
        Builder { workers: 2, cache_bytes: 64 << 20, decoders: vec![Arc::new(Software)] }
    }

    /// Starts a loader with the default settings.
    pub fn new() -> Result<Loader> {
        Loader::builder().build()
    }

    /// Gives the image from the cache, and marks it as the most recently used.
    pub fn cached(&self, key: &Key) -> Option<Image> {
        self.shared.lock().cache.get(key).cloned()
    }

    /// Requests the image. The callback gets the image or the error once.
    ///
    /// A request for an image that is already in the queue or in a worker waits for that load.
    /// The ticket cancels the request when it drops. Call [`Ticket::detach`] to keep it.
    pub fn load(&self, request: Request, callback: impl FnOnce(Result<Image>) + Send + 'static) -> Ticket {
        let mut state = self.shared.lock();
        if let Some(image) = state.cache.get(&request.key).cloned() {
            drop(state);
            callback(Ok(image));
            return Ticket { id: 0, key: request.key, shared: Weak::new() };
        }
        if state.stopped {
            drop(state);
            callback(Err(Error::Stopped));
            return Ticket { id: 0, key: request.key, shared: Weak::new() };
        }
        state.next += 1;
        let id = state.next;
        let waiter = Waiter { id, priority: request.priority, callback: Box::new(callback) };
        let job = state.jobs.entry(request.key.clone()).or_insert_with(|| Job {
            source: request.source,
            waiters: Vec::new(),
            priority: i32::MIN,
            generation: 0,
            running: false,
        });
        let raise = !job.running && (job.waiters.is_empty() || request.priority > job.priority);
        job.waiters.push(waiter);
        if raise {
            state.enqueue(&request.key);
            self.shared.ready.notify_one();
        }
        Ticket { id, key: request.key, shared: Arc::downgrade(&self.shared) }
    }

    /// Removes all images from the cache. Requests in the queue stay.
    pub fn clear_cache(&self) {
        let images = self.shared.lock().cache.clear();
        drop(images);
    }

    /// Changes the budget of the cache.
    pub fn set_cache_bytes(&self, bytes: usize) {
        self.shared.lock().cache.set_budget(bytes);
    }

    /// Gives the number of bytes in the cache.
    pub fn cache_bytes(&self) -> usize {
        self.shared.lock().cache.weight()
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        let jobs = {
            let mut state = self.shared.lock();
            state.stopped = true;
            state.queue.clear();
            std::mem::take(&mut state.jobs)
        };
        self.shared.ready.notify_all();
        for job in jobs.into_values() {
            for waiter in job.waiters {
                (waiter.callback)(Err(Error::Stopped));
            }
        }
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

/// A request in the loader. The request is cancelled when the ticket drops.
#[must_use = "the request is cancelled when the ticket drops"]
pub struct Ticket {
    id: u64,
    key: Key,
    shared: Weak<Shared>,
}

impl Ticket {
    /// Changes the priority of the request, if it is still in the queue.
    pub fn set_priority(&self, priority: i32) {
        let Some(shared) = self.shared.upgrade() else { return };
        let mut state = shared.lock();
        let Some(job) = state.jobs.get_mut(&self.key) else { return };
        let Some(waiter) = job.waiters.iter_mut().find(|w| w.id == self.id) else { return };
        waiter.priority = priority;
        if !job.running {
            state.enqueue(&self.key);
        }
    }

    /// Keeps the request when the ticket drops.
    pub fn detach(mut self) {
        self.shared = Weak::new();
    }

    /// Gives the key of the image.
    pub fn key(&self) -> &Key {
        &self.key
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let Some(shared) = self.shared.upgrade() else { return };
        let callback = {
            let mut state = shared.lock();
            let Some(job) = state.jobs.get_mut(&self.key) else { return };
            let Some(i) = job.waiters.iter().position(|w| w.id == self.id) else { return };
            let waiter = job.waiters.swap_remove(i);
            // A running job finishes and fills the cache, so that a new request finds the image.
            if job.waiters.is_empty() && !job.running {
                state.jobs.remove(&self.key);
            }
            waiter.callback
        };
        drop(callback);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PixelFormat;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    // Decodes the first byte of the data as a 1 × 1 gray image, after the gate opens.
    struct Fake {
        calls: Arc<AtomicUsize>,
        gate: Arc<(Mutex<bool>, Condvar)>,
    }

    impl Decoder for Fake {
        fn decode(&self, data: &[u8], _: &Options) -> Result<Option<Image>> {
            let (open, opened) = &*self.gate;
            let _open = opened.wait_while(open.lock().unwrap(), |open| !*open).unwrap();
            self.calls.fetch_add(1, Ordering::SeqCst);
            match data.first() {
                Some(&v) => Image::from_pixels(1, 1, PixelFormat::Rgb8, vec![v; 3]).map(Some),
                None => Ok(None),
            }
        }
    }

    type Gate = Arc<(Mutex<bool>, Condvar)>;

    fn loader(workers: usize, open: bool) -> (Loader, Arc<AtomicUsize>, Gate) {
        let calls = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new((Mutex::new(open), Condvar::new()));
        let fake = Fake { calls: calls.clone(), gate: gate.clone() };
        let loader = Loader::builder().workers(workers).decoder(fake).build().unwrap();
        (loader, calls, gate)
    }

    fn open(gate: &(Mutex<bool>, Condvar)) {
        *gate.0.lock().unwrap() = true;
        gate.1.notify_all();
    }

    #[test]
    fn idle_decoder_releases_and_can_resume() {
        struct Device(mpsc::Sender<&'static str>);
        impl Decoder for Device {
            fn decode(&self, _: &[u8], _: &Options) -> Result<Option<Image>> {
                self.0.send("decode").unwrap();
                Image::from_pixels(1, 1, PixelFormat::Rgb8, vec![0; 3]).map(Some)
            }
            fn idle(&self) {
                let _ = self.0.send("idle");
            }
        }
        let (send, events) = mpsc::channel();
        let loader = Loader::builder().workers(1).decoder(Device(send)).build().unwrap();
        let receive = || events.recv_timeout(std::time::Duration::from_secs(60)).unwrap();
        loader
            .load(Request::data("first", vec![1u8]), |r| {
                r.unwrap();
            })
            .detach();
        assert_eq!(receive(), "decode");
        assert_eq!(receive(), "idle");
        // The decoder reports its start before the worker delivers the
        // result. Keep the loader alive until the callback has completed.
        let (done, result) = mpsc::channel();
        loader.load(Request::data("second", vec![1u8]), move |r| done.send(r).unwrap()).detach();
        assert_eq!(receive(), "decode");
        result.recv_timeout(std::time::Duration::from_secs(60)).unwrap().unwrap();
    }

    #[test]
    fn equal_requests_share_one_decode_and_the_cache() {
        let (loader, calls, gate) = loader(2, false);
        let (send, results) = mpsc::channel();
        let tickets: Vec<_> = (0..3)
            .map(|_| {
                let send = send.clone();
                loader.load(Request::data("a", vec![7u8]), move |r| send.send(r.unwrap().pixels().unwrap()[0]).unwrap())
            })
            .collect();
        open(&gate);
        let got: Vec<u8> = results.iter().take(3).collect();
        assert_eq!(got, [7, 7, 7]);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let key = tickets[0].key().clone();
        assert!(loader.cached(&key).is_some());
        let send = send.clone();
        loader.load(Request::data("a", vec![7u8]), move |r| send.send(r.unwrap().pixels().unwrap()[0]).unwrap()).detach();
        assert_eq!(results.recv().unwrap(), 7);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn higher_priority_goes_first_and_drop_cancels() {
        let (loader, calls, gate) = loader(1, false);
        let (send, results) = mpsc::channel();
        let request = |name: &str, value: u8, priority| {
            let send = send.clone();
            loader.load(Request::data(name, vec![value]).priority(priority), move |r| send.send(r.unwrap().pixels().unwrap()[0]).unwrap())
        };
        // The worker takes the first request and waits at the gate. The others wait in the queue.
        let first = request("first", 1, 0);
        while loader.shared.lock().jobs.get(first.key()).is_some_and(|j| !j.running) {
            std::thread::yield_now();
        }
        let low = request("low", 2, 0);
        let cancelled = request("cancelled", 3, 5);
        let high = request("high", 4, 9);
        let raised = request("raised", 5, 1);
        raised.set_priority(10);
        drop(cancelled);
        open(&gate);
        let got: Vec<u8> = results.iter().take(4).collect();
        assert_eq!(got, [1, 5, 4, 2]);
        assert_eq!(calls.load(Ordering::SeqCst), 4);
        drop((first, low, high, raised));
    }

    #[test]
    fn drop_stops_the_requests() {
        let (loader, _, gate) = loader(1, false);
        let (send, results) = mpsc::channel();
        let tickets: Vec<_> = (0..4u8)
            .map(|i| {
                let send = send.clone();
                loader.load(Request::data(i.to_string(), vec![i]), move |r| send.send(matches!(r, Err(Error::Stopped))).unwrap())
            })
            .collect();
        // The drop waits for the worker, which waits at the gate.
        let dropper = std::thread::spawn(move || drop(loader));
        let stopped: Vec<bool> = results.iter().take(4).collect();
        assert_eq!(stopped, [true; 4]);
        open(&gate);
        dropper.join().unwrap();
        drop(tickets);
    }

    #[test]
    fn data_without_a_decoder_gives_an_error() {
        let (loader, _, _) = loader(1, true);
        let (send, results) = mpsc::channel();
        loader.load(Request::data("none", Vec::new()), move |r| send.send(r.is_err()).unwrap()).detach();
        assert!(results.recv().unwrap());
    }
}
