//! `snapy-cli`: screenshots, text and QR codes from the command line, made for
//! AI agents (short output, `--json` when structure helps). It runs on its own:
//! no tray, no single-instance check, fine next to a running snapy.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use image::RgbaImage;

use crate::capture::top::{self, TopWindow};
use crate::capture::{monitors, screen};
use crate::geom::IRect;

const HELP: &str = r#"snapy-cli — screenshots, on-screen text (OCR) and QR codes from the command line.
Made for AI agents: one line per result, --json for structure. Coordinates are
physical screen pixels (the virtual desktop; monitors left/above the primary
one have negative coordinates).

USAGE
  snapy-cli <command> [target] [options]
  snapy-cli <command> --help

COMMANDS
  shot      Save a PNG of the target; prints its absolute path.
  text      Recognize the text in the target (Windows OCR, offline); prints it.
  qr        Decode QR codes in the target; prints one per line (exit 1 if none).
  windows   List visible top-level windows: id, process, minimized, rect, title.
  monitors  List monitors: index, rect, DPI scale, primary.
  help      This text. --version prints the version.

TARGETS (shot, text, qr; default --screen)
  --screen               The whole virtual desktop.
  --monitor <n|primary>  One monitor; n is the index from `snapy-cli monitors`.
  --window <query>       A window, captured even when other windows cover it.
                         query: an id from `snapy-cli windows`, a process name
                         ("discord.exe" or "discord"), or part of the title
                         (case-insensitive). Several matches -> error listing them.
  --active               The foreground window.
  --region x,y,w,h       A rect of the screen.
  --file <path>          An existing picture (text and qr only).

OPTIONS
  --crop x,y,w,h   Only this part of the target (relative to its top-left).
  --max <px>       Shrink so the longest side is at most px. Agents: use e.g.
                   --max 1600 to save tokens; small text needs the full size.
  --out <path>     Where shot writes (default %TEMP%\snapy-cli\snp_<time>.png).
                   A .jpg path, or --jpg, writes JPEG.
  --jpg [quality]  JPEG instead of PNG (quality 1-100, default 85).
  --cursor         Draw the mouse cursor (screen, monitor and region targets).
  --json           Structured output (shot, windows, monitors, qr, text).

OUTPUT AND EXIT CODES
  shot      path                 --json: {"path","width","height","rect":[x,y,w,h],"title"}
  text      the text, lines kept --json: {"text","lines":[...]}
  qr        one code per line    --json: {"codes":[...]}
  windows   id  process  [min]  x,y,w,h  title
  monitors  index  x,y,w,h  scale  [primary]
  0 ok · 1 nothing found (qr, empty text) · 2 bad arguments · 3 failed (message on stderr)

EXAMPLES
  snapy-cli shot --max 1600
  snapy-cli windows
  snapy-cli shot --window 263524
  snapy-cli shot --window discord.exe --out C:\tmp\discord.png
  snapy-cli shot --window "Visual Studio Code" --crop 0,0,800,600
  snapy-cli shot --monitor primary --jpg 70 --max 1280
  snapy-cli text --region 100,200,600,80
  snapy-cli text --window notepad.exe
  snapy-cli qr --screen
  snapy-cli text --file C:\tmp\scan.png --json
"#;

const SHOT_HELP: &str = r#"snapy-cli shot [target] [--crop x,y,w,h] [--max px] [--out path] [--jpg [q]] [--cursor] [--json]
Saves a picture of the target and prints its absolute path.
Targets: --screen (default) | --monitor <n|primary> | --window <id|process|title part> | --active | --region x,y,w,h
--window works for covered windows (PrintWindow), not for minimized ones.
Default file: %TEMP%\snapy-cli\snp_<YYYY-MM-DD_HH-MM-SS-mmm>.png
--max 1600 keeps the picture cheap for a model; drop it to read small text.
--json: {"path","width","height","rect":[x,y,w,h],"title"} (rect: the target on screen, before --crop)
Examples:
  snapy-cli shot --window chrome.exe --max 1600
  snapy-cli shot --region 0,0,1920,1080 --cursor
