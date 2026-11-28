//! FIFO disk work, shared by captures and editor windows. The queue is not
//! bounded: a full one would freeze the UI thread that submits the work.
use std::sync::{Arc, Condvar, Mutex, OnceLock, mpsc};
type Job = Box<dyn FnOnce() + Send>;
struct Queue {
    sender: mpsc::Sender<Job>,
    pending: Arc<(Mutex<usize>, Condvar)>,
}
fn queue() -> &'static Queue {
    static QUEUE: OnceLock<Queue> = OnceLock::new();
    QUEUE.get_or_init(|| {
        let (sender, receiver) = mpsc::channel::<Job>();
        let pending = Arc::new((Mutex::new(0), Condvar::new()));
        let worker = pending.clone();
        std::thread::Builder::new().name("snapy-disk".into()).spawn(move || {
            while let Ok(job) = receiver.recv() {
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).is_err() { log::error!("disk job panicked"); }
                let (count, done) = &*worker;
                *count.lock().unwrap() -= 1;
                done.notify_all();
            }
        }).expect("starting disk worker");
        Queue { sender, pending }
    })
}
pub fn disk(job: impl FnOnce() + Send + 'static) {
    let queue = queue();
    *queue.pending.0.lock().unwrap() += 1;
    queue.sender.send(Box::new(job)).expect("disk worker stopped");
}

pub fn flush() {
    let (count, done) = &*queue().pending;
    let mut count = count.lock().unwrap();
    while *count != 0 { count = done.wait(count).unwrap(); }
}

