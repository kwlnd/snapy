//! One bounded upload service for every window; quitting waits for it.
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, OnceLock, mpsc};
use anyhow::Result;
use image::RgbaImage;
use crate::{board_file, output, upload};
use crate::lang::t;

/// `Board` is a `.snapy` file, uploaded as a picture of it.
pub enum Data { File(PathBuf), Image(std::sync::Arc<RgbaImage>), Board(PathBuf) }
pub struct Completed { pub url: String, pub copied: bool }
struct Request { uploader: String, name: String, data: Data, ticket: u64, sink: Box<dyn Fn(Result<Completed, String>) + Send> }
struct Service {
    sender: mpsc::SyncSender<Request>,
    pending: Arc<(Mutex<usize>, Condvar)>,
}
static SERVICE: OnceLock<Service> = OnceLock::new();
fn service() -> &'static Service {
    SERVICE.get_or_init(|| {
        let (sender, receiver) = mpsc::sync_channel::<Request>(2);
        let pending = Arc::new((Mutex::new(0), Condvar::new()));
        let count = pending.clone();
        std::thread::Builder::new().name("snapy-upload".into()).spawn(move || {
            while let Ok(request) = receiver.recv() {
                // A panicking upload must not take the worker down: the count
                // would never reach zero and quitting would wait forever.
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| execute(&request)))
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("upload crashed")))
                    .map_err(|e| format!("{e:#}"));
                (request.sink)(result);
                *count.0.lock().unwrap() -= 1;
                count.1.notify_all();
            }
        }).expect("starting upload worker");
        Service { sender, pending }
    })
}
pub fn submit(uploader: String, name: String, data: Data, sink: impl Fn(Result<Completed, String>) + Send + 'static) -> Result<()> {
    let service = service();
    let ticket = output::clipboard_request();
    *service.pending.0.lock().unwrap() += 1;
    if service.sender.try_send(Request { uploader, name, data, ticket, sink: Box::new(sink) }).is_err() {
        *service.pending.0.lock().unwrap() -= 1;
        anyhow::bail!(t("Очередь загрузок занята — дождись завершения текущих", "The upload queue is busy — wait for the current ones to finish"))
    }
    Ok(())
}
fn execute(request: &Request) -> Result<Completed> {
    let uploader = upload::find(&request.uploader)?;
    let result = match &request.data {
        Data::File(path) => upload::upload_file(&uploader, &request.name, path)?,
        Data::Image(image) => upload::upload(&uploader, &request.name, &output::encode_png(image)?)?,
        Data::Board(path) => {
            let project = board_file::load(path)?;
            let image = crate::editor::render::export_board(&project.document, &mut Default::default())
                .ok_or_else(|| anyhow::anyhow!(t("Доска пуста или больше 32 млн пикселей / 16384 px", "The board is empty or over 32 million pixels / 16384 px")))?;
            upload::upload(&uploader, &request.name, &output::encode_png(&image)?)?
        }
    };
    // Keep the URL even if another process has locked the clipboard or the window closed.
    let persist = (|| -> Result<()> {
        let root = crate::config::data_dir();
        std::fs::create_dir_all(&root)?;
        let mut file = OpenOptions::new().create(true).append(true).open(root.join("uploads.jsonl"))?;
        serde_json::to_writer(&mut file, &serde_json::json!({ "created": chrono::Local::now(), "url": result.url, "deletion_url": result.deletion_url, "name": request.name }))?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(e) = persist { log::error!("saving upload link: {e:#}; {}", result.url); }
    let copied = output::clipboard_write(request.ticket, || output::copy_text(&result.url)).unwrap_or_else(|e| { log::warn!("clipboard: {e:#}"); false });
    Ok(Completed { url: result.url, copied })
}
pub fn is_idle() -> bool { SERVICE.get().is_none_or(|s| *s.pending.0.lock().unwrap() == 0) }

/// Blocks until every queued upload has finished: quitting must not cut one off.
pub fn wait_idle() {
    let Some(service) = SERVICE.get() else { return };
    let mut pending = service.pending.0.lock().unwrap();
    while *pending != 0 { pending = service.pending.1.wait(pending).unwrap(); }
}