"#;

const TEXT_HELP: &str = r#"snapy-cli text [target] [--crop x,y,w,h] [--json]
Recognizes the text in the target with the OCR built into Windows (offline,
languages of the Windows profile that have an OCR pack) and prints it, line by line.
Targets: --screen (default) | --monitor <n|primary> | --window <query> | --active | --region x,y,w,h | --file <path>
Exit 1 when no text is found. --json: {"text","lines":[...]}
Examples:
  snapy-cli text --window notepad.exe
  snapy-cli text --region 100,200,600,80
"#;

const QR_HELP: &str = r#"snapy-cli qr [target] [--crop x,y,w,h] [--json]
Decodes every QR code in the target and prints each on its own line.
Targets: --screen (default) | --monitor <n|primary> | --window <query> | --active | --region x,y,w,h | --file <path>
Exit 1 when there is none. --json: {"codes":[...]}
Examples:
  snapy-cli qr
  snapy-cli qr --file C:\tmp\code.png
"#;

const WINDOWS_HELP: &str = r#"snapy-cli windows [--json]
Lists visible top-level windows with a title, front to back:
  id  process  [min]  x,y,w,h  title
The id (or the process name, or part of the title) goes to --window.
--json: [{"id","process","title","rect":[x,y,w,h],"minimized"}]
"#;

const MONITORS_HELP: &str = r#"snapy-cli monitors [--json]
Lists monitors: index  x,y,w,h  scale  [primary]. The index goes to --monitor.
--json: [{"index","rect":[x,y,w,h],"scale","primary"}]
"#;

#[derive(Clone, Debug, PartialEq)]
pub enum MonitorPick {
    Index(usize),
    Primary,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Screen,
    Monitor(MonitorPick),
    Window(String),
    Active,
    Region(IRect),
    File(PathBuf),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Shot,
    Text,
    Qr,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub target: Target,
    pub crop: Option<IRect>,
    pub max: u32,
    pub out: Option<PathBuf>,
    /// JPEG quality when writing JPEG.
    pub jpg: Option<u8>,
    pub cursor: bool,
    pub json: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Help(&'static str),
    Version,
    Windows { json: bool },
    Monitors { json: bool },
    Run(Action, Options),
}

/// Exit codes.
pub const NOTHING: i32 = 1;
pub const USAGE: i32 = 2;
pub const FAILED: i32 = 3;

fn rect(text: &str) -> Result<IRect, String> {
    let parts: Vec<i32> = text.split(',').map(|p| p.trim().parse::<i32>()).collect::<Result<_, _>>().map_err(|_| format!("expected x,y,w,h, got {text:?}"))?;
    match parts[..] {
        [x, y, w, h] if w > 0 && h > 0 => Ok(IRect::from_xywh(x, y, w, h)),
        [_, _, _, _] => Err(format!("width and height must be positive in {text:?}")),
        _ => Err(format!("expected x,y,w,h, got {text:?}")),
    }
}

/// Parses the arguments after the program name.
pub fn parse(args: &[String]) -> Result<Command, String> {
    let Some((first, rest)) = args.split_first() else { return Ok(Command::Help(HELP)) };
    let wants_help = rest.iter().any(|a| a == "--help" || a == "-h");
    let json = rest.iter().any(|a| a == "--json");
    let action = match first.as_str() {
        "help" | "--help" | "-h" => {
            return Ok(Command::Help(match rest.first().map(String::as_str) {
                Some("shot") => SHOT_HELP,
                Some("text") => TEXT_HELP,
                Some("qr") => QR_HELP,
                Some("windows") => WINDOWS_HELP,
                Some("monitors") => MONITORS_HELP,
                _ => HELP,
            }));
        }
        "--version" | "-V" | "version" => return Ok(Command::Version),
        "windows" if wants_help => return Ok(Command::Help(WINDOWS_HELP)),
        "monitors" if wants_help => return Ok(Command::Help(MONITORS_HELP)),
        "windows" | "monitors" => {
            if let Some(extra) = rest.iter().find(|a| *a != "--json") {
                return Err(format!("{first} takes only --json, not {extra:?}"));
            }
            return Ok(if first == "windows" { Command::Windows { json } } else { Command::Monitors { json } });
        }
        "shot" if wants_help => return Ok(Command::Help(SHOT_HELP)),
        "text" if wants_help => return Ok(Command::Help(TEXT_HELP)),
        "qr" if wants_help => return Ok(Command::Help(QR_HELP)),
        "shot" => Action::Shot,
        "text" => Action::Text,
        "qr" => Action::Qr,
        other => return Err(format!("unknown command {other:?}; see `snapy-cli --help`")),
    };
    let mut options = Options { target: Target::Screen, crop: None, max: 0, out: None, jpg: None, cursor: false, json: false };
    let mut targets = 0;
    let mut i = 0;
    let value = |i: &mut usize, flag: &str| -> Result<String, String> {
        *i += 1;
        rest.get(*i).cloned().ok_or_else(|| format!("{flag} needs a value"))
    };
    while i < rest.len() {
        let flag = rest[i].as_str();
        match flag {
            "--screen" => {
                options.target = Target::Screen;
                targets += 1;
            }
            "--active" => {
                options.target = Target::Active;
                targets += 1;
            }
            "--monitor" => {
                let v = value(&mut i, flag)?;
                options.target = Target::Monitor(if v.eq_ignore_ascii_case("primary") {
                    MonitorPick::Primary
                } else {
                    MonitorPick::Index(v.parse().map_err(|_| format!("--monitor takes an index or `primary`, got {v:?}"))?)
                });
                targets += 1;
            }
            "--window" => {
                options.target = Target::Window(value(&mut i, flag)?);
                targets += 1;
            }
            "--region" => {
                options.target = Target::Region(rect(&value(&mut i, flag)?)?);
                targets += 1;
            }
            "--file" => {
                if action == Action::Shot {
                    return Err("--file works with text and qr, not shot".into());
                }
                options.target = Target::File(PathBuf::from(value(&mut i, flag)?));
                targets += 1;
            }
            "--crop" => options.crop = Some(rect(&value(&mut i, flag)?)?),
            "--max" => {
                let v = value(&mut i, flag)?;
                options.max = v.parse().map_err(|_| format!("--max takes pixels, got {v:?}"))?;
            }
            "--out" if action == Action::Shot => options.out = Some(PathBuf::from(value(&mut i, flag)?)),
            "--jpg" if action == Action::Shot => {
                let quality = rest.get(i + 1).and_then(|v| v.parse::<u8>().ok());
                if quality.is_some() {
                    i += 1;
                }
                let q = quality.unwrap_or(85);
                if !(1..=100).contains(&q) {
                    return Err(format!("--jpg quality is 1-100, got {q}"));
                }
                options.jpg = Some(q);
            }
            "--cursor" if action == Action::Shot => options.cursor = true,
            "--json" => options.json = true,
            other => return Err(format!("unknown option {other:?} for {first}; see `snapy-cli {first} --help`")),
        }
        i += 1;
    }
    if targets > 1 {
        return Err("give one target: --screen, --monitor, --window, --active, --region or --file".into());
    }
    if options.cursor && matches!(options.target, Target::Window(_) | Target::Active) {
        return Err("--cursor works with --screen, --monitor and --region".into());
    }
    if options.out.as_deref().is_some_and(is_jpeg) && options.jpg.is_none() {
        options.jpg = Some(85);
    }
    Ok(Command::Run(action, options))
}

fn is_jpeg(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg"))
}

/// The one window `query` names: an id, a process name or a part of the title.
pub fn find_window<'a>(query: &str, windows: &'a [TopWindow]) -> Result<&'a TopWindow, String> {
    if let Ok(id) = query.parse::<isize>()
        && let Some(w) = windows.iter().find(|w| w.hwnd == id)
    {
        return Ok(w);
    }
    let q = query.to_lowercase();
    let stem = q.strip_suffix(".exe").unwrap_or(&q);
    let by_process: Vec<&TopWindow> = windows.iter().filter(|w| w.process.to_lowercase().strip_suffix(".exe").unwrap_or(&w.process.to_lowercase()) == stem).collect();
    let matches = if by_process.is_empty() { windows.iter().filter(|w| w.title.to_lowercase().contains(&q)).collect() } else { by_process };
    match matches[..] {
        [one] => Ok(one),
        [] => Err(format!("no window matches {query:?}; see `snapy-cli windows`")),
        _ => {
            let mut message = format!("{} windows match {query:?}, pick one by id:", matches.len());
            for w in matches {
                message.push_str(&format!("\n  {}  {}  {}", w.hwnd, w.process, w.title));
            }
            Err(message)
        }
    }
}

fn fmt_rect(r: IRect) -> String {
    format!("{},{},{},{}", r.x0, r.y0, r.width(), r.height())
}

fn json_rect(r: IRect) -> serde_json::Value {
    serde_json::json!([r.x0, r.y0, r.width(), r.height()])
}

/// The target's pixels, where it is on screen and the window's title.
fn grab(options: &Options) -> Result<(RgbaImage, IRect, Option<String>)> {
    let (image, rect, title) = match &options.target {
        Target::Screen => {
            let r = screen::virtual_screen();
            (screen::capture_rect(r, options.cursor)?, r, None)
        }
        Target::Region(r) => (screen::capture_rect(*r, options.cursor)?, *r, None),
        Target::Monitor(pick) => {
            let list = monitors::enumerate();
            let m = match pick {
                MonitorPick::Primary => list.iter().find(|m| m.rect.contains(0, 0)).or(list.first()),
                MonitorPick::Index(i) => list.get(*i),
            }
            .ok_or_else(|| anyhow!("no such monitor; see `snapy-cli monitors` ({} found)", list.len()))?;
            (screen::capture_rect(m.rect, options.cursor)?, m.rect, None)
        }
        Target::Window(query) => {
            let windows = top::top_windows();
            let w = find_window(query, &windows).map_err(|e| anyhow!(e))?;
            (top::capture(w)?, w.rect, Some(w.title.clone()))
        }
        Target::Active => {
            let w = top::active().context("there is no foreground window")?;
            (top::capture(&w)?, w.rect, Some(w.title.clone()))
        }
        Target::File(path) => (image::open(path).with_context(|| format!("reading {}", path.display()))?.to_rgba8(), IRect::EMPTY, None),
    };
    let image = match options.crop {
        Some(c) => {
            let c = c.intersect(&IRect::new(0, 0, image.width() as i32, image.height() as i32));
            if c.is_empty() {
                bail!("--crop is outside the {}x{} picture", image.width(), image.height());
            }
            image::imageops::crop_imm(&image, c.x0 as u32, c.y0 as u32, c.width() as u32, c.height() as u32).to_image()
        }
        None => image,
    };
    Ok((shrink(image, options.max), rect, title))
}

/// Longest side at most `max` (0: as is).
fn shrink(image: RgbaImage, max: u32) -> RgbaImage {
    let longest = image.width().max(image.height());
    if max == 0 || longest <= max {
        return image;
    }
    let k = max as f64 / longest as f64;
    let (w, h) = (((image.width() as f64 * k).round() as u32).max(1), ((image.height() as f64 * k).round() as u32).max(1));
    image::imageops::resize(&image, w, h, image::imageops::FilterType::Triangle)
}

fn default_out(jpeg: bool) -> PathBuf {
    std::env::temp_dir().join("snapy-cli").join(format!("{}.{}", chrono::Local::now().format("snp_%Y-%m-%d_%H-%M-%S-%3f"), if jpeg { "jpg" } else { "png" }))
}

fn save(image: &RgbaImage, path: &Path, jpg: Option<u8>) -> Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    match jpg {
        Some(quality) => {
            let rgb = image::DynamicImage::ImageRgba8(image.clone()).to_rgb8();
            let mut file = std::io::BufWriter::new(std::fs::File::create(path)?);
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut file, quality).encode_image(&rgb)?;
            file.flush()?;
            Ok(())
        }
        None => crate::output::save_image(path, image),
    }
}

/// Runs a parsed command, writing to `out`; returns the exit code.
pub fn run(command: Command, out: &mut impl Write) -> Result<i32> {
    match command {
        Command::Help(text) => write!(out, "{text}")?,
        Command::Version => writeln!(out, "snapy-cli {}", env!("CARGO_PKG_VERSION"))?,
        Command::Windows { json } => {
            let windows = top::top_windows();
            if json {
                let list: Vec<_> = windows
                    .iter()
                    .map(|w| serde_json::json!({ "id": w.hwnd, "process": w.process, "title": w.title, "rect": json_rect(w.rect), "minimized": w.minimized }))
                    .collect();
                writeln!(out, "{}", serde_json::Value::Array(list))?;
            } else {
                for w in &windows {
                    writeln!(out, "{}  {}  {}{}  {}", w.hwnd, w.process, if w.minimized { "[min]  " } else { "" }, fmt_rect(w.rect), w.title)?;
                }
            }
        }
        Command::Monitors { json } => {
            let list = monitors::enumerate();
            if json {
                let list: Vec<_> = list
                    .iter()
                    .enumerate()
                    .map(|(i, m)| serde_json::json!({ "index": i, "rect": json_rect(m.rect), "scale": m.scale, "primary": m.rect.contains(0, 0) }))
                    .collect();
                writeln!(out, "{}", serde_json::Value::Array(list))?;
            } else {
                for (i, m) in list.iter().enumerate() {
                    writeln!(out, "{i}  {}  {}{}", fmt_rect(m.rect), m.scale, if m.rect.contains(0, 0) { "  primary" } else { "" })?;
                }
            }
        }
        Command::Run(Action::Shot, options) => {
            let (image, rect, title) = grab(&options)?;
            let path = options.out.clone().unwrap_or_else(|| default_out(options.jpg.is_some()));
            let path = std::path::absolute(&path).unwrap_or(path);
            save(&image, &path, options.jpg)?;
            if options.json {
                let value = serde_json::json!({ "path": path, "width": image.width(), "height": image.height(), "rect": json_rect(rect), "title": title });
                writeln!(out, "{value}")?;
            } else {
                writeln!(out, "{}", path.display())?;
            }
        }
        Command::Run(Action::Text, options) => {
            let (image, _, _) = grab(&Options { max: 0, ..options.clone() })?;
            let text = crate::ocr::text(&image)?;
            if options.json {
                writeln!(out, "{}", serde_json::json!({ "text": text, "lines": text.lines().collect::<Vec<_>>() }))?;
            } else if !text.is_empty() {
                writeln!(out, "{text}")?;
            }
            if text.trim().is_empty() {
                return Ok(NOTHING);
            }
        }
        Command::Run(Action::Qr, options) => {
            let (image, _, _) = grab(&Options { max: 0, ..options.clone() })?;
            let codes = crate::ocr::qr(&image);
            if options.json {
                writeln!(out, "{}", serde_json::json!({ "codes": codes }))?;
            } else {
                for code in &codes {
                    writeln!(out, "{code}")?;
                }
            }
            if codes.is_empty() {
                return Ok(NOTHING);
            }
        }
    }
    Ok(0)
}

/// `snapy-cli`'s `main`: returns the process exit code.
pub fn main() -> i32 {
    crate::platform::enable_dpi_awareness();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = match parse(&args) {
        Ok(command) => command,
        Err(message) => {
            eprintln!("snapy-cli: {message}");
            return USAGE;
        }
    };
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    match run(command, &mut out) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("snapy-cli: {e:#}");
            FAILED
        }
    }
}

